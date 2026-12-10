//! `rhizome users`: the device's Android users (multi-user), and the check every `--user N`
//! command makes first (docs/BACKUP.md "Multi-user").

use std::io::{Read, Write};
use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::client::Client;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

use crate::{connect, Cli};

/// Whether a daemon whose `capabilities.describe` lists these operations understands the
/// `user` fields: users.list arrived together with them. An older daemon would silently act on
/// user 0, so a `--user N` command must not reach it.
pub fn supports_users(list: &v1::CapabilityList) -> bool {
    list.capabilities.iter().any(|c| c.operations.iter().any(|o| o == "users.list"))
}

/// For `user != 0`: refuses before anything is sent when the daemon is too old for multi-user.
pub fn require_multi_user<S: Read + Write>(c: &mut Client<S>, op: &str, user: u32, log: &dyn OperationLog) -> Result<(), ApiError> {
    if user == 0 {
        return Ok(());
    }
    if user > rhizome_core::backup::policy::MAX_USER {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("invalid Android user {user}")).backend("host"));
    }
    if supports_users(&c.describe(log)?) {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, op, "this daemon handles Android user 0 only; update the Rhizome module for --user").backend("host"))
    }
}

pub fn run(cli: &Cli, adb: &AdbServer, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut c = connect(cli, adb, &dev.serial, &["packages.read"], timeout.max(Duration::from_secs(30)))?;
    let list = match c.call("users.list", Some(Body::UsersList(v1::UsersListRequest {})), log)? {
        response::Result::Users(l) => l,
        _ => return Err(ApiError::new(ErrorCode::Transport, "users.list", "daemon answered with the wrong result type")),
    };
    print(&list, cli.json);
    Ok(())
}

fn print(l: &v1::UserList, json: bool) {
    if json {
        let users: Vec<_> = l.users.iter().map(|u| serde_json::json!({"id": u.id, "name": u.name, "type": u.r#type, "running": u.running, "unlocked": u.unlocked})).collect();
        println!("{}", serde_json::json!({ "users": users }));
        return;
    }
    println!("{:<6} {:<16} {:<24} {:<8} Unlocked", "ID", "Type", "Name", "Running");
    for u in &l.users {
        println!("{:<6} {:<16} {:<24} {:<8} {}", u.id, if u.r#type.is_empty() { "-" } else { &u.r#type }, u.name, if u.running { "yes" } else { "no" }, if u.unlocked { "yes" } else { "no" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_detection() {
        let mut l = v1::CapabilityList::default();
        assert!(!supports_users(&l));
        l.capabilities.push(v1::CapabilityInfo { name: "packages.read".into(), operations: vec!["apps.list".into()], ..Default::default() });
        assert!(!supports_users(&l));
        l.capabilities[0].operations.push("users.list".into());
        assert!(supports_users(&l));
    }
}
