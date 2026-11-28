//! Host-side log locations and `adb-ultimate logs`.
//!
//! Host operation log: `<state dir>/adb-ultimate/logs/operations.jsonl`, where the state
//! dir is %LOCALAPPDATA% on Windows, $XDG_STATE_HOME or ~/.local/state elsewhere.
//!
//! Device logs live in `/data/adb/adb-ultimate/logs/` and are read over adb's `exec:`
//! service (directly when adbd is root, else via `su`). They do not need the daemon to be
//! running, which matters most when it has crashed.

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use adb_ultimate_core::adb::AdbServer;

use adb_ultimate_core::oplog::{JsonLinesLog, NullLog, OperationLog};
use adb_ultimate_core::{ApiError, ErrorCode};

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
}

pub const DEVICE_LOG_DIR: &str = "/data/adb/adb-ultimate/logs";

impl Stream {
    /// The device-side file name, for streams that live on the device.
    pub fn device_file(self) -> Option<&'static str> {
        match self {
            Stream::Daemon => Some("daemon.log"),
            Stream::Crash => Some("crash.log"),
            Stream::Supervisor => Some("supervisor.log"),
            Stream::DeviceOperations => Some("operations.jsonl"),
            Stream::Operations | Stream::Host => None,
        }
    }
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
pub fn fetch_device(adb: &AdbServer, serial: &str, stream: Stream, timeout: Duration) -> Result<String, ApiError> {
    let file = stream.device_file().expect("device stream");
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
    Some(base.join("adb-ultimate").join("logs"))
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
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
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
