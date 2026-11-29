//! `rhizome manager advanced [status|on|off] [--caps ...]`: manager advanced mode
//! (docs/SECURITY.md "Manager advanced mode"). The host can always change it.

use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::ApiError;
use rhizome_protocol::v1;

use crate::{connect, Cli};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum AdvancedAction {
    /// Show the state (default).
    #[default]
    Status,
    /// Turn it on: the manager app may then be granted the listed dangerous capabilities.
    On,
    /// Turn it off: the manager app gets only its standard capabilities again.
    Off,
}

/// The request for `on` / `off`; `None` for `status`. `caps` empty = all.
pub fn set_request(action: AdvancedAction, caps: &[String]) -> Option<v1::ManagerAdvancedSetRequest> {
    match action {
        AdvancedAction::Status => None,
        AdvancedAction::On => Some(v1::ManagerAdvancedSetRequest { enabled: true, capabilities: caps.iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect() }),
        AdvancedAction::Off => Some(v1::ManagerAdvancedSetRequest { enabled: false, capabilities: vec![] }),
    }
}

pub fn advanced(cli: &Cli, adb: &AdbServer, action: AdvancedAction, caps: &[String], timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let req = set_request(action, caps);
    let requested: &[&str] = if req.is_some() { &["grants.manage"] } else { &["device.read"] };
    let mut c = connect(cli, adb, &dev.serial, requested, timeout)?;
    let m = match req {
        Some(r) => c.manager_advanced_set(r, log)?,
        None => c.manager_advanced_get(log)?,
    };
    print(&m, cli.json);
    Ok(())
}

fn print(m: &v1::ManagerAdvanced, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::json!({
                "enabled": m.enabled,
                "capabilities": m.capabilities,
                "changed_at_ms": m.changed_at_ms,
                "changed_by": m.changed_by,
                "self_enable_allowed": m.self_enable_allowed,
                "available": m.available,
            })
        );
        return;
    }
    if m.enabled {
        println!("Manager advanced mode: ON");
        println!("  The manager app may be granted, per action: {}", m.capabilities.join(", "));
    } else {
        println!("Manager advanced mode: off");
        if !m.capabilities.is_empty() {
            println!("  (list kept for next time: {})", m.capabilities.join(", "));
        }
    }
    if m.changed_at_ms > 0 {
        println!("  Last changed by {} at {} (ms since epoch)", if m.changed_by.is_empty() { "-" } else { &m.changed_by }, m.changed_at_ms);
    }
    println!(
        "  Self-enable from the manager app: {}",
        if m.self_enable_allowed { "allowed (after the device credential check)" } else { "forbidden by daemon config (manager.allow_self_advanced = false)" }
    );
    if !m.available.is_empty() {
        println!("  Capabilities: {} (or all)", m.available.join(", "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests() {
        assert!(set_request(AdvancedAction::Status, &[]).is_none());
        let on = set_request(AdvancedAction::On, &["files.write".into(), " ".into()]).unwrap();
        assert!(on.enabled);
        assert_eq!(on.capabilities, vec!["files.write"]);
        assert!(set_request(AdvancedAction::On, &[]).unwrap().capabilities.is_empty(), "empty = all");
        let off = set_request(AdvancedAction::Off, &["files.write".into()]).unwrap();
        assert!(!off.enabled && off.capabilities.is_empty());
    }
}
