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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum NetworkAction {
    /// Show the manager's network policy (default).
    #[default]
    Status,
    /// Remove the ROM's per-app network block for the manager app (only that app, only the
    /// network-blocking bits).
    Allow,
}

/// `rhizome manager network [status|allow]` (docs/MANAGER.md "Blocked network access").
pub fn network(cli: &Cli, adb: &AdbServer, action: NetworkAction, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut c = connect(cli, adb, &dev.serial, &["grants.manage"], timeout.max(Duration::from_secs(20)))?;
    let (op, body) = match action {
        NetworkAction::Status => ("manager.network.get", v1::request::Body::ManagerNetworkGet(v1::ManagerNetworkGetRequest {})),
        NetworkAction::Allow => ("manager.network.allow", v1::request::Body::ManagerNetworkAllow(v1::ManagerNetworkAllowRequest {})),
    };
    let n = match c.call(op, Some(body), log)? {
        v1::response::Result::ManagerNetwork(n) => n,
        _ => return Err(ApiError::new(rhizome_core::ErrorCode::Transport, op, "daemon answered with the wrong result type")),
    };
    print!("{}", network_text(&n, cli.json));
    Ok(())
}

pub fn network_text(n: &v1::ManagerNetwork, json: bool) -> String {
    if json {
        return serde_json::json!({
            "package": n.package, "uid": n.uid, "policy": n.policy, "policy_flags": n.policy_flags,
            "blocking_bits": n.blocking_bits, "blocked_by_policy": n.blocked_by_policy, "supported": n.supported,
            "networking_blocked": match n.networking_blocked { 1 => serde_json::json!(true), 0 => serde_json::json!(false), _ => serde_json::Value::Null },
            "removed": n.removed, "note": n.note,
        })
        .to_string()
            + "
";
    }
    let mut o = format!("Manager app {} (uid {})
", n.package, n.uid);
    let flags = if n.policy_flags.is_empty() { "none".to_string() } else { n.policy_flags.join(", ") };
    o += &format!("  Network policy: 0x{:x} ({flags})
", n.policy);
    if !n.supported {
        o += "  This Android has no per-app network block in NetworkPolicyManager (stock behaviour).
";
    } else if n.blocked_by_policy {
        o += "  Network access: BLOCKED by the ROM's per-app switch (`rhizome manager network allow` turns it off for the manager only)
";
    } else {
        o += "  Network access: not blocked by the per-app switch
";
    }
    match n.networking_blocked {
        1 => o += "  Android reports the manager's networking as blocked right now (also the case while the app is not in the foreground)
",
        0 => o += "  Android reports the manager's networking as not blocked
",
        _ => {}
    }
    if !n.removed.is_empty() {
        o += &format!("  Removed: {}
", n.removed.join(", "));
    }
    if !n.note.is_empty() {
        o += &format!("  Note: {}
", n.note);
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_rendering() {
        let n = v1::ManagerNetwork { package: "dev.rhizome.manager".into(), uid: 10300, policy: 0x40000, policy_flags: vec!["POLICY_REJECT_ALL".into()], blocking_bits: 0x40000, blocked_by_policy: true, supported: true, networking_blocked: 1, ..Default::default() };
        let t = network_text(&n, false);
        assert!(t.contains("0x40000 (POLICY_REJECT_ALL)") && t.contains("BLOCKED"), "{t}");
        let j: serde_json::Value = serde_json::from_str(&network_text(&n, true)).unwrap();
        assert_eq!(j["networking_blocked"], true);
        assert_eq!(j["blocking_bits"], 0x40000);
        let stock = v1::ManagerNetwork { networking_blocked: -1, ..Default::default() };
        assert!(network_text(&stock, false).contains("no per-app network block"));
        assert!(serde_json::from_str::<serde_json::Value>(&network_text(&stock, true)).unwrap()["networking_blocked"].is_null());
    }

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
