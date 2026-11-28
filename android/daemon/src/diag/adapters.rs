//! Sources that forward to another process:
//!
//! - `android`: the framework helper worker ("framework"), op `diag.<topic>` with the same
//!   DiagRequest body; it answers with the topic's result message (`meta` empty: the layer
//!   fills it). UNSUPPORTED_OPERATION from an older helper, or no helper at all, makes the
//!   chain fall through.
//! - `module:<pkg>`: an enabled root module's worker op `source.<topic>`; the DiagRequest is
//!   serialized into `ModuleCall.payload` and `ModuleResult.payload` is decoded as the
//!   topic's result message.

use std::sync::Arc;
use std::time::Duration;

use prost::Message;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request, response::Result as R};

use super::{Ctx, ModuleSources, Source, Topic};
use crate::helper;
use crate::workers::Workers;

/// How long one helper call may take (the first call also starts the JVM).
pub const ANDROID_TIMEOUT: Duration = Duration::from_secs(20);

/// The `android` source.
pub struct AndroidSource {
    pub workers: Arc<Workers>,
}

impl Source for AndroidSource {
    fn name(&self) -> &str {
        super::ANDROID
    }
    fn topics(&self) -> &[Topic] {
        &[Topic::Services, Topic::Battery, Topic::Thermal, Topic::Display, Topic::Storage, Topic::Network]
    }
    fn available(&self) -> bool {
        self.workers.get(helper::FRAMEWORK).is_some()
    }
    fn fetch(&self, ctx: &Ctx<'_>) -> Result<R, ApiError> {
        let Some(h) = self.workers.get(helper::FRAMEWORK) else {
            return Err(ApiError::new(ErrorCode::CapabilityUnavailable, ctx.op, "framework helper is not installed").backend(super::ANDROID));
        };
        let req = v1::Request {
            request_id: rhizome_core::request_id::new_request_id(),
            operation: ctx.topic.operation(),
            device: String::new(),
            body: Some(request::Body::Diag(ctx.req.clone())),
        };
        h.call(&req, ANDROID_TIMEOUT).map_err(|mut e| {
            e.operation = ctx.op.to_string();
            e
        })
    }
}

/// Calls `module:<package>` for `ctx.topic` and decodes its answer.
pub fn module_fetch(m: &dyn ModuleSources, package: &str, ctx: &Ctx<'_>) -> Result<R, ApiError> {
    let backend = format!("{}{package}", super::MODULE_SOURCE_PREFIX);
    if !m.declared().iter().any(|(p, t)| p == package && t.contains(&ctx.topic)) {
        return Err(ApiError::new(ErrorCode::CapabilityUnavailable, ctx.op, "the module is not enabled with root or does not declare this topic").backend(backend));
    }
    let payload = m.call_source(package, ctx.topic, ctx.req.encode_to_vec()).map_err(|mut e| {
        e.operation = ctx.op.to_string();
        e
    })?;
    ctx.topic.decode(&payload).map_err(|e| ApiError::new(ErrorCode::Internal, ctx.op, format!("cannot decode the module's {} answer: {e}", ctx.topic.name())).backend(backend))
}
