//! Daemon-side session: handshake, capability negotiation, request dispatch.
//!
//! Transport-agnostic (any `Read + Write`), so the same code serves the UNIX socket,
//! `--stdio`, and in-memory tests. Device facts come from a [`DeviceBackend`],
//! implemented by the real daemon on Android and by fakes in tests.

use std::io::{Read, Write};
use std::time::Instant;

use rhizome_protocol::v1::{self, frame, request, response, Frame};
use rhizome_protocol::{read_frame, write_frame, FrameError, PROTOCOL_VERSION};

use crate::capability::{negotiate, Capability, CapabilitySet};
use crate::error::{ApiError, ErrorCode};
use crate::oplog::{OperationLog, OperationRecord};
use crate::peer::{allowed_capabilities, PeerClass};
use crate::registry::{self, Route};
use crate::{DAEMON_NAME, VERSION};

/// Facts reported in the handshake. Gathered once per daemon start.
#[derive(Debug, Clone, Default)]
pub struct DeviceFacts {
    pub android_api: u32,
    pub android_release: String,
    pub model: String,
    pub architecture: String,
    pub root: bool,
    pub root_provider: v1::RootProvider,
    pub root_provider_variant: String,
    pub selinux: v1::SelinuxMode,
    pub verified_boot: String,
}

/// Outcome of authorizing an app peer (see [`DeviceBackend::app_access`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAccess {
    /// Capabilities this app may use in this session (before negotiation with the request).
    pub allowed: CapabilitySet,
    /// Peer class reported in the handshake: "app", or "manager" for the manager app.
    pub class: &'static str,
}

pub trait DeviceBackend {
    /// Name of the backend for error reports, e.g. "kernelsu".
    fn backend_name(&self) -> &str;
    fn facts(&self) -> &DeviceFacts;
    /// Capabilities detected at runtime on this device.
    fn detected(&self) -> &CapabilitySet;
    /// Decides what an app uid may do. May block while the user is asked (manager prompt).
    /// `requested` is what the client named in Hello; `client_name` is informational.
    fn app_access(&self, uid: u32, _requested: &CapabilitySet, _client_name: &str) -> Result<AppAccess, ApiError> {
        Err(ApiError::new(ErrorCode::PermissionDenied, "handshake", "this client has not been granted access to the daemon")
            .target(format!("uid {uid}"))
            .backend(self.backend_name()))
    }
    fn device_info(&self) -> Result<v1::DeviceInfo, ApiError>;
    /// apps.* operations (forwarded to the framework helper). Called after capability checks.
    fn packages(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no package backend"))
    }
    /// process.* operations. Called after capability checks.
    fn processes(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no process backend"))
    }
    /// grants.* operations. `body` is the request body (one of the Grant* requests).
    fn grants(&self, operation: &str, _body: Option<&request::Body>) -> Result<v1::GrantList, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, operation, "this daemon has no grant store"))
    }
    /// Why `cap` is not detected (for `capabilities.describe`). Only asked for undetected ones.
    fn capability_reason(&self, _cap: &Capability) -> String {
        "not implemented by this daemon".into()
    }
    /// What serves `cap`, e.g. "procfs". Defaults to [`DeviceBackend::backend_name`].
    fn capability_backend(&self, _cap: &Capability) -> String {
        self.backend_name().into()
    }
}

/// Operation name -> capability it requires (a registry lookup). `None` for operations that
/// need no capability and for unknown operations; use [`registry::lookup`] to tell them apart.
pub fn required_capability(operation: &str) -> Option<Capability> {
    registry::lookup(operation).and_then(|o| o.capability.clone())
}

fn send_err<S: Write>(s: &mut S, e: ApiError) -> Result<(), FrameError> {
    write_frame(s, &Frame { kind: Some(frame::Kind::Error(e.into())) })
}

#[derive(Debug)]
pub enum SessionEnd {
    /// Peer closed the stream normally.
    Closed,
    /// Handshake was refused (error already sent to the peer).
    Rejected(ApiError),
    Transport(FrameError),
}

