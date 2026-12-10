//! Session routing for modules (P3): modules.* rows, dynamic `mod.<package>.<op>` operations and
//! the per-module capability `mod.<package>`.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use std::sync::{Arc, Mutex};
use std::thread;

use common::pair;
use rhizome_core::capability::{Capability, CapabilitySet};
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::session::{serve, AppAccess, DeviceBackend, DeviceFacts};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

const PKG: &str = "dev.rhizome.example";

struct Backend {
    facts: DeviceFacts,
    detected: CapabilitySet,
    /// Root modules currently enabled with root (live state, may change mid-session).
    enabled: Arc<Mutex<Vec<String>>>,
    /// What an app peer was granted.
    app_grants: CapabilitySet,
    calls: Arc<Mutex<Vec<String>>>,
    /// Core capabilities switched on live (like the terminal by the daemon settings).
    live: Arc<Mutex<CapabilitySet>>,
}

impl Backend {
    fn new() -> Self {
        Self {
            facts: DeviceFacts::default(),
            detected: ["device.read", "grants.manage"].iter().map(|c| c.parse().unwrap()).collect(),
            enabled: Arc::new(Mutex::new(vec![PKG.into()])),
            app_grants: CapabilitySet::new(),
            calls: Arc::default(),
            live: Arc::default(),
        }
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
    fn modules(&self, operation: &str, _body: Option<&Body>) -> Result<v1::ModuleList, ApiError> {
        self.calls.lock().unwrap().push(operation.into());
        Ok(v1::ModuleList { modules: vec![v1::ModuleInfo { package: PKG.into(), ..Default::default() }] })
    }
    fn module_call(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        self.calls.lock().unwrap().push(req.operation.clone());
        let Some(Body::ModuleCall(c)) = &req.body else { return Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "no body")) };
        let mut out = b"echo:".to_vec();
        out.extend_from_slice(&c.payload);
        Ok(response::Result::ModuleResult(v1::ModuleResult { payload: out }))
    }
    fn dynamic_capabilities(&self) -> CapabilitySet {
        let mods: CapabilitySet = self.enabled.lock().unwrap().iter().map(|p| Capability::module(p)).collect();
        mods.union(&self.live.lock().unwrap())
    }
}

fn start(b: Backend, peer: PeerClass, requested: &[&str]) -> Result<Client<common::Duplex>, ApiError> {
    let (client, mut server) = pair();
    thread::spawn(move || serve(&mut server, &peer, &b, &NullLog));
    Client::handshake(client, "SER", requested)
}

fn call(c: &mut Client<common::Duplex>, op: &str, payload: &[u8]) -> Result<response::Result, ApiError> {
    c.call(op, Some(Body::ModuleCall(v1::ModuleCall { payload: payload.to_vec() })), &NullLog)
}

#[test]
fn host_calls_a_module_op_only_when_it_asked_for_the_module_capability() {
    let b = Backend::new();
    let calls = b.calls.clone();
    let mut c = start(b, PeerClass::Host, &["mod.dev.rhizome.example"]).unwrap();
    assert!(c.hello().capabilities.contains(&"mod.dev.rhizome.example".to_string()), "advertised while enabled");
    assert_eq!(c.hello().granted_capabilities, vec!["mod.dev.rhizome.example"]);
    match call(&mut c, "mod.dev.rhizome.example.hello", b"hi").unwrap() {
        response::Result::ModuleResult(r) => assert_eq!(r.payload, b"echo:hi"),
        other => panic!("{other:?}"),
    }
    assert_eq!(*calls.lock().unwrap(), vec!["mod.dev.rhizome.example.hello"]);

    // An empty request never grants module capabilities (dangerous).
    let mut c = start(Backend::new(), PeerClass::Host, &[]).unwrap();
    let e = call(&mut c, "mod.dev.rhizome.example.hello", b"").unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert_eq!(e.required_capability, "mod.dev.rhizome.example");
}

