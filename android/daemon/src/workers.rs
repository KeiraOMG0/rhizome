//! Generic worker supervisor (architecture milestone A2).
//!
//! A *worker* is a separate process that serves already-authorized requests for the daemon over
//! its stdin/stdout with the normal frame format: the daemon writes `Frame{request}` and reads
//! back `Frame{response}`. The Java framework helper (`helper.rs`) is one registered worker;
//! future Rust workers and root modules reuse the same supervision:
//!
//! - lazy start: the process is spawned on the first call;
//! - each call has a timeout; on timeout the process is killed (`TIMEOUT`) and started again on
//!   the next call;
//! - a process that died, broke the stream, or answered another request is killed and reported
//!   as `INTERNAL`; the next call starts a fresh one;
//! - after `idle_timeout` without calls the process is stopped (one reaper thread per
//!   [`Workers`] registry checks every 30 s), so nothing stays resident;
//! - stderr goes to a size-capped log file.
//!
//! Workers never decide access: capability checks happen in the session before forwarding.
//!
//! **Known limit:** calls to one worker are serialized (one mutex per worker, held for the
//! whole call). A slow call (e.g. an install) delays every other call to the same worker.
//!
//! Process plumbing is behind the [`Spawner`] trait, so the supervision logic is tested with an
//! in-process fake worker; [`ProcessSpawner`] is the real `std::process` implementation.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, frame, response, Frame};
use rhizome_protocol::{read_frame, write_frame, FrameError};

use crate::rotate::RotatingFile;
use crate::{info, warn};

/// How often the reaper looks for idle workers.
const REAP_INTERVAL: Duration = Duration::from_secs(30);

/// Everything needed to start and supervise one worker. Plain data, so a future extension
/// manifest can produce one.
#[derive(Debug, Clone)]
pub struct WorkerSpec {
    /// Registry key, e.g. `"framework"`.
    pub name: String,
    /// How the worker is called in messages and daemon log lines, e.g. `"helper"`.
    pub label: String,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Extra environment variables (the daemon's own environment is inherited).
    pub env: Vec<(OsString, OsString)>,
    /// File that receives the worker's stderr; `None` discards it.
    pub log_path: Option<PathBuf>,
    /// The log is rotated (to `<log>.1`) at start when it is at least this large.
    pub log_max: u64,
    /// Where a user should look, quoted in error reasons, e.g. `"logs/helper.log"`.
    pub log_hint: String,
    /// `ApiError.backend` for failures of this worker, e.g. `"packagemanager"`.
    pub backend: String,
    pub idle_timeout: Duration,
    pub default_call_timeout: Duration,
}

/// A started worker process, as the supervisor sees it.
pub struct Spawned {
    pub pid: u32,
    /// The worker's stdin; request frames are written (and flushed) here.
    pub input: Box<dyn Write + Send>,
    /// Frames read from the worker's stdout. An `Err` (or a closed channel) ends the stream.
    pub frames: Receiver<Result<Frame, FrameError>>,
    pub control: Box<dyn ProcessControl>,
}

pub trait ProcessControl: Send {
    /// `Some(status)` if the process has exited.
    fn exited(&mut self) -> Option<String>;
    /// Kills the process and reaps it.
    fn kill(&mut self);
}

/// Starts worker processes. Implementations do only plumbing; supervision is in [`Worker`].
pub trait Spawner: Send + Sync {
    fn spawn(&self, spec: &WorkerSpec) -> Result<Spawned, ApiError>;
}

/// Real spawner: `std::process::Command` with piped stdin/stdout and stderr to the log file.
pub struct ProcessSpawner;

struct ChildControl(Child);

impl ProcessControl for ChildControl {
    fn exited(&mut self) -> Option<String> {
        match self.0.try_wait() {
            Ok(Some(status)) => Some(status.to_string()),
            _ => None,
        }
    }
    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Spawner for ProcessSpawner {
    fn spawn(&self, spec: &WorkerSpec) -> Result<Spawned, ApiError> {
        let stderr = match &spec.log_path {
            Some(p) => {
                // rotate if large, then hand the plain file to the child
                drop(RotatingFile::open(p, spec.log_max));
                OpenOptions::new().create(true).append(true).open(p).map(Stdio::from).unwrap_or_else(|_| Stdio::null())
            }
            None => Stdio::null(),
        };
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .map_err(|e| ApiError::new(ErrorCode::CapabilityUnavailable, &spec.label, format!("cannot start {}: {e}", spec.program.display())).backend(&spec.backend))?;
        let input = BufWriter::new(child.stdin.take().expect("piped"));
        let stdout = child.stdout.take().expect("piped");
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::Builder::new().name(format!("{}-reader", spec.label)).spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let f = read_frame(&mut r);
                let end = f.is_err();
                if tx.send(f).is_err() || end {
                    return;
                }
            }
        });
        let mut control = ChildControl(child);
        if let Err(e) = reader {
            control.kill();
            return Err(ApiError::new(ErrorCode::Internal, &spec.label, e.to_string()));
        }
        Ok(Spawned { pid: control.0.id(), input: Box::new(input), frames: rx, control: Box::new(control) })
    }
}

