//! Terminal sessions (advanced tier, docs/TERMINAL.md): the protocol's duplex stream.
//!
//! Wire rules (docs/PROTOCOL.md "Duplex streams"):
//! * Request{`terminal.open` | `terminal.open.root`} -> `Response{terminal_open}` (metadata) or
//!   `Response{error}` (final: nothing else follows).
//! * Then both directions at once: the daemon sends the terminal's output as
//!   `StreamChunk{seq 0..}`; the host sends `TerminalInput` frames (stdin bytes, resize, signal,
//!   stdin EOF, close).
//! * When the shell has exited, or the session was closed (host `close`, idle timeout, peer
//!   gone), the daemon sends an empty `StreamChunk{last = true}` and `Response{terminal_exit}`.
//! * The session returns to request/response once the daemon has sent `terminal_exit` **and**
//!   received `TerminalInput{close}`: the host sends `close` to end the session early, or as the
//!   acknowledgement after it read `terminal_exit`. Input that arrives after the exit is ignored.
//!
//! Daemon side: the connection thread keeps reading host frames (it owns the transport's read
//! half) while a scoped pump thread forwards output through a second handle of the same
//! connection ([`DuplexWriter`]). Guarantees, as for the A4 streams:
//! * bounded buffers: output is forwarded as it is read (at most [`MAX_CHUNK_DATA`] per chunk,
//!   blocking writes = transport backpressure); stdin frames are capped at [`MAX_STDIN_FRAME`];
//! * a closed or vanished host ends the session: the process group is terminated;
//! * no thread is wedged forever: the backend's output half polls with a timeout and reports
//!   the exit within a bounded time after `terminate`; the pump joins before the request ends;
//!   when the host stops answering after the exit, the pump shuts the connection down, which
//!   unblocks the reader.
//!
//! The backend only provides the two halves of a [`TerminalSession`]; it never touches framing.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rhizome_protocol::v1::{self, frame, request, response, terminal_input, Frame};
use rhizome_protocol::{read_frame, write_frame, FrameError, MAX_CHUNK_DATA};

use crate::error::{ApiError, ErrorCode};
use crate::peer::PeerClass;
use crate::session::{DeviceBackend, SessionEnd};
use crate::stream::{check_chunk, chunk_frame, response_frame, Served};

/// Largest `TerminalInput.stdin` the daemon accepts in one frame (senders split larger input).
pub const MAX_STDIN_FRAME: usize = 64 * 1024;
pub const DEFAULT_ROWS: u16 = 24;
pub const DEFAULT_COLS: u16 = 80;
/// Largest rows/cols accepted (larger values are clamped).
pub const MAX_DIMENSION: u32 = 1000;
pub const DEFAULT_TERM: &str = "xterm-256color";
/// How long the pump waits for output before it checks the idle timer again.
pub const POLL_INTERVAL: Duration = Duration::from_millis(200);
/// After `terminal_exit` the host has this long to send `close` before the connection is shut
/// down (a host that vanished without closing the socket must not pin the thread).
pub const CLOSE_GRACE: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------- backend contract

/// What the output half reports.
#[derive(Debug, Clone, PartialEq)]
pub enum TerminalEvent {
    Output(Vec<u8>),
    /// The shell exited (or was killed) and its output is drained. `reason` is "exited" or
    /// "signaled"; the session replaces it when it terminated the shell itself.
    Exited(v1::TerminalExit),
}

/// The output half, owned by the pump thread.
pub trait TerminalOutput: Send {
    /// Waits at most `wait` for output. `Ok(None)` = nothing yet. Must report `Exited` within a
    /// bounded time after [`TerminalControl::terminate`] (the implementation escalates to
    /// SIGKILL and gives up on a process that cannot be reaped).
    fn poll(&mut self, wait: Duration) -> io::Result<Option<TerminalEvent>>;
}

/// The control half, used by the connection thread (input) and the pump (terminate).
pub trait TerminalControl: Send {
    /// Writes to the shell's stdin. May block briefly; must not block forever (drop input the
    /// shell does not consume within a bounded time).
    fn write_stdin(&mut self, data: &[u8]) -> io::Result<()>;
    /// Closes the shell's stdin (pipe mode). With a pty, ^D is the host's job.
    fn stdin_eof(&mut self) -> io::Result<()>;
    /// TIOCSWINSZ (pty only; pipe mode ignores it).
    fn resize(&mut self, rows: u16, cols: u16) -> io::Result<()>;
    /// Signals the shell's whole process group.
    fn signal(&mut self, sig: v1::TerminalSignal) -> io::Result<()>;
    /// Ends the session: kills the process group (HUP, then KILL). Idempotent.
    fn terminate(&mut self);
    /// Called once with the final exit status (for the audit log). Never with output.
    fn ended(&mut self, _exit: &v1::TerminalExit) {}
}

