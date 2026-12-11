//! rhizome-daemon: on-device root daemon.
//!
//! Modes:
//!   --socket PATH   listen on a UNIX socket (default; started by the module's service.sh)
//!   --stdio         serve one session on stdin/stdout (e.g. `adb shell su -c '... --stdio'`)
//!   --check         print detected facts and exit (diagnostics)
//!   --shell-mode    no-root mode as uid 2000 (implied when run as shell; docs/NOROOT.md), with
//!                   --detach / --noroot-status / --noroot-stop / --relay and --helper PATH
//! Options: --config FILE, --state-dir DIR (logs go to DIR/logs), --foreground (log to stderr),
//!          --boot (started by service.sh; honors daemon.autostart)
//!
//! Exit codes (service.sh relies on them): 0 = deliberate stop, do not restart;
//! 1 = runtime error; 2 = bad arguments, do not restart; 101 = panic on the main thread
//! (report in <state>/logs/crash.log). Killed by a signal: the shell sees 128+N.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

// Most of the daemon is Android/unix-only; on Windows only the pure modules are built (for tests).
#![cfg_attr(not(unix), allow(dead_code))]

mod apksig;
mod appupload;
mod apps;
mod boot;
mod backup;
mod capinfo;
mod config;
mod crash;
mod diag;
mod fsops;
mod fswrite;
#[cfg(unix)]
mod detect;
mod grants;
mod helper;
mod log;
mod logread;
mod manager_mode;
mod modules;
mod netpolicy;
mod perf;
mod procs;
mod provider;
mod rescue;
mod rotate;
mod settings;
mod terminal;
#[cfg(unix)]
mod server;
mod shellmode;
mod shizuku;
#[cfg(unix)]
mod watch;
mod workers;

#[cfg(not(unix))]
fn main() {
    eprintln!("rhizome-daemon only runs on Android (build with: cargo ndk -t arm64-v8a build -p rhizome-daemon)");
    std::process::exit(2);
}

#[cfg(unix)]
fn main() {
    // Shizuku shell-level server launcher (shizuku/drop.rs): must run while single-threaded.
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some(cmd) = shizuku::drop::parse(&argv) {
        std::process::exit(match cmd {
            Ok(prog) => shizuku::drop::exec_as_shell(&prog),
            Err(usage) => {
                eprintln!("{usage}");
                2
            }
        });
    }
    std::process::exit(unix_main::run());
}

#[cfg(unix)]
mod unix_main {
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::Arc;

    use rhizome_core::capability::CapabilitySet;
    use rhizome_core::oplog::{JsonLinesLog, NullLog, OperationLog};
    use rhizome_core::peer::PeerClass;
    use rhizome_core::capability::Capability;
    use rhizome_core::session::{AppAccess, DeviceBackend, DeviceFacts};
    use rhizome_core::{ApiError, DAEMON_SOCKET};
    use rhizome_protocol::v1;

    use crate::config::{self, Config};
    use crate::detect::{self, Snapshot};
    use rhizome_core::ErrorCode;

    use crate::apps::Resolver;
    use crate::helper;
    use crate::workers::{ProcessSpawner, Workers};
    use crate::procs::{self, ProcFs};
    use crate::grants::{Grants, GrantsConfig, PromptInfo, Prompter, MANAGER_PACKAGE};
    use crate::rotate::RotatingFile;
    use crate::{error, info, provider, server, warn};

    const OPLOG_MAX: u64 = 2 * 1024 * 1024;

    struct Args {
        socket: PathBuf,
        state_dir: Option<PathBuf>,
        config: Option<PathBuf>,
        stdio: bool,
        check: bool,
        foreground: bool,
        boot: bool,
        socket_label: Option<String>,
        probe: bool,
        manager_cert: Option<PathBuf>,
        /// No-root mode (docs/NOROOT.md): `--shell-mode`, implied when run as uid 2000.
        shell_mode: bool,
        /// Shell mode: start in the background (single instance) and print a JSON report.
        detach: bool,
        /// Framework helper (helper.jar, or the manager APK); default: helper.jar next to the daemon.
        helper: Option<PathBuf>,
        /// Shell-mode control command: "status", "stop" or "relay".
        control: Option<&'static str>,
    }

