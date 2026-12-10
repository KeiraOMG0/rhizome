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
    },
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
        Some(SettingsCmd::Set { key, value, confirm }) => {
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
    print(&list, cli.json);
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
        println!("Changed {} in {}. It applies when the daemon restarts (reboot the phone).", l.changed_key, l.config_path);
        println!();
    }
    println!("{:<28} {:<10} {:<10} {:<14} Allowed", "Key", "Config", "Running", "Class");
    for e in &l.settings {
        let mark = if e.value != e.running { "*" } else { " " };
        println!("{:<28} {:<10} {:<10}{mark}{:<14} {}", e.key, e.value, e.running, e.class, e.allowed);
    }
    if l.restart_required {
        println!("\n* differs from what the running daemon uses: restart the daemon (reboot) to apply.");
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
