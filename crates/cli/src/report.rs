//! `rhizome report [-o FILE]`: a redacted bug report (format 1, docs/ONBOARDING.md), the same
//! text the manager's "Share bug report" makes, built from the computer.
//!
//! Works with the daemon down: device facts come from `getprop` over adb (no root needed),
//! the module's state and the device logs over adb with root (adbd root or `su`, like
//! `rhizome logs` / `rhizome rescue --offline`) when the daemon cannot serve them, and the
//! daemon's own view (handshake, capabilities, modules, logs) when it answers.
//! Everything passes through [`crate::redact`] before it is written.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

use crate::{connect, logs, redact, rescue, Cli};

pub const FORMAT: u32 = 1;
pub const REDACTION_NOTE: &str = "Wi-Fi names, IP and MAC addresses, e-mail addresses, account names, \
serial numbers and phone identifiers are replaced by <...>. Read the report before you share it.";

/// Root manager apps the report (and the manager's setup screen) looks for:
/// `(package, name)`. Keep in sync with `RootApps.java` in the manager.
pub const ROOT_APPS: &[(&str, &str)] = &[
    ("me.weishu.kernelsu", "KernelSU"),
    ("com.rifsxd.ksunext", "KernelSU Next"),
    ("com.sukisu.nova", "SukiSU"),
    ("com.sukisu.ultra", "SukiSU Ultra"),
    ("com.topjohnwu.magisk", "Magisk"),
    ("io.github.vvb2060.magisk", "Magisk Alpha"),
    ("io.github.huskydg.magisk", "Kitsune Mask"),
    ("me.bmax.apatch", "APatch"),
];
pub const MANAGER_PACKAGE: &str = "dev.rhizome.manager";

/// (log name for `logs.read`, file in /data/adb/rhizome/logs, characters kept from the end).
const LOGS: &[(&str, &str, usize)] = &[
    ("crash", "crash.log", 64 * 1024),
    ("supervisor", "supervisor.log", 32 * 1024),
    ("daemon", "daemon.log", 96 * 1024),
    ("helper", "helper.log", 32 * 1024),
];

/// The report text (mirrors the manager's `ReportText`).
pub struct Report {
    text: String,
    literals: Vec<(String, &'static str)>,
}

impl Report {
    pub fn new(made_by: &str, now_ms: u64) -> Self {
        let text = format!("Rhizome bug report (format {FORMAT})\nCreated: {}\nMade by: {made_by}\nRedacted: {REDACTION_NOTE}\n", utc(now_ms));
        Report { text, literals: Vec::new() }
    }

    pub fn secret(&mut self, value: &str, label: &'static str) -> &mut Self {
        self.literals.push((value.to_string(), label));
        self
    }

    pub fn section(&mut self, title: &str) -> &mut Self {
        self.text.push_str(&format!("\n== {title} ==\n"));
        self
    }

    pub fn kv(&mut self, key: &str, value: &str) -> &mut Self {
        let v = if value.is_empty() { "-".to_string() } else { value.replace('\n', " ") };
        self.text.push_str(&format!("{key}: {v}\n"));
        self
    }

    pub fn line(&mut self, s: &str) -> &mut Self {
        self.text.push_str(s);
        self.text.push('\n');
        self
    }

    /// A log section with the last `max` characters of `text` (from a line start).
    pub fn log(&mut self, name: &str, text: &str, max: usize, total_bytes: Option<u64>) -> &mut Self {
        let t = tail(text, max);
        let cut = t.chars().count() < text.chars().count();
        let size = total_bytes.map(|b| format!(" of {b} bytes")).unwrap_or_default();
        let title = if cut {
            format!("Log: {name} (last {} characters{size})", t.chars().count())
        } else if let Some(b) = total_bytes {
            format!("Log: {name} ({b} bytes)")
        } else {
            format!("Log: {name}")
        };
        self.section(&title);
        if t.is_empty() {
            self.text.push_str("(empty)\n");
        } else {
            self.text.push_str(t);
            if !t.ends_with('\n') {
                self.text.push('\n');
            }
        }
        self
    }

