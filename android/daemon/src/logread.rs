//! `logs.read` (A4): streams one of the daemon's own log files from `<state>/logs`.
//!
//! Safety: the request names a log, never a path. Only the fixed names below (plus
//! `module:<valid package name>`) are accepted and each maps to a fixed file in the daemon's log directory (plus its `.1` rotated copy, see
//! rotate.rs). Files are opened without following symlinks and must be regular files. No
//! shelling out. The stream is a snapshot: exactly the bytes present when the request was
//! served (`LogsReadInfo.total_bytes`), even if the daemon appends meanwhile.

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use rhizome_core::stream::Download;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;

const OP: &str = "logs.read";
const BACKEND: &str = "logfiles";

/// Log name (wire) -> file name in the log directory.
pub const LOGS: &[(&str, &str)] = &[
    ("daemon", "daemon.log"),
    ("crash", "crash.log"),
    ("supervisor", "supervisor.log"),
    ("operations", "operations.jsonl"),
    ("helper", "helper.log"),
    // Shizuku servers' stderr (docs/SHIZUKU.md)
    ("shizuku-root", "shizuku-root.log"),
    ("shizuku-shell", "shizuku-shell.log"),
];

/// Prefix of a root module worker's log name: `module:<package>` -> `module-<package>.log`.
pub const MODULE_LOG_PREFIX: &str = "module:";

/// Maps a wire log name to its file name, or `None` if it is not a known log. A module log
/// name must carry a valid package name (ASCII letters, digits, `_` and `.` only), so it can
/// never contain a path separator or `..` segment.
pub fn log_file(name: &str) -> Option<String> {
    if let Some(pkg) = name.strip_prefix(MODULE_LOG_PREFIX) {
        return rhizome_core::capability::is_package_name(pkg).then(|| format!("module-{pkg}.log"));
    }
    LOGS.iter().find(|(n, _)| *n == name).map(|(_, f)| (*f).to_string())
}

/// The daemon's log directory (`<state>/logs`).
pub struct LogDir {
    dir: PathBuf,
}

impl LogDir {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Opens the requested log for streaming: metadata plus a reader of exactly `total_bytes`.
    pub fn open(&self, req: &v1::LogsReadRequest) -> Result<Download<'static>, ApiError> {
        let Some(file) = log_file(&req.log) else {
            let names: Vec<&str> = LOGS.iter().map(|(n, _)| *n).collect();
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                OP,
                format!("unknown log; expected one of: {}, or module:<package>", names.join(", ")),
            )
            .target(&req.log)
            .backend(BACKEND));
        };
        let file = file.as_str();
        let mut names = Vec::new();
        if req.include_backup {
            names.push(format!("{file}.1"));
        }
        names.push((*file).to_string());

        let mut files = Vec::new();
        let mut total = 0u64;
        let mut data: Box<dyn Read> = Box::new(io::empty());
        for name in names {
            let path = self.dir.join(&name);
            let Some((f, len)) = open_log(&path)? else { continue };
            total += len;
            data = Box::new(data.chain(Exact { inner: f.take(len), left: len, name: name.clone() }));
            files.push(name);
        }
        let info = v1::LogsReadInfo { log: req.log.clone(), total_bytes: total, files };
        Ok(Download::new(v1::response::Result::LogsRead(info), data))
    }
}

/// Opens a log file without following symlinks. `None` = it does not exist (yet).
fn open_log(path: &Path) -> Result<Option<(File, u64)>, ApiError> {
    let err = |reason: String| ApiError::new(ErrorCode::Internal, OP, reason).target(path.display().to_string()).backend(BACKEND);
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let f = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(err(format!("cannot open log: {e}"))),
    };
    let meta = f.metadata().map_err(|e| err(format!("cannot stat log: {e}")))?;
    if !meta.is_file() {
        return Err(err("log is not a regular file".into()));
    }
    Ok(Some((f, meta.len())))
}

/// Yields exactly `left` bytes or fails: a file that shrank mid-read must not silently
/// produce fewer bytes than `total_bytes` announced.
struct Exact {
    inner: io::Take<File>,
    left: u64,
    name: String,
}

