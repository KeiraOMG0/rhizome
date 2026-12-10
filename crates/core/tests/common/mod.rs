//! Shared harness for the end-to-end tests: in-memory duplex pipes and a fake device backend.

#![allow(dead_code)] // each test binary uses a different subset

use std::io::{self, Cursor, PipeReader, PipeWriter, Read, Write};
use std::sync::{Arc, Mutex};
use std::thread;

use rhizome_core::advanced::{self, AdvancedState};
use rhizome_core::capability::CapabilitySet;
use rhizome_core::oplog::JsonLinesLog;
use rhizome_core::peer::PeerClass;
use rhizome_core::registry::OperationSpec;
use rhizome_core::session::{serve_with_ops, AppAccess, DeviceBackend, DeviceFacts, SessionEnd};
use rhizome_core::stream::{Download, UploadSink};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, response};

pub struct Duplex {
    r: PipeReader,
    w: PipeWriter,
}
impl Read for Duplex {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.r.read(b)
    }
}
impl Write for Duplex {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.w.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

pub fn pair() -> (Duplex, Duplex) {
    let (r1, w1) = io::pipe().unwrap();
    let (r2, w2) = io::pipe().unwrap();
    (Duplex { r: r1, w: w2 }, Duplex { r: r2, w: w1 })
}

/// Deterministic test payload of `n` bytes.
pub fn payload(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

pub struct Fake {
    pub facts: DeviceFacts,
    pub detected: CapabilitySet,
    pub grants: CapabilitySet,
    /// Size of the fake "daemon" log served by logs.read.
    pub log_bytes: usize,
    /// Refuse every upload before any data is sent.
    pub refuse_upload: bool,
    /// The upload sink fails once more than this many bytes arrived.
    pub upload_limit: usize,
    /// What the last finished upload received.
    pub uploaded: Arc<Mutex<Option<Vec<u8>>>>,
    /// `audit` calls: "operation peer outcome".
    pub audits: Arc<Mutex<Vec<String>>>,
    /// Manager advanced mode (shared so a test can look at it, or start sessions on it).
    pub advanced: Arc<Mutex<AdvancedState>>,
    /// Config `manager.allow_self_advanced`.
    pub allow_self_advanced: bool,
    /// No-root mode (docs/NOROOT.md): the daemon runs as uid 2000.
    pub shell_mode: bool,
}

impl Fake {
    pub fn new(caps: &[&str]) -> Self {
        Self {
            facts: DeviceFacts {
                android_api: 36,
                android_release: "16".into(),
                model: "Pixel 8 Pro".into(),
                architecture: "arm64-v8a".into(),
                root: true,
                root_provider: v1::RootProvider::Kernelsu,
                root_provider_variant: "KernelSU Next 3.4.2".into(),
                selinux: v1::SelinuxMode::Enforcing,
                verified_boot: "green".into(),
            },
            detected: caps.iter().map(|c| c.parse().unwrap()).collect(),
            grants: CapabilitySet::new(),
            log_bytes: 0,
            refuse_upload: false,
            upload_limit: usize::MAX,
            uploaded: Arc::new(Mutex::new(None)),
            audits: Arc::new(Mutex::new(Vec::new())),
            advanced: Arc::new(Mutex::new(AdvancedState::default())),
            allow_self_advanced: true,
            shell_mode: false,
        }
    }
}

/// A source that yields `ok` bytes, then fails with a structured error.
struct FailingAfter {
    left: usize,
}
impl Read for FailingAfter {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(io::Error::other(ApiError::new(ErrorCode::Internal, "logs.read", "fake: disk went away").target("daemon.log")));
        }
        let n = b.len().min(self.left);
        b[..n].fill(b'x');
        self.left -= n;
        Ok(n)
    }
}

