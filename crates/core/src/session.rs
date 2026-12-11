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
use crate::peer::{allowed_capabilities, allowed_in_shell_mode, PeerClass};
use crate::registry::{self, OperationSpec, Route, StreamKind};
use crate::stream::{self, Download, UploadSink};
use crate::terminal::{self, DuplexFactory, TerminalSession};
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
    /// fs.stat / fs.list (read-only filesystem, M4). Called after capability checks.
    fn files(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no filesystem backend"))
    }
    /// grants.* operations. `body` is the request body (one of the Grant* requests).
    fn grants(&self, operation: &str, _body: Option<&request::Body>) -> Result<v1::GrantList, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, operation, "this daemon has no grant store"))
    }
    /// Download (streaming) operations, e.g. `logs.read`. Called after capability checks.
    /// Returns the metadata result plus the byte source the session streams as chunks.
    fn download(&self, req: &v1::Request) -> Result<Download<'_>, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no download backend for the operation"))
    }
    /// Upload (streaming) operations. Called after capability checks and before any data is
    /// sent: an `Err` here refuses the upload without the host transferring anything.
    fn upload(&self, req: &v1::Request) -> Result<Box<dyn UploadSink + '_>, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no upload backend for the operation"))
    }
    /// `terminal.open` / `terminal.open.root` (advanced tier, docs/TERMINAL.md): starts a shell
    /// and returns its two halves; the session runs the duplex stream. Called after capability
    /// checks. `peer_class` is the class reported in the handshake (for the audit log).
    fn terminal(&self, req: &v1::Request, _peer: &PeerClass, _peer_class: &str) -> Result<TerminalSession, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no terminal backend"))
    }
    /// modules.list / modules.enable / modules.disable. Called after capability checks.
    fn modules(&self, operation: &str, _body: Option<&request::Body>) -> Result<v1::ModuleList, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, operation, "this daemon has no module support"))
    }
    /// A root module operation `mod.<package>.<op>`. Called after the session checked the
    /// per-module capability `mod.<package>`; the backend still checks the module's live state.
    fn module_call(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no module support"))
    }
    /// diag.<topic> / diag.sources / diag.sources.set (M5). Called after capability checks.
    /// `peer_class` is the class reported in the handshake ("host", "root", "shell", "app",
    /// "manager"); the backend withholds identifiers from "app" peers.
    fn diag(&self, req: &v1::Request, _peer_class: &str) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no diagnostics backend"))
    }
    /// `perf.snapshot` (M6): system-wide CPU/memory/GPU/disk/network/power/thermal metrics
    /// sampled over a window. Called after capability checks. The streaming perf operations
    /// (`perf.stream`, `perf.trace`) go through [`DeviceBackend::download`].
    fn perf(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no performance backend"))
    }
    /// shizuku.* (Shizuku API compatibility, docs/SHIZUKU.md). Called after capability checks.
    fn shizuku(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no Shizuku support"))
    }
    /// `manager.advanced.get` / `manager.advanced.set` (manager advanced mode,
    /// [`crate::advanced`]). Called after capability checks. `peer_class` is the class reported
    /// in the handshake: the backend decides with [`crate::advanced::apply`] whether this peer
    /// may make the change (the manager only when self-enable is allowed, or to turn it off).
    fn manager_advanced(&self, req: &v1::Request, _peer_class: &str) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no manager advanced mode"))
    }
    /// `boot.report` (docs/RESCUE.md). Called after capability checks. `peer_class` as for
    /// [`DeviceBackend::diag`]: the backend withholds the kernel log from "app" peers.
    fn boot(&self, req: &v1::Request, _peer_class: &str) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no boot report"))
    }
    /// `rescue.*` (docs/RESCUE.md). Called after capability checks (`boot.read` for
    /// rescue.status, the dangerous `rescue` for the changes).
    fn rescue(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no rescue support"))
    }
    /// `settings.get` / `settings.set` (docs/SETTINGS.md). Called after capability checks.
    /// `granted` is this session's set: a dangerous change also needs `settings.advanced`,
    /// decided per key and direction by the backend.
    fn settings(&self, req: &v1::Request, _peer_class: &str, _granted: &CapabilitySet) -> Result<response::Result, ApiError> {
        Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this daemon has no settings support"))
    }
    /// Audit hook, called after every request for a `files.write` or `rescue` operation and every
    /// `manager.advanced.set` (served, refused or failed; see [`is_audited`]) with the peer and
    /// the outcome ("ok" or the error code). The daemon writes it to daemon.log; the default
    /// does nothing.
    fn audit(&self, _peer: &PeerClass, _req: &v1::Request, _outcome: &str) {}
    /// Capabilities that exist only while some runtime state holds, e.g. `mod.<package>` for
    /// each root module enabled with root, or `terminal` while the live daemon settings switch
    /// it on. Added to [`DeviceBackend::detected`] for the handshake and `capabilities.describe`
    /// and checked again (fresh) for every request that needs one.
    fn dynamic_capabilities(&self) -> CapabilitySet {
        CapabilitySet::new()
    }
    /// Whether this daemon runs without root, as uid 2000 (no-root mode, docs/NOROOT.md). Peers
    /// are then authorized by [`crate::peer::allowed_in_shell_mode`] instead of
    /// [`allowed_capabilities`].
    fn shell_mode(&self) -> bool {
        false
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

/// The path(s) a filesystem request names, for logs: `path`, or `from -> to` for fs.rename.
/// Empty for every other request.
pub fn request_target(req: &v1::Request) -> String {
    use request::Body as B;
    match &req.body {
        Some(B::FsStat(r)) => r.path.clone(),
        Some(B::FsList(r)) => r.path.clone(),
        Some(B::FsPull(r)) => r.path.clone(),
        Some(B::FsPush(r)) => r.path.clone(),
        Some(B::FsMkdir(r)) => r.path.clone(),
        Some(B::FsRemove(r)) => r.path.clone(),
        Some(B::FsChmod(r)) => r.path.clone(),
        Some(B::FsChown(r)) => r.path.clone(),
        Some(B::FsRename(r)) => format!("{} -> {}", r.from, r.to),
        Some(B::ManagerAdvancedSet(r)) if r.enabled => format!("on: {}", r.capabilities.join(",")),
        Some(B::ManagerAdvancedSet(_)) => "off".into(),
        Some(B::SettingsSet(r)) => format!("{} = {}", r.key, r.value),
        Some(B::AppInstall(r)) if r.upload => format!("(upload, {} bytes)", r.size),
        _ => String::new(),
    }
    .replace('\0', "\\0")
}

/// Whether requests for `operation` go to [`DeviceBackend::audit`]: every `files.write`
/// operation, `manager.advanced.set`, `settings.set` / `settings.reload`, `daemon.restart` and
/// `manager.network.allow`.
pub fn is_audited(operation: &str) -> bool {
    operation == "manager.advanced.set" || operation == "manager.network.allow" || operation == "settings.set" || operation == "settings.reload" || operation == "daemon.restart" || registry::lookup(operation).is_some_and(|o| matches!(o.capability, Some(Capability::FilesWrite | Capability::Rescue)))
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
    serve_with_ops(stream, peer, backend, log, &[])
}

/// [`serve`] with additional operations beyond the static registry (used by tests to exercise
/// machinery no shipped operation uses yet, e.g. uploads; later the hook for A3 extensions).
/// Registry operations always win over an `extra` entry with the same name.
pub fn serve_with_ops<S, B>(stream: &mut S, peer: &PeerClass, backend: &B, log: &dyn OperationLog, extra: &[OperationSpec]) -> SessionEnd
where
    S: Read + Write,
    B: DeviceBackend + ?Sized,
{
    serve_inner(stream, None, peer, backend, log, extra)
}

/// [`serve`] on a transport that can open a second (write) handle on the same connection,
/// which duplex operations (the terminal) need. Without one they are refused.
pub fn serve_split<S, B>(stream: &mut S, split: DuplexFactory<'_>, peer: &PeerClass, backend: &B, log: &dyn OperationLog, extra: &[OperationSpec]) -> SessionEnd
where
    S: Read + Write,
    B: DeviceBackend + ?Sized,
{
    serve_inner(stream, Some(split), peer, backend, log, extra)
}

fn serve_inner<S, B>(stream: &mut S, split: Option<DuplexFactory<'_>>, peer: &PeerClass, backend: &B, log: &dyn OperationLog, extra: &[OperationSpec]) -> SessionEnd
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

    let detected = &backend.detected().union(&backend.dynamic_capabilities());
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
    let allowed = if backend.shell_mode() { allowed_in_shell_mode(peer, detected) } else { allowed_capabilities(peer, detected, &grants) };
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
        // Streaming operations are audited when they finish; single replies before the reply is
        // sent, so the audit entry exists by the time the client sees the answer.
        let mut audited = false;
        let (outcome, end) = match check(&req, &granted, backend, extra) {
            Ok(spec) if spec.stream_for(req.body.as_ref()) == StreamKind::Download => stream::serve_download(stream, &req, backend),
            Ok(spec) if spec.stream_for(req.body.as_ref()) == StreamKind::Upload => stream::serve_upload(stream, &req, backend),
            Ok(spec) if spec.stream_for(req.body.as_ref()) == StreamKind::Duplex => terminal::serve_duplex(stream, split, &req, backend, peer, class_name),
            checked => {
                let result = match checked {
                    Ok(spec) => dispatch(spec, &req, &granted, backend, class_name),
                    Err(e) => response::Result::Error(e.into()),
                };
                let outcome = match &result {
                    response::Result::Error(e) => ApiError::from(e.clone()).code.as_str().to_string(),
                    _ => "ok".to_string(),
                };
                if is_audited(&req.operation) {
                    backend.audit(peer, &req, &outcome);
                    audited = true;
                }
                let end = write_frame(stream, &stream::response_frame(&req.request_id, result)).err().map(SessionEnd::Transport);
                (outcome, end)
            }
        };
        if !audited && is_audited(&req.operation) {
            backend.audit(peer, &req, &outcome);
        }
        log.record(&OperationRecord::now(&req.request_id, &req.device, &req.operation, start.elapsed(), &outcome, class_name).with_target(request_target(&req)));
        if let Some(end) = end {
            return end;
        }
    }
}

/// Registry, capability and body checks, in that order. An `Err` is answered with a single
/// error Response, also for streaming operations (no chunks, no StreamReady).
fn check<'a, B: DeviceBackend + ?Sized>(req: &v1::Request, granted: &CapabilitySet, backend: &B, extra: &'a [OperationSpec]) -> Result<&'a OperationSpec, ApiError> {
    let op = req.operation.as_str();
    if req.request_id.is_empty() {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, "request_id is required"));
    }
    // Static rows win over test `extra` rows, which win over dynamic module operations.
    let Some(spec) = registry::lookup(op).or_else(|| extra.iter().find(|o| o.name == op)).or_else(|| registry::lookup_module_op(op)) else {
        return Err(ApiError::new(ErrorCode::UnsupportedOperation, op, "this daemon does not implement the operation"));
    };
    if let Some(cap) = &registry::required_capability_for(spec, op) {
        let available = match cap {
            Capability::Module(_) => backend.dynamic_capabilities().contains(cap),
            // Live switches (e.g. the terminal, docs/SETTINGS.md) are dynamic, read fresh.
            _ => backend.detected().contains(cap) || backend.dynamic_capabilities().contains(cap),
        };
        if !available {
            return Err(ApiError::new(ErrorCode::CapabilityUnavailable, op, "capability not available on this device")
                .capability(cap.as_str())
                .backend(backend.backend_name()));
        }
        if !granted.contains(cap) {
            return Err(ApiError::new(ErrorCode::PermissionDenied, op, "capability was not granted to this session")
                .capability(cap.as_str())
                .backend(backend.backend_name()));
        }
    }
    if !spec.accepts(req.body.as_ref()) {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation"));
    }
    Ok(spec)
}