/// A started terminal: metadata plus the two halves.
pub struct TerminalSession {
    pub info: v1::TerminalOpenInfo,
    pub output: Box<dyn TerminalOutput>,
    pub control: Box<dyn TerminalControl>,
    /// Zero = no idle timeout.
    pub idle_timeout: Duration,
}

/// A second handle on the session's connection, used to write while the connection thread
/// is blocked reading. Implemented by the daemon for its UNIX socket (a `try_clone`) and for
/// `--stdio` (stdout).
pub trait DuplexWriter: Write + Send {
    /// Shuts the connection down so a blocked read on the other handle returns.
    fn shutdown(&mut self);
    /// Turns the connection's idle read timeout off for the duration of a terminal session
    /// (the terminal has its own idle timeout) and back on afterwards.
    fn set_idle_read_timeout(&mut self, enabled: bool);
}

/// Opens a [`DuplexWriter`] for the current connection.
pub type DuplexFactory<'a> = &'a dyn Fn() -> io::Result<Box<dyn DuplexWriter>>;

// ---------------------------------------------------------------- pure helpers

/// The requested window size, defaulted and clamped to 1..=[`MAX_DIMENSION`].
pub fn window_size(rows: u32, cols: u32) -> (u16, u16) {
    let fix = |v: u32, d: u16| if v == 0 { d } else { v.min(MAX_DIMENSION) as u16 };
    (fix(rows, DEFAULT_ROWS), fix(cols, DEFAULT_COLS))
}

/// Whether `term` is an acceptable TERM value (empty = default).
pub fn valid_term(term: &str) -> bool {
    term.len() <= 64 && term.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}

/// Request-level checks shared by every backend: command, TERM. Returns the TERM to use.
pub fn check_open(op: &str, r: &v1::TerminalOpenRequest) -> Result<String, ApiError> {
    if r.command.len() > 64 * 1024 {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, "command is longer than 64 KiB"));
    }
    if r.command.contains('\0') {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, "command contains a NUL byte"));
    }
    if !valid_term(&r.term) {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, "term must be at most 64 bytes of [A-Za-z0-9._+-]"));
    }
    Ok(if r.term.is_empty() { DEFAULT_TERM.to_string() } else { r.term.clone() })
}

/// One validated host input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Stdin(Vec<u8>),
    Resize(u16, u16),
    Signal(v1::TerminalSignal),
    StdinEof,
    Close,
}

/// Checks a `TerminalInput` frame. `Err` = protocol violation (ends the connection).
pub fn check_input(i: v1::TerminalInput, request_id: &str) -> Result<Input, String> {
    if i.request_id != request_id {
        return Err(format!("terminal input for request {} while {request_id} is running", i.request_id));
    }
    use terminal_input::Input as I;
    match i.input {
        Some(I::Stdin(d)) if d.len() > MAX_STDIN_FRAME => Err(format!("terminal stdin frame of {} bytes exceeds the {MAX_STDIN_FRAME}-byte limit", d.len())),
        Some(I::Stdin(d)) => Ok(Input::Stdin(d)),
        Some(I::Resize(r)) if r.rows == 0 || r.cols == 0 => Err("terminal resize to 0 rows or columns".into()),
        Some(I::Resize(r)) => {
            let (rows, cols) = window_size(r.rows, r.cols);
            Ok(Input::Resize(rows, cols))
        }
        Some(I::Signal(s)) => match v1::TerminalSignal::try_from(s) {
            Ok(v1::TerminalSignal::Unspecified) | Err(_) => Err(format!("unknown terminal signal {s}")),
            Ok(sig) => Ok(Input::Signal(sig)),
        },
        Some(I::StdinEof(true)) => Ok(Input::StdinEof),
        Some(I::Close(true)) => Ok(Input::Close),
        Some(I::StdinEof(false)) | Some(I::Close(false)) | None => Err("empty terminal input".into()),
    }
}

