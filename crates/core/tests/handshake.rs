//! End-to-end: host Client <-> daemon session over in-memory pipes.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::thread;

use rhizome_core::capability::CapabilitySet;
use rhizome_core::client::Client;
use rhizome_core::oplog::{JsonLinesLog, NullLog};
use rhizome_core::peer::PeerClass;
use rhizome_core::session::{serve, AppAccess, DeviceBackend, DeviceFacts, SessionEnd};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, frame, Frame};
use rhizome_protocol::{read_frame, write_frame};

struct Duplex {
    r: PipeReader,
    w: PipeWriter,
}
impl Read for Duplex {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.r.read(b)
    }
}
impl Write for Duplex {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.w.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

fn pair() -> (Duplex, Duplex) {
    let (r1, w1) = io::pipe().unwrap();
    let (r2, w2) = io::pipe().unwrap();
    (Duplex { r: r1, w: w2 }, Duplex { r: r2, w: w1 })
}

struct Fake {
    facts: DeviceFacts,
    detected: CapabilitySet,
    grants: CapabilitySet,
}

impl Fake {
    fn new(caps: &[&str]) -> Self {
        Self {
            facts: DeviceFacts {
                android_api: 36,
                android_release: "16".into(),
                model: "Pixel 8 Pro".into(),
                architecture: "arm64-v8a".into(),
                root: true,
                root_provider: v1::RootProvider::Kernelsu,
                root_provider_variant: "KernelSU Next 3.4.2".into(),
                selinux: v1::SelinuxMode::Enforcing,
                verified_boot: "green".into(),
            },
            detected: caps.iter().map(|c| c.parse().unwrap()).collect(),
            grants: CapabilitySet::new(),
        }
    }
}

impl DeviceBackend for Fake {
    fn backend_name(&self) -> &str {
        "kernelsu"
    }
    fn facts(&self) -> &DeviceFacts {
        &self.facts
    }
    fn detected(&self) -> &CapabilitySet {
        &self.detected
    }
    fn app_access(&self, uid: u32, _requested: &CapabilitySet, _client: &str) -> Result<AppAccess, ApiError> {
        if self.grants.is_empty() {
            return Err(ApiError::new(ErrorCode::PermissionDenied, "handshake", "not granted").target(format!("uid {uid}")));
        }
        let class = if self.grants.contains(&"grants.manage".parse().unwrap()) { "manager" } else { "app" };
        Ok(AppAccess { allowed: self.grants.clone(), class })
    }
    fn grants(&self, operation: &str, body: Option<&v1::request::Body>) -> Result<v1::GrantList, ApiError> {
        match (operation, body) {
            ("grants.list", _) => Ok(v1::GrantList::default()),
            ("grants.set", Some(v1::request::Body::GrantSet(r))) => Ok(v1::GrantList {
                grants: vec![v1::Grant { package: r.package.clone(), capabilities: r.capabilities.clone(), ..Default::default() }],
                pending: vec![],
            }),
            _ => Err(ApiError::new(ErrorCode::InvalidRequest, operation, "fake")),
        }
    }
    fn capability_reason(&self, cap: &rhizome_core::Capability) -> String {
        format!("fake: no {cap} here")
    }
    fn device_info(&self) -> Result<v1::DeviceInfo, ApiError> {
        Ok(v1::DeviceInfo { model: "Pixel 8 Pro".into(), android_release: "16".into(), android_api: 36, ..Default::default() })
    }
}

fn spawn_server(backend: Fake, peer: PeerClass) -> (Duplex, thread::JoinHandle<(SessionEnd, String)>) {
    let (client_end, mut server_end) = pair();
    let h = thread::spawn(move || {
        let log = JsonLinesLog::new(Vec::new());
        let end = serve(&mut server_end, &peer, &backend, &log);
        (end, String::from_utf8(log.into_inner()).unwrap())
    });
    (client_end, h)
}

#[test]
fn host_handshake_and_device_info() {
    let (s, h) = spawn_server(Fake::new(&["device.read", "packages.read", "packages.manage"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER1", &[]).unwrap();
    let hello = c.hello().clone();
    assert_eq!(hello.protocol_version, 1);
    assert_eq!(hello.daemon_name, "Rhizome");
    assert_eq!(hello.android_api, 36);
    assert_eq!(hello.android_release, "16");
    assert_eq!(hello.peer_class, "host");
    assert_eq!(hello.root_provider(), v1::RootProvider::Kernelsu);
    assert_eq!(hello.capabilities, vec!["device.read", "packages.read", "packages.manage"]);
    // empty request => dangerous packages.manage not granted implicitly
    assert_eq!(hello.granted_capabilities, vec!["device.read", "packages.read"]);

    let info = c.device_info(&NullLog).unwrap();
    assert_eq!(info.model, "Pixel 8 Pro");
    drop(c);
    let (end, log) = h.join().unwrap();
    assert!(matches!(end, SessionEnd::Closed));
    let rec: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(rec["operation"], "device.info");
    assert_eq!(rec["device"], "SER1");
    assert_eq!(rec["result"], "ok");
    assert_eq!(rec["peer"], "host");
    assert_eq!(rec["request_id"].as_str().unwrap().len(), 16);
}

#[test]
fn ungranted_app_is_rejected_at_handshake() {
    let (s, h) = spawn_server(Fake::new(&["device.read"]), PeerClass::App { uid: 10123 });
    let e = Client::handshake(s, "SER", &[]).err().unwrap();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert_eq!(e.target, "uid 10123");
    assert!(matches!(h.join().unwrap().0, SessionEnd::Rejected(_)));
}

#[test]
fn granted_app_gets_only_granted_caps() {
    let mut f = Fake::new(&["device.read", "packages.read"]);
    f.grants = ["device.read"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10123 });
    let c = Client::handshake(s, "SER", &["device.read", "packages.read"]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read"]);
    assert_eq!(c.hello().peer_class, "app");
}

#[test]
fn operation_without_granted_capability_is_permission_denied() {
    // Client asks only for packages.read, then calls device.info.
    let (s, _h) = spawn_server(Fake::new(&["device.read", "packages.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["packages.read"]).unwrap();
    let e = c.device_info(&NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert_eq!(e.required_capability, "device.read");
    assert_eq!(e.backend, "kernelsu");
}

#[test]
fn undetected_capability_is_capability_unavailable() {
    let (s, _h) = spawn_server(Fake::new(&["packages.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.device_info(&NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
}

#[test]
fn unknown_operation_is_unsupported() {
    let (s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Root);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.call("shell.exec", None, &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::UnsupportedOperation);
}

#[test]
fn protocol_version_mismatch_is_reported() {
    let (mut s, h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let hello = v1::Hello { protocol_version: 99, ..Default::default() };
    write_frame(&mut s, &Frame { kind: Some(frame::Kind::Hello(hello)) }).unwrap();
    match read_frame(&mut s).unwrap().kind {
        Some(frame::Kind::Error(e)) => assert_eq!(e.code(), v1::ErrorCode::ProtocolVersionMismatch),
        other => panic!("expected error frame, got {other:?}"),
    }
    assert!(matches!(h.join().unwrap().0, SessionEnd::Rejected(_)));
}

#[test]
fn non_hello_first_frame_is_rejected() {
    let (mut s, h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    write_frame(&mut s, &Frame { kind: Some(frame::Kind::Request(v1::Request::default())) }).unwrap();
    match read_frame(&mut s).unwrap().kind {
        Some(frame::Kind::Error(e)) => assert_eq!(e.code(), v1::ErrorCode::InvalidRequest),
        other => panic!("expected error frame, got {other:?}"),
    }
    assert!(matches!(h.join().unwrap().0, SessionEnd::Rejected(_)));
}

#[test]
fn shell_peer_is_limited_to_device_read() {
    let (s, _h) = spawn_server(Fake::new(&["device.read", "packages.read", "files.read"]), PeerClass::Shell);
    let c = Client::handshake(s, "SER", &[]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read"]);
}

#[test]
fn host_can_manage_grants_when_requested_explicitly() {
    let (s, _h) = spawn_server(Fake::new(&["device.read", "grants.manage"]), PeerClass::Host);
    // grants.manage is dangerous: not granted by an empty request
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read"]);
    let e = c.grants("grants.list", v1::request::Body::GrantsList(v1::GrantsListRequest {}), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);

    let (s, _h) = spawn_server(Fake::new(&["device.read", "grants.manage"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["grants.manage"]).unwrap();
    let body = v1::request::Body::GrantSet(v1::GrantSetRequest { package: "com.x".into(), capabilities: vec!["device.read".into()] });
    let l = c.grants("grants.set", body, &NullLog).unwrap();
    assert_eq!(l.grants[0].package, "com.x");
}

#[test]
fn ordinary_app_cannot_manage_grants_but_manager_can() {
    let mut f = Fake::new(&["device.read", "grants.manage"]);
    f.grants = ["device.read"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10123 });
    let c = Client::handshake(s, "SER", &["device.read", "grants.manage"]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read"]);

    let mut f = Fake::new(&["device.read", "grants.manage"]);
    f.grants = ["device.read", "grants.manage"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10300 });
    let mut c = Client::handshake(s, "SER", &["device.read", "grants.manage"]).unwrap();
    assert_eq!(c.hello().peer_class, "manager");
    assert!(c.grants("grants.list", v1::request::Body::GrantsList(v1::GrantsListRequest {}), &NullLog).is_ok());
}

fn find<'a>(l: &'a v1::CapabilityList, name: &str) -> &'a v1::CapabilityInfo {
    l.capabilities.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("{name} not listed"))
}

#[test]
fn describe_needs_no_requested_capability_and_lists_every_core_capability() {
    let (s, h) = spawn_server(Fake::new(&["device.read", "packages.read", "packages.manage"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let l = c.describe(&NullLog).unwrap();
    let names: Vec<&str> = l.capabilities.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), 12);
    assert_eq!(names[0], "device.read");
    assert!(names.contains(&"grants.manage") && names.contains(&"kernel.interface"));

    let d = find(&l, "device.read");
    assert!(d.detected && d.granted && !d.dangerous);
    assert_eq!(d.reason, "");
    assert_eq!(d.tier, "standard");
    assert_eq!(d.backend, "kernelsu");
    assert_eq!(d.operations, vec!["device.info"]);

    // Detected but dangerous: not granted by an empty request.
    let m = find(&l, "packages.manage");
    assert!(m.detected && !m.granted && m.dangerous);
    assert!(m.operations.contains(&"apps.install".to_string()));

    // Undetected: reason comes from the backend.
    let f = find(&l, "files.read");
    assert!(!f.detected && !f.granted);
    assert_eq!(f.reason, "fake: no files.read here");
    assert!(f.operations.is_empty());
    assert_eq!(find(&l, "process.control").operations, vec!["apps.stop", "process.signal"]);

    drop(c);
    let (_, log) = h.join().unwrap();
    let rec: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(rec["operation"], "capabilities.describe");
    assert_eq!(rec["result"], "ok");
}

#[test]
fn describe_reports_what_this_session_was_granted() {
    let (s, _h) = spawn_server(Fake::new(&["device.read", "packages.read", "packages.manage"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &["packages.manage"]).unwrap();
    let l = c.describe(&NullLog).unwrap();
    assert!(find(&l, "packages.manage").granted);
    assert!(!find(&l, "device.read").granted); // explicit request: only what was named
    assert!(find(&l, "device.read").detected);

    // An app granted only device.read may still describe.
    let mut f = Fake::new(&["device.read", "process.read"]);
    f.grants = ["device.read"].iter().map(|c| c.parse().unwrap()).collect();
    let (s, _h) = spawn_server(f, PeerClass::App { uid: 10123 });
    let mut c = Client::handshake(s, "SER", &["device.read"]).unwrap();
    let l = c.describe(&NullLog).unwrap();
    assert!(find(&l, "device.read").granted);
    let p = find(&l, "process.read");
    assert!(p.detected && !p.granted);
}

#[test]
fn body_mismatch_and_missing_request_id_keep_their_errors() {
    let (s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.call("device.info", Some(v1::request::Body::ProcessList(v1::ProcessListRequest {})), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    assert_eq!(e.reason, "request body does not match the operation");
    assert_eq!(e.operation, "device.info");
    let e = c.call("capabilities.describe", Some(v1::request::Body::DeviceInfo(v1::DeviceInfoRequest {})), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    // No body is still accepted for device.info and describe.
    assert!(matches!(c.call("device.info", None, &NullLog).unwrap(), v1::response::Result::DeviceInfo(_)));
    assert!(matches!(c.call("capabilities.describe", None, &NullLog).unwrap(), v1::response::Result::CapabilityList(_)));

    // Capability checks come before body checks (as before the registry).
    let e = c.call("process.list", Some(v1::request::Body::DeviceInfo(v1::DeviceInfoRequest {})), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    assert_eq!(e.required_capability, "process.read");
    assert_eq!(e.reason, "capability not available on this device");

    let (mut s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let hello = v1::Hello { protocol_version: 1, ..Default::default() };
    write_frame(&mut s, &Frame { kind: Some(frame::Kind::Hello(hello)) }).unwrap();
    assert!(matches!(read_frame(&mut s).unwrap().kind, Some(frame::Kind::HelloResponse(_))));
    let req = v1::Request { operation: "device.info".into(), ..Default::default() };
    write_frame(&mut s, &Frame { kind: Some(frame::Kind::Request(req)) }).unwrap();
    match read_frame(&mut s).unwrap().kind {
        Some(frame::Kind::Response(v1::Response { result: Some(v1::response::Result::Error(e)), .. })) => {
            assert_eq!(e.code(), v1::ErrorCode::InvalidRequest);
            assert_eq!(e.reason, "request_id is required");
        }
        other => panic!("expected error response, got {other:?}"),
    }
}

#[test]
fn unknown_operation_reason_is_unchanged() {
    let (s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.call("shell.exec", None, &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::UnsupportedOperation);
    assert_eq!(e.reason, "this daemon does not implement the operation");
    assert_eq!(e.operation, "shell.exec");
}
