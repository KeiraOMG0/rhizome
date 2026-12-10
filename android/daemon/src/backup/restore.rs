//! `backup.restore`: the worker that consumes the uploaded archive as it arrives.
//!
//! Order: manifest -> policy plan (installed state from apps.info) -> APKs staged (each
//! verified against the manifest's SHA-256) -> install when planned, before the first data
//! entry -> force-stop -> data extracted into per-part staging dirs -> trailer: every checksum
//! must match -> force-stop again -> swap each part -> restorecon. Any failure before the swap
//! leaves the app's data untouched (staging dirs are deleted); a failed swap is rolled back.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use rhizome_core::backup::archive::{ArchiveReader, Item};
use rhizome_core::backup::manifest::Manifest;
use rhizome_core::backup::policy::{excluded_reason, part_dir, plan_restore, Installed, RestoreOptions, RestorePlan, AID_EXT_DATA_RW, AID_EXT_OBB_RW};
use rhizome_core::stream::UploadSink;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, response};

use super::extract::Extractor;
use super::pipe::{ChunkReader, ThreadSink};
use super::sys;
use super::unix::Ctx;
use crate::{info, warn};

const OP: &str = "backup.restore";
const RESTORECON: &str = "/system/bin/restorecon";
/// Free space kept on top of a part's size.
const SPACE_MARGIN: u64 = 64 << 20;

/// One restore at a time (staging dirs, installs and stops of different restores must not mix).
static RUNNING: Mutex<()> = Mutex::new(());

pub fn start(ctx: &Arc<Ctx>, r: &v1::BackupRestoreRequest) -> Result<Box<dyn UploadSink>, ApiError> {
    if r.user > rhizome_core::backup::policy::MAX_USER {
        return Err(ApiError::new(ErrorCode::InvalidRequest, OP, format!("invalid Android user {}", r.user)));
    }
    if r.data_only && r.apk_only {
        return Err(ApiError::new(ErrorCode::InvalidRequest, OP, "data_only and apk_only exclude each other"));
    }
    if !r.expected_package.is_empty() {
        if let Some(why) = excluded_reason(&r.expected_package) {
            return Err(ApiError::new(ErrorCode::PermissionDenied, OP, why).target(&r.expected_package));
        }
    }
    let ctx = ctx.clone();
    let req = r.clone();
    let sink = ThreadSink::spawn(OP, move |reader| {
        let Ok(_guard) = RUNNING.try_lock() else {
            return Err(ApiError::new(ErrorCode::InvalidRequest, OP, "another restore is running; try again when it is done"));
        };
        let res = run(&ctx, &req, reader);
        match &res {
            Ok(response::Result::BackupRestore(r)) => info!("backup.restore {}: done (installed={}, parts {:?})", r.package, r.installed, r.restored_parts),
            Ok(_) => {}
            Err(e) => warn!("backup.restore failed: {} {}", e.code.as_str(), e.reason),
        }
        res
    })?;
    Ok(Box::new(sink))
}

fn io_err(e: io::Error, pkg: &str) -> ApiError {
    match e.get_ref().and_then(|i| i.downcast_ref::<ApiError>()) {
        Some(a) => a.clone(),
        None => {
            let code = match e.kind() {
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidInput => ErrorCode::InvalidRequest,
                io::ErrorKind::ConnectionAborted => ErrorCode::Transport,
                _ => ErrorCode::Internal,
            };
            ApiError::new(code, OP, e.to_string()).target(pkg)
        }
    }
}

/// Removes the APK staging directory whatever happens.
struct TmpDir(PathBuf);

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct State<'a> {
    ctx: &'a Ctx,
    req: &'a v1::BackupRestoreRequest,
    m: Manifest,
    plan: RestorePlan,
    apk_dir: Option<TmpDir>,
    staged_apks: Vec<String>,
    installed_now: bool,
    install_message: String,
    uid: u32,
    stopped: bool,
    parts: BTreeMap<String, Extractor>,
    id: u64,
    warnings: Vec<String>,
}

fn installed_of(d: &v1::AppDetail) -> Installed {
    let s = d.summary.clone().unwrap_or_default();
    Installed { version_code: s.version_code, uid: s.uid, signing_cert_sha256: d.signing_cert_sha256.clone(), system: s.system }
}