struct Collect<'a> {
    fake: &'a Fake,
    buf: Vec<u8>,
}
impl UploadSink for Collect<'_> {
    fn write(&mut self, data: &[u8]) -> Result<(), ApiError> {
        if self.buf.len() + data.len() > self.fake.upload_limit {
            return Err(ApiError::new(ErrorCode::InvalidRequest, "test.upload", "fake: upload too large"));
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<response::Result, ApiError> {
        let n = self.buf.len() as u64;
        *self.fake.uploaded.lock().unwrap() = Some(self.buf);
        // Any result type will do for the test operation.
        Ok(response::Result::LogsRead(v1::LogsReadInfo { log: "upload".into(), total_bytes: n, files: vec![] }))
    }
}

impl DeviceBackend for Fake {
    fn backend_name(&self) -> &str {
        "kernelsu"
    }
    fn facts(&self) -> &DeviceFacts {
        &self.facts
    }
    fn detected(&self) -> &CapabilitySet {
        &self.detected
    }
    fn shell_mode(&self) -> bool {
        self.shell_mode
    }
    fn app_access(&self, uid: u32, requested: &CapabilitySet, _client: &str) -> Result<AppAccess, ApiError> {
        if self.grants.is_empty() {
            return Err(ApiError::new(ErrorCode::PermissionDenied, "handshake", "not granted").target(format!("uid {uid}")));
        }
        // The manager is the app holding grants.manage; advanced mode widens it like the daemon.
        if self.grants.contains(&"grants.manage".parse().unwrap()) {
            let allowed = self.advanced.lock().unwrap().manager_allowed(&self.grants, requested);
            return Ok(AppAccess { allowed, class: "manager" });
        }
        Ok(AppAccess { allowed: self.grants.clone(), class: "app" })
    }
    fn manager_advanced(&self, req: &v1::Request, peer_class: &str) -> Result<response::Result, ApiError> {
        let mut st = self.advanced.lock().unwrap();
        if let Some(v1::request::Body::ManagerAdvancedSet(r)) = &req.body {
            *st = advanced::apply(&req.operation, &st, r, peer_class, self.allow_self_advanced, 1)?;
        }
        Ok(response::Result::ManagerAdvanced(st.to_wire(self.allow_self_advanced)))
    }
    fn packages(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        match &req.body {
            Some(v1::request::Body::AppInstall(r)) => Ok(response::Result::AppOp(v1::AppOpResult { package: "com.fake".into(), message: format!("installed from {}", r.path) })),
            _ => Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "fake: no package backend")),
        }
    }
    fn grants(&self, operation: &str, body: Option<&v1::request::Body>) -> Result<v1::GrantList, ApiError> {
        match (operation, body) {
            ("grants.list", _) => Ok(v1::GrantList::default()),
            ("grants.set", Some(v1::request::Body::GrantSet(r))) => Ok(v1::GrantList {
                grants: vec![v1::Grant { package: r.package.clone(), capabilities: r.capabilities.clone(), ..Default::default() }],
                pending: vec![],
            }),
            _ => Err(ApiError::new(ErrorCode::InvalidRequest, operation, "fake")),
        }
    }
    fn audit(&self, peer: &PeerClass, req: &v1::Request, outcome: &str) {
        self.audits.lock().unwrap().push(format!("{} {} {outcome}", req.operation, peer.as_str()));
    }
    fn capability_reason(&self, cap: &rhizome_core::Capability) -> String {
        format!("fake: no {cap} here")
    }
    fn device_info(&self) -> Result<v1::DeviceInfo, ApiError> {
        Ok(v1::DeviceInfo { model: "Pixel 8 Pro".into(), android_release: "16".into(), android_api: 36, ..Default::default() })
    }
    fn files(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        if let Some(r) = fake_fs_write(req) {
            return r;
        }
        fake_files(req)
    }
    fn download(&self, req: &v1::Request) -> Result<Download<'_>, ApiError> {
        if let Some(v1::request::Body::BackupCreate(r)) = &req.body {
            let bytes = fake_backup(&r.package);
            let info = v1::BackupCreateInfo { package: r.package.clone(), file_name: format!("{}-7-20260101-000000.rzb", r.package), version_code: 7, parts: vec!["ce".into()], ..Default::default() };
            return Ok(Download::new(response::Result::BackupCreate(info), Box::new(Cursor::new(bytes))));
        }
        if let Some(v1::request::Body::FsPull(r)) = &req.body {
            return fake_pull(r, self.log_bytes);
        }
        let Some(v1::request::Body::LogsRead(r)) = &req.body else {
            return Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "fake: no body"));
        };
        let info = |n: usize| response::Result::LogsRead(v1::LogsReadInfo { log: r.log.clone(), total_bytes: n as u64, files: vec![format!("{}.log", r.log)] });
        match r.log.as_str() {
            "daemon" => Ok(Download::new(info(self.log_bytes), Box::new(Cursor::new(payload(self.log_bytes))))),
            // 1.5 chunks of data, then a failure.
            "broken" => Ok(Download::new(info(3 << 20), Box::new(FailingAfter { left: 3 << 19 }))),
            // The metadata itself is an error: no chunks may follow.
            "meta-error" => Ok(Download {
                result: response::Result::Error(ApiError::new(ErrorCode::NotFound, "logs.read", "fake: gone").into()),
                data: Box::new(Cursor::new(payload(10))),
                live: false,
            }),
            _ => Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "unknown log").target(&r.log)),
        }
    }
    fn upload(&self, req: &v1::Request) -> Result<Box<dyn UploadSink + '_>, ApiError> {
        if let Some(v1::request::Body::FsPush(r)) = &req.body {
            return fake_push(self, r);
        }
        if let Some(v1::request::Body::BackupRestore(_) | v1::request::Body::BackupInspect(_)) = &req.body {
            return Ok(Box::new(FakeBackupSink { restore: req.operation == "backup.restore", buf: Vec::new() }));
        }
        if let Some(v1::request::Body::AppInstall(r)) = &req.body {
            if r.size > 64 << 20 {
                return Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "fake: APK too large"));
            }
            return Ok(Box::new(FakeInstall { fake: self, size: r.size, buf: Vec::new() }));
        }
        if self.refuse_upload {
            return Err(ApiError::new(ErrorCode::PermissionDenied, &req.operation, "fake: uploads refused"));
        }
        Ok(Box::new(Collect { fake: self, buf: Vec::new() }))
    }
}