/// Serves a checked non-streaming operation.
fn dispatch<B: DeviceBackend + ?Sized>(spec: &OperationSpec, req: &v1::Request, granted: &CapabilitySet, backend: &B, peer_class: &str) -> response::Result {
    let op = req.operation.as_str();
    let r = match spec.route {
        Route::DeviceInfo => backend.device_info().map(response::Result::DeviceInfo),
        Route::Grants => backend.grants(op, req.body.as_ref()).map(response::Result::GrantList),
        Route::Packages => backend.packages(req),
        Route::Processes => backend.processes(req),
        Route::Files => backend.files(req),
        Route::Describe => Ok(response::Result::CapabilityList(describe(backend, granted))),
        Route::Modules => backend.modules(op, req.body.as_ref()).map(response::Result::ModuleList),
        Route::Module => backend.module_call(req),
        Route::Diag => backend.diag(req, peer_class),
        Route::Perf => backend.perf(req),
        Route::Shizuku => backend.shizuku(req),
        Route::Manager => backend.manager_advanced(req, peer_class),
        Route::Boot => backend.boot(req, peer_class),
        Route::Rescue => backend.rescue(req),
        Route::Settings => backend.settings(req, peer_class, granted),
        // Unreachable for registry rows (Stream <=> streaming kind, tested); a malformed
        // `extra` row is refused rather than answered without its stream.
        Route::Stream => Err(ApiError::new(ErrorCode::Internal, op, "streaming route on a non-streaming operation")),
    };
    r.unwrap_or_else(|e| response::Result::Error(e.into()))
}

/// `capabilities.describe`: every core capability, detected or not, with the reason and backend.
pub fn describe<B: DeviceBackend + ?Sized>(backend: &B, granted: &CapabilitySet) -> v1::CapabilityList {
    let detected = backend.detected().union(&backend.dynamic_capabilities());
    let mut capabilities = Capability::core()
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
        .collect::<Vec<_>>();
    // Per-module capabilities (`mod.<package>`) exist only while that module is enabled with root.
    capabilities.extend(backend.dynamic_capabilities().iter().filter(|c| matches!(c, Capability::Module(_))).map(|cap| v1::CapabilityInfo {
        name: cap.as_str().into(),
        detected: true,
        reason: String::new(),
        backend: backend.capability_backend(cap),
        tier: cap.tier().as_str().into(),
        dangerous: cap.is_dangerous(),
        granted: granted.contains(cap),
        operations: vec![],
    }));
    v1::CapabilityList { capabilities }
}
