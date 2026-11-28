//! End-to-end read-only filesystem operations (M4) on the fake backend: fs.stat, fs.list and
//! the fs.pull download stream, through the real session and client.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use common::{payload, spawn_server, Fake};
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::session::SessionEnd;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request};
use rhizome_protocol::MAX_CHUNK_DATA;

fn fake(n: usize) -> Fake {
    let mut f = Fake::new(&["device.read", "files.read"]);
    f.log_bytes = n;
    f
}

fn pull(c: &mut Client<common::Duplex>, path: &str, follow: bool) -> (Result<v1::FilePullInfo, ApiError>, Vec<usize>, Vec<u8>) {
    let mut sizes = Vec::new();
    let mut bytes = Vec::new();
    let r = c.pull_file(
        path,
        follow,
        |d| {
            sizes.push(d.len());
            bytes.extend_from_slice(d);
            Ok(())
        },
        &NullLog,
    );
    (r, sizes, bytes)
}

#[test]
fn files_read_is_granted_by_default_and_stat_list_work() {
    let (s, h) = spawn_server(fake(0), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert!(c.hello().granted_capabilities.contains(&"files.read".to_string()), "files.read is not dangerous");

    let st = c.fs_stat("/f", &NullLog).unwrap();
    assert_eq!((st.r#type.as_str(), st.permissions.as_str(), st.fs_type.as_str()), ("file", "-rw-r--r--", "f2fs"));

    let l = c.fs_list("/d", false, &NullLog).unwrap();
    let names: Vec<_> = l.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["a", "b"]);
    assert!(!l.truncated);

    let e = c.fs_stat("/nope", &NullLog).unwrap_err();
    assert_eq!((e.code, e.target.as_str()), (ErrorCode::NotFound, "/nope"));
    assert_eq!(c.fs_list("/f", false, &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    drop(c);
    assert!(matches!(h.join().unwrap().0, SessionEnd::Closed));
}

#[test]
fn pull_streams_exact_bytes_and_session_continues() {
    let n = 2 * MAX_CHUNK_DATA + 77;
    let (s, h) = spawn_server(fake(n), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let (r, sizes, bytes) = pull(&mut c, "/f", false);
    let info = r.unwrap();
    assert_eq!((info.path.as_str(), info.size, info.mode, info.mtime_ms), ("/f", n as u64, 0o644, 1_700_000_000_123));
    assert_eq!(sizes, vec![MAX_CHUNK_DATA, MAX_CHUNK_DATA, 77]);
    assert_eq!(bytes, payload(n));
    // Next request on the same connection works.
    assert_eq!(c.fs_stat("/d", &NullLog).unwrap().r#type, "dir");
    drop(c);
    let (_, log) = h.join().unwrap();
    let first: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!((first["operation"].as_str(), first["result"].as_str()), (Some("fs.pull"), Some("ok")));
}

#[test]
fn pull_refusals_arrive_before_any_chunk() {
    let (s, _h) = spawn_server(fake(10), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    for (path, code) in [("/d", ErrorCode::InvalidRequest), ("/link", ErrorCode::InvalidRequest), ("/missing", ErrorCode::NotFound)] {
        let (r, sizes, _) = pull(&mut c, path, false);
        assert_eq!(r.unwrap_err().code, code, "{path}");
        assert!(sizes.is_empty(), "{path}: no chunks after a refusal");
    }
    // Following the symlink explicitly reports the resolved file.
    let (r, _, bytes) = pull(&mut c, "/link", true);
    let info = r.unwrap();
    assert_eq!((info.path.as_str(), info.requested_path.as_str()), ("/f", "/link"));
    assert_eq!(bytes, payload(10));
}

#[test]
fn pull_failure_mid_stream_is_an_error_and_size_mismatch_is_caught() {
    let (s, _h) = spawn_server(fake(10), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let (r, _, bytes) = pull(&mut c, "/broken", false);
    assert_eq!(r.unwrap_err().reason, "fake: disk went away");
    assert_eq!(bytes.len(), MAX_CHUNK_DATA, "only whole chunks before the failure");
    let (r, _, _) = pull(&mut c, "/short", false);
    let e = r.unwrap_err();
    assert_eq!(e.code, ErrorCode::Transport);
    assert!(e.reason.contains("received 10 bytes, daemon announced 11"), "{}", e.reason);
    // Session still in sync.
    assert_eq!(c.fs_stat("/f", &NullLog).unwrap().name, "f");
}

#[test]
fn files_ops_need_the_capability() {
    // Not detected: CAPABILITY_UNAVAILABLE.
    let (s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.fs_stat("/f", &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::CapabilityUnavailable, "files.read"));
    let (r, sizes, _) = pull(&mut c, "/f", false);
    assert_eq!(r.unwrap_err().code, ErrorCode::CapabilityUnavailable);
    assert!(sizes.is_empty());

    // Detected but not requested: PERMISSION_DENIED.
    let (s, _h) = spawn_server(fake(1), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["device.read"]).unwrap();
    assert_eq!(c.fs_list("/d", false, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);

    // Shell peers never get files.read.
    let (s, _h) = spawn_server(fake(1), PeerClass::Shell);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert_eq!(c.fs_stat("/f", &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
}

#[test]
fn pull_cannot_be_called_as_a_plain_request() {
    let (s, _h) = spawn_server(fake(1), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let body = request::Body::FsPull(v1::FsPullRequest { path: "/f".into(), follow_symlinks: false });
    let e = c.call("fs.pull", Some(body), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    // Wrong body for the operation.
    let e = c.call("fs.stat", Some(request::Body::FsList(Default::default())), &NullLog).unwrap_err();
    assert_eq!(e.reason, "request body does not match the operation");
}