/// apps.install from an upload on the fake backend: collects exactly `size` bytes.
struct FakeInstall<'a> {
    fake: &'a Fake,
    size: u64,
    buf: Vec<u8>,
}
impl UploadSink for FakeInstall<'_> {
    fn write(&mut self, data: &[u8]) -> Result<(), ApiError> {
        if self.buf.len() as u64 + data.len() as u64 > self.size {
            return Err(ApiError::new(ErrorCode::InvalidRequest, "apps.install", "received more than the announced bytes"));
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<response::Result, ApiError> {
        if self.buf.len() as u64 != self.size {
            return Err(ApiError::new(ErrorCode::InvalidRequest, "apps.install", "short upload; nothing was installed"));
        }
        let n = self.buf.len();
        *self.fake.uploaded.lock().unwrap() = Some(self.buf);
        Ok(response::Result::AppOp(v1::AppOpResult { package: "com.fake".into(), message: format!("installed {n} bytes") }))
    }
}

pub type Server = thread::JoinHandle<(SessionEnd, String)>;

pub fn spawn_server(backend: Fake, peer: PeerClass) -> (Duplex, Server) {
    spawn_server_with(backend, peer, &[])
}

/// Like [`spawn_server`], with extra (test-only) operations next to the registry.
pub fn spawn_server_with(backend: Fake, peer: PeerClass, extra: &'static [OperationSpec]) -> (Duplex, Server) {
    let (client_end, mut server_end) = pair();
    let h = thread::spawn(move || {
        let log = JsonLinesLog::new(Vec::new());
        let end = serve_with_ops(&mut server_end, &peer, &backend, &log, extra);
        (end, String::from_utf8(log.into_inner()).unwrap())
    });
    (client_end, h)
}

// ---- fs.* on the fake backend (M4). Paths: "/f" = regular file of `log_bytes` bytes,
// "/d" = directory with entries "a" (file) and "b" (symlink to a), "/link" = symlink to /f,
// "/broken" = file that fails mid-stream, anything else NOT_FOUND.

fn fake_stat(path: &str) -> Option<v1::FileStat> {
    let (t, perms) = match path {
        "/f" | "/d/a" => ("file", "-rw-r--r--"),
        "/d" => ("dir", "drwxr-xr-x"),
        "/link" | "/d/b" => ("symlink", "lrwxrwxrwx"),
        _ => return None,
    };
    Some(v1::FileStat { path: path.into(), name: path.rsplit('/').next().unwrap().into(), r#type: t.into(), permissions: perms.into(), owner: "root".into(), group: "root".into(), fs_type: "f2fs".into(), mount_point: "/".into(), ..Default::default() })
}

fn fake_files(req: &v1::Request) -> Result<response::Result, ApiError> {
    let nf = |p: &str| ApiError::new(ErrorCode::NotFound, &req.operation, "no such file or directory").target(p).backend("fs");
    match &req.body {
        Some(v1::request::Body::FsStat(r)) => fake_stat(&r.path).map(response::Result::FileStat).ok_or_else(|| nf(&r.path)),
        Some(v1::request::Body::FsList(r)) if r.path == "/d" => Ok(response::Result::FileList(v1::FileList {
            path: "/d".into(),
            entries: vec![fake_stat("/d/a").unwrap(), fake_stat("/d/b").unwrap()],
            total: 2,
            ..Default::default()
        })),
        Some(v1::request::Body::FsList(r)) if fake_stat(&r.path).is_some() => Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "not a directory").target(&r.path).backend("fs")),
        Some(v1::request::Body::FsList(r)) => Err(nf(&r.path)),
        _ => Err(ApiError::new(ErrorCode::InvalidRequest, &req.operation, "fake: wrong body")),
    }
}

fn fake_pull(r: &v1::FsPullRequest, n: usize) -> Result<Download<'static>, ApiError> {
    let info = |path: &str, size: usize| response::Result::FilePull(v1::FilePullInfo { path: path.into(), size: size as u64, mode: 0o644, mtime_ms: 1_700_000_000_123, requested_path: r.path.clone() });
    let refuse = |why: &str| Err(ApiError::new(ErrorCode::InvalidRequest, "fs.pull", why).target(&r.path).backend("fs"));
    match r.path.as_str() {
        "/f" => Ok(Download::new(info("/f", n), Box::new(Cursor::new(payload(n))))),
        "/link" if r.follow_symlinks => Ok(Download::new(info("/f", n), Box::new(Cursor::new(payload(n))))),
        "/link" => refuse("path is a symbolic link (-> /f); pull the target, or set follow_symlinks"),
        "/d" => refuse("is a directory; only regular files can be pulled (use fs.list)"),
        "/broken" => Ok(Download::new(info("/broken", 3 << 20), Box::new(FailingAfter { left: 3 << 19 }))),
        // Announces more bytes than it sends (a daemon bug): the client must notice.
        "/short" => Ok(Download::new(info("/short", n + 1), Box::new(Cursor::new(payload(n))))),
        _ => Err(ApiError::new(ErrorCode::NotFound, "fs.pull", "no such file or directory").target(&r.path).backend("fs")),
    }
}

