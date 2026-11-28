//! Session routing for performance (M6): perf.snapshot reaches `DeviceBackend::perf`,
//! perf.stream / perf.trace are live/file downloads, all gated by `performance`.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use std::io::{self, Read};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::pair;
use prost::Message;
use rhizome_core::capability::CapabilitySet;
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::session::{serve, AppAccess, DeviceBackend, DeviceFacts, SessionEnd};
use rhizome_core::stream::Download;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};
use rhizome_protocol::MAX_CHUNK_DATA;

struct Backend {
    facts: DeviceFacts,
    detected: CapabilitySet,
    app_grants: CapabilitySet,
    /// Operations seen by the backend, with "body"/"none".
    calls: Arc<Mutex<Vec<String>>>,
    /// How many samples the fake stream source produced (to see it stop when the client left).
    produced: Arc<Mutex<u32>>,
}

impl Backend {
    fn new(detected: &[&str]) -> Self {
        Self { facts: DeviceFacts::default(), detected: set(detected), app_grants: CapabilitySet::new(), calls: Arc::default(), produced: Arc::default() }
    }
}

fn set(names: &[&str]) -> CapabilitySet {
    names.iter().map(|c| c.parse().unwrap()).collect()
}

fn snap(i: u32) -> v1::PerfSnapshot {
    v1::PerfSnapshot { timestamp_ms: 1_000 + u64::from(i), window_ms: 10, cpu: Some(v1::CpuInfo { usage_percent: i as f32, ..Default::default() }), ..Default::default() }
}

/// Live source: `left` snapshots, `delay` apart, one per read.
struct Samples {
    i: u32,
    left: u32,
    delay: Duration,
    produced: Arc<Mutex<u32>>,
}
impl Read for Samples {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        thread::sleep(self.delay);
        let b = snap(self.i).encode_length_delimited_to_vec();
        assert!(out.len() >= b.len());
        out[..b.len()].copy_from_slice(&b);
        self.i += 1;
        self.left -= 1;
        *self.produced.lock().unwrap() += 1;
        Ok(b.len())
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
    fn perf(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        self.calls.lock().unwrap().push(format!("{} {}", req.operation, if req.body.is_some() { "body" } else { "none" }));
        let window = match &req.body {
            Some(Body::PerfSnapshot(r)) => rhizome_core::perf::window_ms(r.window_ms),
            _ => rhizome_core::perf::WINDOW_DEFAULT_MS,
        };
        Ok(response::Result::PerfSnapshot(v1::PerfSnapshot { window_ms: window, ..snap(7) }))
    }
    fn download(&self, req: &v1::Request) -> Result<Download<'_>, ApiError> {
        self.calls.lock().unwrap().push(format!("{} {}", req.operation, if req.body.is_some() { "body" } else { "none" }));
        match req.operation.as_str() {
            "perf.stream" => {
                let r = match &req.body {
                    Some(Body::PerfStream(r)) => r.clone(),
                    _ => v1::PerfStreamRequest::default(),
                };
                let (interval, count) = (rhizome_core::perf::interval_ms(r.interval_ms), rhizome_core::perf::count(r.count));
                // The fake paces by 1/100 of the interval to keep the test fast.
                let src = Samples { i: 0, left: count, delay: Duration::from_millis(u64::from(interval) / 100), produced: self.produced.clone() };
                Ok(Download::live(response::Result::PerfStream(v1::PerfStreamInfo { interval_ms: interval, count }), Box::new(src)))
            }
            "perf.trace" => {
                // A 2.5 MiB "trace file".
                let n = 5 * MAX_CHUNK_DATA / 2;
                let data: Vec<u8> = (0..n).map(|i| (i % 253) as u8).collect();
                Ok(Download::new(response::Result::PerfTrace(v1::PerfTraceInfo { size: n as u64, duration_ms: 10_000, preset: "default".into(), note: "open it at https://ui.perfetto.dev".into(), ..Default::default() }), Box::new(io::Cursor::new(data))))
            }
            _ => Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "fake")),
        }
    }
}

fn start(b: Backend, peer: PeerClass, requested: &[&str]) -> (Result<Client<common::Duplex>, ApiError>, thread::JoinHandle<SessionEnd>) {
    let (client, mut server) = pair();
    let h = thread::spawn(move || serve(&mut server, &peer, &b, &NullLog));
    (Client::handshake(client, "SER", requested), h)
}

