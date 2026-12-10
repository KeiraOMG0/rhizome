//! Host-side log locations and `rhizome logs`.
//!
//! Host operation log: `<state dir>/rhizome/logs/operations.jsonl`, where the state
//! dir is %LOCALAPPDATA% on Windows, $XDG_STATE_HOME or ~/.local/state elsewhere.
//!
//! Device logs live in `/data/adb/rhizome/logs/`. They are read through the daemon's
//! `logs.read` streaming operation when it is available; otherwise (daemon down, older
//! daemon without the operation, capability missing) over adb's `exec:` service (directly
//! when adbd is root, else via `su`). The fallback needs no daemon, which matters most when
//! it has crashed.

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use rhizome_core::adb::AdbServer;
use rhizome_core::client::Client;

use rhizome_core::oplog::{JsonLinesLog, NullLog, OperationLog};
use rhizome_core::{ApiError, ErrorCode};

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Stream {
    /// Host operation log (this PC).
    Operations,
    /// Host log (this PC).
    Host,
    /// Device: daemon.log.
    Daemon,
    /// Device: crash.log (panic reports with backtraces).
    Crash,
    /// Device: supervisor.log (starts, exit codes, signals, crash-loop and reboot-loop guards).
    Supervisor,
    /// Device: operations.jsonl written by the daemon.
    DeviceOperations,
    /// Device: helper.log (the framework helper's stderr).
    Helper,
    /// Device: a root module worker's log (module-<package>.log); give the package after it.
    Module,
}

pub const DEVICE_LOG_DIR: &str = "/data/adb/rhizome/logs";

impl Stream {
    /// The device-side file name, for streams that live on the device.
    pub fn device_file(self) -> Option<&'static str> {
        match self {
            Stream::Daemon => Some("daemon.log"),
            Stream::Crash => Some("crash.log"),
            Stream::Supervisor => Some("supervisor.log"),
            Stream::DeviceOperations => Some("operations.jsonl"),
            Stream::Helper => Some("helper.log"),
            Stream::Operations | Stream::Host | Stream::Module => None,
        }
    }

    /// The `logs.read` name of a device stream.
    pub fn daemon_log_name(self) -> Option<&'static str> {
        match self {
            Stream::Daemon => Some("daemon"),
            Stream::Crash => Some("crash"),
            Stream::Supervisor => Some("supervisor"),
            Stream::DeviceOperations => Some("operations"),
            Stream::Helper => Some("helper"),
            Stream::Operations | Stream::Host | Stream::Module => None,
        }
    }

    /// For a device stream: `(file name, logs.read name)`; `None` for host streams. `module`
    /// needs a valid package name (which also keeps it safe inside a path and a shell quote).
    pub fn device_log(self, package: Option<&str>) -> Result<Option<(String, String)>, ApiError> {
        let op = "logs.read";
        match (self, package) {
            (Stream::Module, Some(p)) if rhizome_core::capability::is_package_name(p) => {
                Ok(Some((format!("module-{p}.log"), format!("module:{p}"))))
            }
            (Stream::Module, Some(p)) => Err(ApiError::new(ErrorCode::InvalidRequest, op, "not a valid package name").target(p)),
            (Stream::Module, None) => Err(ApiError::new(ErrorCode::InvalidRequest, op, "give the module's package: rhizome logs module <package>")),
            (_, Some(p)) => Err(ApiError::new(ErrorCode::InvalidRequest, op, "only the `module` stream takes a package").target(p)),
            (s, None) => Ok(s.device_file().zip(s.daemon_log_name()).map(|(f, n)| (f.to_string(), n.to_string()))),
        }
    }
}

/// Whether a failed `logs.read` should fall back to reading over adb: the daemon is
/// unreachable or broke the connection, does not have the operation (older build), lacks the
/// capability (no state dir), or did not grant it. Real answers (e.g. INVALID_REQUEST) are not
/// retried.
pub fn should_fall_back(e: &ApiError) -> bool {
    matches!(
        e.code,
        ErrorCode::DaemonUnavailable
            | ErrorCode::Transport
            | ErrorCode::Timeout
            | ErrorCode::UnsupportedOperation
            | ErrorCode::CapabilityUnavailable
            | ErrorCode::PermissionDenied
            | ErrorCode::ProtocolVersionMismatch
    )
}