struct Running {
    proc: Spawned,
    last_used: Instant,
}

impl Running {
    fn stop(mut self) {
        self.proc.control.kill();
    }
}

/// One supervised worker. Cheap to share (`Arc`); calls are serialized.
pub struct Worker {
    spec: WorkerSpec,
    spawner: Arc<dyn Spawner>,
    running: Mutex<Option<Running>>,
}

impl Worker {
    fn new(spec: WorkerSpec, spawner: Arc<dyn Spawner>) -> Self {
        Self { spec, spawner, running: Mutex::new(None) }
    }

    pub fn spec(&self) -> &WorkerSpec {
        &self.spec
    }

    /// Whether a process is currently running.
    #[cfg(test)]
    fn is_running(&self) -> bool {
        self.lock().is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Forwards one request and returns the worker's result (or its error as Err).
    pub fn call(&self, req: &v1::Request, timeout: Duration) -> Result<response::Result, ApiError> {
        let op = req.operation.as_str();
        let label = &self.spec.label;
        let hint = &self.spec.log_hint;
        let mut g = self.lock();
        // Restart if it died since the last call.
        if let Some(r) = g.as_mut() {
            if let Some(status) = r.proc.control.exited() {
                warn!("{label} had exited ({status}); restarting");
                *g = None;
            }
        }
        if g.is_none() {
            let proc = self.spawner.spawn(&self.spec)?;
            info!("{label} started (pid {})", proc.pid);
            *g = Some(Running { proc, last_used: Instant::now() });
        }
        let r = g.as_mut().expect("just set");
        r.last_used = Instant::now();

        let input = &mut r.proc.input;
        let sent = write_frame(input, &Frame { kind: Some(frame::Kind::Request(req.clone())) }).and_then(|_| input.flush().map_err(FrameError::Io));
        if let Err(e) = sent {
            g.take().expect("running").stop();
            return Err(ApiError::new(ErrorCode::Internal, op, format!("{label} is not accepting requests: {e}; see {hint}")).backend(&self.spec.backend));
        }
        let res = r.proc.frames.recv_timeout(timeout);
        r.last_used = Instant::now();
        let fail = |g: &mut Option<Running>, why: String, code: ErrorCode| -> Result<response::Result, ApiError> {
            if let Some(dead) = g.take() {
                dead.stop();
            }
            Err(ApiError::new(code, op, why).backend(&self.spec.backend))
        };
        match res {
            Ok(Ok(Frame { kind: Some(frame::Kind::Response(resp)) })) => {
                if resp.request_id != req.request_id {
                    return fail(&mut g, format!("{label} answered a different request"), ErrorCode::Internal);
                }
                match resp.result {
                    Some(response::Result::Error(e)) => Err(e.into()),
                    Some(other) => Ok(other),
                    None => Err(ApiError::new(ErrorCode::Internal, op, format!("{label} sent an empty response"))),
                }
            }
            Ok(Ok(_)) => fail(&mut g, format!("{label} sent an unexpected frame"), ErrorCode::Internal),
            Ok(Err(e)) => fail(&mut g, format!("{label} exited or broke the stream ({e}); see {hint}"), ErrorCode::Internal),
            Err(RecvTimeoutError::Timeout) => fail(&mut g, format!("{label} did not answer within {} s; restarted", timeout.as_secs()), ErrorCode::Timeout),
            Err(RecvTimeoutError::Disconnected) => fail(&mut g, format!("{label} exited; see {hint}"), ErrorCode::Internal),
        }
    }

    /// Stops the process if it has been idle longer than the spec allows.
    fn reap_if_idle(&self) {
        let mut g = self.lock();
        if g.as_ref().is_some_and(|r| r.last_used.elapsed() > self.spec.idle_timeout) {
            if let Some(r) = g.take() {
                info!("stopping idle {}", self.spec.label);
                r.stop();
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(r) = self.running.get_mut().ok().and_then(|g| g.take()) {
            r.stop();
        }
    }
}

/// Registry of workers, keyed by name. Owns the reaper thread that stops idle workers.
pub struct Workers {
    spawner: Arc<dyn Spawner>,
    workers: Mutex<BTreeMap<String, Arc<Worker>>>,
}

impl Workers {
    pub fn new(spawner: Arc<dyn Spawner>) -> Arc<Self> {
        let w = Arc::new(Self { spawner, workers: Mutex::new(BTreeMap::new()) });
        let weak: Weak<Self> = Arc::downgrade(&w);
        std::thread::Builder::new()
            .name("workers-reaper".into())
            .spawn(move || loop {
                std::thread::sleep(REAP_INTERVAL);
                let Some(w) = weak.upgrade() else { return };
                w.reap_idle();
            })
            .ok();
        w
    }

    fn map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Worker>>> {
        self.workers.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Registers a worker (not started until its first call). Refuses a duplicate name.
    pub fn register(&self, spec: WorkerSpec) -> Result<Arc<Worker>, ApiError> {
        let mut m = self.map();
        if m.contains_key(&spec.name) {
            return Err(ApiError::new(ErrorCode::Internal, "workers.register", format!("worker `{}` is already registered", spec.name)));
        }
        let w = Arc::new(Worker::new(spec, self.spawner.clone()));
        m.insert(w.spec.name.clone(), w.clone());
        Ok(w)
    }

    /// Removes a worker. Its process is stopped once no call holds it any more (`Drop`), so a
    /// call in progress finishes first. Returns whether it was registered.
    pub fn unregister(&self, name: &str) -> bool {
        let w = self.map().remove(name);
        let found = w.is_some();
        if let Some(w) = w {
            info!("unregistered {}", w.spec.label);
        }
        found
    }

    pub fn get(&self, name: &str) -> Option<Arc<Worker>> {
        self.map().get(name).cloned()
    }

    /// Stops every worker idle longer than its `idle_timeout`. Called by the reaper thread.
    pub fn reap_idle(&self) {
        // Do not hold the registry lock while waiting for a worker's (possibly long) call.
        let all: Vec<Arc<Worker>> = self.map().values().cloned().collect();
        for w in all {
            w.reap_if_idle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::Sender;

    /// What the fake worker does with a request.
    enum Act {
        Reply(response::Result),
        ReplyWithId(String, response::Result),
        /// Never answers (timeout).
        Silent,
        /// Closes its stdout and exits (reader channel disconnects).
        Exit,
        /// Sends a stream error, like a truncated frame.
        Break,
        /// Sends a non-response frame.
        WrongFrame,
    }

    type Behaviour = dyn Fn(usize, &v1::Request) -> Act + Send + Sync;

    struct FakeState {
        tx: Option<Sender<Result<Frame, FrameError>>>,
        exited: Option<String>,
        /// Writes fail although no exit status is visible yet (the process is dying).
        pipe_broken: bool,
    }

    struct FakeInput {
        buf: Vec<u8>,
        spawn_no: usize,
        state: Arc<Mutex<FakeState>>,
        behave: Arc<Behaviour>,
    }

    impl Write for FakeInput {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            let st = self.state.lock().unwrap();
            if st.pipe_broken || st.exited.is_some() {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"));
            }
            self.buf.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            loop {
                let mut c = Cursor::new(&self.buf[..]);
                let Ok(f) = read_frame(&mut c) else { return Ok(()) };
                let used = c.position() as usize;
                self.buf.drain(..used);
                let Some(frame::Kind::Request(req)) = f.kind else { panic!("fake got a non-request frame") };
                let act = (self.behave)(self.spawn_no, &req);
                let mut st = self.state.lock().unwrap();
                let resp = |id: String, r| Ok(Frame { kind: Some(frame::Kind::Response(v1::Response { request_id: id, result: Some(r) })) });
                match act {
                    Act::Reply(r) => drop(st.tx.as_ref().unwrap().send(resp(req.request_id.clone(), r))),
                    Act::ReplyWithId(id, r) => drop(st.tx.as_ref().unwrap().send(resp(id, r))),
                    Act::Silent => {}
                    Act::Exit => {
                        st.tx = None;
                        st.exited = Some("exit status: 3".into());
                    }
                    Act::Break => drop(st.tx.as_ref().unwrap().send(Err(FrameError::Closed))),
                    Act::WrongFrame => drop(st.tx.as_ref().unwrap().send(Ok(Frame { kind: Some(frame::Kind::Error(v1::Error::default())) }))),
                }
            }
        }
    }

    struct FakeControl {
        state: Arc<Mutex<FakeState>>,
        kills: Arc<AtomicUsize>,
    }

    impl ProcessControl for FakeControl {
        fn exited(&mut self) -> Option<String> {
            self.state.lock().unwrap().exited.clone()
        }
        fn kill(&mut self) {
            let mut st = self.state.lock().unwrap();
            st.tx = None;
            st.exited.get_or_insert_with(|| "signal: 9 (SIGKILL)".into());
            self.kills.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct FakeSpawner {
        spawns: AtomicUsize,
        kills: Arc<AtomicUsize>,
        fail: bool,
        behave: Arc<Behaviour>,
        /// The state of the most recent process, so tests can make it "die" between calls.
        last: Mutex<Option<Arc<Mutex<FakeState>>>>,
    }

    impl FakeSpawner {
        fn new(behave: impl Fn(usize, &v1::Request) -> Act + Send + Sync + 'static) -> Arc<Self> {
            Self::build(false, behave)
        }
        fn failing() -> Arc<Self> {
            Self::build(true, |_, _| Act::Silent)
        }
        fn build(fail: bool, behave: impl Fn(usize, &v1::Request) -> Act + Send + Sync + 'static) -> Arc<Self> {
            Arc::new(Self { spawns: AtomicUsize::new(0), kills: Arc::new(AtomicUsize::new(0)), fail, behave: Arc::new(behave), last: Mutex::new(None) })
        }
        fn current(&self) -> Arc<Mutex<FakeState>> {
            self.last.lock().unwrap().clone().unwrap()
        }
        fn spawns(&self) -> usize {
            self.spawns.load(Ordering::SeqCst)
        }
        fn kills(&self) -> usize {
            self.kills.load(Ordering::SeqCst)
        }
        fn crash_current(&self) {
            let st = self.current();
            let mut st = st.lock().unwrap();
            st.tx = None;
            st.exited = Some("signal: 11 (SIGSEGV)".into());
        }
    }

    impl Spawner for FakeSpawner {
        fn spawn(&self, spec: &WorkerSpec) -> Result<Spawned, ApiError> {
            if self.fail {
                return Err(ApiError::new(ErrorCode::CapabilityUnavailable, &spec.label, format!("cannot start {}: not found", spec.program.display())).backend(&spec.backend));
            }
            let n = self.spawns.fetch_add(1, Ordering::SeqCst) + 1;
            let (tx, rx) = mpsc::channel();
            let state = Arc::new(Mutex::new(FakeState { tx: Some(tx), exited: None, pipe_broken: false }));
            *self.last.lock().unwrap() = Some(state.clone());
            Ok(Spawned {
                pid: 1000 + n as u32,
                input: Box::new(FakeInput { buf: Vec::new(), spawn_no: n, state: state.clone(), behave: self.behave.clone() }),
                frames: rx,
                control: Box::new(FakeControl { state, kills: self.kills.clone() }),
            })
        }
    }

    fn spec(name: &str) -> WorkerSpec {
        WorkerSpec {
            name: name.into(),
            label: "helper".into(),
            program: "/system/bin/app_process".into(),
            args: vec![],
            env: vec![],
            log_path: None,
            log_max: 1024,
            log_hint: "logs/helper.log".into(),
            backend: "packagemanager".into(),
            idle_timeout: Duration::from_secs(120),
            default_call_timeout: Duration::from_secs(60),
        }
    }

    fn req(id: &str) -> v1::Request {
        v1::Request { request_id: id.into(), operation: "apps.list".into(), ..Default::default() }
    }

    fn ok() -> response::Result {
        response::Result::AppList(v1::AppList::default())
    }

    fn setup(fake: &Arc<FakeSpawner>) -> (Arc<Workers>, Arc<Worker>) {
        let ws = Workers::new(fake.clone());
        let w = ws.register(spec("framework")).unwrap();
        (ws, w)
    }

    const T: Duration = Duration::from_secs(5);

    #[test]
    fn starts_lazily_and_reuses_the_process() {
        let fake = FakeSpawner::new(|_, _| Act::Reply(ok()));
        let (ws, w) = setup(&fake);
        assert_eq!(fake.spawns(), 0);
        assert!(!w.is_running());
        assert_eq!(w.call(&req("a"), T).unwrap(), ok());
        assert_eq!(w.call(&req("b"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 1);
        assert!(w.is_running());
        assert!(Arc::ptr_eq(&ws.get("framework").unwrap(), &w));
        assert!(ws.get("other").is_none());
    }

    #[test]
    fn duplicate_name_is_refused() {
        let fake = FakeSpawner::new(|_, _| Act::Reply(ok()));
        let (ws, _) = setup(&fake);
        assert!(ws.register(spec("framework")).is_err());
        assert!(ws.register(spec("other")).is_ok());
    }

    #[test]
    fn mismatched_request_id_is_internal_and_restarts() {
        let fake = FakeSpawner::new(|n, _| if n == 1 { Act::ReplyWithId("other".into(), ok()) } else { Act::Reply(ok()) });
        let (_ws, w) = setup(&fake);
        let e = w.call(&req("a"), T).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert_eq!(e.reason, "helper answered a different request");
        assert_eq!(e.operation, "apps.list");
        assert_eq!(e.backend, "packagemanager");
        assert_eq!(fake.kills(), 1);
        assert!(!w.is_running());
        assert_eq!(w.call(&req("b"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn timeout_kills_and_next_call_restarts() {
        let fake = FakeSpawner::new(|n, _| if n == 1 { Act::Silent } else { Act::Reply(ok()) });
        let (_ws, w) = setup(&fake);
        let e = w.call(&req("a"), Duration::from_millis(50)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Timeout);
        assert_eq!(e.reason, "helper did not answer within 0 s; restarted");
        assert_eq!(e.backend, "packagemanager");
        assert_eq!(fake.kills(), 1);
        assert!(!w.is_running());
        assert_eq!(w.call(&req("b"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn worker_exit_during_call_is_internal_and_restarts() {
        let fake = FakeSpawner::new(|n, _| if n == 1 { Act::Exit } else { Act::Reply(ok()) });
        let (_ws, w) = setup(&fake);
        let e = w.call(&req("a"), T).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert_eq!(e.reason, "helper exited; see logs/helper.log");
        assert!(!w.is_running());
        assert_eq!(w.call(&req("b"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn broken_stream_is_internal_and_restarts() {
        let fake = FakeSpawner::new(|n, _| if n == 1 { Act::Break } else { Act::Reply(ok()) });
        let (_ws, w) = setup(&fake);
        let e = w.call(&req("a"), T).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert_eq!(e.reason, "helper exited or broke the stream (connection closed by peer); see logs/helper.log");
        assert_eq!(fake.kills(), 1);
        assert_eq!(w.call(&req("b"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn unexpected_frame_is_internal_and_restarts() {
        let fake = FakeSpawner::new(|n, _| if n == 1 { Act::WrongFrame } else { Act::Reply(ok()) });
        let (_ws, w) = setup(&fake);
        let e = w.call(&req("a"), T).unwrap_err();
        assert_eq!(e.reason, "helper sent an unexpected frame");
        assert_eq!(w.call(&req("b"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn death_between_calls_restarts_silently() {
        let fake = FakeSpawner::new(|_, _| Act::Reply(ok()));
        let (_ws, w) = setup(&fake);
        w.call(&req("a"), T).unwrap();
        fake.crash_current();
        assert_eq!(w.call(&req("b"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn write_failure_is_internal_and_restarts() {
        let fake = FakeSpawner::new(|_, _| Act::Reply(ok()));
        let (_ws, w) = setup(&fake);
        w.call(&req("a"), T).unwrap();
        // Dying: the pipe is broken but no exit status is visible to the pre-call check yet.
        fake.current().lock().unwrap().pipe_broken = true;
        let e = w.call(&req("b"), T).unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert_eq!(e.reason, "helper is not accepting requests: i/o error: broken pipe; see logs/helper.log");
        assert_eq!(e.backend, "packagemanager");
        assert_eq!(fake.kills(), 1);
        assert!(!w.is_running());
        assert_eq!(w.call(&req("c"), T).unwrap(), ok());
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn error_frame_is_passed_through_without_restart() {
        let fake = FakeSpawner::new(|_, _| {
            Act::Reply(response::Result::Error(v1::Error {
                code: v1::ErrorCode::NotFound as i32,
                operation: "apps.info".into(),
                target: "com.example".into(),
                reason: "no such package".into(),
                required_capability: String::new(),
                backend: "packagemanager".into(),
            }))
        });
        let (_ws, w) = setup(&fake);
        let e = w.call(&req("a"), T).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(e.target, "com.example");
        assert_eq!(e.reason, "no such package");
        assert!(w.is_running());
        assert_eq!(fake.kills(), 0);
        w.call(&req("b"), T).unwrap_err();
        assert_eq!(fake.spawns(), 1);
    }

    #[test]
    fn spawn_failure_is_capability_unavailable() {
        let fake = FakeSpawner::failing();
        let (_ws, w) = setup(&fake);
        let e = w.call(&req("a"), T).unwrap_err();
        assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
        assert_eq!(e.operation, "helper");
        assert_eq!(e.reason, "cannot start /system/bin/app_process: not found");
        assert!(!w.is_running());
    }

    #[test]
    fn idle_worker_is_stopped_and_restarted_on_demand() {
        let fake = FakeSpawner::new(|_, _| Act::Reply(ok()));
        let ws = Workers::new(fake.clone());
        let w = ws.register(WorkerSpec { idle_timeout: Duration::from_millis(30), ..spec("framework") }).unwrap();
        w.call(&req("a"), T).unwrap();
        ws.reap_idle();
        assert!(w.is_running(), "not idle yet");
        std::thread::sleep(Duration::from_millis(60));
        ws.reap_idle();
        assert!(!w.is_running());
        assert_eq!(fake.kills(), 1);
        w.call(&req("b"), T).unwrap();
        assert_eq!(fake.spawns(), 2);
    }

    #[test]
    fn unregister_stops_the_process_and_frees_the_name() {
        let fake = FakeSpawner::new(|_, _| Act::Reply(ok()));
        let (ws, w) = setup(&fake);
        w.call(&req("a"), T).unwrap();
        drop(w);
        assert!(ws.unregister("framework"));
        assert!(!ws.unregister("framework"));
        assert!(ws.get("framework").is_none());
        assert_eq!(fake.kills(), 1);
        assert!(ws.register(spec("framework")).is_ok());
    }

    #[test]
    fn dropping_the_registry_kills_running_workers() {
        let fake = FakeSpawner::new(|_, _| Act::Reply(ok()));
        let (ws, w) = setup(&fake);
        w.call(&req("a"), T).unwrap();
        drop(ws);
        drop(w);
        assert_eq!(fake.kills(), 1);
    }

}
