//! End-to-end: the terminal duplex stream (docs/TERMINAL.md) between the host client helpers
//! and the daemon session, over in-memory pipes, with a fake shell.

#![allow(clippy::result_large_err)] // see crates/core/src/lib.rs

use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rhizome_core::capability::CapabilitySet;
use rhizome_core::client::Client;
use rhizome_core::oplog::{JsonLinesLog, NullLog};
use rhizome_core::peer::PeerClass;
use rhizome_core::session::{serve_split, serve_with_ops, DeviceBackend, DeviceFacts, SessionEnd};
use rhizome_core::terminal::{self, ClientEvent, DuplexWriter, TerminalControl, TerminalEvent, TerminalOutput, TerminalReader, TerminalSession, TerminalWriter};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, frame, request, Frame};
use rhizome_protocol::{read_frame, write_frame};

struct End {
    r: PipeReader,
    w: PipeWriter,
}
impl Read for End {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.r.read(b)
    }
}
impl Write for End {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.w.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

fn pair() -> (End, End) {
    let (r1, w1) = io::pipe().unwrap();
    let (r2, w2) = io::pipe().unwrap();
    (End { r: r1, w: w2 }, End { r: r2, w: w1 })
}

struct PipeDuplex(PipeWriter);
impl Write for PipeDuplex {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl DuplexWriter for PipeDuplex {
    fn shutdown(&mut self) {}
    fn set_idle_read_timeout(&mut self, _enabled: bool) {}
}

enum Msg {
    Stdin(Vec<u8>),
    Terminate,
}

/// A fake shell: echoes stdin; "exit N" exits with N; terminate = killed by signal 9.
struct FakeOut {
    rx: Receiver<Msg>,
    exited: bool,
}
impl TerminalOutput for FakeOut {
    fn poll(&mut self, wait: Duration) -> io::Result<Option<TerminalEvent>> {
        if self.exited {
            return Ok(Some(TerminalEvent::Exited(v1::TerminalExit { exit_code: 0, signal: 9, reason: "signaled".into(), duration_ms: 0 })));
        }
        match self.rx.recv_timeout(wait) {
            Ok(Msg::Stdin(d)) => {
                let text = String::from_utf8_lossy(&d).to_string();
                if let Some(code) = text.trim().strip_prefix("exit ") {
                    self.exited = true;
                    return Ok(Some(TerminalEvent::Exited(v1::TerminalExit { exit_code: code.parse().unwrap(), signal: 0, reason: "exited".into(), duration_ms: 0 })));
                }
                Ok(Some(TerminalEvent::Output(d)))
            }
            Ok(Msg::Terminate) | Err(RecvTimeoutError::Disconnected) => {
                self.exited = true;
                Ok(Some(TerminalEvent::Exited(v1::TerminalExit { exit_code: 0, signal: 9, reason: "signaled".into(), duration_ms: 0 })))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
        }
    }
}

struct FakeCtl {
    tx: Sender<Msg>,
    log: Arc<Mutex<Vec<String>>>,
}
impl TerminalControl for FakeCtl {
    fn write_stdin(&mut self, data: &[u8]) -> io::Result<()> {
        let _ = self.tx.send(Msg::Stdin(data.to_vec()));
        Ok(())
    }
    fn stdin_eof(&mut self) -> io::Result<()> {
        self.log.lock().unwrap().push("eof".into());
        Ok(())
    }
    fn resize(&mut self, rows: u16, cols: u16) -> io::Result<()> {
        self.log.lock().unwrap().push(format!("resize {rows}x{cols}"));
        Ok(())
    }
    fn signal(&mut self, sig: v1::TerminalSignal) -> io::Result<()> {
        self.log.lock().unwrap().push(format!("signal {}", sig.as_str_name()));
        Ok(())
    }
    fn terminate(&mut self) {
        self.log.lock().unwrap().push("terminate".into());
        let _ = self.tx.send(Msg::Terminate);
    }
    fn ended(&mut self, exit: &v1::TerminalExit) {
        self.log.lock().unwrap().push(format!("ended {} {} {}", exit.exit_code, exit.signal, exit.reason));
    }
}

struct Fake {
    facts: DeviceFacts,
    detected: CapabilitySet,
    idle: Duration,
    log: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    fn new(idle: Duration) -> Self {
        Self { facts: DeviceFacts::default(), detected: ["device.read", "terminal", "terminal.root"].iter().map(|c| c.parse().unwrap()).collect(), idle, log: Arc::default() }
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
    fn device_info(&self) -> Result<v1::DeviceInfo, ApiError> {
        Ok(v1::DeviceInfo { model: "Pixel 8 Pro".into(), ..Default::default() })
    }
    fn terminal(&self, req: &v1::Request, _peer: &PeerClass, peer_class: &str) -> Result<TerminalSession, ApiError> {
        let Some(request::Body::TerminalOpen(r)) = &req.body else { unreachable!("checked by the registry") };
        terminal::check_open(&req.operation, r)?;
        self.log.lock().unwrap().push(format!("open {} {peer_class}", req.operation));
        let (tx, rx) = channel();
        let info = v1::TerminalOpenInfo { session_id: "t1".into(), pid: 42, uid: if req.operation.ends_with(".root") { 0 } else { 2000 }, pty: r.pty, ..Default::default() };
        Ok(TerminalSession { info, output: Box::new(FakeOut { rx, exited: false }), control: Box::new(FakeCtl { tx, log: self.log.clone() }), idle_timeout: self.idle })
    }
}

type Server = thread::JoinHandle<(SessionEnd, String)>;

fn spawn(fake: Fake, split: bool) -> (End, Server) {
    let (client, mut server) = pair();
    let h = thread::spawn(move || {
        let log = JsonLinesLog::new(Vec::new());
        let end = if split {
            let w = server.w.try_clone().unwrap();
            let factory = move || -> io::Result<Box<dyn DuplexWriter>> { Ok(Box::new(PipeDuplex(w.try_clone()?))) };
            serve_split(&mut server, &factory, &PeerClass::Host, &fake, &log, &[])
        } else {
            serve_with_ops(&mut server, &PeerClass::Host, &fake, &log, &[])
        };
        (end, String::from_utf8(log.into_inner()).unwrap())
    });
    (client, h)
}

fn open(c: &mut Client<End>, root: bool) -> Result<(String, v1::TerminalOpenInfo, TerminalReader<PipeReader>, TerminalWriter<PipeWriter>), ApiError> {
    let (id, info) = c.open_terminal(root, terminal::open_body(None, true, 24, 80, ""), &NullLog)?;
    let op = terminal::operation(root);
    let r = TerminalReader::new(c.stream().r.try_clone().unwrap(), &id, op);
    let w = TerminalWriter::new(c.stream().w.try_clone().unwrap(), &id, op);
    Ok((id, info, r, w))
}

#[test]
fn echo_exit_code_and_the_session_continues_after_close() {
    let fake = Fake::new(Duration::ZERO);
    let log = fake.log.clone();
    let (s, h) = spawn(fake, true);
    let mut c = Client::handshake(s, "SER", &["terminal", "device.read"]).unwrap();
    let (id, info, mut r, mut w) = open(&mut c, false).unwrap();
    assert_eq!((info.uid, info.pid), (2000, 42));
    w.resize(40, 120).unwrap();
    w.signal(v1::TerminalSignal::Int).unwrap();
    w.stdin(b"hello\n").unwrap();
    assert_eq!(r.next_event().unwrap(), ClientEvent::Output(b"hello\n".to_vec()));
    // Output larger than one chunk is split and arrives whole.
    let big = vec![b'x'; (1 << 20) + 5];
    for piece in big.chunks(60_000) {
        w.stdin(piece).unwrap();
    }
    let mut got = 0;
    while got < big.len() {
        match r.next_event().unwrap() {
            ClientEvent::Output(d) => got += d.len(),
            e => panic!("{e:?}"),
        }
    }
    w.stdin(b"exit 3").unwrap();
    match r.next_event().unwrap() {
        ClientEvent::Exit(e) => assert_eq!((e.exit_code, e.signal, e.reason.as_str()), (3, 0, "exited")),
        e => panic!("{e:?}"),
    }
    w.close().unwrap();
    // The session is back to request/response on the same connection.
    let mut raw = c.stream().w.try_clone().unwrap();
    let mut rin = c.stream().r.try_clone().unwrap();
    let req = v1::Request { request_id: "next".into(), operation: "device.info".into(), device: String::new(), body: None };
    write_frame(&mut raw, &Frame { kind: Some(frame::Kind::Request(req)) }).unwrap();
    match read_frame(&mut rin).unwrap().kind {
        Some(frame::Kind::Response(r)) => assert!(r.request_id == "next" && matches!(r.result, Some(v1::response::Result::DeviceInfo(_)))),
        k => panic!("{k:?}"),
    }
    drop((c, r, w, raw, rin));
    let (end, oplog) = h.join().unwrap();
    assert!(matches!(end, SessionEnd::Closed), "{end:?}");
    let l = log.lock().unwrap().clone();
    assert_eq!(l, vec!["open terminal.open host", "resize 40x120", "signal TERMINAL_SIGNAL_INT", "ended 3 0 exited"]);
    let rec: serde_json::Value = serde_json::from_str(oplog.lines().next().unwrap()).unwrap();
    assert_eq!((rec["operation"].as_str(), rec["result"].as_str(), rec["request_id"].as_str()), (Some("terminal.open"), Some("ok"), Some(id.as_str())));
}

#[test]
fn host_close_terminates_the_shell() {
    let fake = Fake::new(Duration::ZERO);
    let log = fake.log.clone();
    let (s, h) = spawn(fake, true);
    let mut c = Client::handshake(s, "SER", &["terminal.root"]).unwrap();
    let (_, info, mut r, mut w) = open(&mut c, true).unwrap();
    assert_eq!(info.uid, 0);
    w.close().unwrap();
    match r.next_event().unwrap() {
        ClientEvent::Exit(e) => assert_eq!((e.signal, e.reason.as_str()), (9, "closed")),
        e => panic!("{e:?}"),
    }
    drop((c, r, w));
    assert!(matches!(h.join().unwrap().0, SessionEnd::Closed));
    let l = log.lock().unwrap().clone();
    assert_eq!(l, vec!["open terminal.open.root host", "terminate", "ended 0 9 closed"]);
}

#[test]
fn vanished_host_terminates_the_shell_and_ends_the_session() {
    let fake = Fake::new(Duration::ZERO);
    let log = fake.log.clone();
    let (s, h) = spawn(fake, true);
    let mut c = Client::handshake(s, "SER", &["terminal"]).unwrap();
    let (_, _, r, w) = open(&mut c, false).unwrap();
    drop((c, r, w));
    let (end, _) = h.join().unwrap();
    assert!(matches!(end, SessionEnd::Closed | SessionEnd::Transport(_)), "{end:?}");
    let l = log.lock().unwrap().clone();
    assert_eq!(l[1], "terminate");
    assert!(l[2].ends_with("client gone"), "{l:?}");
}

#[test]
fn idle_timeout_ends_the_session() {
    let fake = Fake::new(Duration::from_millis(300));
    let (s, h) = spawn(fake, true);
    let mut c = Client::handshake(s, "SER", &["terminal"]).unwrap();
    let (_, _, mut r, mut w) = open(&mut c, false).unwrap();
    match r.next_event().unwrap() {
        ClientEvent::Exit(e) => assert_eq!(e.reason, "idle timeout"),
        e => panic!("{e:?}"),
    }
    w.close().unwrap();
    drop((c, r, w));
    assert!(matches!(h.join().unwrap().0, SessionEnd::Closed));
}

#[test]
fn violation_ends_the_connection() {
    let (s, h) = spawn(Fake::new(Duration::ZERO), true);
    let mut c = Client::handshake(s, "SER", &["terminal"]).unwrap();
    let (_, _, mut r, _w) = open(&mut c, false).unwrap();
    // A Request in the middle of a terminal session.
    let mut raw = c.stream().w.try_clone().unwrap();
    let req = v1::Request { request_id: "x".into(), operation: "device.info".into(), device: String::new(), body: None };
    write_frame(&mut raw, &Frame { kind: Some(frame::Kind::Request(req)) }).unwrap();
    // The exit (reason "violation") and/or the session Error arrive; then the session ends.
    let mut saw_error = false;
    while let Ok(ev) = r.next_event() {
        if let ClientEvent::Exit(e) = ev {
            assert_eq!(e.reason, "violation");
        }
    }
    let (end, _) = h.join().unwrap();
    if let SessionEnd::Rejected(e) = end {
        saw_error = e.code == ErrorCode::InvalidRequest;
    }
    assert!(saw_error);
}

#[test]
fn refusals_before_any_stream() {
    // Not granted: an empty request never gets the dangerous capability.
    let (s, _h) = spawn(Fake::new(Duration::ZERO), true);
    let mut c = Client::handshake(s, "SER", &[]).unwrap();
    assert_eq!(c.open_terminal(false, terminal::open_body(None, true, 0, 0, ""), &NullLog).unwrap_err().code, ErrorCode::PermissionDenied);
    // terminal does not open the root terminal.
    let (s, _h) = spawn(Fake::new(Duration::ZERO), true);
    let mut c = Client::handshake(s, "SER", &["terminal"]).unwrap();
    let e = c.open_terminal(true, terminal::open_body(None, true, 0, 0, ""), &NullLog).unwrap_err();
    assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "terminal.root"));
    // Bad TERM: refused by the backend, before anything streams.
    let (s, _h) = spawn(Fake::new(Duration::ZERO), true);
    let mut c = Client::handshake(s, "SER", &["terminal"]).unwrap();
    assert_eq!(c.open_terminal(false, terminal::open_body(None, true, 0, 0, "x;y"), &NullLog).unwrap_err().code, ErrorCode::InvalidRequest);
    // A transport without a second handle cannot carry a duplex stream.
    let (s, _h) = spawn(Fake::new(Duration::ZERO), false);
    let mut c = Client::handshake(s, "SER", &["terminal"]).unwrap();
    assert_eq!(c.open_terminal(false, terminal::open_body(None, true, 0, 0, ""), &NullLog).unwrap_err().code, ErrorCode::UnsupportedOperation);
    // A plain call to the duplex op is refused locally.
    let (s, _h) = spawn(Fake::new(Duration::ZERO), true);
    let mut c = Client::handshake(s, "SER", &["terminal"]).unwrap();
    let e = c.call("terminal.open", None, &NullLog).unwrap_err();
    assert_eq!((e.code, e.reason.as_str()), (ErrorCode::InvalidRequest, "duplex operation: use open_terminal"));
}
