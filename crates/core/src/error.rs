//! Structured errors. Never a bare "Error" / "Command failed".
//!
//! JSON shape (stable, used by `--json`):
//! `{"error":"PERMISSION_DENIED","operation":"...","target":"...","reason":"...",
//!   "required_capability":"...","backend":"..."}` with empty fields omitted.

use std::fmt;

use adb_ultimate_protocol::v1;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    PermissionDenied,
    CapabilityUnavailable,
    UnsupportedOperation,
    InvalidRequest,
    ProtocolVersionMismatch,
    Internal,
    NotFound,
    Timeout,
    DaemonUnavailable,
    Transport,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::PermissionDenied => "PERMISSION_DENIED",
            ErrorCode::CapabilityUnavailable => "CAPABILITY_UNAVAILABLE",
            ErrorCode::UnsupportedOperation => "UNSUPPORTED_OPERATION",
            ErrorCode::InvalidRequest => "INVALID_REQUEST",
            ErrorCode::ProtocolVersionMismatch => "PROTOCOL_VERSION_MISMATCH",
            ErrorCode::Internal => "INTERNAL",
            ErrorCode::NotFound => "NOT_FOUND",
            ErrorCode::Timeout => "TIMEOUT",
            ErrorCode::DaemonUnavailable => "DAEMON_UNAVAILABLE",
            ErrorCode::Transport => "TRANSPORT",
        }
    }
}

impl From<v1::ErrorCode> for ErrorCode {
    fn from(c: v1::ErrorCode) -> Self {
        use v1::ErrorCode as W;
        match c {
            W::PermissionDenied => Self::PermissionDenied,
            W::CapabilityUnavailable => Self::CapabilityUnavailable,
            W::UnsupportedOperation => Self::UnsupportedOperation,
            W::InvalidRequest => Self::InvalidRequest,
            W::ProtocolVersionMismatch => Self::ProtocolVersionMismatch,
            W::NotFound => Self::NotFound,
            W::Timeout => Self::Timeout,
            W::DaemonUnavailable => Self::DaemonUnavailable,
            W::Transport => Self::Transport,
            // An unspecified code from a peer is a protocol bug on their side.
            W::Internal | W::Unspecified => Self::Internal,
        }
    }
}

impl From<ErrorCode> for v1::ErrorCode {
    fn from(c: ErrorCode) -> Self {
        use v1::ErrorCode as W;
        match c {
            ErrorCode::PermissionDenied => W::PermissionDenied,
            ErrorCode::CapabilityUnavailable => W::CapabilityUnavailable,
            ErrorCode::UnsupportedOperation => W::UnsupportedOperation,
            ErrorCode::InvalidRequest => W::InvalidRequest,
            ErrorCode::ProtocolVersionMismatch => W::ProtocolVersionMismatch,
            ErrorCode::Internal => W::Internal,
            ErrorCode::NotFound => W::NotFound,
            ErrorCode::Timeout => W::Timeout,
            ErrorCode::DaemonUnavailable => W::DaemonUnavailable,
            ErrorCode::Transport => W::Transport,
        }
    }
}

fn is_empty(s: &str) -> bool {
    s.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    #[serde(rename = "error")]
    pub code: ErrorCode,
    pub operation: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub target: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub required_capability: String,
    #[serde(default, skip_serializing_if = "is_empty")]
    pub backend: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, operation: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            code,
            operation: operation.into(),
            target: String::new(),
            reason: reason.into(),
            required_capability: String::new(),
            backend: String::new(),
        }
    }
    pub fn target(mut self, t: impl Into<String>) -> Self {
        self.target = t.into();
        self
    }
    pub fn capability(mut self, c: impl Into<String>) -> Self {
        self.required_capability = c.into();
        self
    }
    pub fn backend(mut self, b: impl Into<String>) -> Self {
        self.backend = b.into();
        self
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("ApiError always serializes")
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} ({})", self.code.as_str(), self.reason, self.operation)?;
        if !self.target.is_empty() {
            write!(f, " target={}", self.target)?;
        }
        if !self.required_capability.is_empty() {
            write!(f, " requires={}", self.required_capability)?;
        }
        if !self.backend.is_empty() {
            write!(f, " backend={}", self.backend)?;
        }
        Ok(())
    }
}

impl std::error::Error for ApiError {}

impl From<v1::Error> for ApiError {
    fn from(e: v1::Error) -> Self {
        let code = v1::ErrorCode::try_from(e.code).unwrap_or(v1::ErrorCode::Unspecified).into();
        Self {
            code,
            operation: e.operation,
            target: e.target,
            reason: e.reason,
            required_capability: e.required_capability,
            backend: e.backend,
        }
    }
}

impl From<ApiError> for v1::Error {
    fn from(e: ApiError) -> Self {
        Self {
            code: v1::ErrorCode::from(e.code) as i32,
            operation: e.operation,
            target: e.target,
            reason: e.reason,
            required_capability: e.required_capability,
            backend: e.backend,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_matches_spec_shape() {
        let e = ApiError::new(ErrorCode::PermissionDenied, "packages.disable", "package manager denied the requested operation")
            .target("com.example.app")
            .capability("packages.manage")
            .backend("shizuku");
        let v: serde_json::Value = serde_json::from_str(&e.to_json()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "error": "PERMISSION_DENIED",
                "operation": "packages.disable",
                "target": "com.example.app",
                "reason": "package manager denied the requested operation",
                "required_capability": "packages.manage",
                "backend": "shizuku"
            })
        );
    }

    #[test]
    fn empty_optional_fields_are_omitted_and_restored() {
        let e = ApiError::new(ErrorCode::Timeout, "device.info", "no reply in 5s");
        let s = e.to_json();
        assert_eq!(s, r#"{"error":"TIMEOUT","operation":"device.info","reason":"no reply in 5s"}"#);
        assert_eq!(serde_json::from_str::<ApiError>(&s).unwrap(), e);
    }

    #[test]
    fn wire_roundtrip_preserves_every_field() {
        let e = ApiError::new(ErrorCode::CapabilityUnavailable, "op", "why").target("t").capability("c").backend("b");
        let wire: v1::Error = e.clone().into();
        assert_eq!(ApiError::from(wire), e);
    }

    #[test]
    fn every_code_survives_wire_conversion() {
        use ErrorCode::*;
        for c in [PermissionDenied, CapabilityUnavailable, UnsupportedOperation, InvalidRequest, ProtocolVersionMismatch, Internal, NotFound, Timeout, DaemonUnavailable, Transport] {
            assert_eq!(ErrorCode::from(v1::ErrorCode::from(c)), c);
            // serde name and as_str agree
            assert_eq!(serde_json::to_value(c).unwrap(), serde_json::Value::String(c.as_str().into()));
        }
    }

    #[test]
    fn unknown_wire_code_maps_to_internal() {
        let wire = v1::Error { code: 9999, ..Default::default() };
        assert_eq!(ApiError::from(wire).code, ErrorCode::Internal);
    }
}
