//! Session routing for boot & rescue (docs/RESCUE.md): boot.report / rescue.status under the
//! non-dangerous boot.read, the rescue changes under the dangerous `rescue`, audit of changes.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use std::sync::{Arc, Mutex};
use std::thread;

use common::pair;
use rhizome_core::capability::CapabilitySet;
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::session::{serve, AppAccess, DeviceBackend, DeviceFacts};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

struct Backend {
    facts: DeviceFacts,
    detected: CapabilitySet,
    app_grants: CapabilitySet,
    /// "operation peer_class" per backend call.
    calls: Arc<Mutex<Vec<String>>>,
    audits: Arc<Mutex<Vec<String>>>,
}

fn caps(names: &[&str]) -> CapabilitySet {
    names.iter().map(|c| c.parse().unwrap()).collect()
}

impl Backend {
    fn new(detected: &[&str]) -> Self {
        Self { facts: DeviceFacts::default(), detected: caps(detected), app_grants: CapabilitySet::new(), calls: Arc::default(), audits: Arc::default() }
    }
}

impl DeviceBackend for Backend {
    fn backend_name(&self) -> &str {
        "kernelsu"
    }
    fn facts(&self) -> &DeviceFacts {
        &self.facts
    }
    fn detected(&self) -> &CapabilitySet {
        &self.detected
    }
    fn device_info(&self) -> Result<v1::DeviceInfo, ApiError> {
        Ok(v1::DeviceInfo::default())
    }
    fn app_access(&self, _uid: u32, _requested: &CapabilitySet, _client: &str) -> Result<AppAccess, ApiError> {
        Ok(AppAccess { allowed: self.app_grants.clone(), class: "app" })
    }
    fn boot(&self, req: &v1::Request, peer_class: &str) -> Result<response::Result, ApiError> {
        self.calls.lock().unwrap().push(format!("{} {peer_class}", req.operation));
        let kmsg = matches!(&req.body, Some(Body::BootReport(r)) if r.include_kmsg) && peer_class != "app";
        Ok(response::Result::BootReport(v1::BootReport { kmsg: if kmsg { vec![v1::BootLog { name: "console-ramoops-0".into(), ..Default::default() }] } else { vec![] }, ..Default::default() }))
    }
    fn rescue(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        self.calls.lock().unwrap().push(req.operation.clone());
        Ok(match req.operation.as_str() {
            "rescue.status" => response::Result::RescueStatus(v1::RescueStatus { killswitch: true, ..Default::default() }),
            op => response::Result::RescueResult(v1::RescueResult { operation: op.into(), ..Default::default() }),
        })
    }
    fn audit(&self, peer: &PeerClass, req: &v1::Request, outcome: &str) {
        self.audits.lock().unwrap().push(format!("{} {} {outcome}", req.operation, peer.as_str()));
    }
}

fn start(b: Backend, peer: PeerClass, requested: &[&str]) -> Result<Client<common::Duplex>, ApiError> {
    let (client, mut server) = pair();
    thread::spawn(move || serve(&mut server, &peer, &b, &NullLog));
    Client::handshake(client, "SER", requested)
}

const ALL: &[&str] = &["device.read", "boot.read", "rescue"];

fn disable(scope: &str) -> Option<Body> {
    Some(Body::RescueDisable(v1::RescueDisableRequest { scope: scope.into() }))
}

#[test]
fn reads_need_only_boot_read_and_go_to_their_routes() {
    let b = Backend::new(ALL);
    let calls = b.calls.clone();
    // empty request: non-dangerous only
    let mut c = start(b, PeerClass::Host, &[]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read", "boot.read"]);
    let r = c.call("boot.report", Some(Body::BootReport(v1::BootReportRequest { include_kmsg: true, ..Default::default() })), &NullLog).unwrap();
    assert!(matches!(r, response::Result::BootReport(b) if b.kmsg.len() == 1));
    assert!(matches!(c.call("boot.report", None, &NullLog).unwrap(), response::Result::BootReport(_)), "no body = defaults");
    assert!(matches!(c.call("rescue.status", None, &NullLog).unwrap(), response::Result::RescueStatus(s) if s.killswitch));
    assert_eq!(*calls.lock().unwrap(), vec!["boot.report host", "boot.report host", "rescue.status"]);
}

#[test]
fn changes_need_the_named_rescue_capability_and_are_audited() {
    let b = Backend::new(ALL);
    let (calls, audits) = (b.calls.clone(), b.audits.clone());
    let mut c = start(b, PeerClass::Host, &[]).unwrap();
    let e = c.call("rescue.disable_modules", disable("provider"), &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "rescue"));
    assert!(calls.lock().unwrap().is_empty(), "refused before the backend");

    let b = Backend::new(ALL);
    let (calls, audits2) = (b.calls.clone(), b.audits.clone());
    let mut c = start(b, PeerClass::Root, &["rescue", "boot.read"]).unwrap();
    for (op, body) in [
        ("rescue.disable_modules", disable("rhizome")),
        ("rescue.restore", Some(Body::RescueRestore(Default::default()))),
        ("rescue.killswitch", Some(Body::RescueKillswitch(v1::RescueKillswitchRequest { on: true }))),
    ] {
        assert!(matches!(c.call(op, body, &NullLog).unwrap(), response::Result::RescueResult(r) if r.operation == op), "{op}");
    }
    // a change without its body is refused (no defaults for a change)
    assert_eq!(c.call("rescue.restore", None, &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    assert_eq!(*calls.lock().unwrap(), vec!["rescue.disable_modules", "rescue.restore", "rescue.killswitch"]);
    drop(c);
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(audits.lock().unwrap().len(), 1, "the refused attempt is audited too");
    assert_eq!(
        *audits2.lock().unwrap(),
        vec!["rescue.disable_modules root ok", "rescue.restore root ok", "rescue.killswitch root ok", "rescue.restore root INVALID_REQUEST"]
    );
}

#[test]
fn undetected_rescue_and_peer_limits() {
    // rescue not detected (no root / no state dir)
    let mut c = start(Backend::new(&["device.read", "boot.read"]), PeerClass::Host, &["rescue"]).unwrap();
    let e = c.call("rescue.killswitch", Some(Body::RescueKillswitch(Default::default())), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);

    // shell peers get device.read only
    let mut c = start(Backend::new(ALL), PeerClass::Shell, &["boot.read", "rescue"]).unwrap();
    assert_eq!(c.call("boot.report", None, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);

    // an app with a boot.read grant reads, without the kernel log, and never gets rescue
    let mut b = Backend::new(ALL);
    b.app_grants = caps(&["boot.read"]);
    let calls = b.calls.clone();
    let mut c = start(b, PeerClass::App { uid: 10234 }, &["boot.read", "rescue"]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["boot.read"]);
    let r = c.call("boot.report", Some(Body::BootReport(v1::BootReportRequest { include_kmsg: true, ..Default::default() })), &NullLog).unwrap();
    assert!(matches!(r, response::Result::BootReport(b) if b.kmsg.is_empty()));
    assert_eq!(calls.lock().unwrap()[0], "boot.report app");
    assert_eq!(c.call("rescue.disable_modules", disable("provider"), &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    assert!(!"rescue".parse::<rhizome_core::Capability>().unwrap().is_app_grantable());
}
