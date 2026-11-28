//! Performance (M6): request limits shared by the daemon and its clients, the framing of
//! `perf.stream` (length-delimited `PerfSnapshot`s), and the client calls.
//!
//! See docs/PERFORMANCE.md. The daemon clamps every numeric request field with the functions
//! below (out-of-range values are clamped, not refused) and reports the effective values in
//! its metadata (`PerfSnapshot.window_ms`, `PerfStreamInfo`, `PerfTraceInfo`).

use std::io::{Read, Write};

use prost::Message;
use rhizome_protocol::v1::{self, request, response};

use crate::client::Client;
use crate::error::{ApiError, ErrorCode};
use crate::oplog::OperationLog;

/// `perf.snapshot` window: default, minimum and maximum (ms).
pub const WINDOW_DEFAULT_MS: u32 = 250;
pub const WINDOW_MIN_MS: u32 = 50;
pub const WINDOW_MAX_MS: u32 = 5000;
/// Busiest processes per snapshot, at most.
pub const TOP_MAX: u32 = 50;
/// `perf.stream` interval: default, minimum and maximum (ms).
pub const INTERVAL_DEFAULT_MS: u32 = 1000;
pub const INTERVAL_MIN_MS: u32 = 100;
pub const INTERVAL_MAX_MS: u32 = 60_000;
/// `perf.stream` sample count: default and maximum.
pub const COUNT_DEFAULT: u32 = 60;
pub const COUNT_MAX: u32 = 3600;
/// `perf.trace` duration: default, minimum and maximum (ms).
pub const TRACE_DEFAULT_MS: u32 = 10_000;
pub const TRACE_MIN_MS: u32 = 1000;
pub const TRACE_MAX_MS: u32 = 120_000;
/// `perf.trace` buffer: default, minimum and maximum (KiB).
pub const BUFFER_DEFAULT_KB: u32 = 32 * 1024;
pub const BUFFER_MIN_KB: u32 = 1024;
pub const BUFFER_MAX_KB: u32 = 256 * 1024;
/// perfetto is killed when it runs this much longer than the trace duration.
pub const TRACE_GRACE_MS: u32 = 15_000;
/// `perf.trace` presets; the first is the default.
pub const PRESETS: &[&str] = &["default", "cpu", "memory", "power"];

fn pick(v: u32, default: u32, min: u32, max: u32) -> u32 {
    if v == 0 {
        default
    } else {
        v.clamp(min, max)
    }
}

/// Effective `PerfSnapshotRequest.window_ms`.
pub fn window_ms(v: u32) -> u32 {
    pick(v, WINDOW_DEFAULT_MS, WINDOW_MIN_MS, WINDOW_MAX_MS)
}

/// Effective `top_processes` (0 = none).
pub fn top_processes(v: u32) -> u32 {
    v.min(TOP_MAX)
}

/// Effective `PerfStreamRequest.interval_ms`.
pub fn interval_ms(v: u32) -> u32 {
    pick(v, INTERVAL_DEFAULT_MS, INTERVAL_MIN_MS, INTERVAL_MAX_MS)
}

/// Effective `PerfStreamRequest.count`.
pub fn count(v: u32) -> u32 {
    pick(v, COUNT_DEFAULT, 1, COUNT_MAX)
}

/// Effective `PerfTraceRequest.duration_ms`.
pub fn trace_duration_ms(v: u32) -> u32 {
    pick(v, TRACE_DEFAULT_MS, TRACE_MIN_MS, TRACE_MAX_MS)
}

/// Effective `PerfTraceRequest.buffer_kb`.
pub fn buffer_kb(v: u32) -> u32 {
    pick(v, BUFFER_DEFAULT_KB, BUFFER_MIN_KB, BUFFER_MAX_KB)
}

/// Effective preset name: "" = "default"; unknown names are refused.
pub fn preset(name: &str) -> Result<&'static str, String> {
    if name.is_empty() {
        return Ok(PRESETS[0]);
    }
    PRESETS.iter().copied().find(|p| *p == name).ok_or_else(|| format!("unknown preset `{name}`; expected one of: {}", PRESETS.join(", ")))
}

