//! Host-side RPC client over any `Read + Write` stream.

use std::io::{Read, Write};
use std::time::Instant;

use rhizome_protocol::v1::{self, frame, request, response, Frame};
use rhizome_protocol::{read_frame, write_frame, FrameError, PROTOCOL_VERSION};

use crate::error::{ApiError, ErrorCode};
use crate::oplog::{OperationLog, OperationRecord};
use crate::request_id::new_request_id;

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
                Ok(Self { stream, hello: h, device: device.into() })
            }
            Frame { kind: Some(frame::Kind::Error(e)) } => Err(e.into()),
            _ => Err(ApiError::new(ErrorCode::Transport, "handshake", "daemon sent an unexpected frame")),
        }
    }

    pub fn hello(&self) -> &v1::HelloResponse {
        &self.hello
    }

    pub fn call(&mut self, operation: &str, body: Option<request::Body>, log: &dyn OperationLog) -> Result<response::Result, ApiError> {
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
        let req = v1::Request { request_id: id.into(), operation: operation.into(), device: self.device.clone(), body };
        write_frame(&mut self.stream, &Frame { kind: Some(frame::Kind::Request(req)) }).map_err(|e| transport_err(operation, e))?;
        match read_frame(&mut self.stream).map_err(|e| transport_err(operation, e))? {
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
}
