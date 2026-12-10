//! `rhizome shizuku ...`: Shizuku API compatibility (docs/SHIZUKU.md). Apps built on the Shizuku
//! API get shell (adb-level) or root access through Rhizome's own Shizuku servers, approved per
//! app. All of it is grant management (grants.manage).

use std::time::Duration;

use clap::{Args, Subcommand};
use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};
use serde_json::json;

use crate::{connect, Cli};

#[derive(Args)]
pub struct ShizukuArgs {
    #[command(subcommand)]
    pub cmd: Option<ShizukuCmd>,
}

#[derive(Subcommand)]
pub enum ShizukuCmd {
    /// Servers (root, shell), whether the feature is on (default).
    Status,
    /// Shizuku apps: installed clients, approvals, waiting requests.
    Apps,
    /// Approve an app (package + signing certificate) at the shell level, or root with
    /// --root (needs --confirm).
    Allow {
        package: String,
        /// Root level (uid 0): the app can do anything. Default: shell (what adb can do).
        #[arg(long)]
        root: bool,
        /// Required with --root.
        #[arg(long)]
        confirm: bool,
    },
    /// Deny an app (remembered; it is not asked again until you revoke).
    Deny { package: String },
    /// Forget the decision for an app (it asks again).
    Revoke { package: String },
    /// Start Rhizome's Shizuku servers (now and at every boot).
    Enable,
    /// Stop them (apps lose access; if the Shizuku app's server runs, its binder is handed to
    /// the apps that used Rhizome).
    Disable,
    /// Coexistence with the Shizuku app / Sui: show it, or set the mode. `auto` (default):
    /// while the Shizuku app's server or Sui is active, Rhizome only serves the apps chosen with
    /// `prefer`. `always`: Rhizome delivers to every Shizuku app (the first server to reach an
    /// app wins).
    Mode {
        #[arg(value_parser = ["auto", "always"])]
        mode: Option<String>,
    },
    /// Rhizome serves this app even while the Shizuku app / Sui is active (--off: leave it to
    /// them again). Applies the next time the app starts.
    Prefer {
        package: String,
        #[arg(long)]
        off: bool,
    },
}

/// The request for a command (pure; tested).
pub fn request(cmd: Option<&ShizukuCmd>) -> (&'static str, Body) {
    let set = |package: &str, level: &str| Body::ShizukuSet(v1::ShizukuSetRequest { package: package.into(), level: level.into() });
    match cmd {
        None | Some(ShizukuCmd::Status) => ("shizuku.status", Body::ShizukuStatus(v1::ShizukuStatusRequest {})),
        Some(ShizukuCmd::Apps) => ("shizuku.apps", Body::ShizukuApps(v1::ShizukuAppsRequest {})),
        Some(ShizukuCmd::Allow { package, root, .. }) => ("shizuku.allow", set(package, if *root { "root" } else { "shell" })),
        Some(ShizukuCmd::Deny { package }) => ("shizuku.deny", set(package, "")),
        Some(ShizukuCmd::Revoke { package }) => ("shizuku.revoke", set(package, "")),
        Some(ShizukuCmd::Enable) => ("shizuku.enable", Body::ShizukuEnable(v1::ShizukuEnableRequest {})),
        Some(ShizukuCmd::Disable) => ("shizuku.disable", Body::ShizukuEnable(v1::ShizukuEnableRequest {})),
        Some(ShizukuCmd::Mode { mode }) => ("shizuku.coexist", Body::ShizukuCoexist(v1::ShizukuCoexistRequest { mode: mode.clone().unwrap_or_default(), ..Default::default() })),
        Some(ShizukuCmd::Prefer { package, off }) => ("shizuku.coexist", Body::ShizukuCoexist(v1::ShizukuCoexistRequest { package: package.clone(), rhizome_serves: !off, mode: String::new() })),
    }
}

/// `allow --root` gives an app full root: like `modules enable --allow-root`, it needs --confirm.
pub fn check_confirm(cmd: Option<&ShizukuCmd>) -> Result<(), ApiError> {
    match cmd {
        Some(ShizukuCmd::Allow { package, root: true, confirm: false }) => Err(ApiError::new(ErrorCode::PermissionDenied, "shizuku.allow", "--root lets the app run anything as root; add --confirm to proceed")
            .target(package)
            .capability("grants.manage")),
        _ => Ok(()),
    }
}

pub fn run(cli: &Cli, adb: &AdbServer, a: &ShizukuArgs, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    check_confirm(a.cmd.as_ref())?;
    let (op, body) = request(a.cmd.as_ref());
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    // listing apps asks a server for PackageManager discovery
    let mut client = connect(cli, adb, &dev.serial, &["grants.manage"], timeout.max(Duration::from_secs(30)))?;
    match client.call(op, Some(body), log)? {
        response::Result::ShizukuStatus(s) => print_status(&s, cli.json),
        response::Result::ShizukuApps(l) => print_apps(&l, cli.json),
        _ => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
    }
    Ok(())
}

