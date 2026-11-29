//! `apps.install` from an upload: the APK's bytes arrive as an upload stream (docs/PROTOCOL.md
//! "Streaming") instead of a path on the device, so a client needs only `packages.manage` (no
//! `fs.push` / `files.write`).
//!
//! The bytes go to a daemon-owned temporary file in `<state>/tmp` (directory 0700, file 0600,
//! created with `O_CREAT|O_EXCL|O_NOFOLLOW`, name chosen by the daemon). After exactly `size`
//! bytes arrived the file is fsync'ed and handed to the framework helper's normal install path;
//! the file is **always** deleted afterwards: on success, on failure, on a short or long upload
//! and when the client disconnects (the sink is dropped).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use rhizome_core::stream::UploadSink;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, response};

pub const OP: &str = "apps.install";
/// Largest APK accepted from an upload.
pub const MAX_APK: u64 = 2 << 30;
/// Free space kept in reserve on the state partition (on top of the APK itself).
const SPARE: u64 = 64 << 20;

/// Installs the APK at the given path (the helper call). Its result is the operation's result.
pub type Installer<'a> = Box<dyn FnOnce(&Path) -> Result<response::Result, ApiError> + 'a>;

/// The temporary APK; deleted when dropped.
struct TempApk {
    path: PathBuf,
    file: Option<File>,
}

impl Drop for TempApk {
    fn drop(&mut self) {
        self.file = None;
        let _ = fs::remove_file(&self.path);
    }
}

pub struct InstallUpload<'a> {
    tmp: TempApk,
    size: u64,
    written: u64,
    install: Installer<'a>,
}

fn invalid(why: String) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, OP, why).backend("packagemanager")
}

fn internal(why: String) -> ApiError {
    ApiError::new(ErrorCode::Internal, OP, why).backend("packagemanager")
}

fn prepare_dir(d: &Path) -> std::io::Result<()> {
    fs::create_dir_all(d)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(d, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(unix)]
fn free_bytes(f: &File) -> Option<u64> {
    use std::os::fd::AsRawFd;
    // SAFETY: a zeroed statvfs is a valid out-parameter; the fd is open.
    let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::fstatvfs(f.as_raw_fd(), &mut vfs) } == 0).then(|| vfs.f_bavail as u64 * vfs.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_bytes(_f: &File) -> Option<u64> {
    None
}

/// Checks the request and creates the temporary file. Any `Err` here refuses the upload before
/// the client sends a byte. `tmp_dir` is `<state>/tmp`.
pub fn begin<'a>(tmp_dir: Option<&Path>, r: &v1::AppInstallRequest, install: Installer<'a>) -> Result<InstallUpload<'a>, ApiError> {
    if r.size == 0 {
        return Err(invalid("size is required for an upload (the APK's exact byte count)".into()));
    }
    if r.size > MAX_APK {
        return Err(invalid(format!("the APK is {} bytes; uploads are limited to {} bytes (2 GiB)", r.size, MAX_APK)));
    }
    let Some(dir) = tmp_dir else {
        return Err(ApiError::new(ErrorCode::CapabilityUnavailable, OP, "this daemon has no state directory for uploads; push the APK and install it from its path").backend("packagemanager"));
    };
    prepare_dir(dir).map_err(|e| internal(format!("cannot prepare {}: {e}", dir.display())))?;
    let path = dir.join(format!("install-{}.apk", rhizome_core::request_id::new_request_id()));
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = o.open(&path).map_err(|e| internal(format!("cannot create the temporary file {}: {e}", path.display())))?;
    let tmp = TempApk { path, file: Some(file) };
    if let Some(avail) = tmp.file.as_ref().and_then(free_bytes) {
        if avail < r.size.saturating_add(SPARE) {
            return Err(invalid(format!("not enough free space for the upload: {} bytes + 64 MiB margin needed, {avail} available", r.size)));
        }
    }
    Ok(InstallUpload { tmp, size: r.size, written: 0, install })
}

impl InstallUpload<'_> {
    /// Path of the temporary file (tests).
    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.tmp.path
    }
}

