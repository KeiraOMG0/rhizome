//! Protocol streaming (A4): chunked downloads and uploads on top of request/response.
//!
//! Wire rules (docs/PROTOCOL.md "Streaming"):
//! * **Download** (`StreamKind::Download`): Request -> `Response` (metadata or error) ->
//!   `StreamChunk{seq 0..}` -> ... the final chunk has `last = true`. A failure after the
//!   metadata Response is a second `Response{error}` with the same request_id, which ends the
//!   stream (no `last` chunk follows).
//! * **Upload** (`StreamKind::Upload`): Request -> `StreamReady` (or `Response{error}`, and then
//!   no data is sent) -> host sends `StreamChunk{seq 0..}` until `last` -> `Response`.
//! * `data` is at most [`MAX_CHUNK_DATA`]; `seq` starts at 0 and increases by 1. One request
//!   is in flight per session; flow control is the transport's own backpressure (blocking
//!   writes). Cancelling = closing the connection.
//!
//! The backend side is two-phase so handlers never touch framing: [`Download`] carries the
//! metadata result plus a `Read` source; an upload is an [`UploadSink`] the session feeds.

use std::io::{self, Read, Write};

use rhizome_protocol::v1::{self, frame, response, Frame};
use rhizome_protocol::{read_frame, write_frame, FrameError, MAX_CHUNK_DATA};

use crate::error::{ApiError, ErrorCode};
use crate::session::{DeviceBackend, SessionEnd};

/// A download accepted by the backend: the metadata `Response` result, then the bytes.
///
/// A source that fails mid-stream may return `io::Error::other(api_error)` to report a
/// structured error; any other `io::Error` becomes `INTERNAL`.
pub struct Download<'a> {
    pub result: response::Result,
    pub data: Box<dyn Read + 'a>,
    /// Live source (M6 `perf.stream`): every non-empty `read` is sent as its own chunk at once
    /// instead of filling a 1 MiB chunk first, and the stream ends (with an empty `last`
    /// chunk) when `read` returns 0. For sources that produce data over time; file-like
    /// sources leave it `false`.
    pub live: bool,
}

impl<'a> Download<'a> {
    /// A file-like download: chunks are filled to [`MAX_CHUNK_DATA`] before they are sent.
    pub fn new(result: response::Result, data: Box<dyn Read + 'a>) -> Self {
        Self { result, data, live: false }
    }

    /// A live download (see [`Download::live`]): each read is forwarded as soon as it returns.
    pub fn live(result: response::Result, data: Box<dyn Read + 'a>) -> Self {
        Self { result, data, live: true }
    }
}

/// Receives an upload's bytes, chunk by chunk, after the backend accepted the request.
/// Dropped without `finish` when the upload fails or the peer disconnects: implementations
/// must discard partial data on drop (e.g. delete a temporary file).
pub trait UploadSink {
    /// Called once per received chunk, in order. An error stops delivery; the session drains
    /// the rest of the stream and answers with that error.
    fn write(&mut self, data: &[u8]) -> Result<(), ApiError>;
    /// Called after the `last` chunk was written. Its result is the operation's `Response`.
    fn finish(self: Box<Self>) -> Result<response::Result, ApiError>;
}

/// Reads until `buf` is full or the source ends. Returns the number of bytes read.
pub fn read_full<R: Read + ?Sized>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Checks one incoming chunk against the stream it belongs to. `Err` = protocol violation.
pub fn check_chunk(c: &v1::StreamChunk, request_id: &str, expected_seq: u64) -> Result<(), String> {
    if c.request_id != request_id {
        return Err(format!("stream chunk for request {} while {request_id} is streaming", c.request_id));
    }
    if c.seq != expected_seq {
        return Err(format!("stream chunk seq {} out of order (expected {expected_seq})", c.seq));
    }
    if c.data.len() > MAX_CHUNK_DATA {
        return Err(format!("stream chunk of {} bytes exceeds the {MAX_CHUNK_DATA}-byte limit", c.data.len()));
    }
    Ok(())
}

pub(crate) fn chunk_frame(request_id: &str, seq: u64, data: Vec<u8>, last: bool) -> Frame {
    Frame { kind: Some(frame::Kind::StreamChunk(v1::StreamChunk { request_id: request_id.into(), seq, data, last })) }
}

pub(crate) fn response_frame(request_id: &str, result: response::Result) -> Frame {
    Frame { kind: Some(frame::Kind::Response(v1::Response { request_id: request_id.into(), result: Some(result) })) }
}

/// Sends `source` as chunks. `Ok(Err(e))` = the source failed (nothing more was sent);
/// `Err` = transport failure.
pub(crate) fn send_chunks<W: Write, R: Read + ?Sized>(w: &mut W, request_id: &str, source: &mut R) -> Result<Result<(), io::Error>, FrameError> {
    let mut buf = vec![0u8; MAX_CHUNK_DATA];
    let mut seq = 0u64;
    loop {
        let n = match read_full(source, &mut buf) {
            Ok(n) => n,
            Err(e) => return Ok(Err(e)),
        };
        // A short read means the source ended; a full buffer may be followed by an empty `last`.
        let last = n < buf.len();
        write_frame(w, &chunk_frame(request_id, seq, buf[..n].to_vec(), last))?;
        if last {
            return Ok(Ok(()));
        }
        seq += 1;
    }
}

