use adb_ultimate_protocol::v1::{frame, request, response, *};
use adb_ultimate_protocol::{read_frame, write_frame, FrameError, MAX_FRAME_LEN, PROTOCOL_VERSION};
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