// ---- fs writes on the fake backend (M4 writes). "/data/adb/..." = protected, "/f" exists,
// "/d" = non-empty directory (3 entries with itself), "/link" = symlink, "/mnt/..." = other fs.

fn fake_denied(op: &str, path: &str) -> ApiError {
    ApiError::new(ErrorCode::PermissionDenied, op, "refused: /data/adb is protected (root provider and Rhizome state; corrupting it can break boot)").target(path).backend("fs")
}

fn fake_write_stat(path: &str, t: &str, size: u64, mode: u32) -> v1::FileStat {
    v1::FileStat { path: path.into(), name: path.rsplit('/').next().unwrap().into(), r#type: t.into(), size, mode, mode_octal: format!("{mode:04o}"), ..Default::default() }
}

struct FakePush<'a> {
    fake: &'a Fake,
    path: String,
    size: u64,
    buf: Vec<u8>,
}
impl UploadSink for FakePush<'_> {
    fn write(&mut self, data: &[u8]) -> Result<(), ApiError> {
        if self.buf.len() as u64 + data.len() as u64 > self.size {
            return Err(ApiError::new(ErrorCode::InvalidRequest, "fs.push", "received more than the announced bytes").target(&self.path));
        }
        self.buf.extend_from_slice(data);
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<response::Result, ApiError> {
        if self.buf.len() as u64 != self.size {
            return Err(ApiError::new(ErrorCode::InvalidRequest, "fs.push", format!("received {} bytes, expected exactly {}; nothing was written", self.buf.len(), self.size)).target(&self.path));
        }
        let n = self.buf.len() as u64;
        *self.fake.uploaded.lock().unwrap() = Some(self.buf);
        Ok(response::Result::FsWrite(v1::FsWriteResult { stat: Some(fake_write_stat(&self.path, "file", n, 0o644)), removed: 0, detail: String::new() }))
    }
}