pub fn status_json(s: &v1::ShizukuStatus) -> serde_json::Value {
    let servers: Vec<_> = s
        .servers
        .iter()
        .map(|i| json!({"level": i.level, "state": i.state, "pid": i.pid, "uid": i.uid, "selinux_context": i.selinux_context, "api_version": i.api_version, "problem": i.problem, "started_at_ms": i.started_at_ms, "clients": i.clients, "user_services": i.user_services}))
        .collect();
    let c = s.coexistence.clone().unwrap_or_default();
    let coexistence = json!({"shizuku_installed": c.shizuku_installed, "shizuku_running": c.shizuku_running, "shizuku_pid": c.shizuku_pid, "sui_installed": c.sui_installed, "sui_active": c.sui_active, "mode": c.mode, "yielding": c.yielding, "rhizome_serves": c.rhizome_serves, "note": c.note});
    json!({"available": s.available, "reason": s.reason, "enabled": s.enabled, "default_level": s.default_level, "servers": servers, "coexistence": coexistence})
}

fn print_status(s: &v1::ShizukuStatus, json: bool) {
    if json {
        println!("{}", status_json(s));
        return;
    }
    if !s.available {
        println!("Shizuku compatibility: not available ({})", s.reason);
        return;
    }
    println!("Shizuku compatibility: {}", if s.enabled { "enabled" } else { "disabled (rhizome shizuku enable)" });
    for i in &s.servers {
        let mut line = format!("  {:<6} {}", i.level, i.state);
        if i.state == "running" {
            line += &format!("  pid {}  uid {}  {}  API {}  {} app(s)", i.pid, i.uid, i.selinux_context, i.api_version, i.clients);
            if i.user_services > 0 {
                line += &format!("  {} user service(s)", i.user_services);
            }
        }
        if !i.problem.is_empty() {
            line += &format!("  ({})", i.problem);
        }
        println!("{line}");
    }
    if s.enabled {
        println!("  undecided apps ask through the {} server", s.default_level);
    }
    print_coexistence(s.coexistence.as_ref());
}

fn print_coexistence(c: Option<&v1::ShizukuCoexistence>) {
    let Some(c) = c else { return };
    let shizuku = match (c.shizuku_installed, c.shizuku_running) {
        (_, true) => format!("server running (pid {})", c.shizuku_pid),
        (true, false) => "installed, server not running".to_string(),
        (false, false) => "not installed".to_string(),
    };
    let sui = match (c.sui_installed, c.sui_active) {
        (_, true) => "active",
        (true, false) => "installed",
        (false, false) => "not installed",
    };
    println!("Coexistence (mode {}): Shizuku app: {shizuku}; Sui: {sui}", c.mode);
    if c.yielding {
        println!("  stepping aside: Rhizome only delivers to {}", if c.rhizome_serves.is_empty() { "no app (rhizome shizuku prefer <package>)".to_string() } else { c.rhizome_serves.join(", ") });
    } else if !c.rhizome_serves.is_empty() {
        println!("  served by Rhizome even while Shizuku / Sui is active: {}", c.rhizome_serves.join(", "));
    }
    if !c.note.is_empty() {
        println!("  {}", c.note);
    }
}

pub fn apps_json(l: &v1::ShizukuAppList) -> serde_json::Value {
    let apps: Vec<_> = l
        .apps
        .iter()
        .map(|a| json!({"package": a.package, "uid": a.uid, "cert_sha256": a.cert_sha256, "state": a.state, "level": a.level, "decided_at_ms": a.decided_at_ms, "last_used_ms": a.last_used_ms, "attached": a.attached, "discovered": a.discovered, "pending_id": a.pending_id, "rhizome_serves": a.rhizome_serves}))
        .collect();
    json!({"apps": apps, "note": l.note})
}

