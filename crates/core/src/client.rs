//! Host-side RPC client over any `Read + Write` stream.

use std::io::{Read, Write};
use std::time::Instant;

use rhizome_protocol::v1::{self, frame, request, response, Frame};
use rhizome_protocol::{read_frame, write_frame, FrameError, MAX_CHUNK_DATA, PROTOCOL_VERSION};

use crate::error::{ApiError, ErrorCode};
use crate::oplog::{OperationLog, OperationRecord};
use crate::registry::{self, StreamKind};
use crate::request_id::new_request_id;
use crate::stream::{check_chunk, read_full};

fn transport_err(op: &str, e: FrameError) -> ApiError {
    let code = match &e {
        FrameError::Io(io) if io.kind() == std::io::ErrorKind::TimedOut || io.kind() == std::io::ErrorKind::WouldBlock => ErrorCode::Timeout,
        _ => ErrorCode::Transport,
    };
    ApiError::new(code, op, e.to_string())
}

pub struct Client<S> {
    stream: S,
    hello: v1::HelloResponse,
    device: String,
    /// Set when a stream was abandoned midway: the connection is out of sync and every later
    /// call fails. Drop the client (closing the connection) and reconnect.
    broken: bool,
}

impl<S: Read + Write> Client<S> {
    /// Performs the handshake. `device` is the serial used in request envelopes and logs.
    pub fn handshake(mut stream: S, device: &str, requested: &[&str]) -> Result<Self, ApiError> {
        let hello = v1::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_name: "rhizome".into(),
            client_version: crate::VERSION.into(),
            requested_capabilities: requested.iter().map(|s| s.to_string()).collect(),
        };
        write_frame(&mut stream, &Frame { kind: Some(frame::Kind::Hello(hello)) }).map_err(|e| transport_err("handshake", e))?;
        match read_frame(&mut stream).map_err(|e| transport_err("handshake", e))? {
            Frame { kind: Some(frame::Kind::HelloResponse(h)) } => {
                if h.protocol_version != PROTOCOL_VERSION {
                    return Err(ApiError::new(
                        ErrorCode::ProtocolVersionMismatch,
                        "handshake",
                        format!("client speaks protocol {PROTOCOL_VERSION}, daemon answered {}", h.protocol_version),
                    ));
                }
                Ok(Self { stream, hello: h, device: device.into(), broken: false })
            }
            Frame { kind: Some(frame::Kind::Error(e)) } => Err(e.into()),
            _ => Err(ApiError::new(ErrorCode::Transport, "handshake", "daemon sent an unexpected frame")),
        }
    }

    pub fn hello(&self) -> &v1::HelloResponse {
        &self.hello
    }

    /// Calls a non-streaming operation. Streaming operations known to this build are refused
    /// locally: use [`Client::call_download`] / [`Client::call_upload`] for them.
    pub fn call(&mut self, operation: &str, body: Option<request::Body>, log: &dyn OperationLog) -> Result<response::Result, ApiError> {
        Self::require_kind(operation, StreamKind::None)?;
        let id = new_request_id();
        let start = Instant::now();
        let res = self.call_inner(&id, operation, body);
        let outcome = match &res {
            Ok(_) => "ok",
            Err(e) => e.code.as_str(),
        };
        log.record(&OperationRecord::now(&id, &self.device, operation, start.elapsed(), outcome, ""));
        res
    }

    fn call_inner(&mut self, id: &str, operation: &str, body: Option<request::Body>) -> Result<response::Result, ApiError> {
        self.send_request(id, operation, body)?;
        let frame = self.read(operation)?;
        response_of(frame, id, operation)
    }

    fn send_request(&mut self, id: &str, operation: &str, body: Option<request::Body>) -> Result<(), ApiError> {
        if self.broken {
            return Err(ApiError::new(ErrorCode::Transport, operation, "connection is unusable after an interrupted stream; reconnect"));
        }
        let req = v1::Request { request_id: id.into(), operation: operation.into(), device: self.device.clone(), body };
        self.write(operation, &Frame { kind: Some(frame::Kind::Request(req)) })
    }

    fn write(&mut self, operation: &str, f: &Frame) -> Result<(), ApiError> {
        write_frame(&mut self.stream, f).map_err(|e| {
            self.broken = true;
            transport_err(operation, e)
        })
    }

    fn read(&mut self, operation: &str) -> Result<Frame, ApiError> {
        read_frame(&mut self.stream).map_err(|e| {
            self.broken = true;
            transport_err(operation, e)
        })
    }

    /// Fails locally (nothing sent) when this build knows `operation` with another stream kind.
    /// Unknown operations are allowed: a newer daemon (or an extension) may serve them.
    fn require_kind(operation: &str, kind: StreamKind) -> Result<(), ApiError> {
        match registry::stream_kind(operation) {
            // A call-or-upload operation (apps.install) may be sent either way.
            Some(StreamKind::CallOrUpload) if matches!(kind, StreamKind::None | StreamKind::Upload) => Ok(()),
            Some(k) if k != kind => {
                let reason = match k {
                    StreamKind::None => format!("operation does not stream; {kind:?} is not possible"),
                    StreamKind::Download => "download operation: use call_download".to_string(),
                    StreamKind::Upload => "upload operation: use call_upload".to_string(),
                    StreamKind::Duplex => "duplex operation: use open_terminal".to_string(),
                    StreamKind::CallOrUpload => "call or upload operation: use call or call_upload".to_string(),
                };
                Err(ApiError::new(ErrorCode::InvalidRequest, operation, reason))
            }
            _ => Ok(()),
        }
    }

    /// Calls a download operation (`StreamKind::Download`, e.g. `logs.read`). Returns the
    /// metadata result; the streamed bytes are passed to `on_chunk` in order. An `on_chunk`
    /// error stops delivery: the rest of the stream is read and discarded, then the error is
    /// returned. A daemon error before or during the stream is returned as `Err`.
    pub fn call_download<F>(&mut self, operation: &str, body: Option<request::Body>, mut on_chunk: F, log: &dyn OperationLog) -> Result<response::Result, ApiError>
    where
        F: FnMut(&[u8]) -> Result<(), ApiError>,
    {
        Self::require_kind(operation, StreamKind::Download)?;
        let id = new_request_id();
        let start = Instant::now();
        let res = self.download_inner(&id, operation, body, &mut on_chunk);
        self.record(log, &id, operation, start, &res);
        res
    }

    fn download_inner(&mut self, id: &str, operation: &str, body: Option<request::Body>, on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), ApiError>) -> Result<response::Result, ApiError> {
        self.send_request(id, operation, body)?;
        let frame = self.read(operation)?;
        // An error Response here is final: no chunks follow.
        let meta = response_of(frame, id, operation)?;
        let mut consumer_err: Option<ApiError> = None;
        let mut seq = 0u64;
        loop {
            match self.read(operation)? {
                Frame { kind: Some(frame::Kind::StreamChunk(c)) } => {
                    if let Err(reason) = check_chunk(&c, id, seq) {
                        self.broken = true;
                        return Err(ApiError::new(ErrorCode::Transport, operation, reason));
                    }
                    if consumer_err.is_none() {
                        consumer_err = on_chunk(&c.data).err();
                    }
                    if c.last {
                        return match consumer_err {
                            Some(e) => Err(e),
                            None => Ok(meta),
                        };
                    }
                    seq += 1;
                }
                // A Response mid-stream ends the stream; it must carry an error.
                f @ Frame { kind: Some(frame::Kind::Response(_)) } => {
                    return match response_of(f, id, operation) {
                        Err(e) => Err(e),
                        Ok(_) => {
                            self.broken = true;
                            Err(ApiError::new(ErrorCode::Transport, operation, "daemon sent a second result during a stream"))
                        }
                    };
                }
                Frame { kind: Some(frame::Kind::Error(e)) } => {
                    self.broken = true;
                    return Err(e.into());
                }
                _ => {
                    self.broken = true;
                    return Err(ApiError::new(ErrorCode::Transport, operation, "daemon sent an unexpected frame during a stream"));
                }
            }
        }
    }

    /// Calls an upload operation (`StreamKind::Upload`). Sends the request, waits for the
    /// daemon's StreamReady (a refusal arrives instead as an error and nothing is sent), then
    /// streams `data` to its end and returns the daemon's result. If reading `data` fails
    /// midway the upload is abandoned: the error is returned and the client is unusable
    /// (dropping it closes the connection, so the daemon discards the partial upload).
    pub fn call_upload<R: Read + ?Sized>(&mut self, operation: &str, body: Option<request::Body>, data: &mut R, log: &dyn OperationLog) -> Result<response::Result, ApiError> {
        Self::require_kind(operation, StreamKind::Upload)?;
        let id = new_request_id();
        let start = Instant::now();
        let res = self.upload_inner(&id, operation, body, data);
        self.record(log, &id, operation, start, &res);
        res
    }

    fn upload_inner<R: Read + ?Sized>(&mut self, id: &str, operation: &str, body: Option<request::Body>, data: &mut R) -> Result<response::Result, ApiError> {
        self.send_request(id, operation, body)?;
        match self.read(operation)? {
            Frame { kind: Some(frame::Kind::StreamReady(r)) } if r.request_id == id => {}
            f @ Frame { kind: Some(frame::Kind::Response(_)) } => {
                // Refused (or a daemon that does not stream this operation): nothing was sent.
                return match response_of(f, id, operation) {
                    Err(e) => Err(e),
                    Ok(_) => Err(ApiError::new(ErrorCode::Transport, operation, "daemon answered without accepting the upload")),
                };
            }
            Frame { kind: Some(frame::Kind::Error(e)) } => return Err(e.into()),
            _ => {
                self.broken = true;
                return Err(ApiError::new(ErrorCode::Transport, operation, "daemon sent an unexpected frame instead of StreamReady"));
            }
        }
        let mut buf = vec![0u8; MAX_CHUNK_DATA];
        let mut seq = 0u64;
        loop {
            let n = read_full(data, &mut buf).map_err(|e| {
                self.broken = true;
                ApiError::new(ErrorCode::Internal, operation, format!("upload source failed: {e}; upload abandoned"))
            })?;
            let last = n < buf.len();
            let chunk = v1::StreamChunk { request_id: id.into(), seq, data: buf[..n].to_vec(), last };
            self.write(operation, &Frame { kind: Some(frame::Kind::StreamChunk(chunk)) })?;
            if last {
                break;
            }
            seq += 1;
        }
        let frame = self.read(operation)?;
        response_of(frame, id, operation)
    }

    fn record(&self, log: &dyn OperationLog, id: &str, operation: &str, start: Instant, res: &Result<response::Result, ApiError>) {
        let outcome = match res {
            Ok(_) => "ok",
            Err(e) => e.code.as_str(),
        };
        log.record(&OperationRecord::now(id, &self.device, operation, start.elapsed(), outcome, ""));
    }

    /// Starts a terminal (`terminal.open` / `terminal.open.root`, docs/TERMINAL.md): sends the
    /// request and returns its request id and metadata. The connection then belongs to the
    /// terminal: read it with [`crate::terminal::TerminalReader`] and write it with
    /// [`crate::terminal::TerminalWriter`] (e.g. over a `try_clone` of [`Client::stream`]);
    /// this client refuses further calls (reconnect for more requests).
    pub fn open_terminal(&mut self, root: bool, body: request::Body, log: &dyn OperationLog) -> Result<(String, v1::TerminalOpenInfo), ApiError> {
        let operation = crate::terminal::operation(root);
        let id = new_request_id();
        let start = Instant::now();
        let res = self.send_request(&id, operation, Some(body)).and_then(|_| {
            let frame = self.read(operation)?;
            response_of(frame, &id, operation)
        });
        self.record(log, &id, operation, start, &res);
        match res? {
            response::Result::TerminalOpen(info) => {
                self.broken = true;
                Ok((id, info))
            }
            _ => {
                self.broken = true;
                Err(ApiError::new(ErrorCode::Transport, operation, "daemon answered with the wrong result type"))
            }
        }
    }

    /// The underlying connection (e.g. to `try_clone` it for a terminal's two directions).
    pub fn stream(&self) -> &S {
        &self.stream
    }

    /// `logs.read`: the whole daemon log `log` ("daemon", "crash", "supervisor", "operations",
    /// "helper"), optionally preceded by its rotated copy. Returns the metadata and the bytes.
    pub fn read_log(&mut self, log_name: &str, include_backup: bool, log: &dyn OperationLog) -> Result<(v1::LogsReadInfo, Vec<u8>), ApiError> {
        let body = request::Body::LogsRead(v1::LogsReadRequest { log: log_name.into(), include_backup });
        let mut bytes = Vec::new();
        let meta = self.call_download(
            "logs.read",
            Some(body),
            |c| {
                bytes.extend_from_slice(c);
                Ok(())
            },
            log,
        )?;
        match meta {
            response::Result::LogsRead(info) => Ok((info, bytes)),
            _ => Err(ApiError::new(ErrorCode::Transport, "logs.read", "daemon answered with the wrong result type")),
        }
    }

    pub fn device_info(&mut self, log: &dyn OperationLog) -> Result<v1::DeviceInfo, ApiError> {
        match self.call("device.info", Some(request::Body::DeviceInfo(v1::DeviceInfoRequest {})), log)? {
            response::Result::DeviceInfo(d) => Ok(d),
            _ => Err(ApiError::new(ErrorCode::Transport, "device.info", "daemon answered with the wrong result type")),
        }
    }

    /// `capabilities.describe`: every capability with detection status, reason, backend, tier
    /// and whether this session holds it. Needs no capability.
    pub fn describe(&mut self, log: &dyn OperationLog) -> Result<v1::CapabilityList, ApiError> {
        match self.call("capabilities.describe", Some(request::Body::CapabilitiesDescribe(v1::CapabilitiesDescribeRequest {})), log)? {
            response::Result::CapabilityList(l) => Ok(l),
            _ => Err(ApiError::new(ErrorCode::Transport, "capabilities.describe", "daemon answered with the wrong result type")),
        }
    }

    /// Any grants.* operation; all of them answer with the full grant list.
    pub fn grants(&mut self, operation: &str, body: request::Body, log: &dyn OperationLog) -> Result<v1::GrantList, ApiError> {
        match self.call(operation, Some(body), log)? {
            response::Result::GrantList(g) => Ok(g),
            _ => Err(ApiError::new(ErrorCode::Transport, operation, "daemon answered with the wrong result type")),
        }
    }

    /// `manager.advanced.get` (needs `device.read`): the manager advanced-mode state.
    pub fn manager_advanced_get(&mut self, log: &dyn OperationLog) -> Result<v1::ManagerAdvanced, ApiError> {
        match self.call("manager.advanced.get", Some(request::Body::ManagerAdvancedGet(v1::ManagerAdvancedGetRequest {})), log)? {
            response::Result::ManagerAdvanced(m) => Ok(m),
            _ => Err(ApiError::new(ErrorCode::Transport, "manager.advanced.get", "daemon answered with the wrong result type")),
        }
    }

    /// `manager.advanced.set` (needs `grants.manage`): turns manager advanced mode on (with the
    /// allowed dangerous capabilities; empty = all) or off. Returns the new state.
    pub fn manager_advanced_set(&mut self, req: v1::ManagerAdvancedSetRequest, log: &dyn OperationLog) -> Result<v1::ManagerAdvanced, ApiError> {
        match self.call("manager.advanced.set", Some(request::Body::ManagerAdvancedSet(req)), log)? {
            response::Result::ManagerAdvanced(m) => Ok(m),
            _ => Err(ApiError::new(ErrorCode::Transport, "manager.advanced.set", "daemon answered with the wrong result type")),
        }
    }

    /// `apps.install` from an upload (needs `packages.manage` only): streams exactly `size`
    /// bytes of the APK from `data`; the daemon keeps them in its own temporary file, installs
    /// it and deletes it.
    pub fn install_upload<R: Read + ?Sized>(&mut self, size: u64, allow_downgrade: bool, data: &mut R, log: &dyn OperationLog) -> Result<v1::AppOpResult, ApiError> {
        let body = request::Body::AppInstall(v1::AppInstallRequest { upload: true, size, allow_downgrade, ..Default::default() });
        match self.call_upload("apps.install", Some(body), data, log)? {
            response::Result::AppOp(r) => Ok(r),
            _ => Err(ApiError::new(ErrorCode::Transport, "apps.install", "daemon answered with the wrong result type")),
        }
    }

    /// `fs.stat` (M4): lstat-style metadata of one absolute device path.
    pub fn fs_stat(&mut self, path: &str, log: &dyn OperationLog) -> Result<v1::FileStat, ApiError> {
        match self.call("fs.stat", Some(request::Body::FsStat(v1::FsStatRequest { path: path.into() })), log)? {
            response::Result::FileStat(s) => Ok(s),
            _ => Err(ApiError::new(ErrorCode::Transport, "fs.stat", "daemon answered with the wrong result type")),
        }
    }

    /// `fs.list` (M4): directory entries sorted by name, capped (see `FileList.truncated`).
    pub fn fs_list(&mut self, path: &str, include_hidden: bool, log: &dyn OperationLog) -> Result<v1::FileList, ApiError> {
        match self.call("fs.list", Some(request::Body::FsList(v1::FsListRequest { path: path.into(), include_hidden })), log)? {
            response::Result::FileList(l) => Ok(l),
            _ => Err(ApiError::new(ErrorCode::Transport, "fs.list", "daemon answered with the wrong result type")),
        }
    }

    /// `fs.pull` (M4): streams a regular file to `on_chunk`. Checks that exactly
    /// `FilePullInfo.size` bytes arrived. `on_chunk` errors abort delivery (see `call_download`).
    pub fn pull_file<F>(&mut self, path: &str, follow_symlinks: bool, mut on_chunk: F, log: &dyn OperationLog) -> Result<v1::FilePullInfo, ApiError>
    where
        F: FnMut(&[u8]) -> Result<(), ApiError>,
    {
        let body = request::Body::FsPull(v1::FsPullRequest { path: path.into(), follow_symlinks });
        let mut got = 0u64;
        let meta = self.call_download(
            "fs.pull",
            Some(body),
            |c| {
                got += c.len() as u64;
                on_chunk(c)
            },
            log,
        )?;
        match meta {
            response::Result::FilePull(info) if info.size == got => Ok(info),
            response::Result::FilePull(info) => Err(ApiError::new(ErrorCode::Transport, "fs.pull", format!("received {got} bytes, daemon announced {}", info.size)).target(&info.path)),
            _ => Err(ApiError::new(ErrorCode::Transport, "fs.pull", "daemon answered with the wrong result type")),
        }
    }

    /// `fs.push` (M4 writes, needs `files.write`): uploads exactly `req.size` bytes from `data`
    /// to `req.path`. The daemon writes a temporary file and renames it into place only when
    /// all bytes arrived; a refusal (protected path, exists, no space, ...) arrives before any
    /// data is sent.
    pub fn fs_push<R: Read + ?Sized>(&mut self, req: v1::FsPushRequest, data: &mut R, log: &dyn OperationLog) -> Result<v1::FsWriteResult, ApiError> {
        let r = self.call_upload("fs.push", Some(request::Body::FsPush(req)), data, log)?;
        write_result("fs.push", r)
    }

    /// `fs.mkdir` (needs `files.write`).
    pub fn fs_mkdir(&mut self, req: v1::FsMkdirRequest, log: &dyn OperationLog) -> Result<v1::FsWriteResult, ApiError> {
        let r = self.call("fs.mkdir", Some(request::Body::FsMkdir(req)), log)?;
        write_result("fs.mkdir", r)
    }

    /// `fs.remove` (needs `files.write`). `removed` in the result counts what was deleted.
    pub fn fs_remove(&mut self, req: v1::FsRemoveRequest, log: &dyn OperationLog) -> Result<v1::FsWriteResult, ApiError> {
        let r = self.call("fs.remove", Some(request::Body::FsRemove(req)), log)?;
        write_result("fs.remove", r)
    }

    /// `fs.rename` (needs `files.write`): same filesystem only.
    pub fn fs_rename(&mut self, req: v1::FsRenameRequest, log: &dyn OperationLog) -> Result<v1::FsWriteResult, ApiError> {
        let r = self.call("fs.rename", Some(request::Body::FsRename(req)), log)?;
        write_result("fs.rename", r)
    }

    /// `fs.chmod` (needs `files.write`): permission bits of a regular file or directory.
    pub fn fs_chmod(&mut self, req: v1::FsChmodRequest, log: &dyn OperationLog) -> Result<v1::FsWriteResult, ApiError> {
        let r = self.call("fs.chmod", Some(request::Body::FsChmod(req)), log)?;
        write_result("fs.chmod", r)
    }

    /// `fs.chown` (needs `files.write`): owner and/or group (numeric ids) of a regular file or
    /// directory.
    pub fn fs_chown(&mut self, req: v1::FsChownRequest, log: &dyn OperationLog) -> Result<v1::FsWriteResult, ApiError> {
        let r = self.call("fs.chown", Some(request::Body::FsChown(req)), log)?;
        write_result("fs.chown", r)
    }
}

fn write_result(operation: &str, r: response::Result) -> Result<v1::FsWriteResult, ApiError> {
    match r {
        response::Result::FsWrite(w) => Ok(w),
        _ => Err(ApiError::new(ErrorCode::Transport, operation, "daemon answered with the wrong result type")),
    }
}

/// The result of a `Response` frame for request `id`; any other frame is an error.
fn response_of(frame: Frame, id: &str, operation: &str) -> Result<response::Result, ApiError> {
    match frame {
        Frame { kind: Some(frame::Kind::Response(r)) } => {
            if r.request_id != id {
                return Err(ApiError::new(ErrorCode::Transport, operation, format!("response id {} does not match request {id}", r.request_id)));
            }
            match r.result {
                Some(response::Result::Error(e)) => Err(e.into()),
                Some(other) => Ok(other),
                None => Err(ApiError::new(ErrorCode::Transport, operation, "empty response")),
            }
        }
        Frame { kind: Some(frame::Kind::Error(e)) } => Err(e.into()),
        _ => Err(ApiError::new(ErrorCode::Transport, operation, "daemon sent an unexpected frame")),
    }
}