/// The session's progress, shared by the connection thread and the pump (pure state machine).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DuplexState {
    /// The daemon sent (or tried to send) `terminal_exit`.
    pub exit_sent: bool,
    /// The host sent `close`.
    pub close_received: bool,
    /// The connection thread stopped reading (close, violation or the peer went away).
    pub reader_done: bool,
    /// Why the session terminated the shell itself; first reason wins.
    pub terminated: Option<&'static str>,
}

impl DuplexState {
    /// Records a terminate request; `true` the first time (the caller then kills the shell).
    pub fn request_terminate(&mut self, reason: &'static str) -> bool {
        if self.terminated.is_some() || self.exit_sent {
            return false;
        }
        self.terminated = Some(reason);
        true
    }
    /// The reason reported in `terminal_exit`: the session's own, else the process's.
    pub fn final_reason(&self, process_reason: &str) -> String {
        self.terminated.map(str::to_string).unwrap_or_else(|| process_reason.to_string())
    }
    /// Whether the duplex phase is over (the session may serve the next request).
    pub fn done(&self) -> bool {
        self.exit_sent && self.close_received
    }
    /// Whether the pump should wait for the host's `close` after the exit.
    pub fn awaiting_close(&self) -> bool {
        self.exit_sent && !self.close_received && !self.reader_done
    }
    /// Whether input from the host still reaches the shell.
    pub fn accepts_input(&self) -> bool {
        !self.exit_sent && self.terminated.is_none()
    }
}

// ---------------------------------------------------------------- daemon side

struct Shared<'a> {
    state: Mutex<DuplexState>,
    cv: Condvar,
    writer: Mutex<Box<dyn DuplexWriter>>,
    control: Mutex<Box<dyn TerminalControl + 'a>>,
    start: Instant,
    /// Milliseconds since `start` of the last input or output.
    activity: AtomicU64,
}

fn relock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic in the other thread must not wedge this one; the state stays usable.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Shared<'_> {
    fn touch(&self) {
        self.activity.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    fn idle_for(&self) -> Duration {
        self.start.elapsed().saturating_sub(Duration::from_millis(self.activity.load(Ordering::Relaxed)))
    }
    fn terminate(&self, reason: &'static str) {
        if relock(&self.state).request_terminate(reason) {
            relock(&self.control).terminate();
        }
    }
    fn send(&self, f: &Frame) -> Result<(), FrameError> {
        let mut w = relock(&self.writer);
        write_frame(&mut *w, f)
    }
    fn update(&self, f: impl FnOnce(&mut DuplexState)) {
        f(&mut relock(&self.state));
        self.cv.notify_all();
    }
}

/// Daemon side of a duplex (terminal) operation that passed the registry/capability/body checks.
pub(crate) fn serve_duplex<S, B>(s: &mut S, split: Option<DuplexFactory<'_>>, req: &v1::Request, backend: &B, peer: &PeerClass, peer_class: &str) -> Served
where
    S: Read + Write,
    B: DeviceBackend + ?Sized,
{
    let id = req.request_id.as_str();
    let refuse = |s: &mut S, e: ApiError| -> Served {
        let code = e.code.as_str().to_string();
        (code, write_frame(s, &response_frame(id, response::Result::Error(e.into()))).err().map(SessionEnd::Transport))
    };
    let Some(factory) = split else {
        return refuse(s, ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "this transport cannot carry a duplex stream (terminal)"));
    };
    let writer = match factory() {
        Ok(w) => w,
        Err(e) => return refuse(s, ApiError::new(ErrorCode::Internal, &req.operation, format!("cannot open a second handle on the connection: {e}"))),
    };
    let session = match backend.terminal(req, peer, peer_class) {
        Ok(t) => t,
        Err(e) => return refuse(s, e),
    };
    let TerminalSession { info, mut output, control, idle_timeout } = session;
    let shared = Shared {
        state: Mutex::new(DuplexState::default()),
        cv: Condvar::new(),
        writer: Mutex::new(writer),
        control: Mutex::new(control),
        start: Instant::now(),
        activity: AtomicU64::new(0),
    };
    relock(&shared.writer).set_idle_read_timeout(false);
    if let Err(e) = shared.send(&response_frame(id, response::Result::TerminalOpen(info))) {
        shared.terminate("client gone");
        // Drain the output half to its exit so the shell is reaped before we return.
        let _ = drain_to_exit(output.as_mut());
        return ("TRANSPORT".into(), Some(SessionEnd::Transport(e)));
    }
    let end = std::thread::scope(|scope| {
        let pump = scope.spawn(|| pump(output.as_mut(), &shared, id, idle_timeout));
        let end = read_inputs(s, &shared, &req.operation, id);
        let _ = pump.join();
        end
    });
    relock(&shared.writer).set_idle_read_timeout(true);
    let code = match &end {
        None => "ok".to_string(),
        Some(SessionEnd::Rejected(e)) => e.code.as_str().to_string(),
        Some(_) => "TRANSPORT".to_string(),
    };
    (code, end)
}

