//! Device selection and daemon connection, shared by every front-end.

use std::net::TcpStream;
use std::time::Duration;

use crate::adb::{AdbDevice, AdbServer};
use crate::client::Client;
use crate::error::{ApiError, ErrorCode};
use crate::DAEMON_SOCKET;

/// Picks the target device: explicit `--device`, else `$ANDROID_SERIAL`, else the only
/// online device. Mirrors adb's own rules so behavior is unsurprising.
pub fn select_device(devices: &[AdbDevice], explicit: Option<&str>) -> Result<AdbDevice, ApiError> {
    let wanted = explicit.map(str::to_string).or_else(|| std::env::var("ANDROID_SERIAL").ok().filter(|s| !s.is_empty()));
    if let Some(serial) = wanted {
        let d = devices
            .iter()
            .find(|d| d.serial == serial)
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "device.select", "no such device in `adb devices`").target(&serial).backend("adb"))?;
        if d.state != "device" {
            return Err(ApiError::new(ErrorCode::DaemonUnavailable, "device.select", format!("device is {}", d.state)).target(&serial).backend("adb"));
        }
        return Ok(d.clone());
    }
    let online: Vec<_> = devices.iter().filter(|d| d.state == "device").collect();
    match online.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(ApiError::new(ErrorCode::NotFound, "device.select", "no online devices").backend("adb")),
        _ => Err(ApiError::new(ErrorCode::InvalidRequest, "device.select", "more than one device online; pass --device SERIAL").backend("adb")),
    }
}

/// Connects to the daemon on `serial` through the adb server and performs the handshake.
pub fn connect_daemon(adb: &AdbServer, serial: &str, requested: &[&str], timeout: Duration) -> Result<Client<TcpStream>, ApiError> {
    let stream = adb.open_service(serial, &format!("localfilesystem:{DAEMON_SOCKET}")).map_err(|e| {
        ApiError::new(ErrorCode::DaemonUnavailable, "daemon.connect", format!("cannot reach the daemon socket {DAEMON_SOCKET}: {}", e.reason))
            .target(serial)
            .backend("adb")
    })?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    Client::handshake(stream, serial, requested)
}

/// Development / fallback transport: runs `command` on the device through adb's raw
/// `exec:` service (no PTY, binary-safe) and speaks the protocol over its stdin/stdout.
/// `command` must start the daemon in `--stdio` mode, e.g.
/// `su -c '/data/adb/modules/adb_ultimate/bin/adb-ultimate-daemon --stdio'`.
/// Nothing listens on the device; the daemon exits when the session ends.
pub fn connect_daemon_exec(adb: &AdbServer, serial: &str, command: &str, requested: &[&str], timeout: Duration) -> Result<Client<TcpStream>, ApiError> {
    let stream = adb.open_service(serial, &format!("exec:{command}")).map_err(|e| {
        ApiError::new(ErrorCode::DaemonUnavailable, "daemon.exec", format!("cannot start the daemon over exec: {}", e.reason)).target(serial).backend("adb")
    })?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    Client::handshake(stream, serial, requested)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn dev(s: &str, st: &str) -> AdbDevice {
        AdbDevice { serial: s.into(), state: st.into(), props: BTreeMap::new() }
    }

    #[test]
    fn selection_rules() {
        let devs = vec![dev("A", "device"), dev("B", "offline")];
        assert_eq!(select_device(&devs, None).unwrap().serial, "A");
        assert_eq!(select_device(&devs, Some("B")).unwrap_err().code, ErrorCode::DaemonUnavailable);
        assert_eq!(select_device(&devs, Some("Z")).unwrap_err().code, ErrorCode::NotFound);
        let two = vec![dev("A", "device"), dev("C", "device")];
        assert_eq!(select_device(&two, None).unwrap_err().code, ErrorCode::InvalidRequest);
        assert_eq!(select_device(&[], None).unwrap_err().code, ErrorCode::NotFound);
    }
}