impl State<'_> {
    fn pkg(&self) -> &str {
        &self.m.package
    }

    fn err(&self, code: ErrorCode, msg: impl Into<String>) -> ApiError {
        ApiError::new(code, OP, msg).target(self.pkg())
    }

    /// Installs the staged APKs once (before any data is written).
    fn ensure_installed(&mut self) -> Result<(), ApiError> {
        if !self.plan.install || self.installed_now {
            return Ok(());
        }
        if self.staged_apks.len() != self.m.apks.len() {
            return Err(self.err(ErrorCode::InvalidRequest, "the archive does not contain every APK the manifest lists"));
        }
        // The APK must be signed by the certificate the manifest names (a mismatch means the
        // archive was assembled from different apps).
        match crate::apksig::cert_sha256(Path::new(&self.staged_apks[0])) {
            Ok(c) if !self.m.signing_cert_sha256.is_empty() && !self.m.signing_cert_sha256.contains(&c) => {
                return Err(self.err(ErrorCode::InvalidRequest, "base.apk is not signed by the certificate recorded in the manifest"));
            }
            Ok(_) => {}
            Err(e) => self.warnings.push(format!("could not read base.apk's signer ({e}); PackageManager verifies it")),
        }
        let r = self.ctx.install(self.pkg(), self.req.user, self.staged_apks.clone(), self.req.allow_downgrade)?;
        self.install_message = r.message;
        self.installed_now = true;
        self.apk_dir = None; // delete the staged APKs now
        let d = self.ctx.app_info(&self.m.package, self.req.user)?.ok_or_else(|| self.err(ErrorCode::Internal, "the app is not installed after the install"))?;
        self.uid = installed_of(&d).uid;
        info!("backup.restore {}: installed ({})", self.m.package, self.install_message);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), ApiError> {
        let pkg = self.m.package.clone();
        self.ctx.stop(&pkg, self.req.user).map_err(|e| self.err(e.code, format!("cannot force-stop the app: {}", e.reason)))?;
        self.stopped = true;
        Ok(())
    }

    fn extractor(&mut self, part: &str) -> Result<&mut Extractor, ApiError> {
        if !self.parts.contains_key(part) {
            let dir = part_dir(part, &self.m.package, self.req.user).ok_or_else(|| self.err(ErrorCode::InvalidRequest, format!("unknown part {part}")))?;
            let ext_gid = match part {
                "external" => Some(AID_EXT_DATA_RW),
                "obb" => Some(AID_EXT_OBB_RW),
                _ => None,
            };
            if !Path::new(&dir).is_dir() {
                match ext_gid {
                    // vold creates Android/data/<pkg> on demand; do the same (02770 app:ext gid).
                    Some(gid) => create_ext_dir(&dir, self.uid, gid).map_err(|e| self.err(ErrorCode::Internal, format!("cannot create {dir}: {e}")))?,
                    None => return Err(self.err(ErrorCode::NotFound, format!("{dir} does not exist (is the user unlocked? is the app installed?)"))),
                }
            }
            // External: keep the target's group (ext_data_rw / media_rw on sdcardfs devices).
            let x = Extractor::new(part, Path::new(&dir), self.uid, None, self.id).map_err(|e| self.err(ErrorCode::Internal, format!("cannot prepare {dir}: {e}")))?;
            let need = self.m.parts.iter().find(|p| p.name == part).map_or(0, |p| p.estimated_bytes) + SPACE_MARGIN;
            if let Ok(free) = x.free_bytes() {
                if free < need {
                    return Err(self.err(ErrorCode::InvalidRequest, format!("not enough free space for {part}: {free} bytes free, about {need} needed")));
                }
            }
            self.parts.insert(part.to_string(), x);
        }
        Ok(self.parts.get_mut(part).expect("inserted"))
    }
}

fn create_ext_dir(dir: &str, uid: u32, gid: u32) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let p = Path::new(dir);
    let parent = p.parent().ok_or_else(|| io::Error::other("no parent"))?;
    let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| io::Error::other("bad name"))?;
    let pfd = sys::open_dir(parent)?;
    let n = sys::c(name)?;
    sys::mkdir_at(pfd.as_raw_fd(), &n, 0o700)?;
    let fd = sys::open_subdir(pfd.as_raw_fd(), &n)?;
    sys::fchown(fd.as_raw_fd(), uid, gid)?;
    sys::fchmod(fd.as_raw_fd(), 0o2770)?;
    if let Some(l) = sys::get_xattr_fd(pfd.as_raw_fd(), sys::XATTR_SELINUX) {
        let _ = sys::set_xattr_fd(fd.as_raw_fd(), sys::XATTR_SELINUX, &l);
    }
    Ok(())
}

/// `restorecon -RF <dir>`: libselinux labels /data/user*/<pkg> from seapp_contexts and the
/// package's seinfo in packages.list (installd's own rule), incl. the MLS categories.
fn restorecon(dir: &Path) -> Result<(), String> {
    if !Path::new(RESTORECON).exists() {
        return Err(format!("{RESTORECON} not found"));
    }
    let st = Command::new(RESTORECON).arg("-RF").arg(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| e.to_string())?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("exited with {st}"))
    }
}