/// Polls the output half until it reports the exit (used when nothing can be sent any more).
fn drain_to_exit(out: &mut dyn TerminalOutput) -> Option<v1::TerminalExit> {
    for _ in 0..600 {
        match out.poll(POLL_INTERVAL) {
            Ok(Some(TerminalEvent::Exited(e))) => return Some(e),
            Ok(_) => {}
            Err(_) => std::thread::sleep(POLL_INTERVAL),
        }
    }
    None
}

/// The pump thread: output -> chunks, the exit -> last chunk + `terminal_exit`, idle timeout.
fn pump(out: &mut dyn TerminalOutput, sh: &Shared<'_>, id: &str, idle_timeout: Duration) {
    let mut seq = 0u64;
    let mut sending = true;
    let mut errors = 0u32;
    let exit = loop {
        match out.poll(POLL_INTERVAL) {
            Ok(Some(TerminalEvent::Output(d))) => {
                errors = 0;
                sh.touch();
                if !sending {
                    continue;
                }
                for piece in d.chunks(MAX_CHUNK_DATA) {
                    if sh.send(&chunk_frame(id, seq, piece.to_vec(), false)).is_err() {
                        sending = false;
                        sh.terminate("client gone");
                        break;
                    }
                    seq += 1;
                }
            }
            Ok(Some(TerminalEvent::Exited(e))) => break e,
            Ok(None) => {
                errors = 0;
                if !idle_timeout.is_zero() && sh.idle_for() >= idle_timeout {
                    sh.terminate("idle timeout");
                }
            }
            Err(_) => {
                // A broken output half: kill the shell; give up after a while without an exit.
                sh.terminate("internal error");
                errors += 1;
                if errors > 50 {
                    break v1::TerminalExit { exit_code: -1, signal: 0, reason: "internal error".into(), duration_ms: 0 };
                }
                std::thread::sleep(POLL_INTERVAL);
            }
        }
    };
    let mut exit = exit;
    exit.reason = relock(&sh.state).final_reason(&exit.reason);
    exit.duration_ms = sh.start.elapsed().as_millis() as u64;
    relock(&sh.control).ended(&exit);
    if sending {
        let sent = sh.send(&chunk_frame(id, seq, Vec::new(), true)).and_then(|_| sh.send(&response_frame(id, response::Result::TerminalExit(exit))));
        sending = sent.is_ok();
    }
    sh.update(|st| st.exit_sent = true);
    // Wait for the host's `close` (or for the reader to give up); then the request is over.
    let st = relock(&sh.state);
    let (st, _) = sh.cv.wait_timeout_while(st, CLOSE_GRACE, |st| st.awaiting_close()).unwrap_or_else(|p| p.into_inner());
    let hung = st.awaiting_close();
    drop(st);
    if hung || !sending {
        // Unblocks the reader: the host never acknowledged, or the connection is unusable.
        relock(&sh.writer).shutdown();
    }
}

