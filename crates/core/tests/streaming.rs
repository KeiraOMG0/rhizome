//! End-to-end streaming (A4): downloads (`logs.read` on the fake backend) and uploads
//! (a test-only operation passed to `serve_with_ops`, never in the shipped registry).

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

mod common;

use std::io::Cursor;
use std::thread;

use common::{pair, payload, spawn_server, spawn_server_with, Duplex, Fake};
use rhizome_core::capability::{Capability, Tier};
use rhizome_core::client::Client;
use rhizome_core::oplog::NullLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::registry::{self, OperationSpec, Route, StreamKind};
use rhizome_core::session::SessionEnd;
use rhizome_core::ErrorCode;
use rhizome_protocol::v1::{self, frame, request, response, Frame};
use rhizome_protocol::{read_frame, write_frame, MAX_CHUNK_DATA};

const MIB: usize = MAX_CHUNK_DATA;

/// Test-only upload operation. Bodiless; needs device.read so capability checks apply.
static TEST_OPS: &[OperationSpec] = &[OperationSpec {
    name: "test.upload",
    capability: Some(Capability::DeviceRead),
    tier: Tier::Standard,
    bodies: &[],
    allow_no_body: true,
    route: Route::Stream,
    stream: StreamKind::Upload,
}];

fn logs_body(log: &str) -> Option<request::Body> {
    Some(request::Body::LogsRead(v1::LogsReadRequest { log: log.into(), include_backup: true }))
}

fn fake_with_log(n: usize) -> Fake {
    let mut f = Fake::new(&["device.read", "logs.read"]);
    f.log_bytes = n;
    f
}

/// Downloads `log`, returning (result, chunk sizes, bytes).
fn download(c: &mut Client<Duplex>, log: &str) -> (Result<response::Result, rhizome_core::ApiError>, Vec<usize>, Vec<u8>) {
    let mut sizes = Vec::new();
    let mut bytes = Vec::new();
    let r = c.call_download(
        "logs.read",
        logs_body(log),
        |d| {
            sizes.push(d.len());
            bytes.extend_from_slice(d);
            Ok(())
        },
        &NullLog,
    );
    (r, sizes, bytes)
}

fn raw_handshake(s: &mut Duplex) {
    let hello = v1::Hello { protocol_version: 1, requested_capabilities: vec!["device.read".into(), "logs.read".into()], ..Default::default() };
    write_frame(s, &Frame { kind: Some(frame::Kind::Hello(hello)) }).unwrap();
    assert!(matches!(read_frame(s).unwrap().kind, Some(frame::Kind::HelloResponse(_))));
}

fn raw_request(s: &mut Duplex, id: &str, op: &str, body: Option<request::Body>) {
    let req = v1::Request { request_id: id.into(), operation: op.into(), device: "SER".into(), body };
    write_frame(s, &Frame { kind: Some(frame::Kind::Request(req)) }).unwrap();
}

