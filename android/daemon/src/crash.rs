//! Crash reporting. A panic anywhere in the daemon writes a report to
//! `<state>/logs/crash.log` (size-capped, one `.1` backup kept): time, version, pid, thread,
//! source location, message and a backtrace. It also writes a short line to stderr, which
//! service.sh sends to supervisor.log.
//!
//! What a panic then does depends on where it happened:
//! - in a connection thread: the connection is dropped and the daemon keeps serving
//!   (see server.rs, which catches the unwind);
//! - on the main thread: the daemon exits with code 101, and the supervisor restarts it
//!   with backoff, giving up after a crash loop.
//!
//! Native crashes (SIGSEGV etc. from FFI) do not reach this hook. Android's debuggerd
//! writes those to /data/tombstones and `logcat -b crash`, and the supervisor logs the
//! signal number.

use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::rotate::RotatingFile;

pub const CRASH_LOG_MAX: u64 = 256 * 1024;

static CRASH_LOG: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Installs the panic hook. `path` is the crash log file; `None` reports to stderr only.
pub fn install(path: Option<PathBuf>) {
    let _ = CRASH_LOG.set(path);
    std::panic::set_hook(Box::new(|info| {
        let report = report(info);
        if let Some(Some(p)) = CRASH_LOG.get() {
            if let Ok(mut f) = RotatingFile::open(p, CRASH_LOG_MAX) {
                let _ = f.write_all(report.as_bytes());
                let _ = f.flush();
            }
        }
        // First two lines only; the full report (with backtrace) is in crash.log.
        let short: String = report.lines().take(2).collect::<Vec<_>>().join(" | ");
        let _ = writeln!(std::io::stderr(), "{short}");
    }));
}

fn report(info: &PanicHookInfo<'_>) -> String {
    let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    };
    let location = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "?".into());
    let thread = std::thread::current();
    let backtrace = std::backtrace::Backtrace::force_capture();
    format_report(now_ms(), thread.name().unwrap_or("unnamed"), &location, &msg, &backtrace.to_string())
}

pub fn format_report(ts_ms: u128, thread: &str, location: &str, msg: &str, backtrace: &str) -> String {
    format!(
        "=== PANIC ts={ts_ms} adb-ultimate-daemon {} pid={} thread={thread}\n{location}: {msg}\nbacktrace:\n{backtrace}\n",
        adb_ultimate_core::VERSION,
        std::process::id(),
    )
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_the_essentials() {
        let r = format_report(42, "conn", "src/x.rs:7", "boom", "  0: frame");
        let first: Vec<&str> = r.lines().collect();
        assert!(first[0].starts_with("=== PANIC ts=42 adb-ultimate-daemon "));
        assert!(first[0].ends_with("thread=conn"));
        assert_eq!(first[1], "src/x.rs:7: boom");
        assert!(r.contains("  0: frame"));
    }

    // The only test that installs the (process-global) hook.
    #[test]
    fn panic_in_thread_is_written_to_crash_log() {
        let dir = std::env::temp_dir().join(format!("au-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("crash.log");
        install(Some(path.clone()));
        let r = std::thread::Builder::new().name("victim".into()).spawn(|| panic!("test panic 1234")).unwrap().join();
        assert!(r.is_err());
        let _ = std::panic::take_hook();
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.contains("thread=victim"), "{log}");
        assert!(log.contains("test panic 1234"), "{log}");
        assert!(log.contains("crash.rs:"), "{log}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