/// Splits a byte stream into length-delimited messages (varint length prefix, protobuf's
/// `writeDelimitedTo`), across arbitrary chunk boundaries.
#[derive(Default)]
pub struct DelimitedDecoder {
    buf: Vec<u8>,
}

/// Largest single message accepted (a snapshot is a few KiB).
const MAX_MESSAGE: u64 = 4 << 20;

impl DelimitedDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `data` and returns every complete message body now available, in order.
    pub fn push(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        let mut pos = 0usize;
        loop {
            let Some((len, n)) = varint(&self.buf[pos..])? else { break };
            if len > MAX_MESSAGE {
                return Err(format!("length-delimited message of {len} bytes is too large"));
            }
            let end = pos + n + len as usize;
            if end > self.buf.len() {
                break;
            }
            out.push(self.buf[pos + n..end].to_vec());
            pos = end;
        }
        self.buf.drain(..pos);
        Ok(out)
    }

    /// Bytes of an incomplete trailing message.
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

/// Decodes a varint at the start of `b`: `Ok(None)` = incomplete.
fn varint(b: &[u8]) -> Result<Option<(u64, usize)>, String> {
    let mut v = 0u64;
    for (i, byte) in b.iter().enumerate() {
        if i == 10 {
            return Err("malformed varint length prefix".into());
        }
        v |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok(Some((v, i + 1)));
        }
    }
    if b.len() >= 10 {
        return Err("malformed varint length prefix".into());
    }
    Ok(None)
}

/// Decodes a complete `perf.stream` byte sequence into snapshots (tests, tools).
pub fn decode_snapshots(bytes: &[u8]) -> Result<Vec<v1::PerfSnapshot>, String> {
    let mut d = DelimitedDecoder::new();
    let msgs = d.push(bytes)?;
    if d.pending() != 0 {
        return Err(format!("{} trailing bytes after the last snapshot", d.pending()));
    }
    msgs.iter().map(|m| v1::PerfSnapshot::decode(m.as_slice()).map_err(|e| e.to_string())).collect()
}

fn wrong(op: &str) -> ApiError {
    ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")
}

impl<S: Read + Write> Client<S> {
    /// `perf.snapshot`: one snapshot over `req.window_ms`.
    pub fn perf_snapshot(&mut self, req: v1::PerfSnapshotRequest, log: &dyn OperationLog) -> Result<v1::PerfSnapshot, ApiError> {
        match self.call("perf.snapshot", Some(request::Body::PerfSnapshot(req)), log)? {
            response::Result::PerfSnapshot(s) => Ok(s),
            _ => Err(wrong("perf.snapshot")),
        }
    }

    /// `perf.stream`: calls `on_snapshot` for each sample as it arrives. An `on_snapshot`
    /// error stops delivery (the rest of the stream is drained, see `call_download`).
    pub fn perf_stream<F>(&mut self, req: v1::PerfStreamRequest, mut on_snapshot: F, log: &dyn OperationLog) -> Result<v1::PerfStreamInfo, ApiError>
    where
        F: FnMut(v1::PerfSnapshot) -> Result<(), ApiError>,
    {
        const OP: &str = "perf.stream";
        let mut dec = DelimitedDecoder::new();
        let meta = self.call_download(
            OP,
            Some(request::Body::PerfStream(req)),
            |chunk| {
                for m in dec.push(chunk).map_err(|e| ApiError::new(ErrorCode::Transport, OP, e))? {
                    let s = v1::PerfSnapshot::decode(m.as_slice()).map_err(|e| ApiError::new(ErrorCode::Transport, OP, format!("bad snapshot: {e}")))?;
                    on_snapshot(s)?;
                }
                Ok(())
            },
            log,
        )?;
        if dec.pending() != 0 {
            return Err(ApiError::new(ErrorCode::Transport, OP, "stream ended inside a snapshot"));
        }
        match meta {
            response::Result::PerfStream(i) => Ok(i),
            _ => Err(wrong(OP)),
        }
    }