fn fake_push<'a>(fake: &'a Fake, r: &v1::FsPushRequest) -> Result<Box<dyn UploadSink + 'a>, ApiError> {
    if r.path.starts_with("/data/adb") {
        return Err(fake_denied("fs.push", &r.path));
    }
    if r.mode & 0o6000 != 0 {
        return Err(ApiError::new(ErrorCode::InvalidRequest, "fs.push", "setuid/setgid refused").target(&r.path));
    }
    match r.path.as_str() {
        "/f" if !r.overwrite => Err(ApiError::new(ErrorCode::InvalidRequest, "fs.push", "already exists; set overwrite (rhizome fs push --force) to replace it").target(&r.path)),
        "/link" => Err(ApiError::new(ErrorCode::InvalidRequest, "fs.push", "is a symbolic link (-> /f); fs.push never writes through a symlink").target(&r.path)),
        _ => Ok(Box::new(FakePush { fake, path: r.path.clone(), size: r.size, buf: Vec::new() })),
    }
}

pub fn fake_fs_write(req: &v1::Request) -> Option<Result<response::Result, ApiError>> {
    use v1::request::Body as B;
    let op = req.operation.as_str();
    let ok = |stat: Option<v1::FileStat>, removed: u64| Ok(response::Result::FsWrite(v1::FsWriteResult { stat, removed, detail: String::new() }));
    let inv = |path: &str, why: &str| Err(ApiError::new(ErrorCode::InvalidRequest, op, why).target(path).backend("fs"));
    let r = match &req.body {
        Some(B::FsMkdir(r)) if r.path.starts_with("/data/adb") => Err(fake_denied(op, &r.path)),
        Some(B::FsMkdir(r)) if r.path == "/d" && !r.parents => inv(&r.path, "already exists"),
        Some(B::FsMkdir(r)) => ok(Some(fake_write_stat(&r.path, "dir", 0, if r.mode == 0 { 0o755 } else { r.mode })), 0),
        Some(B::FsRemove(r)) if r.path.starts_with("/data/adb") => Err(fake_denied(op, &r.path)),
        Some(B::FsRemove(r)) if r.path == "/d" && !r.recursive => inv(&r.path, "directory is not empty; set recursive (rhizome fs rm -r) to remove it with its contents"),
        Some(B::FsRemove(r)) if r.path == "/d" => ok(None, 3),
        Some(B::FsRemove(r)) if r.path == "/f" || r.path == "/link" => ok(None, 1),
        Some(B::FsRemove(r)) => Err(ApiError::new(ErrorCode::NotFound, op, "no such file or directory").target(&r.path).backend("fs")),
        Some(B::FsRename(r)) if r.from.starts_with("/data/adb") || r.to.starts_with("/data/adb") => Err(fake_denied(op, &r.to)),
        Some(B::FsRename(r)) if r.to.starts_with("/mnt/") => inv(&r.to, "from and to are on different filesystems; fs.rename never copies (pull and push instead)"),
        Some(B::FsRename(r)) => ok(Some(fake_write_stat(&r.to, "file", 1, 0o644)), 0),
        Some(B::FsChmod(r)) if r.mode & 0o6000 != 0 => inv(&r.path, "mode sets setuid/setgid (04000/02000); refused"),
        Some(B::FsChmod(r)) if r.path == "/link" => inv(&r.path, "is a symbolic link; fs.chmod never follows it"),
        Some(B::FsChmod(r)) => ok(Some(fake_write_stat(&r.path, "file", 1, r.mode)), 0),
        Some(B::FsChown(r)) if r.path.starts_with("/data/adb") => Err(fake_denied(op, &r.path)),
        Some(B::FsChown(r)) if r.path == "/link" => inv(&r.path, "is a symbolic link; fs.chown never follows it"),
        Some(B::FsChown(r)) if !r.set_uid && !r.set_gid && r.user.is_empty() && r.group.is_empty() => inv(&r.path, "nothing to change: set a uid and/or gid (or a user/group name)"),
        Some(B::FsChown(r)) => {
            let id = |name: &str, set: bool, n: u32| match name {
                "shell" => 2000,
                "" if set => n,
                _ => 0,
            };
            let mut st = fake_write_stat(&r.path, "file", 1, 0o644);
            (st.uid, st.gid) = (id(&r.user, r.set_uid, r.uid), id(&r.group, r.set_gid, r.gid));
            ok(Some(st), 0)
        }
        _ => return None,
    };
    Some(r)
}