/// The connection thread during a terminal: host frames -> the control half.
fn read_inputs<S: Read>(s: &mut S, sh: &Shared<'_>, op: &str, id: &str) -> Option<SessionEnd> {
    let end = loop {
        let input = match read_frame(s) {
            Ok(Frame { kind: Some(frame::Kind::TerminalInput(i)) }) => check_input(i, id),
            Ok(_) => Err("expected a TerminalInput frame during a terminal session".to_string()),
            Err(FrameError::Closed) => {
                sh.terminate("client gone");
                break Some(SessionEnd::Closed);
            }
            Err(e) => {
                sh.terminate("client gone");
                break Some(SessionEnd::Transport(e));
            }
        };
        let input = match input {
            Ok(i) => i,
            Err(reason) => {
                sh.terminate("violation");
                let e = ApiError::new(ErrorCode::InvalidRequest, op, reason);
                let _ = sh.send(&Frame { kind: Some(frame::Kind::Error(e.clone().into())) });
                break Some(SessionEnd::Rejected(e));
            }
        };
        if input == Input::Close {
            let exited = relock(&sh.state).exit_sent;
            sh.update(|st| st.close_received = true);
            if !exited {
                sh.terminate("closed");
            }
            break None;
        }
        if !relock(&sh.state).accepts_input() {
            continue; // after the exit: stale input, ignored
        }
        sh.touch();
        let mut c = relock(&sh.control);
        // Failures here (e.g. resize in pipe mode, a full pty) do not end the session.
        let _ = match input {
            Input::Stdin(d) => c.write_stdin(&d),
            Input::Resize(r, cl) => c.resize(r, cl),
            Input::Signal(sig) => c.signal(sig),
            Input::StdinEof => c.stdin_eof(),
            Input::Close => unreachable!("handled above"),
        };
    };
    sh.update(|st| st.reader_done = true);
    end
}

// ---------------------------------------------------------------- host side

/// What the host reads during a terminal session.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    Output(Vec<u8>),
    /// The session is over; send [`TerminalWriter::close`] (if not sent yet) to acknowledge.
    Exit(v1::TerminalExit),
}

/// Host-side reader of a terminal session (the daemon -> host direction).
pub struct TerminalReader<R> {
    r: R,
    id: String,
    op: String,
    seq: u64,
    last_seen: bool,
    done: bool,
}

impl<R: Read> TerminalReader<R> {
    /// `request_id` and `operation` of the `terminal.open*` request that started the session.
    pub fn new(r: R, request_id: &str, operation: &str) -> Self {
        Self { r, id: request_id.into(), op: operation.into(), seq: 0, last_seen: false, done: false }
    }

    /// The next output or the exit. After the exit, further calls fail.
    pub fn next_event(&mut self) -> Result<ClientEvent, ApiError> {
        let op = self.op.clone();
        let terr = |reason: String| ApiError::new(ErrorCode::Transport, &op, reason);
        if self.done {
            return Err(terr("the terminal session is over".into()));
        }
        loop {
            let f = read_frame(&mut self.r).map_err(|e| terr(e.to_string()))?;
            match f.kind {
                Some(frame::Kind::StreamChunk(c)) if !self.last_seen => {
                    check_chunk(&c, &self.id, self.seq).map_err(terr)?;
                    self.seq += 1;
                    self.last_seen = c.last;
                    if !c.data.is_empty() {
                        return Ok(ClientEvent::Output(c.data));
                    }
                }
                Some(frame::Kind::Response(r)) if r.request_id == self.id => {
                    self.done = true;
                    return match r.result {
                        Some(response::Result::TerminalExit(e)) if self.last_seen => Ok(ClientEvent::Exit(e)),
                        Some(response::Result::Error(e)) => Err(e.into()),
                        _ => Err(terr("unexpected result during a terminal session".into())),
                    };
                }
                Some(frame::Kind::Error(e)) => {
                    self.done = true;
                    return Err(e.into());
                }
                _ => return Err(terr("unexpected frame during a terminal session".into())),
            }
        }
    }
}

/// Host-side writer of a terminal session (the host -> daemon direction).
pub struct TerminalWriter<W> {
    w: W,
    id: String,
    op: String,
    closed: bool,
}

impl<W: Write> TerminalWriter<W> {
    pub fn new(w: W, request_id: &str, operation: &str) -> Self {
        Self { w, id: request_id.into(), op: operation.into(), closed: false }
    }

    fn send(&mut self, input: terminal_input::Input) -> Result<(), ApiError> {
        let f = Frame { kind: Some(frame::Kind::TerminalInput(v1::TerminalInput { request_id: self.id.clone(), input: Some(input) })) };
        write_frame(&mut self.w, &f).map_err(|e| ApiError::new(ErrorCode::Transport, &self.op, e.to_string()))
    }