/// Sends a live source: one chunk per non-empty read, as soon as it returns; an empty `last`
/// chunk when the source ends. A write failure (peer gone) stops reading the source at once.
pub(crate) fn send_live_chunks<W: Write, R: Read + ?Sized>(w: &mut W, request_id: &str, source: &mut R) -> Result<Result<(), io::Error>, FrameError> {
    let mut buf = vec![0u8; MAX_CHUNK_DATA];
    let mut seq = 0u64;
    loop {
        let n = loop {
            match source.read(&mut buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Ok(Err(e)),
            }
        };
        write_frame(w, &chunk_frame(request_id, seq, buf[..n].to_vec(), n == 0))?;
        if n == 0 {
            return Ok(Ok(()));
        }
        seq += 1;
    }
}

/// Maps a failed source read to the structured error sent to the peer.
pub fn source_error(op: &str, e: io::Error) -> ApiError {
    match e.get_ref().and_then(|i| i.downcast_ref::<ApiError>()) {
        Some(api) => api.clone(),
        None => ApiError::new(ErrorCode::Internal, op, format!("stream source failed: {e}")),
    }
}

/// Outcome of one streaming request on the daemon side: the result code for the operation
/// log, and whether the session must end.
pub(crate) type Served = (String, Option<SessionEnd>);

fn outcome(r: &response::Result) -> String {
    match r {
        response::Result::Error(e) => ApiError::from(e.clone()).code.as_str().to_string(),
        _ => "ok".into(),
    }
}

/// Daemon side of a download operation that passed the registry/capability/body checks.
pub(crate) fn serve_download<S, B>(s: &mut S, req: &v1::Request, backend: &B) -> Served
where
    S: Read + Write,
    B: DeviceBackend + ?Sized,
{
    let id = req.request_id.as_str();
    let dl = match backend.download(req) {
        Ok(d) => d,
        Err(e) => {
            let r = response::Result::Error(e.into());
            let code = outcome(&r);
            return (code, write_frame(s, &response_frame(id, r)).err().map(SessionEnd::Transport));
        }
    };
    let mut data = dl.data;
    let live = dl.live;
    let meta = dl.result;
    let code = outcome(&meta);
    let is_err = matches!(meta, response::Result::Error(_));
    if let Err(e) = write_frame(s, &response_frame(id, meta)) {
        return (code, Some(SessionEnd::Transport(e)));
    }
    if is_err {
        // An error Response is final: no chunks follow it.
        return (code, None);
    }
    let sent = if live { send_live_chunks(s, id, data.as_mut()) } else { send_chunks(s, id, data.as_mut()) };
    match sent {
        Ok(Ok(())) => ("ok".into(), None),
        Ok(Err(e)) => {
            let err = source_error(&req.operation, e);
            let code = err.code.as_str().to_string();
            (code, write_frame(s, &response_frame(id, response::Result::Error(err.into()))).err().map(SessionEnd::Transport))
        }
        Err(e) => ("TRANSPORT".into(), Some(SessionEnd::Transport(e))),
    }
}

/// Daemon side of an upload operation that passed the registry/capability/body checks.
pub(crate) fn serve_upload<S, B>(s: &mut S, req: &v1::Request, backend: &B) -> Served
where
    S: Read + Write,
    B: DeviceBackend + ?Sized,
{
    let id = req.request_id.as_str();
    let mut sink = match backend.upload(req) {
        Ok(sink) => Some(sink),
        Err(e) => {
            // Refused before any data: the host sends no chunks after an error Response.
            let r = response::Result::Error(e.into());
            let code = outcome(&r);
            return (code, write_frame(s, &response_frame(id, r)).err().map(SessionEnd::Transport));
        }
    };
    let ready = Frame { kind: Some(frame::Kind::StreamReady(v1::StreamReady { request_id: id.into() })) };
    if let Err(e) = write_frame(s, &ready) {
        return ("TRANSPORT".into(), Some(SessionEnd::Transport(e)));
    }
    let mut failure: Option<ApiError> = None;
    let mut seq = 0u64;
    loop {
        let chunk = match read_frame(s) {
            Ok(Frame { kind: Some(frame::Kind::StreamChunk(c)) }) => c,
            Ok(_) => return violation(s, &req.operation, "expected a StreamChunk frame during an upload".into()),
            // Peer went away mid-upload: the sink is dropped, discarding partial data.
            Err(FrameError::Closed) => return ("TRANSPORT".into(), Some(SessionEnd::Closed)),
            Err(e) => return ("TRANSPORT".into(), Some(SessionEnd::Transport(e))),
        };
        if let Err(reason) = check_chunk(&chunk, id, seq) {
            return violation(s, &req.operation, reason);
        }
        if let Some(k) = sink.as_mut() {
            if let Err(e) = k.write(&chunk.data) {
                failure = Some(e);
                sink = None; // drop now: partial data is discarded; keep draining the stream
            }
        }
        if chunk.last {
            break;
        }
        seq += 1;
    }
    let result = match (failure, sink) {
        (Some(e), _) => Err(e),
        (None, Some(k)) => k.finish(),
        (None, None) => Err(ApiError::new(ErrorCode::Internal, &req.operation, "upload sink lost")),
    };
    let r = result.unwrap_or_else(|e| response::Result::Error(e.into()));
    let code = outcome(&r);
    (code, write_frame(s, &response_frame(id, r)).err().map(SessionEnd::Transport))
}

/// A malformed stream desynchronises the session: report it as a session-level Error and close.
fn violation<S: Write>(s: &mut S, op: &str, reason: String) -> Served {
    let e = ApiError::new(ErrorCode::InvalidRequest, op, reason);
    let _ = write_frame(s, &Frame { kind: Some(frame::Kind::Error(e.clone().into())) });
    ("INVALID_REQUEST".into(), Some(SessionEnd::Rejected(e)))
}