/// Runs one session to completion.
pub fn serve<S, B>(stream: &mut S, peer: &PeerClass, backend: &B, log: &dyn OperationLog) -> SessionEnd
where
    S: Read + Write,
    B: DeviceBackend + ?Sized,
{
    // ---- handshake
    let hello = match read_frame(stream) {
        Ok(Frame { kind: Some(frame::Kind::Hello(h)) }) => h,
        Ok(_) => {
            let e = ApiError::new(ErrorCode::InvalidRequest, "handshake", "first frame must be Hello");
            let _ = send_err(stream, e.clone());
            return SessionEnd::Rejected(e);
        }
        Err(FrameError::Closed) => return SessionEnd::Closed,
        Err(e) => return SessionEnd::Transport(e),
    };

    if hello.protocol_version != PROTOCOL_VERSION {
        let e = ApiError::new(
            ErrorCode::ProtocolVersionMismatch,
            "handshake",
            format!("daemon speaks protocol {PROTOCOL_VERSION}, client sent {}", hello.protocol_version),
        );
        let _ = send_err(stream, e.clone());
        return SessionEnd::Rejected(e);
    }

    let detected = backend.detected();
    // Unknown requested names are ignored: a newer client may know more capabilities.
    let (requested, _unknown) = CapabilitySet::parse_lenient(&hello.requested_capabilities);
    let (grants, class_name) = match peer {
        PeerClass::App { uid } => match backend.app_access(*uid, &requested, &hello.client_name) {
            Ok(a) => (a.allowed, a.class),
            Err(e) => {
                let _ = send_err(stream, e.clone());
                return SessionEnd::Rejected(e);
            }
        },
        other => (CapabilitySet::new(), other.as_str()),
    };
    let allowed = allowed_capabilities(peer, detected, &grants);
    if allowed.is_empty() {
        let e = ApiError::new(ErrorCode::PermissionDenied, "handshake", "this client has not been granted access to the daemon")
            .target(match peer {
                PeerClass::App { uid } => format!("uid {uid}"),
                other => other.as_str().to_string(),
            })
            .backend(backend.backend_name());
        let _ = send_err(stream, e.clone());
        return SessionEnd::Rejected(e);
    }
    let granted = negotiate(detected, &allowed, &requested);

    let f = backend.facts();
    let resp = v1::HelloResponse {
        protocol_version: PROTOCOL_VERSION,
        daemon_name: DAEMON_NAME.into(),
        daemon_version: VERSION.into(),
        android_api: f.android_api,
        architecture: f.architecture.clone(),
        root: f.root,
        root_provider: f.root_provider as i32,
        root_provider_variant: f.root_provider_variant.clone(),
        selinux: f.selinux as i32,
        verified_boot: f.verified_boot.clone(),
        capabilities: detected.to_strings(),
        granted_capabilities: granted.to_strings(),
        peer_class: class_name.into(),
        android_release: f.android_release.clone(),
        model: f.model.clone(),
    };
    if let Err(e) = write_frame(stream, &Frame { kind: Some(frame::Kind::HelloResponse(resp)) }) {
        return SessionEnd::Transport(e);
    }

    // ---- request loop
    loop {
        let req = match read_frame(stream) {
            Ok(Frame { kind: Some(frame::Kind::Request(r)) }) => r,
            Ok(_) => {
                let e = ApiError::new(ErrorCode::InvalidRequest, "session", "expected a Request frame");
                let _ = send_err(stream, e.clone());
                return SessionEnd::Rejected(e);
            }
            Err(FrameError::Closed) => return SessionEnd::Closed,
            Err(e) => return SessionEnd::Transport(e),
        };
        let start = Instant::now();
        let result = handle(&req, &granted, backend);
        let outcome = match &result {
            response::Result::Error(e) => ApiError::from(e.clone()).code.as_str().to_string(),
            _ => "ok".to_string(),
        };
        log.record(&OperationRecord::now(&req.request_id, &req.device, &req.operation, start.elapsed(), &outcome, class_name));
        let resp = v1::Response { request_id: req.request_id, result: Some(result) };
        if let Err(e) = write_frame(stream, &Frame { kind: Some(frame::Kind::Response(resp)) }) {
            return SessionEnd::Transport(e);
        }
    }
}

fn handle<B: DeviceBackend + ?Sized>(req: &v1::Request, granted: &CapabilitySet, backend: &B) -> response::Result {
    let op = req.operation.as_str();
    if req.request_id.is_empty() {
        return response::Result::Error(ApiError::new(ErrorCode::InvalidRequest, op, "request_id is required").into());
    }
    let Some(spec) = registry::lookup(op) else {
        return response::Result::Error(ApiError::new(ErrorCode::UnsupportedOperation, op, "this daemon does not implement the operation").into());
    };
    if let Some(cap) = &spec.capability {
        if !backend.detected().contains(cap) {
            return response::Result::Error(
                ApiError::new(ErrorCode::CapabilityUnavailable, op, "capability not available on this device")
                    .capability(cap.as_str())
                    .backend(backend.backend_name())
                    .into(),
            );
        }
        if !granted.contains(cap) {
            return response::Result::Error(
                ApiError::new(ErrorCode::PermissionDenied, op, "capability was not granted to this session")
                    .capability(cap.as_str())
                    .backend(backend.backend_name())
                    .into(),
            );
        }
    }
    if !spec.accepts(req.body.as_ref()) {
        return response::Result::Error(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation").into());
    }
    let r = match spec.route {
        Route::DeviceInfo => backend.device_info().map(response::Result::DeviceInfo),
        Route::Grants => backend.grants(op, req.body.as_ref()).map(response::Result::GrantList),
        Route::Packages => backend.packages(req),
        Route::Processes => backend.processes(req),
        Route::Describe => Ok(response::Result::CapabilityList(describe(backend, granted))),
    };
    r.unwrap_or_else(|e| response::Result::Error(e.into()))
}

/// `capabilities.describe`: every core capability, detected or not, with the reason and backend.
pub fn describe<B: DeviceBackend + ?Sized>(backend: &B, granted: &CapabilitySet) -> v1::CapabilityList {
    let detected = backend.detected();
    let capabilities = Capability::core()
        .map(|cap| {
            let is_detected = detected.contains(cap);
            v1::CapabilityInfo {
                name: cap.as_str().into(),
                detected: is_detected,
                reason: if is_detected { String::new() } else { backend.capability_reason(cap) },
                backend: backend.capability_backend(cap),
                tier: cap.tier().as_str().into(),
                dangerous: cap.is_dangerous(),
                granted: granted.contains(cap),
                operations: registry::operations_for(cap).into_iter().map(String::from).collect(),
            }
        })
        .collect();
    v1::CapabilityList { capabilities }
}