impl UploadSink for InstallUpload<'_> {
    fn write(&mut self, data: &[u8]) -> Result<(), ApiError> {
        if self.written + data.len() as u64 > self.size {
            return Err(invalid(format!("received more than the announced {} bytes; nothing was installed", self.size)));
        }
        let f = self.tmp.file.as_mut().ok_or_else(|| internal("temporary file already closed".into()))?;
        f.write_all(data).map_err(|e| internal(format!("cannot write the temporary file: {e}")))?;
        self.written += data.len() as u64;
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<response::Result, ApiError> {
        if self.written != self.size {
            return Err(invalid(format!("received {} bytes, expected exactly {}; nothing was installed", self.written, self.size)));
        }
        let f = self.tmp.file.take().ok_or_else(|| internal("temporary file already closed".into()))?;
        f.sync_all().map_err(|e| internal(format!("cannot sync the temporary file: {e}")))?;
        drop(f);
        let this = *self;
        let InstallUpload { tmp, install, .. } = this;
        let r = install(&tmp.path);
        drop(tmp); // always deleted, whatever the helper did
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> (Dir, PathBuf) {
        let d = std::env::temp_dir().join(format!("rz-appupload-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        (Dir(d.clone()), d.join("tmp"))
    }

    fn req(size: u64) -> v1::AppInstallRequest {
        v1::AppInstallRequest { upload: true, size, ..Default::default() }
    }

    /// An installer that records the bytes it found at the path.
    fn recorder(seen: Rc<RefCell<Option<Vec<u8>>>>, ok: bool) -> Installer<'static> {
        Box::new(move |p: &Path| {
            *seen.borrow_mut() = Some(fs::read(p).unwrap());
            if ok {
                Ok(response::Result::AppOp(v1::AppOpResult { package: "com.x".into(), message: "installed".into() }))
            } else {
                Err(ApiError::new(ErrorCode::InvalidRequest, OP, "INSTALL_FAILED_INVALID_APK"))
            }
        })
    }

    fn empty(tmp: &Path) -> bool {
        fs::read_dir(tmp).unwrap().next().is_none()
    }

    #[test]
    fn exact_upload_is_installed_and_deleted() {
        let (_d, tmp) = dir("ok");
        let seen = Rc::new(RefCell::new(None));
        let mut s = Box::new(begin(Some(&tmp), &req(6), recorder(seen.clone(), true)).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(s.path()).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(&tmp).unwrap().permissions().mode() & 0o777, 0o700);
        }
        s.write(b"abc").unwrap();
        s.write(b"def").unwrap();
        assert!(matches!(s.finish().unwrap(), response::Result::AppOp(_)));
        assert_eq!(seen.borrow().as_deref(), Some(&b"abcdef"[..]));
        assert!(empty(&tmp), "temporary APK deleted after the install");
    }

    #[test]
    fn failed_install_still_deletes() {
        let (_d, tmp) = dir("fail");
        let seen = Rc::new(RefCell::new(None));
        let mut s = Box::new(begin(Some(&tmp), &req(2), recorder(seen.clone(), false)).unwrap());
        s.write(b"PK").unwrap();
        assert_eq!(s.finish().unwrap_err().reason, "INSTALL_FAILED_INVALID_APK");
        assert!(empty(&tmp));
    }

    #[test]
    fn short_long_and_abandoned_uploads_install_nothing() {
        let (_d, tmp) = dir("bad");
        let seen = Rc::new(RefCell::new(None));
        let mut s = Box::new(begin(Some(&tmp), &req(4), recorder(seen.clone(), true)).unwrap());
        s.write(b"ab").unwrap();
        assert!(s.finish().unwrap_err().reason.contains("received 2 bytes, expected exactly 4"));
        let mut s = begin(Some(&tmp), &req(2), recorder(seen.clone(), true)).unwrap();
        assert!(s.write(b"abc").unwrap_err().reason.contains("more than the announced"));
        drop(s);
        let mut s = begin(Some(&tmp), &req(10), recorder(seen.clone(), true)).unwrap();
        s.write(b"abc").unwrap();
        drop(s); // client disconnected
        assert!(seen.borrow().is_none(), "the installer never ran");
        assert!(empty(&tmp));
    }

    #[test]
    fn refusals_before_any_data() {
        let (_d, tmp) = dir("refuse");
        let none = || recorder(Rc::new(RefCell::new(None)), true);
        assert_eq!(begin(Some(&tmp), &req(0), none()).err().unwrap().code, ErrorCode::InvalidRequest);
        let e = begin(Some(&tmp), &req(MAX_APK + 1), none()).err().unwrap();
        assert!(e.reason.contains("2 GiB"), "{}", e.reason);
        assert_eq!(begin(None, &req(5), none()).err().unwrap().code, ErrorCode::CapabilityUnavailable);
        assert!(!tmp.exists() || empty(&tmp));
    }
}
