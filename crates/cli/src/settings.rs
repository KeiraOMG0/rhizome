//! `rhizome settings [list]`, `rhizome settings set <key> <value> [--confirm]`: the daemon
//! config keys that can be changed through the daemon (docs/SETTINGS.md). A change rewrites
//! /data/adb/rhizome/config and applies when the daemon next starts.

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
        /// Restart the daemon afterwards so the change applies now (like `rhizome daemon restart`).
        #[arg(long)]
        restart: bool,
    },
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
    let list = match c.call(op, Some(body), log)? {
        response::Result::Settings(l) => l,
        _ => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
    };
    let restart_now = matches!(&a.cmd, Some(SettingsCmd::Set { restart: true, .. }));
    if restart_now && cli.json {
        print(&list, true);
    } else if restart_now {
        println!("Changed {} in {}.", list.changed_key, list.config_path);
    } else {
        print(&list, cli.json);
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

fn print(l: &v1::SettingsList, json: bool) {
    if json {
        let s: Vec<_> = l
            .settings
            .iter()
            .map(|e| {
                serde_json::json!({
                    "key": e.key, "value": e.value, "running": e.running, "default": e.default_value, "kind": e.kind,
                    "allowed": e.allowed, "class": e.class, "description": e.description, "settable": e.settable,
                    "set_in_file": e.set_in_file, "note": e.note,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({ "config_path": l.config_path, "writable": l.writable, "restart_required": l.restart_required, "problems": l.problems, "changed_key": l.changed_key, "settings": s })
        );
        return;
    }
    if !l.changed_key.is_empty() {
        println!("Changed {} in {}. It applies when the daemon restarts: `rhizome daemon restart` (or reboot).", l.changed_key, l.config_path);
        println!();
    }
    println!("{:<28} {:<10} {:<10} {:<14} Allowed", "Key", "Config", "Running", "Class");
    for e in &l.settings {
        let mark = if e.value != e.running { "*" } else { " " };
        println!("{:<28} {:<10} {:<10}{mark}{:<14} {}", e.key, e.value, e.running, e.class, e.allowed);
    }
    if l.restart_required {
        println!("\n* differs from what the running daemon uses: `rhizome daemon restart` (or reboot) to apply.");
    }
    for p in &l.problems {
        println!("config problem: {p}");
    }
    if !l.writable {
        println!("\nThe daemon has no config file to change (started without --config).");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_rules() {
        assert!(needs_confirm("terminal.enabled", "true") && needs_confirm("terminal.root", "on"));
        assert!(!needs_confirm("terminal.enabled", "false"));
        assert!(needs_confirm("files.allow_protected", "1"));
        assert!(needs_confirm("daemon.enabled", "false") && !needs_confirm("daemon.enabled", "true"));
        assert!(!needs_confirm("daemon.log_level", "debug"));
    }
}
