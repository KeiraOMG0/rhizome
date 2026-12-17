//! `rhizome capabilities` (A1): what the daemon can do on this device, and why not.

use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::ApiError;
use rhizome_protocol::v1;
use serde::Serialize;

use crate::{connect, Cli};

#[derive(Serialize)]
struct Row<'a> {
    name: &'a str,
    detected: bool,
    granted: bool,
    tier: &'a str,
    dangerous: bool,
    backend: &'a str,
    reason: &'a str,
    operations: &'a [String],
}

fn row(c: &v1::CapabilityInfo) -> Row<'_> {
    Row {
        name: &c.name,
        detected: c.detected,
        granted: c.granted,
        tier: &c.tier,
        dangerous: c.dangerous,
        backend: &c.backend,
        reason: &c.reason,
        operations: &c.operations,
    }
}

/// "granted" (a command from this computer may use it), "available" (detected, not granted) or "unavailable".
fn status(c: &v1::CapabilityInfo) -> &'static str {
    match (c.detected, c.granted) {
        (true, true) => "granted",
        (true, false) => "available",
        (false, _) => "unavailable",
    }
}

fn print(l: &v1::CapabilityList, json: bool) {
    if json {
        let rows: Vec<Row> = l.capabilities.iter().map(row).collect();
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
        return;
    }
    println!("{:<18} {:<12} {:<9} {:<10} {:<15} Reason", "Capability", "Status", "Tier", "Dangerous", "Backend");
    for c in &l.capabilities {
        let reason = if c.reason.is_empty() { "-" } else { &c.reason };
        println!(
            "{:<18} {:<12} {:<9} {:<10} {:<15} {}",
            c.name,
            status(c),
            c.tier,
            if c.dangerous { "yes" } else { "no" },
            c.backend,
            reason
        );
    }
}

pub fn run(cli: &Cli, adb: &AdbServer, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    // capabilities.describe needs no capability, but `granted` is about the asking session and a
    // session that names nothing gets no dangerous ones. So ask what exists, then ask for it.
    let list = connect(cli, adb, &dev.serial, &[], timeout)?.describe(log)?;
    let names: Vec<&str> = list.capabilities.iter().filter(|c| c.detected).map(|c| c.name.as_str()).collect();
    let list = connect(cli, adb, &dev.serial, &names, timeout)?.describe(log)?;
    print(&list, cli.json);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_labels() {
        let mut c = v1::CapabilityInfo { detected: true, granted: true, ..Default::default() };
        assert_eq!(status(&c), "granted");
        c.granted = false;
        assert_eq!(status(&c), "available");
        c.detected = false;
        assert_eq!(status(&c), "unavailable");
    }
}
