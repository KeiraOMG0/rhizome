//! End-to-end filesystem writes (M4 part 2) on the fake backend: the fs.push upload stream and
//! fs.mkdir / fs.remove / fs.rename / fs.chmod, through the real session and client, plus the
//! files.write capability gating and the audit hook.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use std::io::{self, Cursor, Read};

use common::{payload, spawn_server, Fake};
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::session::SessionEnd;
use rhizome_core::ErrorCode;
use rhizome_protocol::v1;
use rhizome_protocol::MAX_CHUNK_DATA;

fn fake() -> Fake {
    Fake::new(&["device.read", "files.read", "files.write"])
}

fn push_req(path: &str, size: u64, overwrite: bool) -> v1::FsPushRequest {
    v1::FsPushRequest { path: path.into(), size, mode: 0, overwrite, make_parents: false }
}

#[test]
fn files_write_is_never_granted_by_an_empty_request() {
    let (s, _h) = spawn_server(fake(), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let granted = &c.hello().granted_capabilities;
    assert!(granted.contains(&"files.read".to_string()));
    assert!(!granted.contains(&"files.write".to_string()), "dangerous: only when requested");
    // files.read alone is not enough for any write.
    let e = c.fs_mkdir(v1::FsMkdirRequest { path: "/new".into(), mode: 0, parents: false }, &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "files.write"));
    let e = c.fs_push(push_req("/new", 3, false), &mut Cursor::new(b"abc".to_vec()), &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "files.write"));
    // The session is still in sync after the refused upload (nothing was streamed).
    assert_eq!(c.fs_stat("/f", &NullLog).unwrap().name, "f");
}