/// Reads a whole device log (rotated copy first) through the daemon's `logs.read` stream.
pub fn fetch_via_daemon<S: std::io::Read + std::io::Write>(client: &mut Client<S>, name: &str, log: &dyn OperationLog) -> Result<String, ApiError> {
    let (_info, bytes) = client.read_log(name, true, log)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Marker printed by the device command when it has no way to read root-owned files
/// (adbd not root, and `su` missing, denied, or without `-c` support, as on AOSP su).
const NO_ROOT: &str = "__AU_NO_ROOT__";

/// Shell command that prints the rotated copy then the current file. It runs as adbd's
/// user: root on rooted adbd, else it goes through `su`.
pub fn device_cat_command(file: &str) -> String {
    let f = format!("{DEVICE_LOG_DIR}/{file}");
    format!(
        "if [ \"$(id -u)\" = 0 ]; then cat '{f}.1' '{f}' 2>/dev/null; \
         elif [ \"$(su -c 'id -u' 2>/dev/null)\" = 0 ]; then su -c \"cat '{f}.1' '{f}'\" 2>/dev/null; \
         else echo {NO_ROOT}; fi"
    )
}

/// Reads a device log file through adb. Works whether or not the daemon is running.
pub fn fetch_device(adb: &AdbServer, serial: &str, file: &str, timeout: Duration) -> Result<String, ApiError> {
    let op = "logs.device";
    let target = format!("{DEVICE_LOG_DIR}/{file}");
    let mut s = adb.open_service(serial, &format!("exec:{}", device_cat_command(file)))?;
    s.set_read_timeout(Some(timeout)).ok();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| ApiError::new(ErrorCode::Transport, op, e.to_string()).target(&target).backend("adb"))?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if text.trim() == NO_ROOT {
        return Err(ApiError::new(ErrorCode::PermissionDenied, op, "device logs are root-only and neither adbd is root nor `su` is available")
            .target(&target)
            .backend("adb"));
    }
    Ok(text)
}

pub fn log_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
    }?;
    Some(base.join("rhizome").join("logs"))
}

fn file_for(s: Stream) -> Option<PathBuf> {
    let name = match s {
        Stream::Operations => "operations.jsonl",
        Stream::Host => "host.log",
        _ => return None,
    };
    log_dir().map(|d| d.join(name))
}

/// Opens the operation log for appending; falls back to discarding if unwritable.
pub fn operation_log() -> Box<dyn OperationLog> {
    let Some(path) = file_for(Stream::Operations) else { return Box::new(NullLog) };
    let mut dirs = fs::DirBuilder::new();
    dirs.recursive(true);
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    // Unix: the log names devices, packages and paths; keep it private to the user when
    // creating it (existing files and directories keep their mode).
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dirs.mode(0o700);
        opts.mode(0o600);
    }
    if let Some(dir) = path.parent() {
        let _ = dirs.create(dir);
    }
    match opts.open(&path) {
        Ok(f) => Box::new(JsonLinesLog::new(f)),
        Err(_) => Box::new(NullLog),
    }
}

pub fn show(stream: Stream, lines: usize, json: bool) -> Result<(), ApiError> {
    let Some(path) = file_for(stream) else {
        return Err(ApiError::new(ErrorCode::InvalidRequest, "logs.read", "device log: use show_text with fetch_device"));
    };
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(ApiError::new(ErrorCode::Internal, "logs.read", e.to_string()).target(path.display().to_string())),
    };
    show_text(&text, lines, json);
    Ok(())
}

pub fn show_text(text: &str, lines: usize, json: bool) {
    let all: Vec<&str> = text.lines().collect();
    let tail = &all[all.len().saturating_sub(lines)..];
    if json {
        let parsed: Vec<serde_json::Value> = tail
            .iter()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|_| serde_json::Value::String(l.to_string())))
            .collect();
        println!("{}", serde_json::to_string_pretty(&parsed).unwrap());
    } else if tail.is_empty() {
        eprintln!("(log is empty or does not exist yet)");
    } else {
        for l in tail {
            println!("{l}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn every_device_stream_has_a_daemon_name_and_file() {
        for s in Stream::value_variants() {
            assert_eq!(s.device_file().is_some(), s.daemon_log_name().is_some());
        }
        assert_eq!(Stream::DeviceOperations.daemon_log_name(), Some("operations"));
        assert_eq!(Stream::Helper.device_file(), Some("helper.log"));
    }

    #[test]
    fn module_stream_needs_a_valid_package() {
        assert_eq!(
            Stream::Module.device_log(Some("dev.rhizome.example")).unwrap(),
            Some(("module-dev.rhizome.example.log".to_string(), "module:dev.rhizome.example".to_string()))
        );
        assert!(Stream::Module.device_log(None).is_err());
        assert!(Stream::Module.device_log(Some("x'; rm -rf /; '")).is_err());
        assert!(Stream::Module.device_log(Some("../etc")).is_err());
        assert!(Stream::Daemon.device_log(Some("dev.x.y")).is_err());
        assert_eq!(Stream::Daemon.device_log(None).unwrap(), Some(("daemon.log".to_string(), "daemon".to_string())));
        assert_eq!(Stream::Host.device_log(None).unwrap(), None);
    }

    #[test]
    fn fallback_only_when_the_daemon_cannot_serve() {
        for c in [ErrorCode::DaemonUnavailable, ErrorCode::UnsupportedOperation, ErrorCode::CapabilityUnavailable, ErrorCode::Transport, ErrorCode::Timeout] {
            assert!(should_fall_back(&ApiError::new(c, "logs.read", "x")), "{c:?}");
        }
        for c in [ErrorCode::InvalidRequest, ErrorCode::NotFound] {
            assert!(!should_fall_back(&ApiError::new(c, "logs.read", "x")), "{c:?}");
        }
    }
}
