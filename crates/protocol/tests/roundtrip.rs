use rhizome_protocol::v1::{frame, request, response, *};
use rhizome_protocol::{read_frame, write_frame, FrameError, MAX_CHUNK_DATA, MAX_FRAME_LEN, PROTOCOL_VERSION};
use std::io::Cursor;

fn roundtrip(f: Frame) -> Frame {
    let mut buf = Vec::new();
    write_frame(&mut buf, &f).unwrap();
    read_frame(&mut Cursor::new(buf)).unwrap()
}

#[test]
fn hello_roundtrip() {
    let f = Frame {
        kind: Some(frame::Kind::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            client_name: "test".into(),
            client_version: "0.0.0".into(),
            requested_capabilities: vec!["device.read".into()],
        })),
    };
    assert_eq!(roundtrip(f.clone()), f);
}

#[test]
fn request_and_response_roundtrip() {
    let req = Frame {
        kind: Some(frame::Kind::Request(Request {
            request_id: "abc".into(),
            operation: "device.info".into(),
            device: "SERIAL".into(),
            body: Some(request::Body::DeviceInfo(DeviceInfoRequest {})),
        })),
    };
    assert_eq!(roundtrip(req.clone()), req);

    let resp = Frame {
        kind: Some(frame::Kind::Response(Response {
            request_id: "abc".into(),
            result: Some(response::Result::Error(Error {
                code: ErrorCode::PermissionDenied as i32,
                operation: "device.info".into(),
                reason: "nope".into(),
                ..Default::default()
            })),
        })),
    };
    assert_eq!(roundtrip(resp.clone()), resp);
}

#[test]
fn multiple_frames_on_one_stream() {
    let a = Frame { kind: Some(frame::Kind::Hello(Hello::default())) };
    let b = Frame { kind: Some(frame::Kind::Error(Error::default())) };
    let mut buf = Vec::new();
    write_frame(&mut buf, &a).unwrap();
    write_frame(&mut buf, &b).unwrap();
    let mut c = Cursor::new(buf);
    assert_eq!(read_frame(&mut c).unwrap(), a);
    assert_eq!(read_frame(&mut c).unwrap(), b);
    assert!(matches!(read_frame(&mut c), Err(FrameError::Closed)));
}

#[test]
fn oversized_length_prefix_is_rejected_without_allocating() {
    let mut buf = (MAX_FRAME_LEN + 1).to_be_bytes().to_vec();
    buf.extend_from_slice(&[0; 8]);
    assert!(matches!(read_frame(&mut Cursor::new(buf)), Err(FrameError::TooLarge(_))));
}

#[test]
fn truncated_body_is_an_io_error_not_a_panic() {
    let mut buf = 10u32.to_be_bytes().to_vec();
    buf.extend_from_slice(&[1, 2, 3]);
    assert!(matches!(read_frame(&mut Cursor::new(buf)), Err(FrameError::Io(_))));
}

#[test]
fn garbage_body_is_a_decode_error() {
    let mut buf = 3u32.to_be_bytes().to_vec();
    buf.extend_from_slice(&[0xff, 0xff, 0xff]);
    assert!(matches!(read_frame(&mut Cursor::new(buf)), Err(FrameError::Decode(_))));
}

#[test]
fn stream_chunk_roundtrip_keeps_bytes_and_flags() {
    let data: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
    let f = Frame { kind: Some(frame::Kind::StreamChunk(StreamChunk { request_id: "r1".into(), seq: 7, data: data.clone(), last: true })) };
    match roundtrip(f.clone()).kind {
        Some(frame::Kind::StreamChunk(c)) => {
            assert_eq!(c.request_id, "r1");
            assert_eq!(c.seq, 7);
            assert_eq!(c.data, data);
            assert!(c.last);
        }
        other => panic!("expected a chunk, got {other:?}"),
    }
    let empty_last = Frame { kind: Some(frame::Kind::StreamChunk(StreamChunk { request_id: "r1".into(), seq: 0, data: vec![], last: true })) };
    assert_eq!(roundtrip(empty_last.clone()), empty_last);
    let ready = Frame { kind: Some(frame::Kind::StreamReady(StreamReady { request_id: "r1".into() })) };
    assert_eq!(roundtrip(ready.clone()), ready);
}

#[test]
fn a_full_chunk_fits_in_one_frame() {
    assert!(MAX_CHUNK_DATA * 2 < MAX_FRAME_LEN as usize);
    let f = Frame {
        kind: Some(frame::Kind::StreamChunk(StreamChunk { request_id: "x".repeat(64), seq: u64::MAX, data: vec![0xAB; MAX_CHUNK_DATA], last: true })),
    };
    let mut buf = Vec::new();
    write_frame(&mut buf, &f).unwrap();
    assert!(buf.len() < MAX_FRAME_LEN as usize);
    assert_eq!(read_frame(&mut Cursor::new(buf)).unwrap(), f);
}

#[test]
fn unknown_frame_arm_decodes_as_empty_kind() {
    // What an older peer sees for a newer oneof arm: a frame with no known kind, not an error.
    // Field 99, wire type 2 (length-delimited), 1 byte payload.
    let body = [0x9a, 0x06, 0x01, 0x00];
    let mut buf = (body.len() as u32).to_be_bytes().to_vec();
    buf.extend_from_slice(&body);
    assert_eq!(read_frame(&mut Cursor::new(buf)).unwrap().kind, None);
}