impl Read for Exact {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let n = self.inner.read(buf)?;
        if n == 0 && !buf.is_empty() {
            let e = ApiError::new(ErrorCode::Internal, OP, "log file shrank while being read").target(&self.name).backend(BACKEND);
            return Err(io::Error::other(e));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rz-logread-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn read(dir: &Path, log: &str, include_backup: bool) -> Result<(v1::LogsReadInfo, Vec<u8>), ApiError> {
        let d = LogDir::new(dir.to_path_buf()).open(&v1::LogsReadRequest { log: log.into(), include_backup })?;
        let v1::response::Result::LogsRead(info) = d.result else { panic!("wrong result") };
        let mut bytes = Vec::new();
        let mut data = d.data;
        data.read_to_end(&mut bytes).map_err(|e| rhizome_core::stream::source_error(OP, e))?;
        Ok((info, bytes))
    }

    #[test]
    fn streams_backup_then_current_with_exact_size() {
        let d = tmp("order");
        fs::write(d.join("daemon.log.1"), "old\n").unwrap();
        fs::write(d.join("daemon.log"), "new\n").unwrap();
        let (info, bytes) = read(&d, "daemon", true).unwrap();
        assert_eq!(bytes, b"old\nnew\n");
        assert_eq!(info.total_bytes, 8);
        assert_eq!(info.files, vec!["daemon.log.1", "daemon.log"]);
        assert_eq!(info.log, "daemon");

        let (info, bytes) = read(&d, "daemon", false).unwrap();
        assert_eq!(bytes, b"new\n");
        assert_eq!(info.files, vec!["daemon.log"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn every_fixed_name_maps_to_its_file() {
        let d = tmp("names");
        for (name, file) in LOGS {
            fs::write(d.join(file), name.as_bytes()).unwrap();
        }
        for (name, _) in LOGS {
            assert_eq!(read(&d, name, true).unwrap().1, name.as_bytes(), "{name}");
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_files_are_skipped_not_errors() {
        let d = tmp("missing");
        let (info, bytes) = read(&d, "crash", true).unwrap();
        assert!(bytes.is_empty());
        assert_eq!(info.total_bytes, 0);
        assert!(info.files.is_empty());
        fs::write(d.join("crash.log"), "boom").unwrap();
        let (info, bytes) = read(&d, "crash", true).unwrap();
        assert_eq!(bytes, b"boom");
        assert_eq!(info.files, vec!["crash.log"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn module_logs_map_to_their_file_and_reject_bad_packages() {
        assert_eq!(log_file("module:dev.rhizome.example").as_deref(), Some("module-dev.rhizome.example.log"));
        for bad in ["module:", "module:x", "module:../etc", "module:a/b.c", "module:a..b", "module:dev.x/../../y", "module:.a.b", "module:a.b\0"] {
            assert_eq!(log_file(bad), None, "{bad}");
        }
        let d = tmp("modlog");
        std::fs::write(d.join("module-dev.x.y.log"), b"ready\n").unwrap();
        let (info, bytes) = read(&d, "module:dev.x.y", true).unwrap();
        assert_eq!(info.log, "module:dev.x.y");
        assert_eq!(bytes, b"ready\n");
    }

    #[test]
    fn unknown_names_and_paths_are_rejected() {
        let d = tmp("unknown");
        fs::write(d.join("secret"), "x").unwrap();
        for bad in ["", "secret", "daemon.log", "../daemon", "/etc/passwd", "daemon/../secret", "DAEMON", "daemon ", "grants"] {
            let e = read(&d, bad, false).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidRequest, "{bad:?}");
            assert_eq!(e.target, bad);
            assert!(e.reason.starts_with("unknown log; expected one of: daemon, crash"), "{}", e.reason);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_directory_in_place_of_a_log_is_refused() {
        let d = tmp("dir");
        fs::create_dir_all(d.join("helper.log")).unwrap();
        let r = read(&d, "helper", false);
        // Opening a directory read-only succeeds on unix (then fails the regular-file check)
        // and fails outright on Windows; either way it is an INTERNAL error, never data.
        assert_eq!(r.unwrap_err().code, ErrorCode::Internal);
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_log_is_not_followed() {
        let d = tmp("symlink");
        fs::write(d.join("target"), "secret").unwrap();
        std::os::unix::fs::symlink(d.join("target"), d.join("daemon.log")).unwrap();
        assert_eq!(read(&d, "daemon", false).unwrap_err().code, ErrorCode::Internal);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn shrinking_file_is_an_error_not_a_short_stream() {
        let d = tmp("shrink");
        let p = d.join("daemon.log");
        fs::write(&p, vec![b'a'; 1000]).unwrap();
        let dl = LogDir::new(d.clone()).open(&v1::LogsReadRequest { log: "daemon".into(), include_backup: false }).unwrap();
        // Truncate after the size was taken.
        OpenOptions::new().write(true).open(&p).unwrap().set_len(10).unwrap();
        let mut data = dl.data;
        let e = data.read_to_end(&mut Vec::new()).unwrap_err();
        let api = rhizome_core::stream::source_error(OP, e);
        assert_eq!(api.reason, "log file shrank while being read");
        assert_eq!(api.target, "daemon.log");
        let _ = fs::remove_dir_all(&d);
    }
}
