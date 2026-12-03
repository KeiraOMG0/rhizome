//! End-to-end `backup.*` over a real session with the fake backend: routing (download for
//! create, upload for restore/inspect), capability gating (dangerous: never granted by an empty
//! request, refused when not requested), and the archive surviving the round trip.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use common::{fake_backup, spawn_server, Fake};
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::ErrorCode;
use rhizome_protocol::v1;

fn fake() -> Fake {
    Fake::new(&["device.read", "packages.read", "backup"])
}

fn create_req(pkg: &str) -> v1::BackupCreateRequest {
    v1::BackupCreateRequest { package: pkg.into(), ..Default::default() }
}

#[test]
fn backup_is_dangerous_and_must_be_requested() {
    let (s, _h) = spawn_server(fake(), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert!(!c.hello().granted_capabilities.contains(&"backup".to_string()), "never granted by an empty request");
    let e = c.backup_create(create_req("com.example.app"), |_| Ok(()), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert_eq!(e.required_capability, "backup");
    let e = c.backup_restore(v1::BackupRestoreRequest::default(), &mut &b"x"[..], &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    let e = c.backup_inspect(v1::BackupInspectRequest::default(), &mut &b"x"[..], &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    // the session survives the refusals
    assert_eq!(c.device_info(&NullLog).unwrap().model, "Pixel 8 Pro");
}

#[test]
fn backup_not_detected_is_unavailable() {
    let (s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["backup"]).unwrap();
    let e = c.backup_create(create_req("com.example.app"), |_| Ok(()), &NullLog).unwrap_err();
    assert!(matches!(e.code, ErrorCode::CapabilityUnavailable | ErrorCode::PermissionDenied), "{e:?}");
}

#[test]
fn create_inspect_restore_round_trip() {
    let (s, _h) = spawn_server(fake(), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["backup"]).unwrap();
    assert!(c.hello().granted_capabilities.contains(&"backup".to_string()));
    let mut bytes = vec![];
    let info = c
        .backup_create(
            create_req("com.example.app"),
            |d| {
                bytes.extend_from_slice(d);
                Ok(())
            },
            &NullLog,
        )
        .unwrap();
    assert_eq!(info.package, "com.example.app");
    assert_eq!(bytes, fake_backup("com.example.app"));

    let r = c.backup_inspect(v1::BackupInspectRequest { max_entries: 10, ..Default::default() }, &mut &bytes[..], &NullLog).unwrap();
    assert!(r.verified && r.complete, "{:?}", r.problems);
    assert_eq!(r.package, "com.example.app");
    assert_eq!(r.version_code, 7);
    assert_eq!(r.parts.len(), 1);
    assert_eq!(r.entries.len(), 2);
    assert!(r.manifest_json.contains("\"format\""));

    let r = c.backup_restore(v1::BackupRestoreRequest { expected_package: "com.example.app".into(), ..Default::default() }, &mut &bytes[..], &NullLog).unwrap();
    assert_eq!(r.package, "com.example.app");
    assert_eq!(r.restored_parts, vec!["ce"]);
    assert_eq!(r.entries, 2);
}

#[test]
fn tampered_archive_is_reported() {
    let (s, _h) = spawn_server(fake(), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["backup"]).unwrap();
    let mut bytes = fake_backup("com.example.app");
    let n = bytes.len();
    bytes.truncate(n / 2);
    let r = c.backup_inspect(v1::BackupInspectRequest::default(), &mut &bytes[..], &NullLog).unwrap();
    assert!(!r.verified && !r.complete);
    let e = c.backup_restore(v1::BackupRestoreRequest::default(), &mut &bytes[..], &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
}

#[test]
fn app_peers_need_a_grant() {
    // An app peer without a backup grant cannot use it even when it asks.
    let mut f = fake();
    f.grants = ["device.read"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10123 });
    let mut c = Client::handshake(s, "SER", &["backup"]).unwrap();
    assert!(!c.hello().granted_capabilities.contains(&"backup".to_string()));
    let e = c.backup_create(create_req("com.example.app"), |_| Ok(()), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
}