fn print_apps(l: &v1::ShizukuAppList, json: bool) {
    if json {
        println!("{}", apps_json(l));
        return;
    }
    if l.apps.is_empty() {
        println!("No Shizuku apps found (is the feature enabled? rhizome shizuku status).");
    } else {
        println!("{:<40} {:<15} {:<6} Running on", "Package", "State", "Level");
        for a in &l.apps {
            let level = if a.level.is_empty() { "-" } else { a.level.as_str() };
            let on = if a.attached.is_empty() { "-".to_string() } else { a.attached.join(",") };
            let prefer = if a.rhizome_serves { "  (Rhizome serves it even while Shizuku runs)" } else { "" };
            println!("{:<40} {:<15} {:<6} {on}{prefer}", a.package, a.state, level);
        }
    }
    if !l.note.is_empty() {
        println!("note: {}", l.note);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> Option<ShizukuCmd> {
        let mut v = vec!["rhizome", "shizuku"];
        v.extend_from_slice(args);
        match crate::Cli::try_parse_from(v).unwrap().cmd {
            crate::Cmd::Shizuku(a) => a.cmd,
            _ => panic!("not shizuku"),
        }
    }

    #[test]
    fn commands_map_to_operations() {
        assert_eq!(request(parse(&[]).as_ref()).0, "shizuku.status");
        assert_eq!(request(parse(&["apps"]).as_ref()).0, "shizuku.apps");
        let (op, body) = request(parse(&["allow", "com.example.app"]).as_ref());
        assert!(op == "shizuku.allow" && matches!(body, Body::ShizukuSet(ref r) if r.package == "com.example.app" && r.level == "shell"));
        let root = parse(&["allow", "com.example.app", "--root"]);
        assert_eq!(check_confirm(root.as_ref()).unwrap_err().code, ErrorCode::PermissionDenied);
        let root = parse(&["allow", "com.example.app", "--root", "--confirm"]);
        assert!(check_confirm(root.as_ref()).is_ok());
        let (_, body) = request(root.as_ref());
        assert!(matches!(body, Body::ShizukuSet(ref r) if r.level == "root"));
        assert!(check_confirm(parse(&["allow", "com.example.app"]).as_ref()).is_ok());
        assert_eq!(request(parse(&["deny", "a.b"]).as_ref()).0, "shizuku.deny");
        assert_eq!(request(parse(&["revoke", "a.b"]).as_ref()).0, "shizuku.revoke");
        assert_eq!(request(parse(&["enable"]).as_ref()).0, "shizuku.enable");
        assert_eq!(request(parse(&["disable"]).as_ref()).0, "shizuku.disable");
        let (op, body) = request(parse(&["mode"]).as_ref());
        assert!(op == "shizuku.coexist" && matches!(body, Body::ShizukuCoexist(ref r) if r.mode.is_empty() && r.package.is_empty()));
        let (_, body) = request(parse(&["mode", "always"]).as_ref());
        assert!(matches!(body, Body::ShizukuCoexist(ref r) if r.mode == "always"));
        assert!(crate::Cli::try_parse_from(["rhizome", "shizuku", "mode", "never"]).is_err());
        let (_, body) = request(parse(&["prefer", "a.b"]).as_ref());
        assert!(matches!(body, Body::ShizukuCoexist(ref r) if r.package == "a.b" && r.rhizome_serves));
        let (_, body) = request(parse(&["prefer", "a.b", "--off"]).as_ref());
        assert!(matches!(body, Body::ShizukuCoexist(ref r) if r.package == "a.b" && !r.rhizome_serves));
        assert!(crate::Cli::try_parse_from(["rhizome", "shizuku", "allow"]).is_err());
        // every operation is a registry row needing grants.manage
        for args in [&[][..], &["apps"], &["allow", "x"], &["deny", "x"], &["revoke", "x"], &["enable"], &["disable"], &["mode", "auto"], &["prefer", "x"]] {
            let (op, body) = request(parse(args).as_ref());
            let spec = rhizome_core::registry::lookup(op).unwrap();
            assert_eq!(spec.capability, Some(rhizome_core::Capability::GrantsManage));
            assert!(spec.accepts(Some(&body)), "{op}");
        }
    }

    #[test]
    fn json_shapes() {
        let s = v1::ShizukuStatus { available: true, enabled: true, default_level: "shell".into(), servers: vec![v1::ShizukuServerInfo { level: "root".into(), state: "running".into(), uid: 0, ..Default::default() }], ..Default::default() };
        let j = status_json(&s);
        assert_eq!(j["servers"][0]["level"], "root");
        assert_eq!(j["coexistence"]["yielding"], false);
        let s = v1::ShizukuStatus { coexistence: Some(v1::ShizukuCoexistence { shizuku_running: true, shizuku_pid: 7, mode: "auto".into(), yielding: true, ..Default::default() }), ..s };
        let j = status_json(&s);
        assert_eq!((j["coexistence"]["shizuku_pid"].as_u64(), j["coexistence"]["mode"].as_str()), (Some(7), Some("auto")));
        assert_eq!(j["default_level"], "shell");
        let l = v1::ShizukuAppList { apps: vec![v1::ShizukuApp { package: "a.b".into(), state: "allowed".into(), level: "root".into(), attached: vec!["root".into()], ..Default::default() }], note: String::new() };
        let j = apps_json(&l);
        assert_eq!(j["apps"][0]["level"], "root");
        assert_eq!(j["apps"][0]["attached"][0], "root");
    }
}