    /// The whole report, redacted.
    pub fn build(&self) -> String {
        redact::redact(&self.text, &self.literals)
    }
}

/// The end of `text`, at most `max` characters, cut at a line start (as `ReportText.tail`;
/// counted in chars, which equals Java's UTF-16 units for the ASCII logs).
pub fn tail(text: &str, max: usize) -> &str {
    let n = text.chars().count();
    if n <= max {
        return text;
    }
    let start = text.char_indices().nth(n - max).map(|(i, _)| i).unwrap_or(0);
    let t = &text[start..];
    match t.find('\n') {
        Some(nl) if nl + 1 < t.len() => &t[nl + 1..],
        _ => t,
    }
}

/// `YYYY-MM-DD HH:MM:SS UTC`.
pub fn utc(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    format!("{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02} UTC", t / 3600, t % 3600 / 60, t % 60)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Device-side commands, so the report can be tested without a phone.
pub trait Device {
    /// Runs `cmd` as adb's shell user.
    fn shell(&self, cmd: &str) -> Result<String, ApiError>;
    /// Runs `script` as root (adbd root or `su`); `Ok(None)` when there is no root over adb.
    fn root(&self, script: &str) -> Result<Option<String>, ApiError>;
    /// A device log file read with root (daemon down).
    fn log_file(&self, file: &str) -> Result<String, ApiError>;
}

struct AdbDevice<'a> {
    adb: &'a AdbServer,
    serial: &'a str,
    timeout: Duration,
}

impl AdbDevice<'_> {
    fn exec(&self, cmd: &str) -> Result<String, ApiError> {
        let mut s = self.adb.open_service(self.serial, &format!("exec:{cmd}"))?;
        s.set_read_timeout(Some(self.timeout.max(Duration::from_secs(20)))).ok();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).map_err(|e| ApiError::new(ErrorCode::Transport, "report", e.to_string()).backend("adb"))?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }
}

/// Printed by [`rescue::root_command`] when there is no root over adb.
const NO_ROOT: &str = "__RHIZOME_NO_ROOT__";

impl Device for AdbDevice<'_> {
    fn shell(&self, cmd: &str) -> Result<String, ApiError> {
        self.exec(cmd)
    }

    fn root(&self, script: &str) -> Result<Option<String>, ApiError> {
        let out = self.exec(&rescue::root_command(script))?;
        Ok(if out.trim() == NO_ROOT { None } else { Some(out) })
    }

    fn log_file(&self, file: &str) -> Result<String, ApiError> {
        logs::fetch_device(self.adb, self.serial, file, self.timeout.max(Duration::from_secs(20)))
    }
}

const PROPS: &[(&str, &str)] = &[
    ("ro.product.manufacturer", "Manufacturer"),
    ("ro.product.model", "Model"),
    ("ro.product.device", "Device"),
    ("ro.build.version.release", "Android"),
    ("ro.build.version.sdk", "API"),
    ("ro.product.cpu.abi", "ABI"),
    ("ro.product.cpu.abilist", "ABI list"),
    ("ro.build.fingerprint", "Build"),
    ("ro.build.version.security_patch", "Security patch"),
];

/// One adb command for the facts any shell can read: properties, kernel, SELinux mode and the
/// versions of the root manager apps and the Rhizome manager.
pub fn facts_command() -> String {
    let props: Vec<&str> = PROPS.iter().map(|(p, _)| *p).chain(["ro.serialno", "ro.boot.serialno"]).collect();
    let pkgs: Vec<&str> = ROOT_APPS.iter().map(|(p, _)| *p).chain([MANAGER_PACKAGE]).collect();
    format!(
        "for p in {}; do echo \"$p=$(getprop $p)\"; done; echo \"kernel=$(uname -r)\"; echo \"selinux=$(getenforce 2>/dev/null)\"; \
         for p in {}; do v=$(dumpsys package $p 2>/dev/null | grep -m1 versionName=); [ -n \"$v\" ] && echo \"pkg $p ${{v#*versionName=}}\"; done; true",
        props.join(" "),
        pkgs.join(" ")
    )
}

