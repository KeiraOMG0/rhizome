//! End-to-end: manager advanced mode (manager.advanced.get/set and what the manager peer is
//! granted) and apps.install from an upload, on the fake backend.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use common::{payload, spawn_server, Fake};
use rhizome_core::advanced::AdvancedState;
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::ErrorCode;
use rhizome_protocol::v1;

const DETECTED: &[&str] = &["device.read", "grants.manage", "files.read", "files.write", "packages.read", "packages.manage", "process.control"];

/// A manager session (the app holding grants.manage) on shared advanced-mode state.
fn manager(state: &Arc<Mutex<AdvancedState>>, allow_self: bool, requested: &[&str]) -> (Client<common::Duplex>, Arc<Mutex<Vec<String>>>) {
    let mut f = Fake::new(DETECTED);
    f.grants = ["device.read", "grants.manage", "files.read", "packages.read"].iter().map(|c| c.parse().unwrap()).collect();
    f.advanced = state.clone();
    f.allow_self_advanced = allow_self;
    let audits = f.audits.clone();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10300 });
    let c = Client::handshake(s, "SER", requested).unwrap();
    assert_eq!(c.hello().peer_class, "manager");
    (c, audits)
}

fn host(state: &Arc<Mutex<AdvancedState>>, allow_self: bool) -> Client<common::Duplex> {
    let mut f = Fake::new(DETECTED);
    f.advanced = state.clone();
    f.allow_self_advanced = allow_self;
    let (s, _h) = spawn_server(f, PeerClass::Host);
    Client::handshake(s, "SER", &["device.read", "grants.manage"]).unwrap()
}

fn set(enabled: bool, caps: &[&str]) -> v1::ManagerAdvancedSetRequest {
    v1::ManagerAdvancedSetRequest { enabled, capabilities: caps.iter().map(|s| s.to_string()).collect() }
}

const ASK: &[&str] = &["device.read", "grants.manage", "files.write", "packages.manage", "process.control"];

#[test]
fn off_by_default_refuses_dangerous_capabilities() {
    let st = Arc::new(Mutex::new(AdvancedState::default()));
    let (mut c, _) = manager(&st, true, ASK);
    assert_eq!(c.hello().granted_capabilities, vec!["device.read", "grants.manage"]);
    let e = c.fs_mkdir(v1::FsMkdirRequest { path: "/data/local/tmp/x".into(), ..Default::default() }, &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert_eq!(e.required_capability, "files.write");
    let m = c.manager_advanced_get(&NullLog).unwrap();
    assert!(!m.enabled && m.self_enable_allowed && m.changed_by.is_empty());
    assert!(m.available.contains(&"files.write".to_string()) && m.available.contains(&"mod.*".to_string()));
}

#[test]
fn manager_self_enable_grants_only_the_allowed_requested_caps() {
    let st = Arc::new(Mutex::new(AdvancedState::default()));
    let (mut c, audits) = manager(&st, true, &["device.read", "grants.manage"]);
    let m = c.manager_advanced_set(set(true, &["files.write"]), &NullLog).unwrap();
    assert!(m.enabled);
    assert_eq!((m.capabilities, m.changed_by.as_str()), (vec!["files.write".to_string()], "manager"));
    assert_eq!(audits.lock().unwrap().as_slice(), ["manager.advanced.set app ok"]);

    // A new session asking for three dangerous capabilities gets only the allowed one.
    let (mut c, _) = manager(&st, true, ASK);
    assert_eq!(c.hello().granted_capabilities, vec!["device.read", "files.write", "grants.manage"]);
    assert!(c.fs_mkdir(v1::FsMkdirRequest { path: "/data/local/tmp/x".into(), ..Default::default() }, &NullLog).is_ok());
    let e = c.call("apps.uninstall", Some(v1::request::Body::AppUninstall(v1::AppUninstallRequest { package: "com.x".into(), keep_data: false })), &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "packages.manage"));

    // Still never granted by an empty request.
    let (c, _) = manager(&st, true, &[]);
    assert!(!c.hello().granted_capabilities.contains(&"files.write".to_string()));
}

