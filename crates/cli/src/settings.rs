//! `rhizome settings [list]`, `rhizome settings set <key> <value> [--confirm]`,
//! `rhizome settings reload`: the daemon config keys that can be changed through the daemon
//! (docs/SETTINGS.md). A change rewrites /data/adb/rhizome/config; a v0.13+ daemon applies it at
//! once (`live_apply`), a v0.12 daemon when it restarts (`rhizome daemon restart`).

use std::time::Duration;

use clap::{Args, Subcommand};
use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

use crate::{connect, Cli};

#[derive(Args, Debug)]
pub struct SettingsArgs {
    #[command(subcommand)]
    pub cmd: Option<SettingsCmd>,
}

#[derive(Subcommand, Debug)]
pub enum SettingsCmd {
    /// Every setting: value in the config file, value the running daemon uses, who may change it.
    List,
    /// Change one setting, e.g. `settings set daemon.log_level debug`. Turning on a dangerous
    /// one (terminal.enabled, terminal.root, files.allow_protected) or switching the daemon off
    /// (daemon.enabled / daemon.autostart = false) needs --confirm.
    Set {
        key: String,
        value: String,
        #[arg(long)]
        confirm: bool,
        /// Only for a v0.12 daemon, which applies settings when it restarts: restart it
        /// afterwards (like `rhizome daemon restart`). A v0.13+ daemon has already applied it.
        #[arg(long)]
        restart: bool,
    },
    /// Re-read the config file and apply it now (after editing it by hand). The daemon also
    /// watches the file and applies hand edits by itself; invalid values keep the running value.
    Reload,
}

/// The extra `--device X` for commands we suggest, so they can be pasted as they are.
pub fn device_flag(cli: &Cli) -> String {
    cli.device.as_deref().map(|d| format!(" --device {d}")).unwrap_or_default()
}

