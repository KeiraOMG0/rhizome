//! The channel between the daemon and one Shizuku server process: normal frames over the
//! process's stdin/stdout, but **both** sides send Requests (docs/SHIZUKU.md "Server channel").
//!
//! - server -> daemon requests (`shizuku.server.hello/check/request/usage`) are answered on the
//!   dispatcher thread by the [`Handler`]; the handler must never wait for the server itself;
//! - daemon -> server: [`Link::call`] waits for the matching Response; [`Link::notify`] writes a
//!   Request and ignores the answer (decisions, sweeps).
//!
//! Only the spawned process holds these pipes, so nothing on the channel needs authenticating.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, frame, request, response, Frame};
use rhizome_protocol::{write_frame, FrameError};

use super::policy::Level;

pub type Msg = v1::ShizukuServerMessage;
/// Answers a request the server sent: `(server level, operation, body)`.
pub type Handler = Arc<dyn Fn(Level, &str, Msg) -> Result<Msg, ApiError> + Send + Sync>;

pub const PREFIX: &str = "shizuku.server.";

pub struct Link {
    level: Level,
    input: Mutex<Box<dyn Write + Send>>,
    waiting: Mutex<HashMap<String, Sender<Result<Msg, ApiError>>>>,
    alive: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Link {
    /// Starts the dispatcher thread; it returns when the server's output ends.
    pub fn start(level: Level, input: Box<dyn Write + Send>, frames: Receiver<Result<Frame, FrameError>>, handler: Handler) -> (Arc<Link>, std::thread::JoinHandle<()>) {
        let link = Arc::new(Link { level, input: Mutex::new(input), waiting: Mutex::new(HashMap::new()), alive: AtomicBool::new(true) });
        let l = link.clone();
        let t = std::thread::Builder::new()
            .name(format!("shizuku-{}", level.as_str()))
            .spawn(move || {
                while let Ok(Ok(f)) = frames.recv() {
                    l.dispatch(f, &handler);
                }
                l.alive.store(false, Ordering::SeqCst);
                for (_, tx) in lock(&l.waiting).drain() {
                    let _ = tx.send(Err(ApiError::new(ErrorCode::Internal, "shizuku", "the Shizuku server exited").backend("shizuku")));
                }
            })
            .expect("spawn dispatcher");
        (link, t)
    }

    pub fn level(&self) -> Level {
        self.level
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn write(&self, f: &Frame) -> Result<(), FrameError> {
        let mut w = lock(&self.input);
        write_frame(&mut *w, f)?;
        w.flush().map_err(FrameError::Io)
    }

    fn dispatch(&self, f: Frame, handler: &Handler) {
        match f.kind {
            Some(frame::Kind::Response(r)) => {
                let Some(tx) = lock(&self.waiting).remove(&r.request_id) else { return };
                let res = match r.result {
                    Some(response::Result::ShizukuServer(m)) => Ok(m),
                    Some(response::Result::Error(e)) => Err(e.into()),
                    _ => Err(ApiError::new(ErrorCode::Internal, "shizuku", "unexpected answer from the Shizuku server")),
                };
                let _ = tx.send(res);
            }
            Some(frame::Kind::Request(req)) => {
                let result = match (req.operation.starts_with(PREFIX), req.body) {
                    (true, Some(request::Body::ShizukuServer(m))) => handler(self.level, &req.operation, m),
                    _ => Err(ApiError::new(ErrorCode::UnsupportedOperation, &req.operation, "not a Shizuku server channel operation")),
                };
                let result = match result {
                    Ok(m) => response::Result::ShizukuServer(m),
                    Err(e) => response::Result::Error(e.into()),
                };
                let _ = self.write(&Frame { kind: Some(frame::Kind::Response(v1::Response { request_id: req.request_id, result: Some(result) })) });
            }
            _ => {}
        }
    }

    fn request(op: &str, msg: Msg) -> (String, Frame) {
        let id = rhizome_core::request_id::new_request_id();
        let req = v1::Request { request_id: id.clone(), operation: op.into(), device: String::new(), body: Some(request::Body::ShizukuServer(msg)) };
        (id, Frame { kind: Some(frame::Kind::Request(req)) })
    }

    /// Sends `op` and waits up to `timeout` for the server's answer.
    pub fn call(&self, op: &str, msg: Msg, timeout: Duration) -> Result<Msg, ApiError> {
        if !self.alive() {
            return Err(ApiError::new(ErrorCode::DaemonUnavailable, op, "the Shizuku server is not running").backend("shizuku"));
        }
        let (id, f) = Self::request(op, msg);
        let (tx, rx) = mpsc::channel();
        lock(&self.waiting).insert(id.clone(), tx);
        if let Err(e) = self.write(&f) {
            lock(&self.waiting).remove(&id);
            return Err(ApiError::new(ErrorCode::Internal, op, format!("cannot reach the Shizuku server: {e}")).backend("shizuku"));
        }
        match rx.recv_timeout(timeout) {
            Ok(r) => r,
            Err(_) => {
                lock(&self.waiting).remove(&id);
                Err(ApiError::new(ErrorCode::Timeout, op, "the Shizuku server did not answer in time").backend("shizuku"))
            }
        }
    }

    /// Sends `op` without waiting; the server's answer is ignored.
    pub fn notify(&self, op: &str, msg: Msg) {
        if self.alive() {
            let _ = self.write(&Self::request(op, msg).1);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rhizome_protocol::read_frame;
    use std::io::Read;

    /// A pipe end usable as the server's stdin (daemon writes) from a test thread.
    pub struct PipeWriter(pub Sender<Vec<u8>>);
    impl Write for PipeWriter {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.send(b.to_vec()).map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    pub struct PipeReader {
        pub rx: Receiver<Vec<u8>>,
        pub buf: Vec<u8>,
    }
    impl Read for PipeReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.buf.is_empty() {
                match self.rx.recv() {
                    Ok(b) => self.buf = b,
                    Err(_) => return Ok(0),
                }
            }
            let n = out.len().min(self.buf.len());
            out[..n].copy_from_slice(&self.buf[..n]);
            self.buf.drain(..n);
            Ok(n)
        }
    }

    pub type Pair = (Box<dyn Write + Send>, PipeReader, Sender<Result<Frame, FrameError>>, Receiver<Result<Frame, FrameError>>);

    /// Fake server end: (daemon's input, frames the daemon wrote, sender of frames "from the
    /// server", the daemon's frame receiver).
    pub fn pair() -> Pair {
        let (tx, rx) = mpsc::channel();
        let (ftx, frx) = mpsc::channel();
        (Box::new(PipeWriter(tx)), PipeReader { rx, buf: vec![] }, ftx, frx)
    }

    pub fn req_frame(id: &str, op: &str, m: Msg) -> Frame {
        Frame { kind: Some(frame::Kind::Request(v1::Request { request_id: id.into(), operation: op.into(), device: String::new(), body: Some(request::Body::ShizukuServer(m)) })) }
    }

    #[test]
    fn server_requests_are_answered_by_the_handler() {
        let (input, mut from_daemon, to_daemon, frames) = pair();
        let handler: Handler = Arc::new(|lvl, op, m| {
            assert_eq!(lvl, Level::Shell);
            assert_eq!(op, "shizuku.server.check");
            Ok(Msg { uid: m.uid, decision: "ask".into(), ..Default::default() })
        });
        let (_link, t) = Link::start(Level::Shell, input, frames, handler);
        to_daemon.send(Ok(req_frame("r1", "shizuku.server.check", Msg { uid: 10100, ..Default::default() }))).unwrap();
        to_daemon.send(Ok(req_frame("r2", "apps.list", Msg::default()))).unwrap();
        let Frame { kind: Some(frame::Kind::Response(r)) } = read_frame(&mut from_daemon).unwrap() else { panic!() };
        assert_eq!(r.request_id, "r1");
        assert!(matches!(r.result, Some(response::Result::ShizukuServer(ref m)) if m.uid == 10100 && m.decision == "ask"));
        let Frame { kind: Some(frame::Kind::Response(r)) } = read_frame(&mut from_daemon).unwrap() else { panic!() };
        assert!(matches!(r.result, Some(response::Result::Error(ref e)) if e.code == v1::ErrorCode::UnsupportedOperation as i32));
        drop(to_daemon);
        t.join().unwrap();
    }

    #[test]
    fn daemon_calls_get_the_matching_answer_and_fail_when_the_server_exits() {
        let (input, mut from_daemon, to_daemon, frames) = pair();
        let (link, t) = Link::start(Level::Root, input, frames, Arc::new(|_, _, _| Ok(Msg::default())));
        let l2 = link.clone();
        let caller = std::thread::spawn(move || l2.call("shizuku.server.status", Msg::default(), Duration::from_secs(5)));
        let Frame { kind: Some(frame::Kind::Request(r)) } = read_frame(&mut from_daemon).unwrap() else { panic!() };
        assert_eq!(r.operation, "shizuku.server.status");
        // an answer to some other id is ignored
        let resp = |id: &str, uid| Frame { kind: Some(frame::Kind::Response(v1::Response { request_id: id.into(), result: Some(response::Result::ShizukuServer(Msg { server_uid: uid, ..Default::default() })) })) };
        to_daemon.send(Ok(resp("other", 7))).unwrap();
        to_daemon.send(Ok(resp(&r.request_id, 0))).unwrap();
        assert_eq!(caller.join().unwrap().unwrap().server_uid, 0);

        let l3 = link.clone();
        let pending = std::thread::spawn(move || l3.call("shizuku.server.scan", Msg::default(), Duration::from_secs(5)));
        let _ = read_frame(&mut from_daemon).unwrap();
        drop(to_daemon); // the server exits
        assert_eq!(pending.join().unwrap().unwrap_err().code, ErrorCode::Internal);
        t.join().unwrap();
        assert!(!link.alive());
        assert_eq!(link.call("shizuku.server.scan", Msg::default(), Duration::from_secs(1)).unwrap_err().code, ErrorCode::DaemonUnavailable);
    }
}
