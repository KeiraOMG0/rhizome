//! `backup.create`: plan (apps.info, APK digests, stop, part estimates), answer with the
//! metadata, then stream the archive from a producer thread.

use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;

use rhizome_core::backup::archive::{hex, ArchiveWriter};
use rhizome_core::backup::manifest::{is_apk_name, ApkInfo, Manifest, Options, PartInfo, FORMAT, FORMAT_VERSION};
use rhizome_core::backup::policy::{excluded_dirs, excluded_reason, file_name, part_dir};
use rhizome_core::capability::is_package_name;
use rhizome_core::stream::Download;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, response};
use sha2::{Digest, Sha256};

use super::pipe::{pipe, PipeWriter};
use super::sys::{self, Visit};
use super::unix::Ctx;
use crate::{info, warn};

const OP: &str = "backup.create";

fn sha256_file(path: &str) -> io::Result<(u64, String)> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            return Ok((n, hex(&h.finalize())));
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
}

struct PlannedPart {
    info: PartInfo,
    dir: String,
}

pub fn create(ctx: &Arc<Ctx>, r: &v1::BackupCreateRequest) -> Result<Download<'static>, ApiError> {
    let pkg = r.package.as_str();
    if !is_package_name(pkg) {
        return Err(ApiError::new(ErrorCode::InvalidRequest, OP, "invalid package name").target(pkg));
    }
    if r.user > rhizome_core::backup::policy::MAX_USER {
        return Err(ApiError::new(ErrorCode::InvalidRequest, OP, format!("invalid Android user {}", r.user)).target(pkg));
    }
    if let Some(why) = excluded_reason(pkg) {
        return Err(ApiError::new(ErrorCode::PermissionDenied, OP, why).target(pkg));
    }
    let detail = ctx.app_info(pkg, r.user)?.ok_or_else(|| ApiError::new(ErrorCode::NotFound, OP, format!("package is not installed for user {}", r.user)).target(pkg))?;
    let summary = detail.summary.clone().unwrap_or_default();
    let mut warnings = vec![];
    if summary.system {
        if !r.allow_system {
            return Err(ApiError::new(ErrorCode::PermissionDenied, OP, "system app: pass allow_system to back up its data (restoring system apps can break the OS)").target(pkg));
        }
        warnings.push("system app: only its data and any APKs under /data/app (updates) are backed up".to_string());
    }

    // APKs: digests now (the manifest comes first in the stream); verified again while streaming.
    let mut apks = vec![];
    let mut apk_paths = vec![];
    for p in &detail.apk_paths {
        if summary.system && !p.starts_with("/data/app/") {
            continue;
        }
        let name = Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if !is_apk_name(&name) {
            warnings.push(format!("{p}: unusual APK name, not backed up"));
            continue;
        }
        if apks.is_empty() && name != "base.apk" {
            warnings.push(format!("{p}: the first APK is not base.apk; APKs not backed up"));
            break;
        }
        let (size, sha256) = sha256_file(p).map_err(|e| ApiError::new(ErrorCode::Internal, OP, format!("cannot read {p}: {e}")).target(pkg))?;
        apks.push(ApkInfo { name, size, sha256 });
        apk_paths.push(p.clone());
    }

    let stopped = if r.no_stop {
        warnings.push("the app was not stopped; its data may be inconsistent".into());
        false
    } else {
        ctx.stop(pkg, r.user).map_err(|e| ApiError::new(e.code, OP, format!("cannot force-stop the app first ({}); use no_stop to back it up while it runs", e.reason)).target(pkg))?;
        true
    };

    let mut parts = vec![];
    for (name, wanted) in [("ce", true), ("de", true), ("external", r.include_external), ("obb", r.include_obb)] {
        if !wanted {
            continue;
        }
        let dir = part_dir(name, pkg, r.user).expect("valid package");
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => {}
            _ => {
                warnings.push(format!("{name}: {dir} does not exist; nothing to back up"));
                continue;
            }
        }
        let excluded = excluded_dirs(name, r.include_cache);
        let (mut bytes, mut entries) = (0u64, 0u64);
        let walked = sys::walk(Path::new(&dir), &excluded, false, &mut |v| {
            if let Visit::Entry(m, _) = v {
                bytes += m.size;
                entries += 1;
            }
            Ok(())
        });
        if let Err(e) = walked {
            return Err(ApiError::new(ErrorCode::Internal, OP, format!("cannot read {dir}: {e}")).target(pkg));
        }
        parts.push(PlannedPart { info: PartInfo { name: name.into(), source: dir.clone(), excluded, estimated_bytes: bytes, estimated_entries: entries }, dir });
    }

    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let m = Manifest {
        format: FORMAT.into(),
        format_version: FORMAT_VERSION,
        package: pkg.into(),
        label: summary.label.clone(),
        version_code: summary.version_code,
        version_name: summary.version_name.clone(),
        signing_cert_sha256: detail.signing_cert_sha256.clone(),
        uid: summary.uid,
        user: r.user,
        system_app: summary.system,
        target_sdk: detail.target_sdk,
        min_sdk: detail.min_sdk,
        android_sdk: ctx.android_api,
        android_release: ctx.android_release.clone(),
        device_model: ctx.model.clone(),
        created_at_ms: now,
        created_by: format!("rhizome {}", rhizome_core::VERSION),
        compression: "gzip".into(),
        app_stopped: stopped,
        options: Options { include_cache: r.include_cache, external: r.include_external, obb: r.include_obb },
        apks,
        parts: parts.iter().map(|p| p.info.clone()).collect(),
        warnings: warnings.clone(),
    };
    m.validate().map_err(|e| ApiError::new(ErrorCode::Internal, OP, format!("manifest: {e}")).target(pkg))?;
    let info = v1::BackupCreateInfo {
        package: pkg.into(),
        file_name: file_name(pkg, m.version_code, now),
        version_code: m.version_code,
        version_name: m.version_name.clone(),
        estimated_bytes: m.apks.iter().map(|a| a.size).sum::<u64>() + m.parts.iter().map(|p| p.estimated_bytes).sum::<u64>(),
        parts: m.parts.iter().map(|p| p.name.clone()).collect(),
        apks: m.apks.iter().map(|a| a.name.clone()).collect(),
        manifest_json: m.to_json(),
        stopped,
        warnings,
    };
    info!("backup.create {pkg}: {} APK(s), parts {:?}, ~{} bytes", m.apks.len(), info.parts, info.estimated_bytes);

    let (mut w, reader) = pipe(OP);
    let level = r.compression_level;
    let package = pkg.to_string();
    std::thread::Builder::new()
        .name("backup-create".into())
        .spawn(move || match produce(&mut w, level, &m, &apk_paths, &parts) {
            Ok(()) => {
                if w.end().is_ok() {
                    info!("backup.create {package}: done");
                }
            }
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => warn!("backup.create {package}: client stopped reading"),
            Err(e) => {
                warn!("backup.create {package} failed: {e}");
                w.fail(ApiError::new(ErrorCode::Internal, OP, format!("backup failed: {e}")).target(&package));
            }
        })
        .map_err(|e| ApiError::new(ErrorCode::Internal, OP, format!("cannot start the backup thread: {e}")))?;
    Ok(Download::new(response::Result::BackupCreate(info), Box::new(reader)))
}

fn produce(w: &mut PipeWriter, level: u32, m: &Manifest, apk_paths: &[String], parts: &[PlannedPart]) -> io::Result<()> {
    let mut aw = ArchiveWriter::new(w, level, m)?;
    for (apk, path) in m.apks.iter().zip(apk_paths) {
        let mut f = std::fs::File::open(path)?;
        aw.append_apk(apk, &mut f)?;
    }
    for p in parts {
        aw.begin_part(&p.info.name);
        sys::walk(Path::new(&p.dir), &p.info.excluded, true, &mut |v| {
            match v {
                Visit::Entry(meta, Some(f)) => {
                    aw.append(meta, f)?;
                }
                Visit::Entry(meta, None) => {
                    aw.append(meta, &mut io::empty())?;
                }
                Visit::Skipped(why) => aw.warn(format!("{}/{why}", p.info.name)),
            }
            Ok(())
        })?;
    }
    aw.finish()?;
    Ok(())
}
