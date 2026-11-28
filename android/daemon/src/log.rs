//! Daemon log stream: plain timestamped lines, level-filtered, to a file (and stderr
//! when attached to a terminal / `--foreground`). Logging never fails the daemon.
//! The file is size-capped (`daemon.log` + `daemon.log.1`, 1 MiB each).

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::LogLevel;
use crate::rotate::RotatingFile;

pub const DAEMON_LOG_MAX: u64 = 1024 * 1024;

struct Logger {
    level: LogLevel,
    file: Option<Mutex<RotatingFile>>,
    stderr: bool,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

pub fn init(level: LogLevel, path: Option<&Path>, stderr: bool) {
    let file = path.and_then(|p| RotatingFile::open(p, DAEMON_LOG_MAX).ok()).map(Mutex::new);
    let _ = LOGGER.set(Logger { level, file, stderr });
}

pub fn log(level: LogLevel, msg: &str) {
    let Some(l) = LOGGER.get() else {
        let _ = writeln!(std::io::stderr(), "[{}] {msg}", level.as_str());
        return;
    };
    if level > l.level {
        return;
    }
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let line = format!("{ts} {} {msg}\n", level.as_str());
    if let Some(f) = &l.file {
        if let Ok(mut f) = f.lock() {
            let _ = f.write_all(line.as_bytes());
        }
    }
    if l.stderr {
        // Never eprint!: it panics if stderr is unwritable (e.g. /data full).
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::log::log($crate::config::LogLevel::Info, &format!($($t)*)) } }
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::log::log($crate::config::LogLevel::Warn, &format!($($t)*)) } }
#[macro_export]
macro_rules! error { ($($t:tt)*) => { $crate::log::log($crate::config::LogLevel::Error, &format!($($t)*)) } }
#[macro_export]
macro_rules! debug { ($($t:tt)*) => { $crate::log::log($crate::config::LogLevel::Debug, &format!($($t)*)) } }