#[test]
fn snapshot_routes_to_the_backend_with_or_without_a_body() {
    let b = Backend::new(&["performance", "device.read"]);
    let calls = b.calls.clone();
    // performance is not dangerous: an empty request gets it.
    let (c, _h) = start(b, PeerClass::Host, &[]);
    let mut c = c.unwrap();
    assert!(c.hello().granted_capabilities.contains(&"performance".to_string()));
    let s = c.perf_snapshot(v1::PerfSnapshotRequest { window_ms: 99_999, top_processes: 5 }, &NullLog).unwrap();
    assert_eq!((s.window_ms, s.cpu.unwrap().usage_percent), (5000, 7.0));
    assert!(matches!(c.call("perf.snapshot", None, &NullLog).unwrap(), response::Result::PerfSnapshot(_)));
    // wrong body
    assert_eq!(c.call("perf.snapshot", Some(Body::PerfTrace(Default::default())), &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    // streaming ops refuse the plain call locally
    assert_eq!(c.call("perf.stream", None, &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    assert_eq!(*calls.lock().unwrap(), vec!["perf.snapshot body", "perf.snapshot none"]);
}

#[test]
fn performance_capability_gates_every_perf_operation() {
    // Not detected.
    let (c, _h) = start(Backend::new(&["device.read"]), PeerClass::Host, &["performance"]);
    let mut c = c.unwrap();
    assert_eq!(c.call("perf.snapshot", None, &NullLog).unwrap_err().code, ErrorCode::CapabilityUnavailable);
    let e = c.perf_stream(Default::default(), |_| Ok(()), &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::CapabilityUnavailable, "performance"));
    // Detected, not granted (asked only for device.read).
    let (c, _h) = start(Backend::new(&["device.read", "performance"]), PeerClass::Host, &["device.read"]);
    let mut c = c.unwrap();
    assert_eq!(c.call("perf.snapshot", None, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    assert_eq!(c.perf_trace(Default::default(), |_| Ok(()), &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    // An app needs the user's grant.
    let mut b = Backend::new(&["device.read", "performance"]);
    b.app_grants = set(&["device.read"]);
    let (c, _h) = start(b, PeerClass::App { uid: 10_123 }, &["device.read", "performance"]);
    let mut c = c.unwrap();
    assert_eq!(c.call("perf.snapshot", None, &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    let mut b = Backend::new(&["device.read", "performance"]);
    b.app_grants = set(&["performance"]);
    let (c, _h) = start(b, PeerClass::App { uid: 10_124 }, &["performance"]);
    assert!(c.unwrap().perf_snapshot(Default::default(), &NullLog).is_ok());
}

#[test]
fn stream_delivers_framed_snapshots_live_and_the_session_continues() {
    let b = Backend::new(&["performance"]);
    let calls = b.calls.clone();
    let (c, _h) = start(b, PeerClass::Host, &[]);
    let mut c = c.unwrap();
    let mut got = Vec::new();
    let mut arrivals = Vec::new();
    let t0 = Instant::now();
    // 1000 ms interval -> the fake sleeps 10 ms per sample.
    let info = c
        .perf_stream(
            v1::PerfStreamRequest { interval_ms: 1000, count: 5, top_processes: 0 },
            |s| {
                arrivals.push(t0.elapsed());
                got.push(s);
                Ok(())
            },
            &NullLog,
        )
        .unwrap();
    assert_eq!((info.interval_ms, info.count), (1000, 5));
    assert_eq!(got, (0..5).map(snap).collect::<Vec<_>>());
    // Live: the first sample arrived well before the last was produced.
    assert!(arrivals[0] + Duration::from_millis(25) <= arrivals[4], "{arrivals:?}");
    // Defaults with no body; the session is still usable afterwards.
    let mut n = 0;
    let info = c.perf_stream(v1::PerfStreamRequest { interval_ms: 100, count: 3, top_processes: 0 }, |_| { n += 1; Ok(()) }, &NullLog).unwrap();
    assert_eq!((info.count, n), (3, 3));
    let bytes = {
        let mut v = Vec::new();
        c.call_download("perf.stream", None, |d| { v.extend_from_slice(d); Ok(()) }, &NullLog).unwrap();
        v
    };
    assert_eq!(rhizome_core::perf::decode_snapshots(&bytes).unwrap().len(), 60, "no body = default count");
    assert!(c.perf_snapshot(Default::default(), &NullLog).is_ok());
    assert_eq!(calls.lock().unwrap()[2], "perf.stream none");
}

#[test]
fn stream_consumer_error_is_reported_and_the_stream_drained() {
    let (c, _h) = start(Backend::new(&["performance"]), PeerClass::Host, &[]);
    let mut c = c.unwrap();
    let mut seen = 0;
    let e = c
        .perf_stream(
            v1::PerfStreamRequest { interval_ms: 100, count: 4, top_processes: 0 },
            |_| {
                seen += 1;
                Err(ApiError::new(ErrorCode::Internal, "perf.stream", "host: stop"))
            },
            &NullLog,
        )
        .unwrap_err();
    assert_eq!((e.reason.as_str(), seen), ("host: stop", 1));
    assert!(c.perf_snapshot(Default::default(), &NullLog).is_ok(), "session in sync after the drain");
}

#[test]
fn stream_stops_producing_when_the_client_disconnects() {
    use rhizome_protocol::v1::{frame, Frame};
    use rhizome_protocol::{read_frame, write_frame};
    let b = Backend::new(&["performance"]);
    let produced = b.produced.clone();
    let (mut client, mut server) = pair();
    let h = thread::spawn(move || serve(&mut server, &PeerClass::Host, &b, &NullLog));
    // Raw protocol: handshake, request a long stream, read the metadata and two chunks, leave.
    let hello = v1::Hello { protocol_version: rhizome_protocol::PROTOCOL_VERSION, client_name: "t".into(), client_version: "0".into(), requested_capabilities: vec![] };
    write_frame(&mut client, &Frame { kind: Some(frame::Kind::Hello(hello)) }).unwrap();
    assert!(matches!(read_frame(&mut client).unwrap().kind, Some(frame::Kind::HelloResponse(_))));
    let req = v1::Request { request_id: "r1".into(), operation: "perf.stream".into(), device: String::new(), body: Some(Body::PerfStream(v1::PerfStreamRequest { interval_ms: 100, count: 3600, top_processes: 0 })) };
    write_frame(&mut client, &Frame { kind: Some(frame::Kind::Request(req)) }).unwrap();
    assert!(matches!(read_frame(&mut client).unwrap().kind, Some(frame::Kind::Response(_))));
    for seq in 0..2 {
        match read_frame(&mut client).unwrap().kind {
            Some(frame::Kind::StreamChunk(ch)) => {
                assert_eq!((ch.seq, ch.last), (seq, false));
                // one snapshot per chunk
                assert_eq!(rhizome_core::perf::decode_snapshots(&ch.data).unwrap(), vec![snap(seq as u32)]);
            }
            other => panic!("{other:?}"),
        }
    }
    drop(client);
    let end = h.join().unwrap();
    assert!(matches!(end, SessionEnd::Transport(_)), "{end:?}");
    let total = *produced.lock().unwrap();
    assert!(total < 100, "the source stopped soon after the client left (produced {total} of 3600)");
}

#[test]
fn trace_streams_the_file_with_its_size() {
    let (c, _h) = start(Backend::new(&["performance"]), PeerClass::Host, &[]);
    let mut c = c.unwrap();
    let mut data = Vec::new();
    let info = c
        .perf_trace(
            v1::PerfTraceRequest { duration_ms: 10_000, preset: "default".into(), ..Default::default() },
            |d| {
                data.extend_from_slice(d);
                Ok(())
            },
            &NullLog,
        )
        .unwrap();
    assert_eq!(info.size, data.len() as u64);
    assert_eq!(data.len(), 5 * MAX_CHUNK_DATA / 2);
    assert!(data.iter().enumerate().all(|(i, b)| *b == (i % 253) as u8));
    assert!(info.note.contains("ui.perfetto.dev"));
    // no body works too
    let mut n = 0u64;
    c.call_download("perf.trace", None, |d| { n += d.len() as u64; Ok(()) }, &NullLog).unwrap();
    assert_eq!(n, info.size);
}

#[test]
fn backends_without_performance_answer_unsupported() {
    struct Old(DeviceFacts, CapabilitySet);
    impl DeviceBackend for Old {
        fn backend_name(&self) -> &str {
            "kernelsu"
        }
        fn facts(&self) -> &DeviceFacts {
            &self.0
        }
        fn detected(&self) -> &CapabilitySet {
            &self.1
        }
        fn device_info(&self) -> Result<v1::DeviceInfo, ApiError> {
            Ok(v1::DeviceInfo::default())
        }
    }
    let (client, mut server) = pair();
    thread::spawn(move || serve(&mut server, &PeerClass::Host, &Old(DeviceFacts::default(), set(&["performance"])), &NullLog));
    let mut c = Client::handshake(client, "SER", &[]).unwrap();
    assert_eq!(c.perf_snapshot(Default::default(), &NullLog).unwrap_err().code, ErrorCode::UnsupportedOperation);
    assert_eq!(c.perf_stream(Default::default(), |_| Ok(()), &NullLog).unwrap_err().code, ErrorCode::UnsupportedOperation);
    assert!(c.perf_snapshot(Default::default(), &NullLog).is_err(), "session still usable");
}
