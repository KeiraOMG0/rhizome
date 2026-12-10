//! rhizome-daemon: on-device root daemon.
//!
//! Modes:
//!   --socket PATH   listen on a UNIX socket (default; started by the module's service.sh)
//!   --stdio         serve one session on stdin/stdout (e.g. `adb shell su -c '... --stdio'`)
//!   --check         print detected facts and exit (diagnostics)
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
mod perf;
mod procs;
mod provider;
mod rescue;
mod rotate;
mod settings;
mod terminal;
#[cfg(unix)]
mod server;
mod shizuku;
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
    }

    fn parse_args() -> Result<Args, String> {
        let mut a = Args { socket: DAEMON_SOCKET.into(), state_dir: None, config: None, stdio: false, check: false, foreground: false, boot: false, socket_label: None, probe: false, manager_cert: None };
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
        /// Daemon settings: settings.get / settings.set (docs/SETTINGS.md).
        settings: crate::settings::Settings,
    }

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
            self.modules.dynamic_capabilities()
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
            let r = match &req.body {
                Some(v1::request::Body::SettingsSet(b)) => {
                    let r = self.settings.set(b, peer_class, adv);
                    match &r {
                        Ok(_) => info!("settings.set {} = {} by {peer_class} (applies when the daemon restarts)", b.key, b.value),
                        Err(e) => warn!("settings.set {} by {peer_class} refused: {} {}", b.key, e.code.as_str(), e.reason),
                    }
                    r
                }
                _ => self.settings.get(peer_class, adv),
            };
            r.map(v1::response::Result::Settings)
        }
        fn capability_reason(&self, cap: &Capability) -> String {
            crate::capinfo::reason(cap, self.snap.evidence.euid == 0)
        }
        fn capability_backend(&self, cap: &Capability) -> String {
            crate::capinfo::backend(cap, self.name)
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
        let helper_jar = helper::locate();
        let shizuku_jar = crate::shizuku::spawn::locate();
        if snap.evidence.euid == 0 {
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
            // Terminal (advanced tier): only when the owner switched it on in the config.
            if cfg.terminal.shell_enabled() {
                snap.detected.insert(Capability::Terminal);
            }
            if cfg.terminal.root_enabled() {
                snap.detected.insert(Capability::TerminalRoot);
            }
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
            println!("capabilities: {:?}", snap.detected.to_strings());
            println!("config: {cfg:?}");
            return 0;
        }
        if snap.evidence.euid != 0 {
            error!("must run as root (euid={})", snap.evidence.euid);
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
            store_path: args.state_dir.as_ref().map(|d| d.join("grants.json")),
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
            store_path: args.state_dir.as_ref().map(|d| d.join("modules.json")),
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
            prompter: shizuku_prompter(manager_cert),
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
        let settings = crate::settings::Settings::new(args.config.clone(), cfg.clone());
        let backend = Arc::new(Backend { settings, name: prov.name(), snap, grants, workers, backup, procs: ProcFs::default(), logs, fs: crate::fsops::Fs::default(), fsw: crate::fswrite::FsWrite { allow_protected: cfg.files_allow_protected, ..Default::default() }, modules, diag, perf, mode, tmp_dir, boot, rescue, terminals, shizuku });

        if args.stdio {
            // The caller already had to be root to exec us as root; trust as Root.
            let mut stdio = StdioStream;
            let split = || -> std::io::Result<Box<dyn rhizome_core::terminal::DuplexWriter>> { Ok(Box::new(StdioStream)) };
            let end = rhizome_core::session::serve_split(&mut stdio, &split, &PeerClass::Root, backend.as_ref(), oplog.as_ref(), &[]);
            info!("stdio session ended: {end:?}");
            return 0;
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
        match server::run(listener, backend, oplog, cfg.max_connections) {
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