#[test]
fn download_streams_exact_bytes_over_several_chunks() {
    let n = 2 * MIB + 123;
    let (s, h) = spawn_server(fake_with_log(n), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert!(c.hello().granted_capabilities.contains(&"logs.read".to_string()), "logs.read is non-dangerous");
    let (r, sizes, bytes) = download(&mut c, "daemon");
    match r.unwrap() {
        response::Result::LogsRead(info) => assert_eq!(info.total_bytes, n as u64),
        other => panic!("wrong metadata {other:?}"),
    }
    assert_eq!(sizes, vec![MIB, MIB, 123]);
    assert_eq!(bytes, payload(n));

    // The session continues normally after a stream.
    assert_eq!(c.device_info(&NullLog).unwrap().model, "Pixel 8 Pro");
    let (_, bytes) = c.read_log("daemon", true, &NullLog).unwrap();
    assert_eq!(bytes.len(), n);
    drop(c);
    let (end, log) = h.join().unwrap();
    assert!(matches!(end, SessionEnd::Closed));
    let rec: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(rec["operation"], "logs.read");
    assert_eq!(rec["result"], "ok");
}

#[test]
fn download_boundaries_end_with_one_last_chunk() {
    // Exactly one chunk of data: a full chunk, then an empty `last` one.
    let (s, _h) = spawn_server(fake_with_log(MIB), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let (r, sizes, bytes) = download(&mut c, "daemon");
    r.unwrap();
    assert_eq!(sizes, vec![MIB, 0]);
    assert_eq!(bytes, payload(MIB));

    // Empty source: a single empty `last` chunk.
    let (s, _h) = spawn_server(fake_with_log(0), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let (r, sizes, _) = download(&mut c, "daemon");
    r.unwrap();
    assert_eq!(sizes, vec![0]);
}

#[test]
fn download_wire_format_is_response_then_ordered_chunks() {
    let (mut s, _h) = spawn_server(fake_with_log(MIB + 5), PeerClass::Host);
    raw_handshake(&mut s);
    raw_request(&mut s, "r1", "logs.read", logs_body("daemon"));
    match read_frame(&mut s).unwrap().kind {
        Some(frame::Kind::Response(v1::Response { request_id, result: Some(response::Result::LogsRead(i)) })) => {
            assert_eq!(request_id, "r1");
            assert_eq!(i.total_bytes, (MIB + 5) as u64);
        }
        other => panic!("expected metadata response, got {other:?}"),
    }
    let mut chunks = Vec::new();
    loop {
        match read_frame(&mut s).unwrap().kind {
            Some(frame::Kind::StreamChunk(c)) => {
                let last = c.last;
                chunks.push(c);
                if last {
                    break;
                }
            }
            other => panic!("expected a chunk, got {other:?}"),
        }
    }
    let meta: Vec<(u64, usize, bool, &str)> = chunks.iter().map(|c| (c.seq, c.data.len(), c.last, c.request_id.as_str())).collect();
    assert_eq!(meta, vec![(0, MIB, false, "r1"), (1, 5, true, "r1")]);
    // Next request is answered normally.
    raw_request(&mut s, "r2", "device.info", None);
    assert!(matches!(read_frame(&mut s).unwrap().kind, Some(frame::Kind::Response(v1::Response { result: Some(response::Result::DeviceInfo(_)), .. }))));
}

#[test]
fn error_mid_stream_ends_the_stream_with_an_error_response() {
    let (s, h) = spawn_server(fake_with_log(10), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let (r, sizes, bytes) = download(&mut c, "broken");
    let e = r.unwrap_err();
    assert_eq!(e.code, ErrorCode::Internal);
    assert_eq!(e.reason, "fake: disk went away");
    assert_eq!(e.target, "daemon.log");
    // The full first chunk arrived before the failure; the partial second one is not sent.
    assert_eq!(sizes, vec![MIB]);
    assert_eq!(bytes.len(), MIB);
    // The session stays in sync.
    assert!(c.device_info(&NullLog).is_ok());
    drop(c);
    let (_, log) = h.join().unwrap();
    let rec: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(rec["result"], "INTERNAL");

    // On the wire: chunk seq 0 (not last), then a Response{error} with the same id.
    let (mut s, _h) = spawn_server(fake_with_log(10), PeerClass::Host);
    raw_handshake(&mut s);
    raw_request(&mut s, "rx", "logs.read", logs_body("broken"));
    assert!(matches!(read_frame(&mut s).unwrap().kind, Some(frame::Kind::Response(_))));
    assert!(matches!(read_frame(&mut s).unwrap().kind, Some(frame::Kind::StreamChunk(v1::StreamChunk { seq: 0, last: false, .. }))));
    match read_frame(&mut s).unwrap().kind {
        Some(frame::Kind::Response(v1::Response { request_id, result: Some(response::Result::Error(e)) })) => {
            assert_eq!(request_id, "rx");
            assert_eq!(e.code(), v1::ErrorCode::Internal);
        }
        other => panic!("expected terminating error response, got {other:?}"),
    }
}

#[test]
fn refused_download_sends_no_chunks() {
    let (s, _h) = spawn_server(fake_with_log(10), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let (r, sizes, _) = download(&mut c, "../../etc/passwd");
    assert_eq!(r.unwrap_err().code, ErrorCode::InvalidRequest);
    assert!(sizes.is_empty());
    let (r, sizes, _) = download(&mut c, "meta-error");
    assert_eq!(r.unwrap_err().code, ErrorCode::NotFound);
    assert!(sizes.is_empty());
    assert!(c.device_info(&NullLog).is_ok(), "no stray chunks left on the connection");

    // Capability checks apply to streaming operations as to any other.
    let (s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let (r, _, _) = download(&mut c, "daemon");
    let e = r.unwrap_err();
    assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    assert_eq!(e.required_capability, "logs.read");
    let (s, _h) = spawn_server(fake_with_log(10), PeerClass::Shell);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert_eq!(download(&mut c, "daemon").0.unwrap_err().code, ErrorCode::PermissionDenied);
}

#[test]
fn consumer_error_drains_the_stream_and_keeps_the_session() {
    let (s, _h) = spawn_server(fake_with_log(3 * MIB), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let mut calls = 0;
    let e = c
        .call_download(
            "logs.read",
            logs_body("daemon"),
            |_| {
                calls += 1;
                Err(rhizome_core::ApiError::new(ErrorCode::Internal, "logs.read", "disk full on host"))
            },
            &NullLog,
        )
        .unwrap_err();
    assert_eq!(e.reason, "disk full on host");
    assert_eq!(calls, 1);
    assert!(c.device_info(&NullLog).is_ok());
}

#[test]
fn non_streaming_calls_are_unaffected_and_misuse_is_refused_locally() {
    let (s, _h) = spawn_server(fake_with_log(10), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    // A plain call to a streaming op would leave chunks on the wire: refused before sending.
    let e = c.call("logs.read", logs_body("daemon"), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    assert_eq!(e.reason, "download operation: use call_download");
    let e = c.call_download("device.info", None, |_| Ok(()), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    let e = c.call_upload("logs.read", None, &mut Cursor::new(vec![1u8]), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    // Ordinary operations still get exactly one Response each.
    for _ in 0..3 {
        assert!(c.device_info(&NullLog).is_ok());
        assert_eq!(c.describe(&NullLog).unwrap().capabilities.len(), 20); // + settings.advanced
    }
    // Every shipped operation except logs.read, fs.pull and fs.push (M4), perf.stream /
    // perf.trace (M6), apps.install (an upload when its body asks for one) and
    // backup.create / restore / inspect and the duplex terminal.open / terminal.open.root is
    // non-streaming.
    let streaming: Vec<_> = registry::operations().iter().filter(|o| o.stream != StreamKind::None).map(|o| o.name).collect();
    assert_eq!(streaming, vec!["apps.install", "logs.read", "fs.pull", "fs.push", "perf.stream", "perf.trace", "terminal.open", "terminal.open.root", "backup.create", "backup.restore", "backup.inspect"]);
    assert_eq!(registry::stream_kind("apps.install"), Some(StreamKind::CallOrUpload));
    assert!(registry::lookup("test.upload").is_none(), "the test upload op is not shipped");
}

#[test]
fn upload_happy_path_delivers_exact_bytes() {
    let fake = Fake::new(&["device.read"]);
    let got = fake.uploaded.clone();
    let (s, h) = spawn_server_with(fake, PeerClass::Host, TEST_OPS);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let data = payload(2 * MIB + 77);
    match c.call_upload("test.upload", None, &mut Cursor::new(data.clone()), &NullLog).unwrap() {
        response::Result::LogsRead(i) => assert_eq!(i.total_bytes, data.len() as u64),
        other => panic!("wrong result {other:?}"),
    }
    assert_eq!(got.lock().unwrap().take().unwrap(), data);

    // Exact multiple of the chunk size, and an empty upload.
    let data = payload(MIB);
    c.call_upload("test.upload", None, &mut Cursor::new(data.clone()), &NullLog).unwrap();
    assert_eq!(got.lock().unwrap().take().unwrap(), data);
    c.call_upload("test.upload", None, &mut Cursor::new(Vec::new()), &NullLog).unwrap();
    assert_eq!(got.lock().unwrap().take().unwrap(), Vec::<u8>::new());

    assert!(c.device_info(&NullLog).is_ok());
    drop(c);
    let (end, log) = h.join().unwrap();
    assert!(matches!(end, SessionEnd::Closed));
    assert!(log.lines().all(|l| l.contains("\"result\":\"ok\"")), "{log}");
}

#[test]
fn refused_upload_transfers_nothing() {
    let mut fake = Fake::new(&["device.read"]);
    fake.refuse_upload = true;
    let got = fake.uploaded.clone();
    let (s, _h) = spawn_server_with(fake, PeerClass::Host, TEST_OPS);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.call_upload("test.upload", None, &mut Cursor::new(payload(3 * MIB)), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied);
    assert!(got.lock().unwrap().is_none());
    assert!(c.device_info(&NullLog).is_ok(), "nothing was sent, so the session is in sync");

    // On the wire: an error Response instead of StreamReady.
    let mut fake = Fake::new(&["device.read"]);
    fake.refuse_upload = true;
    let (mut s, _h) = spawn_server_with(fake, PeerClass::Host, TEST_OPS);
    raw_handshake(&mut s);
    raw_request(&mut s, "u1", "test.upload", None);
    assert!(matches!(read_frame(&mut s).unwrap().kind, Some(frame::Kind::Response(v1::Response { result: Some(response::Result::Error(_)), .. }))));

    // A daemon without the operation (older build): UNSUPPORTED_OPERATION, nothing sent.
    let (s, _h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.call_upload("test.upload", None, &mut Cursor::new(payload(10)), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::UnsupportedOperation);
    assert!(c.device_info(&NullLog).is_ok());
}

#[test]
fn sink_failure_mid_upload_is_reported_after_the_stream() {
    let mut fake = Fake::new(&["device.read"]);
    fake.upload_limit = MIB + 10;
    let got = fake.uploaded.clone();
    let (s, _h) = spawn_server_with(fake, PeerClass::Host, TEST_OPS);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    let e = c.call_upload("test.upload", None, &mut Cursor::new(payload(3 * MIB)), &NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::InvalidRequest);
    assert_eq!(e.reason, "fake: upload too large");
    assert!(got.lock().unwrap().is_none(), "partial upload discarded");
    assert!(c.device_info(&NullLog).is_ok());
}

/// Raw upload: handshake, request, StreamReady. Returns the stream.
fn raw_upload_start() -> (Duplex, common::Server) {
    let (mut s, h) = spawn_server_with(Fake::new(&["device.read"]), PeerClass::Host, TEST_OPS);
    raw_handshake(&mut s);
    raw_request(&mut s, "u1", "test.upload", None);
    match read_frame(&mut s).unwrap().kind {
        Some(frame::Kind::StreamReady(r)) => assert_eq!(r.request_id, "u1"),
        other => panic!("expected StreamReady, got {other:?}"),
    }
    (s, h)
}

fn send_chunk(s: &mut Duplex, id: &str, seq: u64, data: Vec<u8>, last: bool) {
    write_frame(s, &Frame { kind: Some(frame::Kind::StreamChunk(v1::StreamChunk { request_id: id.into(), seq, data, last })) }).unwrap();
}

fn expect_session_error(s: &mut Duplex, h: common::Server, reason_part: &str) {
    match read_frame(s).unwrap().kind {
        Some(frame::Kind::Error(e)) => {
            assert_eq!(e.code(), v1::ErrorCode::InvalidRequest);
            assert!(e.reason.contains(reason_part), "{}", e.reason);
        }
        other => panic!("expected a session error, got {other:?}"),
    }
    assert!(matches!(h.join().unwrap().0, SessionEnd::Rejected(_)));
}

#[test]
fn oversized_chunk_is_rejected() {
    let (mut s, h) = raw_upload_start();
    send_chunk(&mut s, "u1", 0, vec![0; MIB + 1], true);
    expect_session_error(&mut s, h, "exceeds the 1048576-byte limit");
}

#[test]
fn out_of_order_or_foreign_chunks_are_rejected() {
    let (mut s, h) = raw_upload_start();
    send_chunk(&mut s, "u1", 0, vec![1; 10], false);
    send_chunk(&mut s, "u1", 2, vec![1; 10], true);
    expect_session_error(&mut s, h, "out of order");

    let (mut s, h) = raw_upload_start();
    send_chunk(&mut s, "other", 0, vec![1; 10], true);
    expect_session_error(&mut s, h, "while u1 is streaming");

    let (mut s, h) = raw_upload_start();
    raw_request(&mut s, "u2", "device.info", None);
    expect_session_error(&mut s, h, "expected a StreamChunk");

    // A chunk outside any upload is a protocol error too (as any non-Request frame).
    let (mut s, h) = spawn_server(Fake::new(&["device.read"]), PeerClass::Host);
    raw_handshake(&mut s);
    send_chunk(&mut s, "zz", 0, vec![], true);
    expect_session_error(&mut s, h, "expected a Request frame");
}

#[test]
fn client_rejects_an_oversized_chunk_from_the_daemon() {
    // A misbehaving daemon: valid metadata, then a chunk over the limit.
    let (client_end, mut server_end) = pair();
    let h = thread::spawn(move || {
        let _hello = read_frame(&mut server_end).unwrap();
        write_frame(&mut server_end, &Frame { kind: Some(frame::Kind::HelloResponse(v1::HelloResponse { protocol_version: 1, ..Default::default() })) }).unwrap();
        let id = match read_frame(&mut server_end).unwrap().kind {
            Some(frame::Kind::Request(r)) => r.request_id,
            other => panic!("{other:?}"),
        };
        let meta = response::Result::LogsRead(v1::LogsReadInfo::default());
        write_frame(&mut server_end, &Frame { kind: Some(frame::Kind::Response(v1::Response { request_id: id.clone(), result: Some(meta) })) }).unwrap();
        send_chunk(&mut server_end, &id, 0, vec![0; MIB + 1], true);
    });
    let mut c = Client::handshake(client_end, "SER", &[]).unwrap();
    let (r, sizes, _) = download(&mut c, "daemon");
    assert_eq!(r.unwrap_err().code, ErrorCode::Transport);
    assert!(sizes.is_empty());
    // The connection is out of sync: later calls fail without touching the wire.
    let e = c.device_info(&NullLog).unwrap_err();
    assert_eq!(e.code, ErrorCode::Transport);
    assert!(e.reason.contains("reconnect"));
    h.join().unwrap();
}