    /// Sends stdin bytes, split into frames of at most [`MAX_STDIN_FRAME`].
    pub fn stdin(&mut self, data: &[u8]) -> Result<(), ApiError> {
        for piece in data.chunks(MAX_STDIN_FRAME) {
            self.send(terminal_input::Input::Stdin(piece.to_vec()))?;
        }
        Ok(())
    }
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<(), ApiError> {
        self.send(terminal_input::Input::Resize(v1::TerminalResize { rows: rows.into(), cols: cols.into() }))
    }
    pub fn signal(&mut self, sig: v1::TerminalSignal) -> Result<(), ApiError> {
        self.send(terminal_input::Input::Signal(sig as i32))
    }
    pub fn stdin_eof(&mut self) -> Result<(), ApiError> {
        self.send(terminal_input::Input::StdinEof(true))
    }
    /// Ends the session (or acknowledges its exit). Sent at most once.
    pub fn close(&mut self) -> Result<(), ApiError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        self.send(terminal_input::Input::Close(true))
    }
}

/// The `terminal.open*` operation for a root or shell (uid 2000) terminal.
pub fn operation(root: bool) -> &'static str {
    if root {
        "terminal.open.root"
    } else {
        "terminal.open"
    }
}

/// The request body for `terminal.open*`.
pub fn open_body(command: Option<&str>, pty: bool, rows: u16, cols: u16, term: &str) -> request::Body {
    request::Body::TerminalOpen(v1::TerminalOpenRequest { command: command.unwrap_or_default().into(), pty, rows: rows.into(), cols: cols.into(), term: term.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(i: terminal_input::Input) -> v1::TerminalInput {
        v1::TerminalInput { request_id: "r1".into(), input: Some(i) }
    }

    #[test]
    fn window_size_defaults_and_clamps() {
        assert_eq!(window_size(0, 0), (24, 80));
        assert_eq!(window_size(50, 0), (50, 80));
        assert_eq!(window_size(5000, 70000), (1000, 1000));
        assert_eq!(window_size(1, 1), (1, 1));
    }

    #[test]
    fn term_and_command_checks() {
        let ok = |t: &str| check_open("terminal.open", &v1::TerminalOpenRequest { term: t.into(), ..Default::default() });
        assert_eq!(ok("").unwrap(), "xterm-256color");
        assert_eq!(ok("vt100").unwrap(), "vt100");
        assert_eq!(ok("screen.xterm-256color").unwrap(), "screen.xterm-256color");
        for bad in ["x y", "a;b", "$(id)", "xterm\n", &"x".repeat(65)] {
            assert_eq!(ok(bad).unwrap_err().code, ErrorCode::InvalidRequest, "{bad:?}");
        }
        let nul = v1::TerminalOpenRequest { command: "echo\0hi".into(), ..Default::default() };
        assert_eq!(check_open("terminal.open", &nul).unwrap_err().code, ErrorCode::InvalidRequest);
        let long = v1::TerminalOpenRequest { command: "x".repeat(64 * 1024 + 1), ..Default::default() };
        assert!(check_open("terminal.open", &long).is_err());
    }

    #[test]
    fn input_validation() {
        use terminal_input::Input as I;
        assert_eq!(check_input(input(I::Stdin(b"ls\r".to_vec())), "r1"), Ok(Input::Stdin(b"ls\r".to_vec())));
        assert!(check_input(input(I::Stdin(vec![0; MAX_STDIN_FRAME + 1])), "r1").is_err());
        assert!(check_input(input(I::Stdin(vec![0; MAX_STDIN_FRAME])), "r1").is_ok());
        assert_eq!(check_input(input(I::Resize(v1::TerminalResize { rows: 40, cols: 5000 })), "r1"), Ok(Input::Resize(40, 1000)));
        assert!(check_input(input(I::Resize(v1::TerminalResize { rows: 0, cols: 80 })), "r1").is_err());
        assert_eq!(check_input(input(I::Signal(v1::TerminalSignal::Int as i32)), "r1"), Ok(Input::Signal(v1::TerminalSignal::Int)));
        assert!(check_input(input(I::Signal(0)), "r1").is_err());
        assert!(check_input(input(I::Signal(99)), "r1").is_err());
        assert_eq!(check_input(input(I::StdinEof(true)), "r1"), Ok(Input::StdinEof));
        assert_eq!(check_input(input(I::Close(true)), "r1"), Ok(Input::Close));
        assert!(check_input(input(I::Close(false)), "r1").is_err());
        assert!(check_input(v1::TerminalInput { request_id: "r1".into(), input: None }, "r1").is_err());
        assert!(check_input(input(I::Close(true)), "other").is_err());
    }

    #[test]
    fn state_machine() {
        // Shell exits first: done only after the host's close.
        let mut st = DuplexState::default();
        assert!(st.accepts_input() && !st.done());
        st.exit_sent = true;
        assert!(st.awaiting_close() && !st.accepts_input() && !st.done());
        assert!(!st.request_terminate("closed"), "nothing to kill after the exit");
        assert_eq!(st.final_reason("exited"), "exited");
        st.close_received = true;
        assert!(st.done() && !st.awaiting_close());

        // Host closes first: terminate once, the reason sticks.
        let mut st = DuplexState::default();
        assert!(st.request_terminate("closed"));
        assert!(!st.request_terminate("idle timeout"));
        assert!(!st.accepts_input());
        assert_eq!(st.final_reason("signaled"), "closed");
        st.close_received = true;
        st.exit_sent = true;
        assert!(st.done());

        // Peer vanished: the pump must not wait for a close that never comes.
        let mut st = DuplexState { exit_sent: true, reader_done: true, ..Default::default() };
        assert!(!st.awaiting_close());
        st.reader_done = false;
        assert!(st.awaiting_close());
    }

    #[test]
    fn host_frames_roundtrip() {
        let mut buf = Vec::new();
        let mut w = TerminalWriter::new(&mut buf, "r1", "terminal.open");
        w.stdin(&vec![b'a'; MAX_STDIN_FRAME + 10]).unwrap();
        w.resize(30, 100).unwrap();
        w.signal(v1::TerminalSignal::Hup).unwrap();
        w.stdin_eof().unwrap();
        w.close().unwrap();
        w.close().unwrap(); // only once on the wire
        let mut r = &buf[..];
        let mut got = Vec::new();
        while let Ok(Frame { kind: Some(frame::Kind::TerminalInput(i)) }) = read_frame(&mut r) {
            got.push(check_input(i, "r1").unwrap());
        }
        assert_eq!(
            got,
            vec![
                Input::Stdin(vec![b'a'; MAX_STDIN_FRAME]),
                Input::Stdin(vec![b'a'; 10]),
                Input::Resize(30, 100),
                Input::Signal(v1::TerminalSignal::Hup),
                Input::StdinEof,
                Input::Close
            ]
        );
    }

    #[test]
    fn reader_decodes_output_and_exit() {
        let mut buf = Vec::new();
        write_frame(&mut buf, &chunk_frame("r1", 0, b"hi\r\n".to_vec(), false)).unwrap();
        write_frame(&mut buf, &chunk_frame("r1", 1, Vec::new(), true)).unwrap();
        let exit = v1::TerminalExit { exit_code: 3, signal: 0, reason: "exited".into(), duration_ms: 5 };
        write_frame(&mut buf, &response_frame("r1", response::Result::TerminalExit(exit.clone()))).unwrap();
        let mut r = TerminalReader::new(&buf[..], "r1", "terminal.open");
        assert_eq!(r.next_event().unwrap(), ClientEvent::Output(b"hi\r\n".to_vec()));
        assert_eq!(r.next_event().unwrap(), ClientEvent::Exit(exit));
        assert!(r.next_event().is_err());

        // Out-of-order chunk, and an exit before the last chunk, are violations.
        let mut buf = Vec::new();
        write_frame(&mut buf, &chunk_frame("r1", 1, b"x".to_vec(), false)).unwrap();
        assert_eq!(TerminalReader::new(&buf[..], "r1", "terminal.open").next_event().unwrap_err().code, ErrorCode::Transport);
        let mut buf = Vec::new();
        write_frame(&mut buf, &response_frame("r1", response::Result::TerminalExit(v1::TerminalExit::default()))).unwrap();
        assert!(TerminalReader::new(&buf[..], "r1", "terminal.open").next_event().is_err());
        // A mid-session error Response is the daemon's error.
        let mut buf = Vec::new();
        let e = ApiError::new(ErrorCode::Internal, "terminal.open", "boom");
        write_frame(&mut buf, &response_frame("r1", response::Result::Error(e.into()))).unwrap();
        assert_eq!(TerminalReader::new(&buf[..], "r1", "terminal.open").next_event().unwrap_err().code, ErrorCode::Internal);
    }

    #[test]
    fn operation_names() {
        assert_eq!(operation(false), "terminal.open");
        assert_eq!(operation(true), "terminal.open.root");
        match open_body(Some("id"), false, 0, 0, "") {
            request::Body::TerminalOpen(r) => assert!(r.command == "id" && !r.pty),
            _ => panic!(),
        }
    }
}