    /// `perf.trace`: records a Perfetto trace on the device (blocks for its duration) and
    /// streams the file to `on_chunk`. Checks that exactly `PerfTraceInfo.size` bytes arrived.
    pub fn perf_trace<F>(&mut self, req: v1::PerfTraceRequest, mut on_chunk: F, log: &dyn OperationLog) -> Result<v1::PerfTraceInfo, ApiError>
    where
        F: FnMut(&[u8]) -> Result<(), ApiError>,
    {
        const OP: &str = "perf.trace";
        let mut got = 0u64;
        let meta = self.call_download(
            OP,
            Some(request::Body::PerfTrace(req)),
            |c| {
                got += c.len() as u64;
                on_chunk(c)
            },
            log,
        )?;
        match meta {
            response::Result::PerfTrace(i) if i.size == got => Ok(i),
            response::Result::PerfTrace(i) => Err(ApiError::new(ErrorCode::Transport, OP, format!("received {got} bytes, daemon announced {}", i.size))),
            _ => Err(wrong(OP)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamping() {
        assert_eq!((window_ms(0), window_ms(1), window_ms(1000), window_ms(99_999)), (250, 50, 1000, 5000));
        assert_eq!((top_processes(0), top_processes(10), top_processes(500)), (0, 10, 50));
        assert_eq!((interval_ms(0), interval_ms(5), interval_ms(2000), interval_ms(u32::MAX)), (1000, 100, 2000, 60_000));
        assert_eq!((count(0), count(1), count(10_000)), (60, 1, 3600));
        assert_eq!((trace_duration_ms(0), trace_duration_ms(10), trace_duration_ms(500_000)), (10_000, 1000, 120_000));
        assert_eq!((buffer_kb(0), buffer_kb(1), buffer_kb(1 << 30)), (32_768, 1024, 262_144));
        assert_eq!(preset(""), Ok("default"));
        assert_eq!(preset("power"), Ok("power"));
        assert!(preset("everything").unwrap_err().contains("default, cpu, memory, power"));
    }

    fn snap(i: u64) -> v1::PerfSnapshot {
        v1::PerfSnapshot { timestamp_ms: 1000 + i, window_ms: 100, cpu: Some(v1::CpuInfo { usage_percent: i as f32, ..Default::default() }), ..Default::default() }
    }

    #[test]
    fn delimited_framing_across_any_split() {
        let mut bytes = Vec::new();
        for i in 0..5 {
            bytes.extend(snap(i).encode_length_delimited_to_vec());
        }
        // Whole.
        let all = decode_snapshots(&bytes).unwrap();
        assert_eq!(all.len(), 5);
        assert_eq!(all[3], snap(3));
        // Every split point, and byte by byte.
        for cut in 0..bytes.len() {
            let mut d = DelimitedDecoder::new();
            let mut n = d.push(&bytes[..cut]).unwrap().len();
            n += d.push(&bytes[cut..]).unwrap().len();
            assert_eq!((n, d.pending()), (5, 0), "cut at {cut}");
        }
        let mut d = DelimitedDecoder::new();
        let n: usize = bytes.iter().map(|b| d.push(std::slice::from_ref(b)).unwrap().len()).sum();
        assert_eq!(n, 5);
        // Truncated stream.
        assert!(decode_snapshots(&bytes[..bytes.len() - 1]).unwrap_err().contains("trailing"));
        // Empty message (all defaults) is a valid zero-length entry.
        assert_eq!(decode_snapshots(&[0]).unwrap(), vec![v1::PerfSnapshot::default()]);
    }

    #[test]
    fn bad_length_prefixes() {
        let mut d = DelimitedDecoder::new();
        assert!(d.push(&[0xff; 11]).is_err());
        let mut d = DelimitedDecoder::new();
        // 1 GiB announced: refused instead of buffering forever.
        assert!(d.push(&[0x80, 0x80, 0x80, 0x80, 0x04]).unwrap_err().contains("too large"));
    }
}
