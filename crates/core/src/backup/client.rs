//! Host-side calls for `backup.*` (thin wrappers over the streaming client).

use std::io::{Read, Write};

use rhizome_protocol::v1::{self, request::Body, response};

use crate::client::Client;
use crate::error::{ApiError, ErrorCode};
use crate::oplog::OperationLog;

fn wrong(op: &str) -> ApiError {
    ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")
}

impl<S: Read + Write> Client<S> {
    /// `backup.create`: streams the `.rzb` archive of one app to `on_chunk`. `on_info` gets the
    /// metadata (file name, estimated size, ...) before the first chunk is delivered.
    pub fn backup_create<F>(&mut self, req: v1::BackupCreateRequest, on_chunk: F, log: &dyn OperationLog) -> Result<v1::BackupCreateInfo, ApiError>
    where
        F: FnMut(&[u8]) -> Result<(), ApiError>,
    {
        match self.call_download("backup.create", Some(Body::BackupCreate(req)), on_chunk, log)? {
            response::Result::BackupCreate(i) => Ok(i),
            _ => Err(wrong("backup.create")),
        }
    }

    /// `backup.restore`: uploads a `.rzb` archive from `data`.
    pub fn backup_restore<R: Read + ?Sized>(&mut self, req: v1::BackupRestoreRequest, data: &mut R, log: &dyn OperationLog) -> Result<v1::BackupRestoreResult, ApiError> {
        match self.call_upload("backup.restore", Some(Body::BackupRestore(req)), data, log)? {
            response::Result::BackupRestore(r) => Ok(r),
            _ => Err(wrong("backup.restore")),
        }
    }

    /// `backup.inspect`: uploads (part of) an archive, or names a device path with an empty upload.
    pub fn backup_inspect<R: Read + ?Sized>(&mut self, req: v1::BackupInspectRequest, data: &mut R, log: &dyn OperationLog) -> Result<v1::BackupInspectResult, ApiError> {
        match self.call_upload("backup.inspect", Some(Body::BackupInspect(req)), data, log)? {
            response::Result::BackupInspect(r) => Ok(r),
            _ => Err(wrong("backup.inspect")),
        }
    }
}

/// Converts a core inspection report into the wire result.
pub fn inspect_result(rep: &crate::backup::archive::InspectReport) -> v1::BackupInspectResult {
    let m = rep.manifest.as_ref();
    v1::BackupInspectResult {
        manifest_json: rep.manifest_json.clone(),
        package: m.map(|m| m.package.clone()).unwrap_or_default(),
        version_code: m.map_or(0, |m| m.version_code),
        version_name: m.map(|m| m.version_name.clone()).unwrap_or_default(),
        created_at_ms: m.map_or(0, |m| m.created_at_ms),
        parts: rep
            .parts
            .iter()
            .map(|p| v1::BackupPart { name: p.name.clone(), entries: p.entries, bytes: p.bytes, sha256: p.sha256.clone(), verified: p.verified, problem: p.problem.clone() })
            .collect(),
        complete: rep.complete,
        verified: rep.verified,
        problems: rep.problems.clone(),
        entries: rep.entries.iter().map(|e| v1::BackupEntry { path: e.path.clone(), r#type: e.kind.clone(), size: e.size, mode: e.mode }).collect(),
        entries_truncated: rep.entries_truncated,
    }
}