/// A small but real `.rzb` archive (built with the core writer).
pub fn fake_backup(package: &str) -> Vec<u8> {
    use rhizome_core::backup::archive::ArchiveWriter;
    use rhizome_core::backup::manifest::{Manifest, Options, PartInfo, FORMAT, FORMAT_VERSION};
    use rhizome_core::backup::tar::EntryMeta;
    let m = Manifest {
        format: FORMAT.into(),
        format_version: FORMAT_VERSION,
        package: package.into(),
        label: "Example".into(),
        version_code: 7,
        version_name: "1.7".into(),
        signing_cert_sha256: vec!["ab".repeat(32)],
        uid: 10123,
        user: 0,
        system_app: false,
        target_sdk: 35,
        min_sdk: 26,
        android_sdk: 36,
        android_release: "16".into(),
        device_model: "Pixel 8 Pro".into(),
        created_at_ms: 1_767_225_600_000,
        created_by: "test".into(),
        compression: "gzip".into(),
        app_stopped: true,
        options: Options::default(),
        apks: vec![],
        parts: vec![PartInfo { name: "ce".into(), source: format!("/data/user/0/{package}"), excluded: vec!["no_backup".into()], estimated_bytes: 5, estimated_entries: 2 }],
        warnings: vec![],
    };
    let mut w = ArchiveWriter::new(Vec::new(), 1, &m).unwrap();
    w.begin_part("ce");
    w.append(&EntryMeta::dir("files", 0o771), &mut io::empty()).unwrap();
    w.append(&EntryMeta::file("files/a", 0o600, 5), &mut &b"hello"[..]).unwrap();
    w.finish().unwrap().0
}

/// backup.restore / backup.inspect on the fake: buffers the upload and runs the core inspection.
struct FakeBackupSink {
    restore: bool,
    buf: Vec<u8>,
}
impl UploadSink for FakeBackupSink {
    fn write(&mut self, data: &[u8]) -> Result<(), ApiError> {
        self.buf.extend_from_slice(data);
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<response::Result, ApiError> {
        let rep = rhizome_core::backup::archive::inspect(&self.buf[..], false, 100);
        if !self.restore {
            return Ok(response::Result::BackupInspect(rhizome_core::backup::client::inspect_result(&rep)));
        }
        if !rep.verified {
            return Err(ApiError::new(ErrorCode::InvalidRequest, "backup.restore", format!("fake: archive failed verification: {}", rep.problems.join("; "))));
        }
        let m = rep.manifest.unwrap();
        Ok(response::Result::BackupRestore(v1::BackupRestoreResult { package: m.package, restored_parts: vec!["ce".into()], entries: rep.parts.iter().map(|p| p.entries).sum(), uid: m.uid, ..Default::default() }))
    }
}