#[test]
fn unknown_or_disabled_modules_are_refused_before_the_backend() {
    let b = Backend::new();
    let enabled = b.enabled.clone();
    let calls = b.calls.clone();
    let mut c = start(b, PeerClass::Root, &["mod.dev.rhizome.example", "grants.manage"]).unwrap();
    // another module: never granted
    let e = call(&mut c, "mod.com.other.mod.hello", b"").unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    assert_eq!(e.required_capability, "mod.com.other.mod");
    // malformed names are not module operations at all
    assert_eq!(call(&mut c, "mod.dev.rhizome.example.Bad", b"").unwrap_err().code, ErrorCode::UnsupportedOperation);
    assert_eq!(call(&mut c, "modules.scan", b"").unwrap_err().code, ErrorCode::UnsupportedOperation, "internal helper op");
    // disabled mid-session (or signer changed): the fresh dynamic set no longer has it
    enabled.lock().unwrap().clear();
    let e = call(&mut c, "mod.dev.rhizome.example.hello", b"").unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    assert!(calls.lock().unwrap().is_empty());
    // wrong body for a module op
    enabled.lock().unwrap().push(PKG.into());
    let e = c.call("mod.dev.rhizome.example.hello", Some(Body::DeviceInfo(Default::default())), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
}

#[test]
fn modules_rows_need_grants_manage_and_app_needs_an_explicit_module_grant() {
    let b = Backend::new();
    let calls = b.calls.clone();
    let mut c = start(b, PeerClass::Root, &["grants.manage"]).unwrap();
    let r = c.call("modules.list", None, &NullLog).unwrap();
    assert!(matches!(r, response::Result::ModuleList(l) if l.modules.len() == 1));
    c.call("modules.enable", Some(Body::ModuleSetEnabled(Default::default())), &NullLog).unwrap();
    assert_eq!(*calls.lock().unwrap(), vec!["modules.list", "modules.enable"]);

    // An app granted only device.read cannot call the module...
    let mut b = Backend::new();
    b.app_grants = ["device.read"].iter().map(|c| c.parse().unwrap()).collect();
    let mut c = start(b, PeerClass::App { uid: 10234 }, &["device.read", "mod.dev.rhizome.example"]).unwrap();
    assert_eq!(c.hello().granted_capabilities, vec!["device.read"]);
    assert_eq!(call(&mut c, "mod.dev.rhizome.example.hello", b"").unwrap_err().code, ErrorCode::PermissionDenied);
    assert_eq!(c.call("modules.list", None, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    // ...but one the user granted mod.<package> can.
    let mut b = Backend::new();
    b.app_grants = ["mod.dev.rhizome.example"].iter().map(|c| c.parse().unwrap()).collect();
    let mut c = start(b, PeerClass::App { uid: 10234 }, &["mod.dev.rhizome.example"]).unwrap();
    assert!(call(&mut c, "mod.dev.rhizome.example.hello", b"x").is_ok());
}

#[test]
fn describe_lists_enabled_module_capabilities() {
    let mut c = start(Backend::new(), PeerClass::Host, &["mod.dev.rhizome.example"]).unwrap();
    let l = c.describe(&NullLog).unwrap();
    let m = l.capabilities.iter().find(|x| x.name == "mod.dev.rhizome.example").expect("listed while enabled");
    assert!(m.detected && m.dangerous && m.granted);
}

#[test]
fn a_core_capability_switched_on_live_is_offered_described_and_checked_fresh() {
    let b = Backend::new();
    let live = b.live.clone();
    // Off: not offered, described as not detected, refused as unavailable.
    let mut c = start(b, PeerClass::Root, &["network"]).unwrap();
    assert!(!c.hello().granted_capabilities.contains(&"network".to_string()));
    let described = |c: &mut Client<common::Duplex>| match c.call("capabilities.describe", None, &NullLog).unwrap() {
        response::Result::CapabilityList(l) => l.capabilities.iter().find(|x| x.name == "network").unwrap().detected,
        other => panic!("{other:?}"),
    };
    assert!(!described(&mut c));
    assert_eq!(c.call("diag.network", Some(Body::Diag(Default::default())), &NullLog).unwrap_err().code, ErrorCode::CapabilityUnavailable);
    // Switched on: the same session sees it described; a new session is granted it and the
    // request reaches the backend (which has no diagnostics here).
    live.lock().unwrap().insert(Capability::Network);
    assert!(described(&mut c));
    let b2 = Backend { live: live.clone(), ..Backend::new() };
    let mut c2 = start(b2, PeerClass::Root, &["network"]).unwrap();
    assert!(c2.hello().granted_capabilities.contains(&"network".to_string()));
    assert_eq!(c2.call("diag.network", Some(Body::Diag(Default::default())), &NullLog).unwrap_err().code, ErrorCode::UnsupportedOperation);
    // Switched off again: refused at once in the open session.
    *live.lock().unwrap() = CapabilitySet::new();
    assert_eq!(c2.call("diag.network", Some(Body::Diag(Default::default())), &NullLog).unwrap_err().code, ErrorCode::CapabilityUnavailable);
}