#[test]
fn write_capability_must_be_detected_and_shell_never_gets_it() {
    let (s, _h) = spawn_server(Fake::new(&["device.read", "files.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["files.read", "files.write"]).unwrap();
    let e = c.fs_chmod(v1::FsChmodRequest { path: "/f".into(), mode: 0o600 }, &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    let e = c.fs_chown(v1::FsChownRequest { path: "/f".into(), uid: 0, set_uid: true, ..Default::default() }, &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);

    let (s, _h) = spawn_server(fake(), PeerClass::Shell);
    let mut c = Client::handshake(s, "SER", &["files.write"]).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!c.hello().granted_capabilities.contains(&"files.write".to_string()));
    assert_eq!(c.fs_remove(v1::FsRemoveRequest { path: "/f".into(), recursive: false }, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);

    // An app gets it only through an explicit user grant.
    let mut f = fake();
    f.grants = ["files.read"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10_123 });
    let c = Client::handshake(s, "SER", &["files.read", "files.write"]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["files.read"]);
    let mut f = fake();
    f.grants = ["files.write"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10_123 });
    let mut c = Client::handshake(s, "SER", &["files.write"]).unwrap();
    assert!(c.fs_mkdir(v1::FsMkdirRequest { path: "/new".into(), mode: 0, parents: false }, &NullLog).is_ok());
}

#[test]
fn push_uploads_exact_bytes() {
    let f = fake();
    let got = f.uploaded.clone();
    let audits = f.audits.clone();
    let (s, h) = spawn_server(f, PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["files.write", "files.read"]).unwrap();
    let n = 2 * MAX_CHUNK_DATA + 5;
    let data = payload(n);
    let r = c.fs_push(push_req("/data/local/tmp/a.bin", n as u64, false), &mut Cursor::new(data.clone()), &NullLog).unwrap();
    let st = r.stat.unwrap();
    assert_eq!((st.path.as_str(), st.size, st.r#type.as_str()), ("/data/local/tmp/a.bin", n as u64, "file"));
    assert_eq!(got.lock().unwrap().as_deref(), Some(data.as_slice()));
    // Exactly a multiple of the chunk size (an empty `last` chunk follows).
    let data = payload(MAX_CHUNK_DATA);
    c.fs_push(push_req("/data/local/tmp/b.bin", MAX_CHUNK_DATA as u64, false), &mut Cursor::new(data.clone()), &NullLog).unwrap();
    assert_eq!(got.lock().unwrap().as_deref(), Some(data.as_slice()));
    // Empty file.
    assert_eq!(c.fs_push(push_req("/data/local/tmp/empty", 0, false), &mut io::empty(), &NullLog).unwrap().stat.unwrap().size, 0);
    // Session continues.
    assert_eq!(c.fs_stat("/d", &NullLog).unwrap().r#type, "dir");
    drop(c);
    let (end, log) = h.join().unwrap();
    assert!(matches!(end, SessionEnd::Closed));
    // The operation log names the target path; the audit hook saw every write with its peer.
    let first: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!((first["operation"].as_str(), first["target"].as_str(), first["peer"].as_str()), (Some("fs.push"), Some("/data/local/tmp/a.bin"), Some("host")));
    assert_eq!(*audits.lock().unwrap(), vec!["fs.push host ok", "fs.push host ok", "fs.push host ok"]);
}

#[test]
fn short_or_long_streams_fail_and_refusals_come_before_data() {
    let f = fake();
    let got = f.uploaded.clone();
    let (s, _h) = spawn_server(f, PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["files.write", "files.read"]).unwrap();
    // Fewer bytes than announced.
    let e = c.fs_push(push_req("/x", 10, false), &mut Cursor::new(payload(7)), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    assert!(e.reason.contains("received 7 bytes, expected exactly 10"), "{}", e.reason);
    // More bytes than announced.
    let e = c.fs_push(push_req("/x", 3, false), &mut Cursor::new(payload(MAX_CHUNK_DATA + 1)), &NullLog).unwrap_err();
    assert!(e.reason.contains("more than"), "{}", e.reason);
    assert!(got.lock().unwrap().is_none(), "nothing was written");

    /// A source that must never be read: refusals arrive before StreamReady.
    struct Untouchable;
    impl Read for Untouchable {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("data was read although the push was refused");
        }
    }
    for (path, overwrite, code) in [("/data/adb/modules/x", true, ErrorCode::PermissionDenied), ("/f", false, ErrorCode::InvalidRequest), ("/link", true, ErrorCode::InvalidRequest)] {
        let e = c.fs_push(push_req(path, 1, overwrite), &mut Untouchable, &NullLog).unwrap_err();
        assert_eq!(e.code, code, "{path}");
        assert_eq!(e.target, path);
    }
    let mut req = push_req("/y", 1, false);
    req.mode = 0o4755;
    assert_eq!(c.fs_push(req, &mut Untouchable, &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    // Overwrite of an existing file is accepted.
    assert!(c.fs_push(push_req("/f", 2, true), &mut Cursor::new(b"ok".to_vec()), &NullLog).is_ok());
    assert_eq!(c.fs_stat("/f", &NullLog).unwrap().name, "f");
}

#[test]
fn mkdir_remove_rename_chmod_route_and_report_errors() {
    let f = fake();
    let audits = f.audits.clone();
    let (s, h) = spawn_server(f, PeerClass::Root);
    let mut c = Client::handshake(s, "SER", &["files.write"]).unwrap();

    let r = c.fs_mkdir(v1::FsMkdirRequest { path: "/new".into(), mode: 0, parents: false }, &NullLog).unwrap();
    let st = r.stat.unwrap();
    assert_eq!((st.r#type.as_str(), st.mode), ("dir", 0o755));
    assert_eq!(c.fs_mkdir(v1::FsMkdirRequest { path: "/d".into(), mode: 0, parents: false }, &NullLog).unwrap_err().reason, "already exists");
    assert!(c.fs_mkdir(v1::FsMkdirRequest { path: "/d".into(), mode: 0, parents: true }, &NullLog).is_ok());
    assert_eq!(c.fs_mkdir(v1::FsMkdirRequest { path: "/data/adb/x".into(), mode: 0, parents: true }, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);

    let e = c.fs_remove(v1::FsRemoveRequest { path: "/d".into(), recursive: false }, &NullLog).unwrap_err();
    assert!(e.reason.contains("not empty"), "{}", e.reason);
    let r = c.fs_remove(v1::FsRemoveRequest { path: "/d".into(), recursive: true }, &NullLog).unwrap();
    assert_eq!((r.removed, r.stat.is_none()), (3, true));
    assert_eq!(c.fs_remove(v1::FsRemoveRequest { path: "/gone".into(), recursive: false }, &NullLog).unwrap_err().code, ErrorCode::NotFound);

    let r = c.fs_rename(v1::FsRenameRequest { from: "/f".into(), to: "/g".into(), overwrite: false }, &NullLog).unwrap();
    assert_eq!(r.stat.unwrap().path, "/g");
    let e = c.fs_rename(v1::FsRenameRequest { from: "/f".into(), to: "/mnt/usb/f".into(), overwrite: false }, &NullLog).unwrap_err();
    assert!(e.reason.contains("different filesystems"), "{}", e.reason);
    assert_eq!(c.fs_rename(v1::FsRenameRequest { from: "/f".into(), to: "/data/adb/f".into(), overwrite: true }, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);

    assert_eq!(c.fs_chmod(v1::FsChmodRequest { path: "/f".into(), mode: 0o640 }, &NullLog).unwrap().stat.unwrap().mode_octal, "0640");
    assert!(c.fs_chmod(v1::FsChmodRequest { path: "/f".into(), mode: 0o4755 }, &NullLog).unwrap_err().reason.contains("setuid"));
    assert!(c.fs_chmod(v1::FsChmodRequest { path: "/link".into(), mode: 0o600 }, &NullLog).unwrap_err().reason.contains("symbolic link"));

    let st = c.fs_chown(v1::FsChownRequest { path: "/f".into(), uid: 1000, set_uid: true, group: "shell".into(), ..Default::default() }, &NullLog).unwrap().stat.unwrap();
    assert_eq!((st.uid, st.gid), (1000, 2000));
    assert!(c.fs_chown(v1::FsChownRequest { path: "/link".into(), uid: 0, set_uid: true, ..Default::default() }, &NullLog).unwrap_err().reason.contains("symbolic link"));
    assert!(c.fs_chown(v1::FsChownRequest { path: "/f".into(), ..Default::default() }, &NullLog).unwrap_err().reason.contains("nothing to change"));
    assert_eq!(c.fs_chown(v1::FsChownRequest { path: "/data/adb/x".into(), uid: 0, set_uid: true, ..Default::default() }, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    let e = c.call("fs.chown", Some(v1::request::Body::FsChmod(Default::default())), &NullLog).unwrap_err();
    assert_eq!(e.reason, "request body does not match the operation");

    // Wrong body for a write operation.
    let e = c.call("fs.chmod", Some(v1::request::Body::FsMkdir(Default::default())), &NullLog).unwrap_err();
    assert_eq!(e.reason, "request body does not match the operation");
    // fs.push is an upload: a plain call is refused locally.
    let e = c.call("fs.push", Some(v1::request::Body::FsPush(push_req("/x", 0, false))), &NullLog).unwrap_err();
    assert_eq!(e.reason, "upload operation: use call_upload");

    drop(c);
    let (_, log) = h.join().unwrap();
    let rename = log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).find(|v| v["operation"] == "fs.rename").unwrap();
    assert_eq!(rename["target"], "/f -> /g");
    let a = audits.lock().unwrap();
    assert!(a.contains(&"fs.mkdir root ok".to_string()));
    assert!(a.contains(&"fs.mkdir root PERMISSION_DENIED".to_string()), "refusals are audited too: {a:?}");
    assert!(a.contains(&"fs.chmod root INVALID_REQUEST".to_string()), "{a:?}");
    assert!(a.contains(&"fs.chown root ok".to_string()), "{a:?}");
    assert!(a.contains(&"fs.chown root PERMISSION_DENIED".to_string()), "{a:?}");
    assert!(a.iter().all(|l| l.starts_with("fs.")), "{a:?}");
}