fn run(ctx: &Ctx, req: &v1::BackupRestoreRequest, reader: ChunkReader) -> Result<response::Result, ApiError> {
    let mut ar = ArchiveReader::open(reader).map_err(|e| io_err(e, ""))?;
    let m = ar.manifest().clone();
    let installed = ctx.app_info(&m.package, req.user)?;
    let inst = installed.as_ref().map(installed_of);
    let opts = RestoreOptions {
        reinstall: req.reinstall,
        force: req.force,
        data_only: req.data_only,
        apk_only: req.apk_only,
        allow_downgrade: req.allow_downgrade,
        allow_system: req.allow_system,
        expected_package: req.expected_package.clone(),
        user: req.user,
    };
    let plan = plan_restore(&m, inst.as_ref(), &opts).map_err(|why| {
        let code = if excluded_reason(&m.package).is_some() || why.contains("system app") { ErrorCode::PermissionDenied } else { ErrorCode::InvalidRequest };
        ApiError::new(code, OP, why).target(&m.package)
    })?;
    info!("backup.restore {}: install={} data={} (backup version {})", m.package, plan.install, plan.restore_data, m.version_code);
    let id = sys::random_u64();
    let apk_dir = if plan.install {
        let d = ctx.tmp_dir.join(format!("restore-{id:016x}"));
        std::fs::create_dir_all(&d).map_err(|e| ApiError::new(ErrorCode::Internal, OP, format!("cannot create {}: {e}", d.display())))?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
        Some(TmpDir(d))
    } else {
        None
    };
    let mut st = State {
        ctx,
        req,
        warnings: plan.warnings.clone(),
        plan,
        m,
        apk_dir,
        staged_apks: vec![],
        installed_now: false,
        install_message: String::new(),
        uid: inst.as_ref().map_or(0, |i| i.uid),
        stopped: false,
        parts: BTreeMap::new(),
        id,
    };
    let pkg = st.m.package.clone();
    loop {
        match ar.next_item().map_err(|e| io_err(e, &pkg))? {
            Item::Apk(a) => {
                if let Some(dir) = &st.apk_dir {
                    let path = dir.0.join(&a.name);
                    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| st.err(ErrorCode::Internal, format!("cannot stage {}: {e}", a.name)))?;
                    ar.copy_data(&mut f).map_err(|e| io_err(e, &pkg))?;
                    f.sync_all().map_err(|e| st.err(ErrorCode::Internal, e.to_string()))?;
                    st.staged_apks.push(path.to_string_lossy().into_owned());
                }
                // otherwise skipped: next_item() still reads and verifies it
            }
            Item::Entry { part, meta } => {
                if !st.plan.restore_data {
                    continue;
                }
                // The APK digest is checked when the next item is read, i.e. now: install first.
                st.ensure_installed()?;
                if !st.stopped {
                    st.stop()?;
                }
                let x = st.extractor(&part)?;
                x.extract(&meta, &mut ar).map_err(|e| io_err(e, &pkg))?;
            }
            Item::End => break,
        }
    }
    if !ar.problems().is_empty() {
        return Err(st.err(ErrorCode::InvalidRequest, format!("the archive failed verification; nothing was restored: {}", ar.problems().join("; "))));
    }
    st.ensure_installed()?;
    let mut restored = vec![];
    let (mut entries, mut bytes) = (0, 0);
    let mut selinux = vec![];
    if st.plan.restore_data {
        // Parts the manifest lists but that had no entries (empty dirs) get an empty extractor
        // so their contents are replaced too.
        for p in st.m.parts.clone() {
            st.extractor(&p.name)?;
        }
        st.stop()?;
        let names: Vec<String> = st.parts.keys().cloned().collect();
        for name in names {
            let keep = st.m.parts.iter().find(|p| p.name == name).map(|p| p.excluded.clone()).unwrap_or_default();
            let x = st.parts.get_mut(&name).expect("present");
            for s in x.skipped.drain(..) {
                st.warnings.push(s);
            }
            let w = x.swap(&keep).map_err(|e| {
                ApiError::new(ErrorCode::Internal, OP, format!("swapping in {name} failed and was rolled back: {e}{}", if restored.is_empty() { String::new() } else { format!("; already restored: {}", restored.join(", ")) } )).target(&pkg)
            })?;
            entries += x.entries;
            bytes += x.bytes;
            let target = x.target.clone();
            st.warnings.extend(w);
            restored.push(name.clone());
            if name == "ce" || name == "de" {
                match restorecon(&target) {
                    Ok(()) => selinux.push(format!("{name}: restorecon -RF ok")),
                    Err(e) => {
                        selinux.push(format!("{name}: labels copied from {} (restorecon failed: {e})", target.display()));
                        st.warnings.push(format!("restorecon {}: {e}", target.display()));
                    }
                }
            } else {
                selinux.push(format!("{name}: labels copied from {}", target.display()));
            }
        }
    }
    Ok(response::Result::BackupRestore(v1::BackupRestoreResult {
        package: pkg,
        installed: st.installed_now,
        install_message: st.install_message.clone(),
        restored_parts: restored,
        entries,
        bytes,
        uid: st.uid,
        selinux: selinux.join("; "),
        warnings: st.warnings.clone(),
        manifest_json: String::from_utf8_lossy(ar.manifest_json()).into_owned(),
    }))
}
