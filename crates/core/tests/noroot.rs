//! No-root mode (docs/NOROOT.md): capability gating of a daemon that runs as uid 2000.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use common::{spawn_server, Fake};
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::ErrorCode;
use rhizome_protocol::v1;

/// What a shell-mode daemon detects with the helper, /proc and a state dir
/// (android/daemon/src/shellmode.rs `capabilities` + device.read).
const SHELL_DETECTED: &[&str] =
    &["device.read", "packages.read", "packages.manage", "files.read", "process.read", "process.control", "performance", "network", "logs.read", "boot.read"];

fn shell_daemon() -> Fake {
    let mut f = Fake::new(SHELL_DETECTED);
    f.shell_mode = true;
    f.facts.root = false;
    f.facts.root_provider = v1::RootProvider::None;
    f.facts.root_provider_variant = String::new();
    f
}

const NON_DANGEROUS: &[&str] = &["device.read", "packages.read", "files.read", "process.read", "performance", "network", "logs.read", "boot.read"];

#[test]
fn shell_peer_gets_every_non_dangerous_capability() {
    let (s, _h) = spawn_server(shell_daemon(), PeerClass::Shell);
    let c = Client::handshake(s, "SER", &[]).unwrap();
    let h = c.hello();
    assert_eq!(h.peer_class, "shell");
    assert!(!h.root);
    assert_eq!(h.root_provider(), v1::RootProvider::None);
    assert_eq!(h.granted_capabilities, NON_DANGEROUS);
}

#[test]
fn dangerous_capabilities_still_need_an_explicit_request() {
    let (s, _h) = spawn_server(shell_daemon(), PeerClass::Shell);
    let c = Client::handshake(s, "SER", &["packages.manage", "process.control"]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["packages.manage", "process.control"]);
}

#[test]
fn root_only_capabilities_are_not_granted_even_when_requested() {
    let (s, _h) = spawn_server(shell_daemon(), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["files.write", "grants.manage", "rescue", "backup", "terminal", "shizuku", "device.read"]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read"]);
    // files.write is not detected: CAPABILITY_UNAVAILABLE, never PERMISSION_DENIED
    let e = c.call("fs.mkdir", Some(v1::request::Body::FsMkdir(v1::FsMkdirRequest { path: "/data/local/tmp/x".into(), ..Default::default() })), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    assert_eq!(e.required_capability, "files.write");
    let e = c.call("grants.list", Some(v1::request::Body::GrantsList(v1::GrantsListRequest {})), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
}

#[test]
fn host_gets_the_same_as_shell_in_shell_mode() {
    let (s, _h) = spawn_server(shell_daemon(), PeerClass::Host);
    let c = Client::handshake(s, "SER", &[]).unwrap();
    assert_eq!(c.hello().peer_class, "host");
    assert_eq!(c.hello().granted_capabilities, NON_DANGEROUS);
}

#[test]
fn apps_get_nothing_in_shell_mode_even_with_grants() {
    let mut f = shell_daemon();
    f.grants = ["device.read", "packages.read"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10123 });
    let e = Client::handshake(s, "SER", &[]).err().unwrap();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
}

#[test]
fn root_daemon_still_limits_shell_peers_to_device_read() {
    // Regression guard: the shell-mode policy must not leak into the root daemon.
    let (s, _h) = spawn_server(Fake::new(SHELL_DETECTED), PeerClass::Shell);
    let c = Client::handshake(s, "SER", &["packages.manage"]).unwrap();
    assert!(c.hello().granted_capabilities.is_empty());
    let (s, _h) = spawn_server(Fake::new(SHELL_DETECTED), PeerClass::Shell);
    let c = Client::handshake(s, "SER", &[]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read"]);
}

#[test]
fn describe_marks_root_only_capabilities_unavailable() {
    let (s, _h) = spawn_server(shell_daemon(), PeerClass::Shell);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let list = c.describe(&NullLog).unwrap();
    let get = |n: &str| list.capabilities.iter().find(|i| i.name == n).unwrap_or_else(|| panic!("{n}")).clone();
    assert!(get("packages.read").detected && get("packages.read").granted);
    assert!(!get("files.write").detected && !get("files.write").granted);
    assert!(!get("grants.manage").detected);
}