/// Root script: the module directory, its markers, a pending update (flashed, not rebooted),
/// the kill switch, the socket and the daemon's pid. Double quotes only (see `root_command`).
pub fn module_script() -> &'static str {
    "M=/data/adb/modules/rhizome; if [ -d $M ]; then echo module=installed; grep -E \"^(version|versionCode)=\" $M/module.prop | sed \"s/^/prop_/\"; \
     for f in disable remove update; do [ -e $M/$f ] && echo marker=$f; done; else echo module=absent; fi; \
     [ -d /data/adb/modules_update/rhizome ] && echo pending=installed-not-rebooted; \
     [ -e /data/adb/rhizome/disable ] && echo killswitch=on; \
     if [ -S /dev/rhizome/daemon.sock ]; then echo socket=present; else echo socket=absent; fi; \
     P=$(pidof rhizome-daemon); echo daemon_pid=${P:-none}"
}

/// Parsed output of [`facts_command`].
#[derive(Default, Debug)]
pub struct Facts {
    pub props: BTreeMap<String, String>,
    /// (package, versionName)
    pub packages: Vec<(String, String)>,
}

pub fn parse_facts(out: &str) -> Facts {
    let mut f = Facts::default();
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("pkg ") {
            let (p, v) = rest.split_once(' ').unwrap_or((rest, ""));
            f.packages.push((p.to_string(), v.trim().to_string()));
        } else if let Some((k, v)) = line.split_once('=') {
            f.props.insert(k.to_string(), v.trim().to_string());
        }
    }
    f
}

/// What the daemon session gave (None when unreachable).
pub struct DaemonView {
    pub hello: v1::HelloResponse,
    pub caps: Result<v1::CapabilityList, ApiError>,
    pub modules: Result<v1::ModuleList, ApiError>,
    pub advanced: Result<v1::ManagerAdvanced, ApiError>,
    /// log name -> (text, total bytes) or the error
    pub logs: BTreeMap<String, Result<(String, u64), ApiError>>,
}

fn err_text(e: &ApiError) -> String {
    format!("{}: {}", e.code.as_str(), e.reason)
}

fn provider_name(p: i32) -> &'static str {
    match v1::RootProvider::try_from(p).unwrap_or(v1::RootProvider::Unspecified) {
        v1::RootProvider::Kernelsu => "KernelSU",
        v1::RootProvider::Magisk => "Magisk",
        v1::RootProvider::Apatch => "APatch",
        v1::RootProvider::None => "none",
        _ => "unknown",
    }
}

fn selinux_name(s: i32) -> &'static str {
    match v1::SelinuxMode::try_from(s).unwrap_or(v1::SelinuxMode::Unspecified) {
        v1::SelinuxMode::Enforcing => "enforcing",
        v1::SelinuxMode::Permissive => "permissive",
        v1::SelinuxMode::Disabled => "disabled",
        _ => "unknown",
    }
}

