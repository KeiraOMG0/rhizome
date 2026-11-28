//! Operation log: one JSON line per operation, on both host and daemon.
//! Fields: timestamp · request_id · device · operation · duration · result, plus the peer class
//! (daemon) and the target path(s) of filesystem operations (`target`, e.g. `/a -> /b`).

use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OperationRecord {
    pub timestamp_ms: u64,
    pub request_id: String,
    pub device: String,
    pub operation: String,
    pub duration_ms: u64,
    /// "ok" or the error code, e.g. "PERMISSION_DENIED".
    pub result: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub peer: String,
    /// What the operation acted on, when it names a path (fs.*): `path`, or `from -> to`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
}

impl OperationRecord {
    pub fn now(request_id: &str, device: &str, operation: &str, took: Duration, result: &str, peer: &str) -> Self {
        Self {
            timestamp_ms: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
            request_id: request_id.into(),
            device: device.into(),
            operation: operation.into(),
            duration_ms: took.as_millis() as u64,
            result: result.into(),
            peer: peer.into(),
            target: String::new(),
        }
    }

    /// Sets [`OperationRecord::target`].
    pub fn with_target(mut self, target: impl Into<String>) -> Self {
        self.target = target.into();
        self
    }
}

pub trait OperationLog: Send + Sync {
    fn record(&self, rec: &OperationRecord);
}

/// Discards records. For tests and when logging is disabled.
pub struct NullLog;
impl OperationLog for NullLog {
    fn record(&self, _: &OperationRecord) {}
}

/// Appends JSON lines to any writer (a file in practice). Logging failures never
/// fail the operation itself.
pub struct JsonLinesLog<W: Write + Send>(Mutex<W>);

impl<W: Write + Send> JsonLinesLog<W> {
    pub fn new(w: W) -> Self {
        Self(Mutex::new(w))
    }
    pub fn into_inner(self) -> W {
        self.0.into_inner().unwrap_or_else(|p| p.into_inner())
    }
}

impl<W: Write + Send> OperationLog for JsonLinesLog<W> {
    fn record(&self, rec: &OperationRecord) {
        if let Ok(mut w) = self.0.lock() {
            if let Ok(line) = serde_json::to_string(rec) {
                let _ = writeln!(w, "{line}");
                let _ = w.flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_json_line_per_record() {
        let log = JsonLinesLog::new(Vec::new());
        log.record(&OperationRecord::now("r1", "SER", "device.info", Duration::from_millis(3), "ok", "host"));
        log.record(&OperationRecord::now("r2", "SER", "device.info", Duration::ZERO, "TIMEOUT", ""));
        let out = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<_> = out.lines().collect();
        assert_eq!(lines.len(), 2);
        let v: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(v["request_id"], "r1");
        assert_eq!(v["duration_ms"], 3);
        assert_eq!(v["result"], "ok");
        assert!(serde_json::from_str::<serde_json::Value>(lines[1]).unwrap().get("peer").is_none());
        assert!(v.get("target").is_none(), "empty target is omitted");
        let log = JsonLinesLog::new(Vec::new());
        log.record(&OperationRecord::now("r3", "SER", "fs.rename", Duration::ZERO, "ok", "host").with_target("/a -> /b"));
        let v: serde_json::Value = serde_json::from_str(String::from_utf8(log.into_inner()).unwrap().trim()).unwrap();
        assert_eq!(v["target"], "/a -> /b");
    }
}
