//! Session routing for diagnostics (M5): diag.* rows reach `DeviceBackend::diag` with the peer
//! class, `diag.network` needs `network`, `diag.sources.set` needs `grants.manage`.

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
    app_class: &'static str,
    /// "operation peer_class" per diag call.
    calls: Arc<Mutex<Vec<String>>>,
}

impl Backend {
    fn new(detected: &[&str]) -> Self {
        Self { facts: DeviceFacts::default(), detected: set(detected), app_grants: CapabilitySet::new(), app_class: "app", calls: Arc::default() }
    }
}

fn set(names: &[&str]) -> CapabilitySet {
    names.iter().map(|c| c.parse().unwrap()).collect()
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
        Ok(AppAccess { allowed: self.app_grants.clone(), class: self.app_class })
    }
    fn diag(&self, req: &v1::Request, peer_class: &str) -> Result<response::Result, ApiError> {
        self.calls.lock().unwrap().push(format!("{} {peer_class}", req.operation));
        let meta = Some(v1::DiagMeta { source: "fake".into(), attempts: vec![v1::DiagAttempt { source: "fake".into(), error: String::new() }], elapsed_ms: 1 });
        Ok(match req.operation.as_str() {
            "diag.battery" => response::Result::DiagBattery(v1::BatteryInfo { meta, level_percent: 80, ..Default::default() }),
            "diag.network" => response::Result::DiagNetwork(v1::NetworkInfo { meta, ..Default::default() }),
            "diag.sources" | "diag.sources.set" => response::Result::DiagSources(v1::SourceList::default()),
            _ => return Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "fake")),
        })
    }
}

fn start(b: Backend, peer: PeerClass, requested: &[&str]) -> Result<Client<common::Duplex>, ApiError> {
    let (client, mut server) = pair();
    thread::spawn(move || serve(&mut server, &peer, &b, &NullLog));
    Client::handshake(client, "SER", requested)
}

fn diag_body() -> Option<Body> {
    Some(Body::Diag(v1::DiagRequest::default()))
}

#[test]
fn diag_topics_reach_the_backend_with_the_peer_class() {
    let b = Backend::new(&["device.read", "network"]);
    let calls = b.calls.clone();
    let mut c = start(b, PeerClass::Host, &["device.read"]).unwrap();
    match c.call("diag.battery", diag_body(), &NullLog).unwrap() {
        response::Result::DiagBattery(i) => {
            assert_eq!(i.level_percent, 80);
            assert_eq!(i.meta.unwrap().source, "fake");
        }
        other => panic!("{other:?}"),
    }
    // No body is accepted too (older/simple clients).
    assert!(matches!(c.call("diag.sources", None, &NullLog).unwrap(), response::Result::DiagSources(_)));
    assert_eq!(*calls.lock().unwrap(), vec!["diag.battery host", "diag.sources host"]);
}

#[test]
fn diag_network_needs_the_network_capability() {
    // Detected but not granted: device.read alone does not reach diag.network.
    let mut c = start(Backend::new(&["device.read", "network"]), PeerClass::Host, &["device.read"]).unwrap();
    let e = c.call("diag.network", diag_body(), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert_eq!(e.required_capability, "network");

    // Not detected at all.
    let mut c = start(Backend::new(&["device.read"]), PeerClass::Host, &["device.read", "network"]).unwrap();
    let e = c.call("diag.network", diag_body(), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);

    // Granted.
    let mut c = start(Backend::new(&["device.read", "network"]), PeerClass::Host, &["device.read", "network"]).unwrap();
    assert!(matches!(c.call("diag.network", diag_body(), &NullLog).unwrap(), response::Result::DiagNetwork(_)));
}

#[test]
fn sources_set_needs_grants_manage_and_its_own_body() {
    let mut c = start(Backend::new(&["device.read", "grants.manage"]), PeerClass::Host, &["device.read"]).unwrap();
    let body = Some(Body::DiagSourcesSet(v1::DiagSourcesSetRequest { topic: "battery".into(), chain: vec!["sysfs".into()] }));
    assert_eq!(c.call("diag.sources.set", body.clone(), &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);

    let mut c = start(Backend::new(&["device.read", "grants.manage"]), PeerClass::Host, &["device.read", "grants.manage"]).unwrap();
    assert!(matches!(c.call("diag.sources.set", body, &NullLog).unwrap(), response::Result::DiagSources(_)));
    assert_eq!(c.call("diag.sources.set", None, &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    assert_eq!(c.call("diag.sources.set", diag_body(), &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    // A topic op refuses the sources.set body.
    let wrong = Some(Body::DiagSourcesSet(v1::DiagSourcesSetRequest::default()));
    assert_eq!(c.call("diag.battery", wrong, &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
}

#[test]
fn app_and_manager_peers_are_told_apart() {
    let mut b = Backend::new(&["device.read"]);
    b.app_grants = set(&["device.read"]);
    let calls = b.calls.clone();
    let mut c = start(b, PeerClass::App { uid: 10_123 }, &["device.read"]).unwrap();
    c.call("diag.battery", diag_body(), &NullLog).unwrap();

    let mut b = Backend::new(&["device.read"]);
    b.app_grants = set(&["device.read"]);
    b.app_class = "manager";
    let calls2 = b.calls.clone();
    let mut c = start(b, PeerClass::App { uid: 10_124 }, &["device.read"]).unwrap();
    c.call("diag.battery", diag_body(), &NullLog).unwrap();

    assert_eq!(*calls.lock().unwrap(), vec!["diag.battery app"]);
    assert_eq!(*calls2.lock().unwrap(), vec!["diag.battery manager"]);
}

#[test]
fn backends_without_diagnostics_answer_unsupported() {
    let mut c = start(Backend::new(&["device.read"]), PeerClass::Host, &["device.read"]).unwrap();
    // The fake backend serves only battery/network/sources; everything else falls to its error.
    assert_eq!(c.call("diag.display", diag_body(), &NullLog).unwrap_err().code, ErrorCode::UnsupportedOperation);
}
