//! The app's terminal: the daemon's `terminal.open` / `terminal.open.root` (docs/TERMINAL.md),
//! opened through the CLI's own `rhizome_cli::shell::open` (same grant check, same
//! "switched off" message as `rhizome shell`), with a pty, driven by xterm.js in the page.
//!
//! Each session has a reader thread that turns the daemon's output into [`Event`]s; input,
//! resizes and close go through the session's [`TerminalWriter`].

use std::collections::HashMap;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rhizome_cli::shell::{self, Opened, Utf8Lossy};
use rhizome_core::adb::AdbServer;
use rhizome_core::terminal::{self, ClientEvent, TerminalReader, TerminalWriter};
use serde::Serialize;
use serde_json::{json, Value};

use crate::api;

/// What the page receives from a session.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// Opened: uid, SELinux context and the daemon's note (e.g. "pty unavailable").
    Opened { uid: u32, context: String, note: String, root: bool },
    /// Output, decoded as UTF-8 (incomplete sequences wait for the next chunk).
    Output { data: String },
    /// The shell ended: its exit code (128+N for signal N, like `rhizome shell`) and why.
    Exit { code: i32, reason: String },
    /// The connection broke.
    Error { reason: String },
}

type Writer = Arc<Mutex<TerminalWriter<TcpStream>>>;

/// The open sessions. Cloning gives another handle to the same sessions.
#[derive(Default, Clone)]
pub struct Terminals {
    next: Arc<AtomicU64>,
    open: Arc<Mutex<HashMap<u64, Writer>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Window size the daemon accepts (it clamps too).
pub fn clamp_size(rows: u16, cols: u16) -> (u16, u16) {
    (rows.clamp(2, 1000), cols.clamp(10, 1000))
}

impl Terminals {
    /// Opens a terminal on `serial` (root or uid 2000); `on_event` gets everything that happens.
    /// Returns the session number for [`Self::input`], [`Self::resize`], [`Self::close`].
    pub fn open(&self, serial: Option<&str>, root: bool, rows: u16, cols: u16, on_event: impl Fn(Event) + Send + 'static) -> Result<u64, Value> {
        let cli = api::cli_for(serial)?;
        let adb = AdbServer::from_env();
        let log = rhizome_cli::logs::operation_log();
        let size = clamp_size(rows, cols);
        let opened = shell::open(&cli, &adb, root, None, true, size, terminal::DEFAULT_TERM, Duration::from_secs(10), log.as_ref());
        let s = match opened {
            Ok(Opened::Session(s)) => s,
            // Only in text mode; the app passes --json, so a switched-off terminal is an error.
            Ok(Opened::Off(help)) => return Err(api::error("CAPABILITY_UNAVAILABLE", terminal::operation(root), help.one_line())),
            Err(e) => return Err(serde_json::to_value(&e).unwrap_or_else(|_| json!({"error": "INTERNAL"}))),
        };
        let transport = |e: std::io::Error| api::error("TRANSPORT", s.op, e.to_string());
        let tcp = s.stream();
        tcp.set_read_timeout(None).map_err(transport)?;
        let reader = tcp.try_clone().map_err(transport)?;
        let writer: Writer = Arc::new(Mutex::new(TerminalWriter::new(tcp.try_clone().map_err(transport)?, &s.id, s.op)));
        let n = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        lock(&self.open).insert(n, writer.clone());
        on_event(Event::Opened { uid: s.info.uid, context: s.info.selinux_context.clone(), note: s.info.note.clone(), root });
        let open = self.open.clone();
        std::thread::Builder::new()
            .name(format!("terminal-{n}"))
            .spawn(move || {
                // The session (and its client) lives as long as this thread reads.
                let s = s;
                let mut r = TerminalReader::new(reader, &s.id, s.op);
                let mut text = Utf8Lossy::default();
                loop {
                    match r.next_event() {
                        Ok(ClientEvent::Output(d)) => {
                            let data = text.push(&d);
                            if !data.is_empty() {
                                on_event(Event::Output { data });
                            }
                        }
                        Ok(ClientEvent::Exit(e)) => {
                            let _ = lock(&writer).close();
                            on_event(Event::Exit { code: shell::exit_code(&e), reason: e.reason.clone() });
                            break;
                        }
                        Err(e) => {
                            on_event(Event::Error { reason: e.reason.clone() });
                            break;
                        }
                    }
                }
                lock(&open).remove(&n);
            })
            .map_err(|e| api::error("INTERNAL", "terminal", e.to_string()))?;
        Ok(n)
    }

    fn writer(&self, id: u64) -> Result<Writer, Value> {
        lock(&self.open).get(&id).cloned().ok_or_else(|| api::error("NOT_FOUND", "terminal", "this terminal session has ended"))
    }

    /// Typed text (xterm.js gives the bytes a terminal would send, as a string).
    pub fn input(&self, id: u64, data: &str) -> Result<(), Value> {
        let w = self.writer(id)?;
        let r = lock(&w).stdin(data.as_bytes());
        r.map_err(|e| serde_json::to_value(&e).unwrap_or(Value::Null))
    }

    pub fn resize(&self, id: u64, rows: u16, cols: u16) -> Result<(), Value> {
        let (rows, cols) = clamp_size(rows, cols);
        let w = self.writer(id)?;
        let r = lock(&w).resize(rows, cols);
        r.map_err(|e| serde_json::to_value(&e).unwrap_or(Value::Null))
    }

    /// Ends the session (the shell gets SIGHUP on the device); the reader then reports the exit.
    pub fn close(&self, id: u64) -> Result<(), Value> {
        let Ok(w) = self.writer(id) else { return Ok(()) };
        let r = lock(&w).close();
        r.map_err(|e| serde_json::to_value(&e).unwrap_or(Value::Null))
    }

    /// Closes every session (the window is closing).
    pub fn close_all(&self) {
        let all: Vec<Writer> = lock(&self.open).values().cloned().collect();
        for w in all {
            let _ = lock(&w).close();
        }
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        lock(&self.open).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_clamped() {
        assert_eq!(clamp_size(0, 0), (2, 10));
        assert_eq!(clamp_size(40, 120), (40, 120));
        assert_eq!(clamp_size(5000, 5000), (1000, 1000));
    }

    #[test]
    fn events_serialize_for_the_page() {
        assert_eq!(serde_json::to_value(Event::Output { data: "a".into() }).unwrap(), json!({"kind": "output", "data": "a"}));
        assert_eq!(serde_json::to_value(Event::Exit { code: 130, reason: "signaled".into() }).unwrap(), json!({"kind": "exit", "code": 130, "reason": "signaled"}));
    }

    #[test]
    fn unknown_sessions() {
        let t = Terminals::default();
        assert!(t.input(7, "x").is_err());
        assert!(t.resize(7, 10, 10).is_err());
        assert!(t.close(7).is_ok(), "closing an ended session is fine");
        assert_eq!(t.count(), 0);
    }
}
