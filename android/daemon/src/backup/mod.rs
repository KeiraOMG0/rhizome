//! App backup & restore (`backup.create`, `backup.restore`, `backup.inspect`; capability
//! `backup`, docs/BACKUP.md). The archive format and the pure rules live in
//! `rhizome_core::backup`; this module does the device side:
//!
//! * `create`: apps.info + force-stop through the framework helper, then a producer thread
//!   walks the app's directories and streams the `.rzb` archive into the download.
//! * `restore`: a worker thread reads the upload as it arrives, checks the manifest against
//!   the installed app, installs the APKs (helper `backup.install`, one PackageInstaller
//!   session with all splits), extracts the data into staging directories and swaps them in
//!   once every checksum matched; then `restorecon -RF`.
//! * `inspect`: the core inspection of an uploaded archive or a device path.

#[cfg_attr(not(unix), allow(dead_code))]
pub mod pipe;

#[cfg(unix)]
mod create;
#[cfg(unix)]
mod extract;
#[cfg(unix)]
mod restore;
#[cfg(unix)]
mod sys;

#[cfg(unix)]
pub use unix::{Backup, Ctx};

#[cfg(unix)]
mod unix {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use rhizome_core::backup::archive::inspect;
    use rhizome_core::backup::client::inspect_result;
    use rhizome_core::stream::{Download, UploadSink};
    use rhizome_core::{ApiError, ErrorCode};
    use rhizome_protocol::v1::{self, request::Body, response};

    use super::pipe::ThreadSink;
    use crate::helper;
    use crate::workers::Workers;

    /// Shared by the request handlers and their threads.
    pub struct Ctx {
        pub workers: Arc<Workers>,
        /// Where restores stage APKs before installing them (`<state>/tmp`, else /data/local/tmp).
        pub tmp_dir: PathBuf,
        pub android_api: u32,
        pub android_release: String,
        pub model: String,
    }

    const INSTALL_TIMEOUT: Duration = Duration::from_secs(330);

    impl Ctx {
        fn helper(&self, op: &str, body: Body, timeout: Option<Duration>) -> Result<response::Result, ApiError> {
            let Some(h) = self.workers.get(helper::FRAMEWORK) else {
                return Err(ApiError::new(ErrorCode::CapabilityUnavailable, op, "framework helper is not installed").backend("packagemanager"));
            };
            let req = v1::Request { request_id: rhizome_core::request_id::new_request_id(), operation: op.into(), device: String::new(), body: Some(body) };
            h.call(&req, timeout.unwrap_or(h.spec().default_call_timeout))
        }

        /// apps.info; `None` when the package is not installed.
        pub fn app_info(&self, package: &str, user: u32) -> Result<Option<v1::AppDetail>, ApiError> {
            match self.helper("apps.info", Body::AppInfo(v1::AppInfoRequest { package: package.into(), user }), None) {
                Ok(response::Result::AppDetail(d)) => Ok(Some(d)),
                Ok(_) => Err(ApiError::new(ErrorCode::Internal, "apps.info", "helper answered with the wrong result type")),
                Err(e) if e.code == ErrorCode::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }

        /// Force-stops the app (ActivityManager.forceStopPackage, like apps.stop).
        pub fn stop(&self, package: &str, user: u32) -> Result<(), ApiError> {
            self.helper("apps.stop", Body::AppStop(v1::AppStopRequest { package: package.into(), user }), None).map(|_| ())
        }

        /// One PackageInstaller session with every APK (base first).
        pub fn install(&self, package: &str, user: u32, apks: Vec<String>, allow_downgrade: bool) -> Result<v1::AppOpResult, ApiError> {
            let body = Body::BackupInstall(v1::BackupInstallRequest { apk_paths: apks, allow_downgrade, package: package.into(), user });
            match self.helper("backup.install", body, Some(INSTALL_TIMEOUT))? {
                response::Result::AppOp(r) => Ok(r),
                _ => Err(ApiError::new(ErrorCode::Internal, "backup.install", "helper answered with the wrong result type")),
            }
        }
    }

    pub struct Backup {
        ctx: Arc<Ctx>,
    }

    impl Backup {
        pub fn new(ctx: Ctx) -> Self {
            Self { ctx: Arc::new(ctx) }
        }

        pub fn create(&self, r: &v1::BackupCreateRequest) -> Result<Download<'static>, ApiError> {
            super::create::create(&self.ctx, r)
        }

        pub fn restore(&self, r: &v1::BackupRestoreRequest) -> Result<Box<dyn UploadSink>, ApiError> {
            super::restore::start(&self.ctx, r)
        }

        pub fn inspect(&self, r: &v1::BackupInspectRequest) -> Result<Box<dyn UploadSink>, ApiError> {
            const OP: &str = "backup.inspect";
            let max = r.max_entries.min(10_000) as usize;
            let head = r.head_only;
            if r.path.is_empty() {
                let sink = ThreadSink::spawn(OP, move |reader| Ok(response::Result::BackupInspect(inspect_result(&inspect(reader, head, max)))))?;
                return Ok(Box::new(sink));
            }
            let path = crate::fsops::normalize(&r.path).map_err(|e| ApiError::new(ErrorCode::InvalidRequest, OP, e).target(&r.path))?;
            let md = std::fs::metadata(&path).map_err(|e| crate::fsops::io_error(OP, &path, &e))?;
            if !md.is_file() {
                return Err(ApiError::new(ErrorCode::InvalidRequest, OP, "not a regular file").target(&path));
            }
            let f = std::fs::File::open(&path).map_err(|e| crate::fsops::io_error(OP, &path, &e))?;
            // The upload carries nothing in path mode; whatever arrives is ignored.
            let sink = ThreadSink::spawn(OP, move |_reader| Ok(response::Result::BackupInspect(inspect_result(&inspect(std::io::BufReader::new(f), head, max)))))?;
            Ok(Box::new(sink))
        }
    }
}