/// `rhizome daemon restart`, and `settings set --restart`: asks the daemon to restart (it
/// answers, exits, and the module's supervisor starts a new one that reads the config), then
/// waits until the new daemon answers. Returns how long that took.
pub fn restart(cli: &Cli, adb: &AdbServer, serial: &str, timeout: Duration, log: &dyn OperationLog) -> Result<Duration, ApiError> {
    const OP: &str = "daemon.restart";
    let started = std::time::Instant::now();
    let mut c = connect(cli, adb, serial, &["grants.manage"], timeout)?;
    let delay = match c.call(OP, Some(Body::DaemonRestart(v1::DaemonRestartRequest {})), log) {
        Ok(response::Result::DaemonRestart(r)) => Duration::from_millis(r.delay_ms.into()),
        Ok(_) => return Err(ApiError::new(ErrorCode::Transport, OP, "daemon answered with the wrong result type")),
        Err(e) if e.code == ErrorCode::UnsupportedOperation && e.reason.contains("does not implement") => {
            return Err(ApiError::new(
                ErrorCode::UnsupportedOperation,
                OP,
                "this daemon is older than v0.12 and cannot restart itself: reboot the phone to apply the settings (or update the module)",
            ));
        }
        Err(e) => return Err(e),
    };
    drop(c);
    // The old daemon exits after `delay`; the supervisor waits 1 s and starts the new one.
    std::thread::sleep(delay + Duration::from_millis(700));
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        match connect(cli, adb, serial, &["device.read"], timeout) {
            Ok(_) => return Ok(started.elapsed()),
            Err(e) if std::time::Instant::now() >= deadline => {
                return Err(ApiError::new(
                    ErrorCode::DaemonUnavailable,
                    OP,
                    format!("the daemon did not come back within 30 s ({}); see `rhizome logs supervisor{}`", e.reason, device_flag(cli)),
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

pub fn print_restarted(took: Duration, json: bool) {
    if json {
        println!("{}", serde_json::json!({ "restarted": true, "seconds": (took.as_secs_f64() * 10.0).round() / 10.0 }));
    } else {
        println!("Daemon restarted ({:.1} s); it now uses the settings in its config file.", took.as_secs_f64());
    }
}

/// Changes that need `--confirm` on the CLI: the ones the daemon guards with
/// `settings.advanced`, and switching the daemon itself off.
pub fn needs_confirm(key: &str, value: &str) -> bool {
    let on = matches!(value.trim(), "true" | "1" | "yes" | "on");
    let off = matches!(value.trim(), "false" | "0" | "no" | "off");
    match key {
        "terminal.enabled" | "terminal.root" | "files.allow_protected" => on,
        "daemon.enabled" | "daemon.autostart" => off,
        _ => false,
    }
}

pub fn run(cli: &Cli, adb: &AdbServer, a: &SettingsArgs, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let (op, body, caps): (&str, Body, Vec<&str>) = match &a.cmd {
        None | Some(SettingsCmd::List) => ("settings.get", Body::SettingsGet(v1::SettingsGetRequest {}), vec!["device.read"]),
        Some(SettingsCmd::Reload) => ("settings.reload", Body::SettingsReload(v1::SettingsReloadRequest {}), vec!["grants.manage"]),
        Some(SettingsCmd::Set { key, value, confirm, .. }) => {
            if needs_confirm(key, value) && !confirm {
                return Err(ApiError::new(ErrorCode::PermissionDenied, "settings.set", format!("setting {key} to {value} is a dangerous change; add --confirm to proceed"))
                    .target(key)
                    .capability("settings.advanced"));
            }
            // settings.advanced is requested only with --confirm, like every dangerous capability.
            let caps = if *confirm { vec!["grants.manage", "settings.advanced"] } else { vec!["grants.manage"] };
            ("settings.set", Body::SettingsSet(v1::SettingsSetRequest { key: key.clone(), value: value.clone() }), caps)
        }
    };
    let mut c = connect(cli, adb, &dev.serial, &caps, timeout)?;
    let list = match c.call(op, Some(body), log) {
        Ok(response::Result::Settings(l)) => l,
        Ok(_) => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
        Err(e) if op == "settings.reload" && e.code == ErrorCode::UnsupportedOperation && e.reason.contains("does not implement") => {
            return Err(ApiError::new(
                ErrorCode::UnsupportedOperation,
                op,
                format!("this daemon is older than v0.13 and reads its config only when it starts: `rhizome daemon restart{}` (or reboot)", device_flag(cli)),
            ));
        }
        Err(e) => return Err(e),
    };
    // --restart only helps a daemon that does not apply settings live (v0.12).
    let asked_restart = matches!(&a.cmd, Some(SettingsCmd::Set { restart: true, .. }));
    let restart_now = asked_restart && !list.live_apply;
    let reloaded = op == "settings.reload";
    if restart_now && cli.json {
        print(&list, true, reloaded);
    } else if restart_now {
        println!("Changed {} in {}.", list.changed_key, list.config_path);
    } else {
        print(&list, cli.json, reloaded);
        if asked_restart && !cli.json {
            println!("\n(--restart skipped: this daemon applies settings when they are saved.)");
        }
    }
    if restart_now {
        drop(c);
        if !cli.json {
            println!("Restarting the daemon...");
        }
        let took = restart(cli, adb, &dev.serial, timeout, log)?;
        print_restarted(took, cli.json);
    }
    Ok(())
}

/// The line(s) after a change: what the daemon did with it.
pub fn change_summary(l: &v1::SettingsList, cli_device: &str, reloaded: bool) -> Vec<String> {
    let mut out = Vec::new();
    if l.changed_key.is_empty() && !reloaded {
        return out;
    }
    let entry = l.settings.iter().find(|e| e.key == l.changed_key);
    if !l.live_apply {
        // A v0.12 daemon: nothing applies before it restarts.
        out.push(format!("Changed {} in {}. It applies when the daemon restarts: `rhizome daemon restart{cli_device}` (or reboot).", l.changed_key, l.config_path));
        return out;
    }
    if !l.changed_key.is_empty() {
        match entry.map(|e| e.applies.as_str()) {
            Some("next_start") => out.push(format!("Saved {} in {}. It is read when the daemon starts (the running daemon is not affected).", l.changed_key, l.config_path)),
            _ if l.applied.is_empty() => out.push(format!("Saved {} in {}; it already had that value.", l.changed_key, l.config_path)),
            _ => out.push(format!("Changed {} in {}: applied.", l.changed_key, l.config_path)),
        }
    } else if l.applied.is_empty() {
        out.push(format!("Reloaded {}: nothing to apply.", l.config_path));
    } else {
        out.push(format!("Reloaded {}: applied.", l.config_path));
    }
    out.extend(l.applied.iter().map(|a| format!("  {a}")));
    out
}

fn print(l: &v1::SettingsList, json: bool, reloaded: bool) {
    if json {
        let s: Vec<_> = l
            .settings
            .iter()
            .map(|e| {
                serde_json::json!({
                    "key": e.key, "value": e.value, "running": e.running, "default": e.default_value, "kind": e.kind,
                    "allowed": e.allowed, "class": e.class, "description": e.description, "settable": e.settable,
                    "set_in_file": e.set_in_file, "note": e.note, "applies": if l.live_apply { e.applies.as_str() } else { "restart" },
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "config_path": l.config_path, "writable": l.writable, "restart_required": l.restart_required, "problems": l.problems,
                "changed_key": l.changed_key, "live_apply": l.live_apply, "applied": l.applied, "watching": l.watching,
                "reload_pending": l.reload_pending, "settings": s,
            })
        );
        return;
    }
    let summary = change_summary(l, "", reloaded);
    for line in &summary {
        println!("{line}");
    }
    if !summary.is_empty() {
        println!();
    }
    println!("{:<28} {:<10} {:<10} {:<14} Allowed", "Key", "Config", "Running", "Class");
    for e in &l.settings {
        let mark = if e.value == e.running {
            " "
        } else if l.live_apply && e.applies == "next_start" {
            "+"
        } else {
            "*"
        };
        println!("{:<28} {:<10} {:<10}{mark}{:<14} {}", e.key, e.value, e.running, e.class, e.allowed);
    }
    for line in footer(l) {
        println!("{line}");
    }
    for p in &l.problems {
        println!("config problem: {p}");
    }
    if !l.writable {
        println!("\nThe daemon has no config file to change (started without --config).");
    }
}

/// What the marks in the table mean, and how changes apply on this daemon.
pub fn footer(l: &v1::SettingsList) -> Vec<String> {
    let mut out = Vec::new();
    if !l.live_apply {
        if l.restart_required {
            out.push("\n* differs from what the running daemon uses: `rhizome daemon restart` (or reboot) to apply.".into());
        }
        return out;
    }
    if l.reload_pending {
        out.push(if l.watching {
            "\n* edited in the file but not applied yet (invalid, or the watcher has not seen it): `rhizome settings reload`.".into()
        } else {
            "\n* edited in the file but not applied yet: `rhizome settings reload`.".into()
        });
    }
    if l.settings.iter().any(|e| e.applies == "next_start" && e.value != e.running) {
        out.push("+ read when the daemon starts (daemon.enabled / daemon.autostart): the running daemon is not affected.".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, value: &str, running: &str, applies: &str) -> v1::SettingEntry {
        v1::SettingEntry { key: key.into(), value: value.into(), running: running.into(), applies: applies.into(), ..Default::default() }
    }

    #[test]
    fn a_live_daemon_says_applied_and_an_old_one_says_restart() {
        let mut l = v1::SettingsList {
            settings: vec![entry("daemon.log_level", "debug", "debug", "live"), entry("daemon.autostart", "false", "true", "next_start")],
            config_path: "/data/adb/rhizome/config".into(),
            writable: true,
            changed_key: "daemon.log_level".into(),
            live_apply: true,
            applied: vec!["daemon.log_level: info -> debug".into()],
            ..Default::default()
        };
        let s = change_summary(&l, "", false);
        assert_eq!(s, ["Changed daemon.log_level in /data/adb/rhizome/config: applied.", "  daemon.log_level: info -> debug"]);
        assert!(!s.concat().contains("restart"));
        let f = footer(&l);
        assert_eq!(f.len(), 1);
        assert!(f[0].contains("read when the daemon starts"), "{f:?}");
        l.changed_key = "daemon.autostart".into();
        l.applied.clear();
        assert!(change_summary(&l, "", false)[0].contains("read when the daemon starts"));
        // A reload with nothing new; a plain list says nothing.
        l.changed_key.clear();
        assert_eq!(change_summary(&l, "", true), ["Reloaded /data/adb/rhizome/config: nothing to apply."]);
        assert!(change_summary(&l, "", false).is_empty());
        l.reload_pending = true;
        assert!(footer(&l)[0].contains("rhizome settings reload"));

        // A v0.12 daemon: no live_apply, no applies; the old restart hint.
        let old = v1::SettingsList { settings: vec![entry("daemon.log_level", "debug", "info", "")], changed_key: "daemon.log_level".into(), restart_required: true, config_path: "c".into(), ..Default::default() };
        assert!(change_summary(&old, " --device x", false)[0].contains("`rhizome daemon restart --device x`"));
        assert!(footer(&old)[0].contains("rhizome daemon restart"));
        let listed = v1::SettingsList { changed_key: String::new(), ..old };
        assert!(change_summary(&listed, "", false).is_empty());
    }

    #[test]
    fn confirm_rules() {
        assert!(needs_confirm("terminal.enabled", "true") && needs_confirm("terminal.root", "on"));
        assert!(!needs_confirm("terminal.enabled", "false"));
        assert!(needs_confirm("files.allow_protected", "1"));
        assert!(needs_confirm("daemon.enabled", "false") && !needs_confirm("daemon.enabled", "true"));
        assert!(!needs_confirm("daemon.log_level", "debug"));
    }
}