    fn parse_args() -> Result<Args, String> {
        let mut a = Args { socket: DAEMON_SOCKET.into(), state_dir: None, config: None, stdio: false, check: false, foreground: false, boot: false, socket_label: None, probe: false, manager_cert: None, shell_mode: false, detach: false, helper: None, control: None };
        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--socket" => a.socket = it.next().ok_or("--socket needs a path")?.into(),
                "--state-dir" => a.state_dir = Some(it.next().ok_or("--state-dir needs a path")?.into()),
                "--config" => a.config = Some(it.next().ok_or("--config needs a path")?.into()),
                "--stdio" => a.stdio = true,
                "--check" => a.check = true,
                "--foreground" => a.foreground = true,
                "--boot" => a.boot = true,
                // File holding the SHA-256 (hex) of the manager app's signing certificate.
                "--manager-cert" => a.manager_cert = Some(it.next().ok_or("--manager-cert needs a path")?.into()),
                // DEV/TEST: override the provider's socket label (e.g. on an emulator without a root provider policy).
                "--socket-label" => a.socket_label = Some(it.next().ok_or("--socket-label needs a label")?),
                // DEV/TEST: act as a client: connect to --socket, handshake, print the result, exit.
                "--probe" => a.probe = true,
                // No-root mode (docs/NOROOT.md).
                "--shell-mode" => a.shell_mode = true,
                "--detach" => a.detach = true,
                "--helper" => a.helper = Some(it.next().ok_or("--helper needs a path")?.into()),
                "--noroot-status" => a.control = Some("status"),
                "--noroot-stop" => a.control = Some("stop"),
                "--relay" => a.control = Some("relay"),
                "--version" => {
                    println!("rhizome-daemon {}", rhizome_core::VERSION);
                    std::process::exit(0);
                }
                other => return Err(format!("unknown argument `{other}`")),
            }
        }
        Ok(a)
    }

    struct Backend {
        name: &'static str,
        /// No-root mode (docs/NOROOT.md): what the shell-mode daemon found. `None` as root.
        shell: Option<crate::shellmode::Probe>,
        snap: Snapshot,
        grants: Grants,
        workers: Arc<Workers>,
        procs: ProcFs,
        /// `<state>/logs` for `logs.read`; `None` without --state-dir.
        logs: Option<crate::logread::LogDir>,
        /// fs.stat / fs.list / fs.pull (M4, read-only).
        fs: crate::fsops::Fs,
        /// fs.push / fs.mkdir / fs.remove / fs.rename / fs.chmod / fs.chown (M4 writes).
        fsw: crate::fswrite::FsWrite,
        /// Modules (P3): discovery, modules.json, root module workers. Shared with the
        /// diagnostics source layer (module sources).
        modules: Arc<crate::modules::Modules>,
        /// Diagnostics (M5): the source layer behind diag.*.
        diag: crate::diag::Diag,
        /// Performance (M6): perf.snapshot / perf.stream / perf.trace.
        perf: crate::perf::Perf,
        /// Shizuku API compatibility: shizuku.* (docs/SHIZUKU.md).
        shizuku: Arc<crate::shizuku::Shizuku>,
        /// Terminal (advanced tier): terminal.open / terminal.open.root.
        terminals: crate::terminal::Terminals,
        /// Manager advanced mode (`<state>/manager.json`).
        mode: crate::manager_mode::ManagerMode,
        /// `<state>/tmp` for apps.install uploads; `None` without --state-dir.
        tmp_dir: Option<PathBuf>,
        /// Boot & rescue (docs/RESCUE.md): boot.report and rescue.*.
        boot: crate::boot::Boot,
        rescue: crate::rescue::Rescue,
        /// App backup & restore: backup.create / backup.restore / backup.inspect.
        backup: crate::backup::Backup,
        /// Daemon settings: settings.get / settings.set / settings.reload (docs/SETTINGS.md).
        /// Holds the running config; [`Backend::apply_settings`] pushes changes into the
        /// components, which read their live values at use time.
        settings: crate::settings::Settings,
        /// `daemon.max_connections`, read by the server for every new connection.
        max_connections: Arc<std::sync::atomic::AtomicUsize>,
        /// Root (not no-root mode): the terminal capabilities can be offered.
        root: bool,
        /// daemon.restart: started by the module's supervisor (service.sh, --boot), which
        /// relaunches it on exit code [`RESTART_EXIT`]. Otherwise nothing would start it again.
        supervised: bool,
        /// SHA-256 of the manager's signing certificate (`--manager-cert`); manager.network.*
        /// acts only on the uid of the genuine manager.
        manager_cert: Option<String>,
    }

    /// Exit code asking module/service.sh for an immediate restart (not counted as a failure).
    pub const RESTART_EXIT: i32 = 75;
    /// Time for the answer to reach the client before the process exits.
    const RESTART_DELAY_MS: u32 = 300;

    impl DeviceBackend for Backend {
        fn backend_name(&self) -> &str {
            self.name
        }
        fn facts(&self) -> &DeviceFacts {
            &self.snap.facts
        }
        fn detected(&self) -> &CapabilitySet {
            &self.snap.detected
        }
        fn device_info(&self) -> Result<v1::DeviceInfo, ApiError> {
            Ok(self.snap.info.clone())
        }
        fn app_access(&self, uid: u32, requested: &CapabilitySet, client_name: &str) -> Result<AppAccess, ApiError> {
            if self.shell.is_some() {
                info!("app uid={uid} refused: no-root mode");
                return Err(ApiError::new(ErrorCode::PermissionDenied, "handshake", "no-root mode: apps cannot use this daemon (the manager connects through Shizuku)")
                    .target(format!("uid {uid}"))
                    .backend(self.name));
            }
            let mut r = self.grants.app_access(uid, requested, client_name);
            if let Ok(a) = &mut r {
                if a.class == "manager" {
                    // Advanced mode: dangerous capabilities the manager named and the mode allows.
                    a.allowed = self.mode.manager_allowed(&a.allowed, requested);
                }
            }
            match &r {
                Ok(a) => info!("app uid={uid} allowed as {}: {:?}", a.class, a.allowed.to_strings()),
                Err(e) => info!("app uid={uid} refused: {} {}", e.code.as_str(), e.reason),
            }
            r
        }
        fn packages(&self, req: &v1::Request) -> Result<v1::response::Result, ApiError> {
            let Some(h) = self.workers.get(helper::FRAMEWORK) else {
                return Err(ApiError::new(ErrorCode::CapabilityUnavailable, &req.operation, "framework helper is not installed").backend("packagemanager"));
            };
            let r = h.call(req, helper::timeout_override(&req.operation).unwrap_or(h.spec().default_call_timeout));
            if !matches!(req.operation.as_str(), "apps.list" | "apps.info" | "users.list") {
                match &r {
                    Ok(_) => info!("{} ok", req.operation),
                    Err(e) => warn!("{} failed: {} {}", req.operation, e.code.as_str(), e.reason),
                }
            }
            r
        }
        fn processes(&self, req: &v1::Request) -> Result<v1::response::Result, ApiError> {
            use v1::request::Body;
            use v1::response::Result as R;
            let text = std::fs::read_to_string(crate::apps::PACKAGES_LIST).unwrap_or_default();
            let pkgs = crate::apps::parse_packages_list(&text);
            match &req.body {
                Some(Body::ProcessInfo(r)) => self.procs.detail(r.pid, &pkgs).map(R::ProcessDetail),
                Some(Body::ProcessSignal(r)) => {
                    let res = procs::send_signal(&self.procs, r.pid, &r.signal, &pkgs);
                    match &res {
                        Ok(s) => info!("process.signal {} -> pid {} ({})", s.signal, s.pid, s.name),
                        Err(e) => warn!("process.signal refused/failed: {} {}", e.code.as_str(), e.reason),
                    }
                    res.map(R::ProcessSignal)
                }
                _ => self.procs.list(&pkgs).map(R::ProcessList),
            }
        }
        fn files(&self, req: &v1::Request) -> Result<v1::response::Result, ApiError> {
            use v1::request::Body;
            use v1::response::Result as R;
            match &req.body {
                Some(Body::FsStat(r)) => self.fs.stat(r).map(R::FileStat),
                Some(Body::FsList(r)) => self.fs.list(r).map(R::FileList),
                Some(Body::FsMkdir(r)) => self.fsw.mkdir(r).map(R::FsWrite),
                Some(Body::FsRemove(r)) => self.fsw.remove(r).map(R::FsWrite),
                Some(Body::FsRename(r)) => self.fsw.rename(r).map(R::FsWrite),
                Some(Body::FsChmod(r)) => self.fsw.chmod(r).map(R::FsWrite),
                Some(Body::FsChown(r)) => self.fsw.chown(r).map(R::FsWrite),
                _ => Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "request body does not match the operation")),
            }
        }
        fn grants(&self, operation: &str, body: Option<&v1::request::Body>) -> Result<v1::GrantList, ApiError> {
            let r = self.grants.handle(operation, body);
            if r.is_ok() && operation != "grants.list" {
                info!("{operation} done");
            }
            r
        }
        fn download(&self, req: &v1::Request) -> Result<rhizome_core::stream::Download<'_>, ApiError> {
            use v1::request::Body;
            // perf.stream / perf.trace accept no body (all defaults), so route them by name.
            match (req.operation.as_str(), &req.body) {
                ("perf.stream", b) => return self.perf.stream(if let Some(Body::PerfStream(r)) = b { Some(r) } else { None }),
                ("perf.trace", b) => {
                    let r = if let Some(Body::PerfTrace(r)) = b { Some(r) } else { None };
                    let res = self.perf.trace(r);
                    match &res {
                        Ok(_) => info!("perf.trace recorded"),
                        Err(e) => info!("perf.trace failed: {} {}", e.code.as_str(), e.reason),
                    }
                    return res;
                }
                _ => {}
            }
            match (&req.body, &self.logs) {
                (Some(v1::request::Body::LogsRead(r)), Some(logs)) => logs.open(r),
                (Some(v1::request::Body::BackupCreate(r)), _) => {
                    let res = self.backup.create(r);
                    if let Err(e) = &res {
                        warn!("backup.create {} refused: {} {}", r.package, e.code.as_str(), e.reason);
                    }
                    res
                }
                (Some(v1::request::Body::FsPull(r)), _) => {
                    let res = self.fs.pull(r);
                    match &res {
                        Ok(_) => info!("fs.pull {}", r.path),
                        Err(e) => info!("fs.pull refused: {} {}", e.code.as_str(), e.reason),
                    }
                    res
                }
                _ => Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "no download backend for the operation").backend(self.name)),
            }
        }
        fn upload(&self, req: &v1::Request) -> Result<Box<dyn rhizome_core::stream::UploadSink + '_>, ApiError> {
            match &req.body {
                Some(v1::request::Body::FsPush(r)) => self.fsw.push(r),
                Some(v1::request::Body::AppInstall(r)) => {
                    if self.workers.get(helper::FRAMEWORK).is_none() {
                        return Err(ApiError::new(ErrorCode::CapabilityUnavailable, &req.operation, "framework helper is not installed").backend("packagemanager"));
                    }
                    let template = req.clone();
                    let downgrade = r.allow_downgrade;
                    let sink = crate::appupload::begin(
                        self.tmp_dir.as_deref(),
                        r,
                        Box::new(move |path: &std::path::Path| {
                            let mut call = template;
                            call.body = Some(v1::request::Body::AppInstall(v1::AppInstallRequest {
                                path: path.to_string_lossy().into_owned(),
                                allow_downgrade: downgrade,
                                delete_after: true,
                                upload: false,
                                size: 0,
                            }));
                            self.packages(&call)
                        }),
                    );
                    match &sink {
                        Ok(_) => info!("apps.install upload accepted: {} bytes", r.size),
                        Err(e) => info!("apps.install upload refused: {} {}", e.code.as_str(), e.reason),
                    }
                    Ok(Box::new(sink?))
                }
                Some(v1::request::Body::BackupRestore(r)) => self.backup.restore(r),
                Some(v1::request::Body::BackupInspect(r)) => self.backup.inspect(r),
                _ => Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "no upload backend for the operation").backend(self.name)),
            }
        }
        fn audit(&self, peer: &PeerClass, req: &v1::Request, outcome: &str) {
            let who = match peer {
                PeerClass::App { uid } => format!("app uid={uid}"),
                other => other.as_str().to_string(),
            };
            let details = if req.operation.starts_with("rescue.") { crate::rescue::audit_details(req) } else { crate::fswrite::audit_details(req) };
            info!("audit {} {details} peer={who} result={outcome}", req.operation);
        }
        fn modules(&self, operation: &str, body: Option<&v1::request::Body>) -> Result<v1::ModuleList, ApiError> {
            let r = self.modules.handle(operation, body, &self.grants);
            match &r {
                Ok(_) if operation == "modules.list" => {}
                Ok(_) => info!("{operation} done"),
                Err(e) => warn!("{operation} failed: {} {}", e.code.as_str(), e.reason),
            }
            r
        }
        fn module_call(&self, req: &v1::Request) -> Result<v1::response::Result, ApiError> {
            let r = self.modules.call(req);
            if let Err(e) = &r {
                warn!("{} failed: {} {}", req.operation, e.code.as_str(), e.reason);
            }
            r
        }
        fn diag(&self, req: &v1::Request, peer_class: &str) -> Result<v1::response::Result, ApiError> {
            let r = self.diag.handle(req, peer_class);
            match &r {
                Ok(_) if req.operation == "diag.sources.set" => info!("diag.sources.set done"),
                Ok(_) => {}
                Err(e) => info!("{} failed: {} {}", req.operation, e.code.as_str(), e.reason),
            }
            r
        }
        fn perf(&self, req: &v1::Request) -> Result<v1::response::Result, ApiError> {
            let r = if let Some(v1::request::Body::PerfSnapshot(r)) = &req.body { Some(r) } else { None };
            self.perf.snapshot(r).map(v1::response::Result::PerfSnapshot)
        }
        fn shizuku(&self, req: &v1::Request) -> Result<v1::response::Result, ApiError> {
            self.shizuku.handle(req)
        }
        fn terminal(&self, req: &v1::Request, peer: &PeerClass, peer_class: &str) -> Result<rhizome_core::terminal::TerminalSession, ApiError> {
            let who = match peer {
                PeerClass::App { uid } => format!("{peer_class} uid={uid}"),
                other => other.as_str().to_string(),
            };
            self.terminals.open(req, &who)
        }

        fn manager_advanced(&self, req: &v1::Request, peer_class: &str) -> Result<v1::response::Result, ApiError> {
            if req.operation.starts_with("manager.network.") {
                return self.manager_network(req, peer_class);
            }
            let r = self.mode.handle(&req.operation, req.body.as_ref(), peer_class);
            if req.operation == "manager.advanced.set" {
                match &r {
                    Ok(_) => info!("manager advanced mode {} (changed by {peer_class})", self.mode.state().summary()),
                    Err(e) => warn!("manager advanced mode change by {peer_class} refused: {} {}", e.code.as_str(), e.reason),
                }
            }
            r.map(v1::response::Result::ManagerAdvanced)
        }
        fn dynamic_capabilities(&self) -> CapabilitySet {
            let mut caps = self.modules.dynamic_capabilities();
            // Terminal (advanced tier): only while the live settings switch it on.
            if self.root {
                let t = self.terminals.config();
                if t.shell_enabled() {
                    caps.insert(Capability::Terminal);
                }
                if t.root_enabled() {
                    caps.insert(Capability::TerminalRoot);
                }
            }
            caps
        }
        fn boot(&self, req: &v1::Request, peer_class: &str) -> Result<v1::response::Result, ApiError> {
            use crate::diag::props::PropReader;
            let r = if let Some(v1::request::Body::BootReport(r)) = &req.body { *r } else { Default::default() };
            let live = crate::boot::Live::read(crate::diag::props::Bionic.all().unwrap_or_default());
            self.boot.report(&r, peer_class, &live).map(v1::response::Result::BootReport)
        }
        fn rescue(&self, req: &v1::Request) -> Result<v1::response::Result, ApiError> {
            let rhz = crate::modules::RescueModules { modules: &self.modules, grants: &self.grants };
            let r = self.rescue.handle(req, &rhz, crate::boot::now_ms() as u64);
            match &r {
                Ok(_) if req.operation == "rescue.status" => {}
                Ok(v1::response::Result::RescueResult(x)) => {
                    for a in &x.actions {
                        info!("{}: {} {} {}", req.operation, a.target, a.action, a.detail);
                    }
                }
                Ok(_) => {}
                Err(e) => warn!("{} failed: {} {}", req.operation, e.code.as_str(), e.reason),
            }
            r
        }
        fn settings(&self, req: &v1::Request, peer_class: &str, granted: &CapabilitySet) -> Result<v1::response::Result, ApiError> {
            let adv = granted.contains(&Capability::SettingsAdvanced);
            if let Some(v1::request::Body::DaemonRestart(_)) = &req.body {
                return self.restart(req, peer_class);
            }
            let apply = |old: &Config, new: &Config| self.apply_settings(old, new);
            let r = match &req.body {
                Some(v1::request::Body::SettingsSet(b)) => {
                    let r = self.settings.set(b, peer_class, adv, &apply);
                    match &r {
                        Ok(l) if l.applied.is_empty() => info!("settings.set {} = {} by {peer_class}: saved{}", b.key, b.value, if crate::settings::find(b.key.trim()).is_some_and(|k| k.applies == crate::settings::Applies::NextStart) { "; applies when the daemon next starts" } else { "; nothing to apply" }),
                        Ok(l) => info!("settings.set {} = {} by {peer_class}: applied ({})", b.key, b.value, l.applied.join("; ")),
                        Err(e) => warn!("settings.set {} by {peer_class} refused: {} {}", b.key, e.code.as_str(), e.reason),
                    }
                    r
                }
                Some(v1::request::Body::SettingsReload(_)) => {
                    let r = self.settings.reload(peer_class, adv, &apply);
                    match &r {
                        Ok(l) => {
                            info!("settings.reload by {peer_class}: {}", if l.applied.is_empty() { "nothing changed".to_string() } else { format!("applied ({})", l.applied.join("; ")) });
                            for p in &l.problems {
                                warn!("config: {p}");
                            }
                        }
                        Err(e) => warn!("settings.reload by {peer_class} failed: {} {}", e.code.as_str(), e.reason),
                    }
                    r
                }
                _ => self.settings.get(peer_class, adv),
            };
            r.map(v1::response::Result::Settings)
        }
        fn capability_reason(&self, cap: &Capability) -> String {
            match &self.shell {
                Some(p) => crate::shellmode::reason(cap, p),
                None => crate::capinfo::reason(cap, self.snap.evidence.euid == 0),
            }
        }
        fn shell_mode(&self) -> bool {
            self.shell.is_some()
        }
        fn capability_backend(&self, cap: &Capability) -> String {
            crate::capinfo::backend(cap, self.name)
        }
    }

    impl Backend {
        /// manager.network.get / manager.network.allow (crate::netpolicy): the uid is the genuine
        /// manager's (package and pinned certificate), user 0; never one from the request.
        fn manager_network(&self, req: &v1::Request, peer_class: &str) -> Result<v1::response::Result, ApiError> {
            let op = req.operation.as_str();
            if self.shell.is_some() {
                return Err(ApiError::new(ErrorCode::UnsupportedOperation, op, "needs the root daemon (no-root mode cannot change network policy)").backend(self.name));
            }
            let pin = self.manager_cert.as_deref().ok_or_else(|| ApiError::new(ErrorCode::CapabilityUnavailable, op, "no manager certificate configured, so the manager app is not known").backend(self.name))?;
            let m = Resolver::default()
                .by_package(MANAGER_PACKAGE)
                .map_err(|e| ApiError::new(ErrorCode::NotFound, op, format!("the manager app is not installed or unreadable: {e}")).target(MANAGER_PACKAGE))?;
            if m.cert_sha256 != pin {
                return Err(ApiError::new(ErrorCode::PermissionDenied, op, "the installed dev.rhizome.manager is not signed with the pinned manager key").target(MANAGER_PACKAGE));
            }
            let Some(h) = self.workers.get(helper::FRAMEWORK) else {
                return Err(ApiError::new(ErrorCode::CapabilityUnavailable, op, "framework helper is not installed").backend("netpolicy"));
            };
            let call = |uid: u32, remove: u32| -> Result<v1::ManagerNetwork, ApiError> {
                let hop = if remove == 0 { "manager.network.query" } else { "manager.network.remove" };
                let body = v1::request::Body::ManagerNetworkHelper(v1::ManagerNetworkHelperRequest { uid, remove_bits: remove });
                let r = v1::Request { request_id: rhizome_core::request_id::new_request_id(), operation: hop.into(), device: String::new(), body: Some(body) };
                match h.call(&r, h.spec().default_call_timeout)? {
                    v1::response::Result::ManagerNetwork(n) => Ok(n),
                    _ => Err(ApiError::new(ErrorCode::Internal, hop, "helper answered with the wrong result type")),
                }
            };
            let r = crate::netpolicy::handle(op, MANAGER_PACKAGE, m.uid, &call);
            if op == "manager.network.allow" {
                match &r {
                    Ok(n) => info!("manager.network.allow by {peer_class}: uid {} policy now 0x{:x}, removed [{}]", n.uid, n.policy, n.removed.join(", ")),
                    Err(e) => warn!("manager.network.allow by {peer_class} failed: {} {}", e.code.as_str(), e.reason),
                }
            }
            r.map(v1::response::Result::ManagerNetwork)
        }

        /// Pushes a new running config into the components (settings.set, settings.reload, the
        /// file watcher). Each component reads its value at use time, so this is all it takes.
        /// Returns what was done beyond the value changes (closed sessions, advanced mode off).
        fn apply_settings(&self, old: &Config, new: &Config) -> Vec<String> {
            let mut done = Vec::new();
            if old.log_level != new.log_level {
                crate::log::set_level(new.log_level);
            }
            if old.prompt_timeout_secs != new.prompt_timeout_secs || old.max_connections != new.max_connections {
                self.grants.set_limits(std::time::Duration::from_secs(new.prompt_timeout_secs), (new.max_connections / 2).max(1));
            }
            if old.max_connections != new.max_connections {
                self.max_connections.store(new.max_connections, std::sync::atomic::Ordering::SeqCst);
            }
            if old.terminal != new.terminal {
                if self.shell.is_none() {
                    done.extend(self.terminals.set_config(new.terminal.clone()));
                }
                if new.terminal.shell_enabled() && !old.terminal.shell_enabled() {
                    warn!("terminal.enabled = true: the advanced-tier terminal is available (root: {})", new.terminal.root_enabled());
                } else if new.terminal.root_enabled() && !old.terminal.root_enabled() {
                    warn!("terminal.root = true: the root terminal is available");
                }
            }
            if old.manager_allow_self_advanced != new.manager_allow_self_advanced {
                match self.mode.set_allow_self(new.manager_allow_self_advanced) {
                    Ok(Some(d)) => done.push(d),
                    Ok(None) => {}
                    Err(e) => {
                        warn!("manager: {e}");
                        done.push(e);
                    }
                }
            }
            if old.files_allow_protected != new.files_allow_protected {
                self.fsw.set_allow_protected(new.files_allow_protected);
                if new.files_allow_protected {
                    warn!("files.allow_protected = true: fs writes may change /data/adb, /data/system and /data/misc");
                }
            }
            if old.source_chains != new.source_chains {
                for w in self.diag.set_config_chains(new.source_chains.clone()) {
                    warn!("diag: {w}");
                    done.push(w);
                }
            }
            done
        }

        /// The config file changed on disk (watch.rs): apply it like `settings.reload`.
        fn reload_from_file(&self) {
            let apply = |old: &Config, new: &Config| self.apply_settings(old, new);
            match self.settings.reload_apply(&apply) {
                Ok((applied, problems)) => {
                    for p in &self.settings.changed_problems(problems) {
                        warn!("config: {p}");
                    }
                    if !applied.is_empty() {
                        info!("audit settings.reload peer=file-watcher result=ok applied: {}", applied.join("; "));
                    }
                }
                Err(e) => warn!("config file changed but cannot be read: {} {}; nothing applied", e.code.as_str(), e.reason),
            }
        }

        /// daemon.restart: answer first, then stop the Shizuku servers gracefully (their user
        /// services and processes end with them) and exit; service.sh starts a fresh daemon,
        /// which reads the config again. Workers and terminals end when their pipes and ptys
        /// close with this process.
        fn restart(&self, req: &v1::Request, peer_class: &str) -> Result<v1::response::Result, ApiError> {
            if !self.supervised {
                let how = if self.shell.is_some() {
                    "no-root mode: run `rhizome noroot stop` and `rhizome noroot start` (or stop and start it in the manager)"
                } else {
                    "this daemon was not started by the Rhizome module's supervisor, so nothing would start it again; restart it the way you started it, or reboot"
                };
                return Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, how));
            }
            info!("daemon.restart requested by {peer_class}: restarting in {RESTART_DELAY_MS} ms to apply the config");
            let shizuku = self.shizuku.clone();
            std::thread::Builder::new()
                .name("restart".into())
                .spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(RESTART_DELAY_MS as u64));
                    shizuku.shutdown();
                    info!("daemon.restart: exiting with {RESTART_EXIT}; the supervisor starts a new daemon");
                    std::process::exit(RESTART_EXIT);
                })
                .map_err(|e| ApiError::new(ErrorCode::Internal, &req.operation, format!("cannot schedule the restart: {e}")))?;
            Ok(v1::response::Result::DaemonRestart(v1::DaemonRestart { delay_ms: RESTART_DELAY_MS, pid: std::process::id() }))
        }
    }

    /// Launches the manager's prompt with `am start`, if the genuine manager is installed.
    fn prompter(manager_cert: Option<String>) -> Prompter {
        Box::new(move |p: &PromptInfo<'_>| {
            let Some(pin) = manager_cert.as_deref() else { return false };
            match Resolver::default().by_package(MANAGER_PACKAGE) {
                Ok(m) if m.cert_sha256 == pin => {}
                _ => return false,
            }
            let user = (p.uid / rhizome_core::peer::PER_USER_RANGE).to_string();
            let uid = p.uid.to_string();
            let caps = p.capabilities.join(",");
            let component = format!("{MANAGER_PACKAGE}/.GrantPromptActivity");
            let child = std::process::Command::new("/system/bin/am")
                .args(["start", "--user", &user, "-n", &component, "--es", "id", p.id, "--es", "package", p.package, "--ei", "uid", &uid, "--es", "caps", &caps])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            match child {
                Ok(mut c) => {
                    // Reap it in the background; do not delay the waiting connection.
                    std::thread::spawn(move || {
                        let _ = c.wait();
                    });
                    true
                }
                Err(e) => {
                    warn!("cannot launch the grant prompt: {e}");
                    false
                }
            }
        })
    }

    /// Launches the manager's Shizuku prompt (ShizukuPromptActivity, not exported, so only this
    /// root `am start` can open it), if the genuine manager is installed.
    fn shizuku_prompter(manager_cert: Option<String>) -> crate::shizuku::Prompter {
        Box::new(move |id: &str, package: &str, uid: u32| {
            let Some(pin) = manager_cert.as_deref() else { return false };
            match Resolver::default().by_package(MANAGER_PACKAGE) {
                Ok(m) if m.cert_sha256 == pin => {}
                _ => return false,
            }
            let user = (uid / rhizome_core::peer::PER_USER_RANGE).to_string();
            let component = format!("{MANAGER_PACKAGE}/.ShizukuPromptActivity");
            let child = std::process::Command::new("/system/bin/am")
                .args(["start", "--user", &user, "-n", &component, "--es", "id", id, "--es", "package", package, "--ei", "uid", &uid.to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            match child {
                Ok(mut c) => {
                    std::thread::spawn(move || {
                        let _ = c.wait();
                    });
                    true
                }
                Err(e) => {
                    warn!("cannot launch the Shizuku prompt: {e}");
                    false
                }
            }
        })
    }

    /// Module discovery through the framework helper's internal `modules.scan` operation
    /// (called directly on the worker; never routed for clients).
    fn module_scanner(workers: Arc<Workers>) -> crate::modules::Scanner {
        Box::new(move || {
            let op = crate::modules::SCAN_OP;
            let Some(h) = workers.get(helper::FRAMEWORK) else {
                return Err(ApiError::new(ErrorCode::CapabilityUnavailable, op, "framework helper is not installed; modules cannot be discovered").backend("packagemanager"));
            };
            let req = v1::Request {
                request_id: rhizome_core::request_id::new_request_id(),
                operation: op.into(),
                device: String::new(),
                body: Some(v1::request::Body::ModulesList(v1::ModulesListRequest {})),
            };
            match h.call(&req, h.spec().default_call_timeout)? {
                v1::response::Result::ModuleCandidates(c) => Ok(c.candidates),
                _ => Err(ApiError::new(ErrorCode::Internal, op, "framework helper answered with the wrong result type").backend("packagemanager")),
            }
        })
    }

    fn load_config(path: Option<&PathBuf>) -> (Config, Vec<String>) {
        let Some(p) = path else { return (Config::default(), vec![]) };
        match std::fs::read(p) {
            Ok(bytes) => config::parse(&String::from_utf8_lossy(&bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), vec![]),
            Err(e) => (Config::default(), vec![format!("cannot read {}: {e}; using defaults", p.display())]),
        }
    }

    pub fn run() -> i32 {
        let args = match parse_args() {
            Ok(a) => a,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "rhizome-daemon: {e}");
                return 2;
            }
        };
        if args.probe {
            return probe(&args.socket);
        }
        // No-root mode (docs/NOROOT.md): control commands, then the background start. Both run
        // first, while the process is still single-threaded (--detach forks).
        // SAFETY: geteuid cannot fail.
        let euid = unsafe { libc::geteuid() };
        let mut args = args;
        let shell_mode = args.shell_mode || euid == rhizome_core::noroot::SHELL_UID;
        if shell_mode {
            if euid != rhizome_core::noroot::SHELL_UID {
                let _ = writeln!(std::io::stderr(), "rhizome-daemon: --shell-mode runs as shell (uid 2000), not uid {euid}; with root, use the module");
                return 2;
            }
            args.state_dir.get_or_insert_with(|| rhizome_core::noroot::STATE_DIR.into());
        }
        let state = args.state_dir.clone().unwrap_or_else(|| rhizome_core::noroot::STATE_DIR.into());
        match args.control {
            Some("status") => {
                println!("{}", crate::shellmode::status(&state).to_json());
                return 0;
            }
            Some("stop") => {
                let r = crate::shellmode::stop(&state);
                println!("{}", r.to_json());
                return if r.running { 1 } else { 0 };
            }
            Some(_) => return crate::shellmode::relay(&state),
            None => {}
        }
        let mut notifier = None;
        if shell_mode && !args.check {
            if let Err(e) = crate::shellmode::prepare_state_dir(&state) {
                println!("{}", rhizome_core::noroot::Report { detail: format!("cannot create {}: {e}", state.display()), ..Default::default() }.to_json());
                return 1;
            }
            if args.detach && !args.stdio {
                match crate::shellmode::detach(&state) {
                    Ok(n) => notifier = Some(n),
                    Err(code) => return code,
                }
            }
        }
        let (cfg, problems) = load_config(args.config.as_ref());
        // Boot & rescue: at the first start of a boot, archive the previous boot's logs before
        // this daemon opens daemon.log (docs/RESCUE.md). Errors are logged once logging is up.
        let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string();
        let rotation = match (&args.state_dir, args.boot && !args.check) {
            (Some(d), true) => Some(crate::boot::Archive::new(d).rotate(&boot_id, crate::boot::now_ms())),
            _ => None,
        };
        let log_dir = args.state_dir.as_ref().map(|d| d.join("logs"));
        if let Some(d) = &log_dir {
            let _ = std::fs::create_dir_all(d);
        }
        // In --stdio mode stdout carries the protocol; logs must never go there.
        crate::log::init(cfg.log_level, log_dir.as_ref().map(|d| d.join("daemon.log")).as_deref(), args.foreground || args.check);
        crate::crash::install(log_dir.as_ref().map(|d| d.join("crash.log")));
        for p in &problems {
            warn!("config: {p}");
        }
        match &rotation {
            Some(Ok(crate::boot::Rotation::NewBoot { had_logs })) => info!("boot {boot_id}: previous boot archived in boots/1 (logs: {had_logs})"),
            Some(Ok(crate::boot::Rotation::SameBoot)) => info!("boot {boot_id}: daemon restarted in the same boot"),
            Some(Err(e)) => warn!("cannot archive the previous boot's logs: {e}"),
            None => {}
        }
        if !cfg.enabled && !args.check {
            info!("daemon.enabled=false in config; exiting");
            return 0;
        }
        if args.boot && !cfg.autostart && !args.check {
            info!("daemon.autostart=false in config; not starting at boot");
            return 0;
        }

        let mut snap = detect::snapshot();
        let helper_jar = match &args.helper {
            Some(p) if p.is_file() => Some(p.clone()),
            Some(p) => {
                warn!("--helper {} is not a file; looking next to the daemon", p.display());
                helper::locate()
            }
            None => helper::locate(),
        };
        // No-root mode: no Shizuku servers (the Shizuku app is the one running), no module store.
        let shizuku_jar = if shell_mode { None } else { crate::shizuku::spawn::locate() };
        let shell_probe = shell_mode.then(|| crate::shellmode::Probe {
            helper: helper_jar.is_some(),
            proc_readable: std::fs::read("/proc/1/stat").is_ok(),
            state_dir: args.state_dir.is_some(),
        });
        if let Some(p) = &shell_probe {
            snap.detected = snap.detected.union(&crate::shellmode::capabilities(p));
        }
        if snap.evidence.euid == 0 && !shell_mode {
            // Shizuku API compatibility (dangerous; approvals per app, docs/SHIZUKU.md).
            if shizuku_jar.is_some() {
                snap.detected.insert(Capability::Shizuku);
            }
            snap.detected.insert(Capability::GrantsManage);
            // Read-only filesystem access (M4): root can lstat/readdir/open anything SELinux allows.
            snap.detected.insert(Capability::FilesRead);
            // Filesystem writes (M4): dangerous, so only granted when requested explicitly
            // (host/root) or granted to an app by the user.
            snap.detected.insert(Capability::FilesWrite);
            if helper_jar.is_some() {
                snap.detected.insert(Capability::PackagesRead);
                snap.detected.insert(Capability::PackagesManage);
                // App backup & restore: dangerous, needs root + the helper (apps.info/stop/install).
                snap.detected.insert(Capability::Backup);
            }
            if std::fs::read("/proc/1/stat").is_ok() {
                snap.detected.insert(Capability::ProcessRead);
                snap.detected.insert(Capability::ProcessControl);
            }
            // diag.network (M5): interfaces/addresses from sysfs + getifaddrs, the rest from
            // the framework helper when it is installed.
            snap.detected.insert(Capability::Network);
            // perf.* (M6): procfs/sysfs metrics and the platform perfetto; read-only.
            snap.detected.insert(Capability::Performance);
            // Terminal (advanced tier): offered while the live settings switch it on, so it is
            // a dynamic capability (Backend::dynamic_capabilities), not a detected one.
            // Dangerous daemon settings (docs/SETTINGS.md): needs a config file to rewrite.
            if args.config.is_some() {
                snap.detected.insert(Capability::SettingsAdvanced);
            }
        }
        if log_dir.is_some() {
            snap.detected.insert(Capability::LogsRead);
        }
        // boot.report / rescue.status: always (they report what is missing); the rescue changes
        // need root and the state dir (kill switch and undo record live there).
        snap.detected.insert(Capability::BootRead);
        if snap.evidence.euid == 0 && args.state_dir.is_some() {
            snap.detected.insert(Capability::Rescue);
        }
        let det = &snap.detection;
        info!(
            "rhizome-daemon {} starting: provider={:?} variant={:?} confidence={:?} signals={:?} api={} abi={} selinux={:?}",
            rhizome_core::VERSION,
            det.provider,
            det.variant,
            det.confidence,
            det.signals,
            snap.facts.android_api,
            snap.facts.architecture,
            snap.facts.selinux
        );

        if args.check {
            println!("evidence: {:?}", snap.evidence);
            println!("detection: {:?}", snap.detection);
            println!("facts: {:?}", snap.facts);
            println!("info: {:?}", snap.info);
            let mut caps = snap.detected.clone();
            if snap.evidence.euid == 0 && !shell_mode && cfg.terminal.shell_enabled() {
                caps.insert(Capability::Terminal);
            }
            if snap.evidence.euid == 0 && !shell_mode && cfg.terminal.root_enabled() {
                caps.insert(Capability::TerminalRoot);
            }
            println!("capabilities: {:?}", caps.to_strings());
            println!("config: {cfg:?}");
            return 0;
        }
        if snap.evidence.euid != 0 && !shell_mode {
            error!("must run as root (euid={}); without root, start it in no-root mode (docs/NOROOT.md)", snap.evidence.euid);
            return 1;
        }

        let prov = provider::implementation(det.provider);
        let oplog: Arc<dyn OperationLog> = match log_dir.as_ref().map(|d| RotatingFile::open(&d.join("operations.jsonl"), OPLOG_MAX)) {
            Some(Ok(f)) => Arc::new(JsonLinesLog::new(f)),
            _ => Arc::new(NullLog),
        };
        let shizuku_available = match &shizuku_jar {
            Some(_) => Ok(()),
            None => Err(crate::capinfo::reason(&Capability::Shizuku, true)),
        };
        let manager_cert = args.manager_cert.as_ref().and_then(|p| match std::fs::read_to_string(p) {
            Ok(s) => Some(s.trim().to_string()),
            Err(e) => {
                warn!("cannot read manager certificate {}: {e}; the manager app will not be trusted", p.display());
                None
            }
        });
        if manager_cert.is_none() {
            info!("no manager certificate configured; app grants only via `rhizome grant`");
        }
        let (grants, problems) = Grants::new(GrantsConfig {
            store_path: args.state_dir.as_ref().filter(|_| !shell_mode).map(|d| d.join("grants.json")),
            resolver: Resolver::default(),
            manager_cert: manager_cert.clone(),
            prompter: prompter(manager_cert.clone()),
            prompt_timeout: std::time::Duration::from_secs(cfg.prompt_timeout_secs),
            max_waiting: (cfg.max_connections / 2).max(1),
            detected: snap.detected.clone(),
            backend: prov.name().to_string(),
        });
        for p in &problems {
            warn!("grants: {p}");
        }
        let workers = Workers::new(Arc::new(ProcessSpawner));
        if let Some(jar) = helper_jar {
            info!("framework helper: {}", jar.display());
            if let Err(e) = workers.register(helper::spec(&jar, log_dir.as_ref().map(|d| d.join("helper.log")))) {
                warn!("cannot register the framework helper: {}", e.reason);
            }
        }
        let (modules, problems) = crate::modules::Modules::new(crate::modules::ModulesConfig {
            store_path: args.state_dir.as_ref().filter(|_| !shell_mode).map(|d| d.join("modules.json")),
            scanner: module_scanner(workers.clone()),
            resolver: Resolver::default(),
            workers: workers.clone(),
            log_dir: log_dir.clone(),
        });
        for p in problems.iter().chain(modules.restore().iter()) {
            info!("modules: {p}");
        }
        let modules = Arc::new(modules);
        let (diag, problems) = crate::diag::Diag::new(crate::diag::DiagConfig {
            sources: vec![
                Box::new(crate::diag::adapters::AndroidSource { workers: workers.clone() }),
                Box::new(crate::diag::sysfs::SysfsSource::default()),
                Box::new(crate::diag::props::PropsSource {
                    reader: Box::new(crate::diag::props::Bionic),
                    selinux: Box::new(detect::selinux_mode),
                    kernel_release: detect::kernel_release(),
                    root_provider: prov.name().to_string(),
                }),
                Box::new(crate::diag::dumpsys::DumpsysSource::default()),
            ],
            modules: Some(Box::new(modules.clone())),
            config_chains: cfg.source_chains.clone(),
            store_path: args.state_dir.as_ref().map(|d| d.join("sources.json")),
        });
        for p in &problems {
            warn!("diag: {p}");
        }
        let logs = log_dir.clone().map(crate::logread::LogDir::new);
        if cfg.files_allow_protected {
            warn!("files.allow_protected = true: fs writes may change /data/adb, /data/system and /data/misc");
        }
        let live = {
            use crate::diag::props::PropReader;
            crate::boot::Live::read(crate::diag::props::Bionic.all().unwrap_or_default())
        };
        let started = crate::boot::daemon_start_event(&live, "daemon start");
        if let (Some(d), true) = (&args.state_dir, args.boot) {
            let a = crate::boot::Archive::new(d);
            let meta = match a.current().filter(|m| m.boot_id == live.boot_id) {
                Some(mut m) => {
                    m.events.push(crate::boot::daemon_start_event(&live, "daemon restart"));
                    m
                }
                None => crate::boot::current_meta(&live),
            };
            if let Err(e) = a.write_current(&meta) {
                warn!("cannot write boots/current.json: {e}");
            }
        }
        let boot = crate::boot::Boot { state: args.state_dir.clone(), pstore: crate::boot::PSTORE_DIR.into(), last_kmsg: crate::boot::LAST_KMSG.into(), started };
        let rescue = crate::rescue::Rescue {
            state: args.state_dir.clone(),
            modules_dir: rhizome_core::rescue::MODULES_DIR.into(),
            own_id: crate::rescue::own_module_id(std::env::current_exe().ok().as_deref()),
            provider: prov.name().to_string(),
        };
        let (mode, problems) = crate::manager_mode::ManagerMode::load(args.state_dir.as_ref().map(|d| d.join("manager.json")), cfg.manager_allow_self_advanced);
        for p in &problems {
            warn!("manager: {p}");
        }
        let st = mode.state();
        if st.enabled {
            warn!("manager advanced mode is ON ({}; changed by {}): the manager app may be granted these dangerous capabilities", st.summary(), st.changed_by);
        }
        if !cfg.manager_allow_self_advanced {
            info!("manager.allow_self_advanced = false: only the host or root can turn manager advanced mode on");
        }
        let tmp_dir = args.state_dir.as_ref().map(|d| d.join("tmp"));
        let perf = crate::perf::Perf::new(crate::perf::Sampler::default(), crate::perf::trace::Tracer::new(args.state_dir.as_ref().map(|d| d.join("tmp")), snap.facts.android_api));
        let (shizuku, problems) = crate::shizuku::Shizuku::new(crate::shizuku::ShizukuConfig {
            store_path: args.state_dir.as_ref().map(|d| d.join("shizuku.json")),
            resolver: Resolver::default(),
            prompter: shizuku_prompter(manager_cert.clone()),
            available: shizuku_available,
            servers: shizuku_jar.as_deref().map(|j| crate::shizuku::spawn::setups(j, log_dir.as_deref())).unwrap_or_default(),
            probe: Box::new(|| crate::shizuku::coexist::probe(&Default::default())),
            handover: shizuku_jar.as_deref().map(crate::shizuku::spawn::handover),
        });
        for p in &problems {
            warn!("shizuku: {p}");
        }
        if !args.stdio {
            shizuku.start();
        }
        if cfg.terminal.shell_enabled() {
            warn!("terminal.enabled = true: the advanced-tier terminal is available (root: {})", cfg.terminal.root_enabled());
        }
        let terminals = crate::terminal::Terminals::new(cfg.terminal.clone(), args.state_dir.as_deref(), detect::selinux_mode() != v1::SelinuxMode::Disabled);
        let backup = crate::backup::Backup::new(crate::backup::Ctx {
            workers: workers.clone(),
            tmp_dir: args.state_dir.as_ref().map(|d| d.join("tmp")).unwrap_or_else(|| "/data/local/tmp".into()),
            android_api: snap.facts.android_api,
            android_release: snap.facts.android_release.clone(),
            model: snap.facts.model.clone(),
        });
        let name = if shell_mode { "shell" } else { prov.name() };
        let settings = crate::settings::Settings::new(args.config.clone(), cfg.clone());
        let supervised = args.boot && !args.stdio && !shell_mode;
        let max_connections = Arc::new(std::sync::atomic::AtomicUsize::new(cfg.max_connections));
        let root = snap.evidence.euid == 0 && !shell_mode;
        let fsw = crate::fswrite::FsWrite::default();
        fsw.set_allow_protected(cfg.files_allow_protected);
        let backend = Arc::new(Backend { manager_cert, settings, max_connections: max_connections.clone(), root, supervised, name, shell: shell_probe, snap, grants, workers, backup, procs: ProcFs::default(), logs, fs: crate::fsops::Fs::default(), fsw, modules, diag, perf, mode, tmp_dir, boot, rescue, terminals, shizuku });
        // Hand edits of the config apply by themselves (docs/SETTINGS.md "Applying changes").
        if let (Some(path), false) = (&args.config, args.stdio) {
            let b = backend.clone();
            match crate::watch::spawn(path, move || b.reload_from_file()) {
                Ok(()) => {
                    backend.settings.set_watching(true);
                    info!("watching {} for changes", path.display());
                }
                Err(e) => warn!("cannot watch {} ({e}); apply hand edits with `rhizome settings reload`", path.display()),
            }
        }

        if args.stdio {
            // The caller already had to be root to exec us as root; trust as Root. In no-root mode
            // the caller is uid 2000 (adb exec:, or Shizuku newProcess): Shell.
            let peer = if shell_mode { PeerClass::Shell } else { PeerClass::Root };
            let mut stdio = StdioStream;
            let split = || -> std::io::Result<Box<dyn rhizome_core::terminal::DuplexWriter>> { Ok(Box::new(StdioStream)) };
            let end = rhizome_core::session::serve_split(&mut stdio, &split, &peer, backend.as_ref(), oplog.as_ref(), &[]);
            info!("stdio session ended: {end:?}");
            return 0;
        }

        if shell_mode {
            // No-root mode: abstract socket with a random name, published in run.json.
            let listener = match crate::shellmode::listen(&state) {
                Ok((l, run)) => {
                    info!("no-root mode: listening on @{} (pid {})", run.socket, run.pid);
                    if let Some(n) = notifier.as_mut() {
                        n.send(&rhizome_core::noroot::Report { running: true, started: true, run: Some(run), ..Default::default() });
                    }
                    l
                }
                Err(e) => {
                    error!("no-root mode: cannot listen: {e}");
                    if let Some(n) = notifier.as_mut() {
                        n.send(&rhizome_core::noroot::Report { detail: format!("cannot listen: {e}"), ..Default::default() });
                    }
                    return 1;
                }
            };
            drop(notifier);
            return match server::run(listener, backend, oplog, max_connections) {
                Ok(()) => 0,
                Err(e) => {
                    error!("server stopped: {e}");
                    1
                }
            };
        }
        let label = args.socket_label.as_deref().or(prov.socket_label());
        if label.is_none() {
            warn!("no socket label known for provider {}; adbd/apps may be denied by SELinux", prov.name());
        }
        if prov.needs_module_sepolicy() {
            // Run from the module (bin/rhizome-daemon): the rule file sits in the module root.
            let rule = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.parent()?.join("sepolicy.rule")));
            if !rule.as_ref().is_some_and(|r| r.is_file()) {
                warn!("provider {} relies on the module's sepolicy.rule, which is not next to this daemon; adbd/apps may be denied by SELinux (docs/PROVIDERS.md)", prov.name());
            }
        }
        let listener = match server::bind(&args.socket, label) {
            Ok(l) => l,
            Err(e) => {
                error!("cannot bind {}: {e}", args.socket.display());
                return 1;
            }
        };
        info!("listening on {}", args.socket.display());
        match server::run(listener, backend, oplog, max_connections) {
            Ok(()) => 0,
            Err(e) => {
                error!("server stopped: {e}");
                1
            }
        }
    }

    /// Client-side self test, run on the device: shows how the daemon classifies *this* process.
    fn probe(socket: &std::path::Path) -> i32 {
        let stream = match std::os::unix::net::UnixStream::connect(socket) {
            Ok(s) => s,
            Err(e) => {
                println!("probe: connect {} failed: {e}", socket.display());
                return 1;
            }
        };
        match rhizome_core::client::Client::handshake(stream, "local", &[]) {
            Ok(c) => {
                let h = c.hello();
                println!("probe: OK peer_class={} granted={:?} provider={:?}", h.peer_class, h.granted_capabilities, h.root_provider());
                0
            }
            Err(e) => {
                println!("probe: REJECTED {}", e.to_json());
                1
            }
        }
    }

    struct StdioStream;
    impl std::io::Read for StdioStream {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            std::io::stdin().lock().read(b)
        }
    }
    impl std::io::Write for StdioStream {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            std::io::stdout().lock().write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            std::io::stdout().lock().flush()
        }
    }
    /// The terminal's second handle in --stdio mode: stdout (stdin is the read side). There
    /// is no socket to shut down: a vanished host ends stdin, which ends the session.
    impl rhizome_core::terminal::DuplexWriter for StdioStream {
        fn shutdown(&mut self) {}
        fn set_idle_read_timeout(&mut self, _enabled: bool) {}
    }
}