#[test]
fn self_enable_forbidden_by_config_but_host_can_and_manager_can_turn_off() {
    let st = Arc::new(Mutex::new(AdvancedState::default()));
    let (mut c, audits) = manager(&st, false, &["device.read", "grants.manage"]);
    assert!(!c.manager_advanced_get(&NullLog).unwrap().self_enable_allowed);
    let e = c.manager_advanced_set(set(true, &[]), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert!(e.reason.contains("rhizome manager advanced on"), "{}", e.reason);
    assert!(!st.lock().unwrap().enabled);
    assert_eq!(audits.lock().unwrap().as_slice(), ["manager.advanced.set app PERMISSION_DENIED"]);

    // The host enables it (all capabilities)...
    let mut h = host(&st, false);
    let m = h.manager_advanced_set(set(true, &["all"]), &NullLog).unwrap();
    assert!(m.enabled && m.changed_by == "host");
    assert_eq!(m.capabilities.len(), 8); // the 8 of "all": ADVANCEABLE minus the by-name-only terminal and settings.advanced
    let (c2, _) = manager(&st, false, ASK);
    assert_eq!(c2.hello().granted_capabilities, vec!["device.read", "packages.manage", "files.write", "process.control", "grants.manage"]);

    // ...the manager may still turn it off, but not widen or re-enable it.
    let m = c.manager_advanced_set(set(false, &[]), &NullLog).unwrap();
    assert!(!m.enabled && m.changed_by == "manager");
    assert_eq!(m.capabilities.len(), 8, "the list is kept for next time");
    assert_eq!(c.manager_advanced_set(set(true, &["files.write"]), &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    let (c3, _) = manager(&st, false, ASK);
    assert_eq!(c3.hello().granted_capabilities, vec!["device.read", "grants.manage"]);
}

#[test]
fn turning_off_restores_the_standard_set() {
    let st = Arc::new(Mutex::new(AdvancedState::default()));
    let mut h = host(&st, true);
    h.manager_advanced_set(set(true, &["packages.manage", "process.control"]), &NullLog).unwrap();
    let (c, _) = manager(&st, true, ASK);
    assert_eq!(c.hello().granted_capabilities, vec!["device.read", "packages.manage", "process.control", "grants.manage"]);
    let m = h.manager_advanced_set(set(false, &[]), &NullLog).unwrap();
    assert!(!m.enabled);
    let (c, _) = manager(&st, true, ASK);
    assert_eq!(c.hello().granted_capabilities, vec!["device.read", "grants.manage"]);
}

#[test]
fn bad_lists_and_unauthorised_peers_are_refused() {
    let st = Arc::new(Mutex::new(AdvancedState::default()));
    let mut h = host(&st, true);
    for bad in ["grants.manage", "device.read", "bogus"] {
        assert_eq!(h.manager_advanced_set(set(true, &[bad]), &NullLog).unwrap_err().code, ErrorCode::InvalidRequest, "{bad}");
    }
    assert!(!st.lock().unwrap().enabled);

    // An ordinary app cannot hold grants.manage, so it never reaches manager.advanced.set.
    let mut f = Fake::new(DETECTED);
    f.grants = ["device.read"].iter().map(|c| c.parse().unwrap()).collect();
    f.advanced = st.clone();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10123 });
    let mut c = Client::handshake(s, "SER", &["device.read", "grants.manage"]).unwrap();
    assert_eq!(c.hello().peer_class, "app");
    assert!(c.manager_advanced_get(&NullLog).is_ok());
    assert_eq!(c.manager_advanced_set(set(true, &[]), &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);

    // A shell peer gets device.read only: it may look, not change.
    let mut f = Fake::new(DETECTED);
    f.advanced = st.clone();
    let (s, _h) = spawn_server(f, PeerClass::Shell);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert!(c.manager_advanced_get(&NullLog).is_ok());
    assert_eq!(c.manager_advanced_set(set(true, &[]), &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
}

#[test]
fn changes_are_in_the_operation_log_with_a_target() {
    let mut f = Fake::new(DETECTED);
    let audits = f.audits.clone();
    f.allow_self_advanced = true;
    let (s, h) = spawn_server(f, PeerClass::Root);
    let mut c = Client::handshake(s, "SER", &["grants.manage"]).unwrap();
    c.manager_advanced_set(set(true, &["files.write"]), &NullLog).unwrap();
    c.manager_advanced_set(set(false, &[]), &NullLog).unwrap();
    drop(c);
    let (_, log) = h.join().unwrap();
    let recs: Vec<serde_json::Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(recs.len(), 2);
    assert_eq!((recs[0]["operation"].as_str(), recs[0]["target"].as_str(), recs[0]["peer"].as_str()), (Some("manager.advanced.set"), Some("on: files.write"), Some("root")));
    assert_eq!(recs[1]["target"], "off");
    assert_eq!(audits.lock().unwrap().as_slice(), ["manager.advanced.set root ok", "manager.advanced.set root ok"]);
}

// ---- apps.install from an upload

#[test]
fn install_upload_needs_only_packages_manage() {
    let st = Arc::new(Mutex::new(AdvancedState::default()));
    let mut h = host(&st, true);
    h.manager_advanced_set(set(true, &["packages.manage"]), &NullLog).unwrap();

    let mut f = Fake::new(DETECTED);
    f.grants = ["device.read", "grants.manage"].iter().map(|c| c.parse().unwrap()).collect();
    f.advanced = st.clone();
    let got = f.uploaded.clone();
    let (s, h) = spawn_server(f, PeerClass::App { uid: 10300 });
    let mut c = Client::handshake(s, "SER", &["device.read", "grants.manage", "packages.manage"]).unwrap();
    assert!(!c.hello().granted_capabilities.contains(&"files.write".to_string()));
    let apk = payload(3 * rhizome_protocol::MAX_CHUNK_DATA + 5);
    let r = c.install_upload(apk.len() as u64, false, &mut Cursor::new(apk.clone()), &NullLog).unwrap();
    assert_eq!(r.message, format!("installed {} bytes", apk.len()));
    assert_eq!(got.lock().unwrap().as_deref(), Some(apk.as_slice()));

    // The same operation still works as a normal call with a device path.
    let body = v1::request::Body::AppInstall(v1::AppInstallRequest { path: "/data/local/tmp/a.apk".into(), ..Default::default() });
    match c.call("apps.install", Some(body), &NullLog).unwrap() {
        v1::response::Result::AppOp(r) => assert_eq!(r.message, "installed from /data/local/tmp/a.apk"),
        other => panic!("{other:?}"),
    }
    drop(c);
    let (_, log) = h.join().unwrap();
    assert!(log.lines().next().unwrap().contains("\"target\":\"(upload, "), "{log}");
}

#[test]
fn install_upload_refusals_arrive_before_any_data() {
    let f = Fake::new(DETECTED);
    let got = f.uploaded.clone();
    let (s, _h) = spawn_server(f, PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["packages.manage"]).unwrap();
    // Too large for the backend: refused before StreamReady, the session stays usable.
    let e = c.install_upload(100 << 20, false, &mut Cursor::new(Vec::<u8>::new()), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    assert!(got.lock().unwrap().is_none());
    // A short upload is rejected by the sink and nothing is installed.
    let e = c.install_upload(10, false, &mut Cursor::new(payload(4)), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    assert!(got.lock().unwrap().is_none());

    // Without packages.manage nothing is accepted.
    let (s, _h) = spawn_server(Fake::new(DETECTED), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["device.read"]).unwrap();
    let e = c.install_upload(4, false, &mut Cursor::new(payload(4)), &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "packages.manage"));
}


/// The terminal (advanced tier) reaches the manager only when advanced mode lists it by name
/// AND the daemon detects it (config `terminal.enabled`), and only when requested.
#[test]
fn terminal_needs_listing_and_detection() {
    let session = |detected: &[&str], st: &Arc<Mutex<AdvancedState>>, requested: &[&str]| {
        let mut f = Fake::new(detected);
        f.grants = ["device.read", "grants.manage"].iter().map(|c| c.parse().unwrap()).collect();
        f.advanced = st.clone();
        let (s, _h) = spawn_server(f, PeerClass::App { uid: 10300 });
        let c = Client::handshake(s, "SER", requested).unwrap();
        c.hello().granted_capabilities.clone()
    };
    let enabled = &["device.read", "grants.manage", "terminal", "terminal.root"];
    let ask = &["device.read", "grants.manage", "terminal", "terminal.root"];
    // "all" leaves the terminal out.
    let st = Arc::new(Mutex::new(AdvancedState { enabled: true, capabilities: rhizome_core::advanced::default_list(), ..Default::default() }));
    assert_eq!(session(enabled, &st, ask), vec!["device.read", "grants.manage"]);
    // Listed by name: granted when detected and requested.
    *st.lock().unwrap() = AdvancedState { enabled: true, capabilities: vec!["terminal".into()], ..Default::default() };
    assert_eq!(session(enabled, &st, ask), vec!["device.read", "grants.manage", "terminal"]);
    assert_eq!(session(enabled, &st, &[]), vec!["device.read"]); // an empty request gets no dangerous capability
    // Not detected (terminal.enabled off): not granted even though listed.
    assert_eq!(session(&["device.read", "grants.manage"], &st, ask), vec!["device.read", "grants.manage"]);
}