/// Builds the report from what could be gathered. `daemon` is the session's view or the error
/// that prevented one; `host` adds host-side facts (`None` in tests).
pub fn render(
    dev: &dyn Device,
    daemon: Result<DaemonView, ApiError>,
    host: Option<(String, String)>,
    secrets: &[(String, &'static str)],
    now_ms: u64,
) -> Report {
    let mut r = Report::new(&format!("rhizome CLI {} ({} {})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH), now_ms);
    for (v, l) in secrets {
        r.secret(v, l);
    }
    let facts = dev.shell(&facts_command()).map(|o| parse_facts(&o));
    if let Ok(f) = &facts {
        for k in ["ro.serialno", "ro.boot.serialno"] {
            if let Some(v) = f.props.get(k) {
                r.secret(v, "serial");
            }
        }
    }
    let module = dev.root(module_script());

    r.section("Summary");
    match &daemon {
        Ok(d) => {
            r.kv("State", "daemon reachable");
            if d.hello.daemon_version != env!("CARGO_PKG_VERSION") {
                r.kv("Note", &format!("CLI {} and daemon {} are different versions", env!("CARGO_PKG_VERSION"), d.hello.daemon_version));
            }
        }
        Err(e) => {
            r.kv("State", "daemon not reachable");
            r.kv("Error", &err_text(e));
        }
    }

    r.section("Device");
    match &facts {
        Ok(f) => {
            for (p, label) in PROPS {
                r.kv(label, f.props.get(*p).map(String::as_str).unwrap_or(""));
            }
            r.kv("Kernel", f.props.get("kernel").map(String::as_str).unwrap_or(""));
            r.kv("SELinux", f.props.get("selinux").map(String::as_str).unwrap_or(""));
        }
        Err(e) => {
            r.kv("Error", &err_text(e));
        }
    }

    r.section("Root");
    if let Ok(d) = &daemon {
        r.kv("Provider (daemon)", provider_name(d.hello.root_provider));
        r.kv("Provider version", &d.hello.root_provider_variant);
        r.kv("SELinux (daemon)", selinux_name(d.hello.selinux));
        r.kv("Verified boot", &d.hello.verified_boot);
    }
    if let Ok(f) = &facts {
        let apps: Vec<String> = ROOT_APPS
            .iter()
            .filter_map(|(p, name)| f.packages.iter().find(|(q, _)| q == p).map(|(_, v)| format!("{name} {v} ({p})")))
            .collect();
        r.kv("Root manager apps", &if apps.is_empty() { "none found".to_string() } else { apps.join(", ") });
    }
    match &module {
        Ok(Some(out)) => {
            r.kv("Root over adb", "yes");
            for line in out.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()) {
                if let Some((k, v)) = line.split_once('=') {
                    r.kv(&format!("Module {k}"), v);
                }
            }
        }
        Ok(None) => {
            r.kv("Root over adb", "no (adbd is not root and su is missing or denied the shell; module state unknown)");
        }
        Err(e) => {
            r.kv("Root over adb", &format!("failed: {}", err_text(e)));
        }
    }

    r.section("Rhizome");
    r.kv("CLI", env!("CARGO_PKG_VERSION"));
    if let Ok(f) = &facts {
        r.kv("Manager app", f.packages.iter().find(|(p, _)| p == MANAGER_PACKAGE).map(|(_, v)| v.as_str()).unwrap_or("not installed"));
    }
    if let Some((os, extra)) = &host {
        r.kv("Host", os);
        if !extra.is_empty() {
            r.kv("Host note", extra);
        }
    }
    if let Ok(d) = &daemon {
        r.kv("Daemon", &format!("{} {}", d.hello.daemon_name, d.hello.daemon_version));
        r.kv("Protocol", &d.hello.protocol_version.to_string());
        r.kv("Daemon root", if d.hello.root { "yes" } else { "no" });
        r.kv("Architecture", &d.hello.architecture);
        r.kv("Peer class", &d.hello.peer_class);
        match &d.advanced {
            Ok(a) => r.kv("Manager advanced mode", &if a.enabled { format!("on ({})", a.capabilities.join(", ")) } else { "off".to_string() }),
            Err(e) => r.kv("Manager advanced mode", &err_text(e)),
        };

        r.section("Capabilities");
        match &d.caps {
            Ok(l) => {
                for c in &l.capabilities {
                    let state = if c.detected { "detected" } else { "not detected" };
                    let why = if c.reason.is_empty() { String::new() } else { format!(": {}", c.reason) };
                    r.line(&format!("{} [{}, {}{}]{}", c.name, state, c.tier, if c.dangerous { ", dangerous" } else { "" }, why));
                }
            }
            Err(e) => {
                r.kv("Error", &err_text(e));
            }
        }

        r.section("Modules");
        match &d.modules {
            Ok(l) if l.modules.is_empty() => {
                r.line("none");
            }
            Ok(l) => {
                for m in &l.modules {
                    let root = if m.has_root_worker { ", root worker" } else { "" };
                    let problem = if m.problem.is_empty() { String::new() } else { format!(": {}", m.problem) };
                    r.line(&format!("{} {} [{}{}]{}", m.package, m.version_name, m.state, root, problem));
                }
            }
            Err(e) => {
                r.kv("Error", &err_text(e));
            }
        };
    }

    for (name, file, max) in LOGS {
        let from_daemon = daemon.as_ref().ok().and_then(|d| d.logs.get(*name));
        let got = match from_daemon {
            Some(Ok((t, total))) => Ok((t.clone(), Some(*total))),
            Some(Err(e)) if !logs::should_fall_back(e) => Err(e.clone()),
            _ => dev.log_file(file).map(|t| (t, None)),
        };
        match got {
            Ok((t, total)) => {
                r.log(file, &t, *max, total);
            }
            Err(e) => {
                r.section(&format!("Log: {file}"));
                r.line(&format!("(not available: {})", err_text(&e)));
            }
        }
    }
    r
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Host facts and the literals to redact on the host side (user name, home, computer name).
fn host_facts() -> ((String, String), Vec<(String, &'static str)>) {
    let mut secrets = Vec::new();
    for (var, label) in [("USERNAME", "user"), ("USER", "user"), ("COMPUTERNAME", "host"), ("HOSTNAME", "host")] {
        if let Ok(v) = std::env::var(var) {
            secrets.push((v, label));
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        secrets.push((home.to_string_lossy().into_owned(), "home"));
    }
    let os = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    ((os, String::new()), secrets)
}

pub fn default_name(now: u64) -> String {
    let u = utc(now);
    let compact: String = u.trim_end_matches(" UTC").chars().filter(|c| c.is_ascii_digit()).collect();
    format!("rhizome-report-{}-{}.txt", &compact[..8], &compact[8..])
}

pub fn run(cli: &Cli, adb: &AdbServer, output: Option<&std::path::Path>, force: bool, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let op = "report";
    let now = now_ms();
    let path: Option<PathBuf> = match output {
        Some(p) if p.as_os_str() == "-" => None,
        Some(p) => Some(p.to_path_buf()),
        None => Some(PathBuf::from(default_name(now))),
    };
    if let Some(p) = &path {
        if p.exists() && !force {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, "file already exists; add --force or choose another -o").target(p.display().to_string()).backend("host"));
        }
    }
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let device = AdbDevice { adb, serial: &dev.serial, timeout };
    let daemon = connect(cli, adb, &dev.serial, &["device.read", "logs.read", "grants.manage"], timeout.max(Duration::from_secs(20))).map(|mut c| {
        let hello = c.hello().clone();
        let caps = c.describe(log);
        let modules = match c.call("modules.list", Some(Body::ModulesList(v1::ModulesListRequest {})), log) {
            Ok(response::Result::ModuleList(l)) => Ok(l),
            Ok(_) => Err(ApiError::new(ErrorCode::Transport, "modules.list", "daemon answered with the wrong result type")),
            Err(e) => Err(e),
        };
        let advanced = c.manager_advanced_get(log);
        let mut logs_map = BTreeMap::new();
        for (name, _, _) in LOGS {
            let r = c.read_log(name, true, log).map(|(info, bytes)| (String::from_utf8_lossy(&bytes).into_owned(), info.total_bytes));
            logs_map.insert(name.to_string(), r);
        }
        DaemonView { hello, caps, modules, advanced, logs: logs_map }
    });
    let ((os, note), mut secrets) = host_facts();
    secrets.push((dev.serial.clone(), "serial"));
    let text = render(&device, daemon, Some((os, note)), &secrets, now).build();

    match &path {
        None => print!("{text}"),
        Some(p) => {
            std::fs::write(p, &text).map_err(|e| ApiError::new(ErrorCode::Internal, op, e.to_string()).target(p.display().to_string()).backend("host"))?;
            if cli.json {
                println!("{}", serde_json::json!({ "path": p.display().to_string(), "bytes": text.len(), "format": FORMAT }));
            } else {
                println!("wrote {} ({} bytes)", p.display(), text.len());
                println!("Read it, then attach it to a bug report: https://github.com/KeiraOMG0/rhizome/issues/new/choose");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        root: bool,
    }

    impl Device for Fake {
        fn shell(&self, cmd: &str) -> Result<String, ApiError> {
            assert!(cmd.contains("getprop") && !cmd.contains('\''));
            Ok("ro.product.manufacturer=Google\nro.product.model=Pixel 8 Pro\nro.build.version.sdk=36\nro.serialno=35111FDH200ABC\n\
                kernel=6.1.99-android14\nselinux=Enforcing\npkg com.rifsxd.ksunext 3.4.2\npkg dev.rhizome.manager 0.10.0\n"
                .to_string())
        }
        fn root(&self, script: &str) -> Result<Option<String>, ApiError> {
            assert!(!script.contains('\''), "root scripts never contain single quotes");
            Ok(self.root.then(|| "module=installed\nprop_version=v0.10.0\nmarker=disable\nsocket=absent\ndaemon_pid=none\n".to_string()))
        }
        fn log_file(&self, file: &str) -> Result<String, ApiError> {
            if self.root {
                Ok(format!("{file} line from 192.168.1.4 serial 35111FDH200ABC\n"))
            } else {
                Err(ApiError::new(ErrorCode::PermissionDenied, "logs.device", "no root"))
            }
        }
    }

    #[test]
    fn report_without_daemon() {
        let down = Err(ApiError::new(ErrorCode::DaemonUnavailable, "daemon.connect", "cannot reach the daemon socket"));
        let t = render(&Fake { root: true }, down, None, &[("R58X".to_string(), "serial")], 0).build();
        assert!(t.starts_with("Rhizome bug report (format 1)\nCreated: 1970-01-01 00:00:00 UTC\nMade by: rhizome CLI "), "{t}");
        assert!(t.contains("State: daemon not reachable\nError: DAEMON_UNAVAILABLE: cannot reach the daemon socket\n"), "{t}");
        assert!(t.contains("Model: Pixel 8 Pro\n") && t.contains("SELinux: Enforcing\n"), "{t}");
        assert!(t.contains("Root manager apps: KernelSU Next 3.4.2 (com.rifsxd.ksunext)\n"), "{t}");
        assert!(t.contains("Module marker: disable\n") && t.contains("Manager app: 0.10.0\n"), "{t}");
        assert!(t.contains("== Log: crash.log ==\ncrash.log line from <ipv4> serial <serial>\n"), "{t}");
        assert!(!t.contains("35111FDH200ABC") && !t.contains("192.168"), "{t}");
    }

    #[test]
    fn report_without_daemon_or_root() {
        let down = Err(ApiError::new(ErrorCode::DaemonUnavailable, "daemon.connect", "x"));
        let t = render(&Fake { root: false }, down, None, &[], 0).build();
        assert!(t.contains("Root over adb: no ("), "{t}");
        assert!(t.contains("== Log: daemon.log ==\n(not available: PERMISSION_DENIED: no root)\n"), "{t}");
    }

    #[test]
    fn report_with_daemon() {
        let mut logs_map = BTreeMap::new();
        logs_map.insert("daemon".to_string(), Ok(("a\nb\n".to_string(), 4)));
        logs_map.insert("crash".to_string(), Ok((String::new(), 0)));
        logs_map.insert("helper".to_string(), Err(ApiError::new(ErrorCode::InvalidRequest, "logs.read", "bad")));
        let view = DaemonView {
            hello: v1::HelloResponse {
                daemon_name: "rhizome-daemon".into(),
                daemon_version: "0.10.0".into(),
                protocol_version: 1,
                root: true,
                root_provider: v1::RootProvider::Kernelsu as i32,
                root_provider_variant: "KernelSU Next 3.4.2 (12345)".into(),
                ..Default::default()
            },
            caps: Ok(v1::CapabilityList { capabilities: vec![v1::CapabilityInfo { name: "files.read".into(), detected: true, tier: "standard".into(), ..Default::default() }] }),
            modules: Ok(v1::ModuleList::default()),
            advanced: Ok(v1::ManagerAdvanced::default()),
            logs: logs_map,
        };
        let t = render(&Fake { root: false }, Ok(view), None, &[], 0).build();
        assert!(t.contains("State: daemon reachable\n"), "{t}");
        assert!(t.contains("Provider (daemon): KernelSU\nProvider version: KernelSU Next 3.4.2 (12345)\n"), "{t}");
        assert!(t.contains("== Capabilities ==\nfiles.read [detected, standard]\n"), "{t}");
        assert!(t.contains("== Modules ==\nnone\n") && t.contains("Manager advanced mode: off\n"), "{t}");
        assert!(t.contains("== Log: daemon.log (4 bytes) ==\na\nb\n") && t.contains("== Log: crash.log (0 bytes) ==\n(empty)\n"), "{t}");
        // a real refusal is shown, not retried over adb; supervisor (missing) falls back
        assert!(t.contains("== Log: helper.log ==\n(not available: INVALID_REQUEST: bad)\n"), "{t}");
        assert!(t.contains("== Log: supervisor.log ==\n(not available: PERMISSION_DENIED: no root)\n"), "{t}");
    }

    #[test]
    fn tail_and_names() {
        assert_eq!(tail("a\nb\nc\nd", 4), "c\nd");
        assert_eq!(tail("a\nb", 10), "a\nb");
        assert_eq!(tail("ééé\nxy", 3), "xy");
        assert_eq!(utc(1_765_280_000_000), "2025-12-09 11:33:20 UTC");
        assert_eq!(default_name(1_765_280_000_000), "rhizome-report-20251209-113320.txt");
    }
}
