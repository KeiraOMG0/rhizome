//! The framework helper (`bin/helper.jar`, Java, run as root with `app_process`).
//!
//! PackageManager / PackageInstaller are Java framework APIs, so apps.* operations go to this
//! helper (docs/ARCHITECTURE.md §2). The daemon starts it on first use and talks to it over its
//! stdin/stdout with the normal frame format: the daemon forwards an already-authorized
//! `Request` and gets back the `Response`. One helper process is shared by all connections;
//! calls are serialized. It is stopped after `IDLE` without calls, and restarted if it dies.
//! Its stderr goes to `<state>/logs/helper.log`.
//!
//! The helper never decides access: capability checks happen in the session before forwarding.

use std::fs::OpenOptions;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use adb_ultimate_core::{ApiError, ErrorCode};
use adb_ultimate_protocol::v1::{self, frame, response, Frame};
use adb_ultimate_protocol::{read_frame, write_frame, FrameError};

use crate::rotate::RotatingFile;
use crate::{info, warn};

const IDLE: Duration = Duration::from_secs(120);
const HELPER_LOG_MAX: u64 = 512 * 1024;
const MAIN_CLASS: &str = "dev.adbultimate.helper.Main";
const APP_PROCESS: &str = "/system/bin/app_process";

struct Running {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    frames: Receiver<Result<Frame, FrameError>>,
    last_used: Instant,
}

pub struct Helper {
    jar: PathBuf,
    log: Option<PathBuf>,
    running: Mutex<Option<Running>>,
}

impl Helper {
    /// `jar`: path of helper.jar; `None` if it is not installed (packages.* not detected).
    pub fn locate() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let jar = exe.parent()?.join("helper.jar");
        (jar.is_file() && Path::new(APP_PROCESS).exists()).then_some(jar)
    }

    pub fn new(jar: PathBuf, log: Option<PathBuf>) -> Arc<Self> {
        let h = Arc::new(Self { jar, log, running: Mutex::new(None) });
        // Reaper: stop an idle helper so no JVM stays resident.
        let weak = Arc::downgrade(&h);
        std::thread::Builder::new()
            .name("helper-reaper".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(30));
                let Some(h) = weak.upgrade() else { return };
                let mut g = h.running.lock().unwrap_or_else(|p| p.into_inner());
                if g.as_ref().is_some_and(|r| r.last_used.elapsed() > IDLE) {
                    if let Some(mut r) = g.take() {
                        info!("stopping idle helper");
                        stop(&mut r);
                    }
                }
            })
            .ok();
        h
    }

    fn spawn(&self) -> Result<Running, ApiError> {
        let stderr = match &self.log {
            Some(p) => {
                // rotate if large, then hand the plain file to the child
                drop(RotatingFile::open(p, HELPER_LOG_MAX));
                OpenOptions::new().create(true).append(true).open(p).map(Stdio::from).unwrap_or_else(|_| Stdio::null())
            }
            None => Stdio::null(),
        };
        let mut child = Command::new(APP_PROCESS)
            .args(["/system/bin", MAIN_CLASS])
            .env("CLASSPATH", &self.jar)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .map_err(|e| ApiError::new(ErrorCode::CapabilityUnavailable, "helper", format!("cannot start {APP_PROCESS}: {e}")).backend("packagemanager"))?;
        let stdin = BufWriter::new(child.stdin.take().expect("piped"));
        let stdout = child.stdout.take().expect("piped");
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("helper-reader".into())
            .spawn(move || {
                let mut r = BufReader::new(stdout);
                loop {
                    let f = read_frame(&mut r);
                    let end = f.is_err();
                    if tx.send(f).is_err() || end {
                        return;
                    }
                }
            })
            .map_err(|e| ApiError::new(ErrorCode::Internal, "helper", e.to_string()))?;
        info!("helper started (pid {})", child.id());
        Ok(Running { child, stdin, frames: rx, last_used: Instant::now() })
    }

    /// Forwards one request and returns the helper's result (or its error as Err).
    pub fn call(&self, req: &v1::Request, timeout: Duration) -> Result<response::Result, ApiError> {
        let op = req.operation.as_str();
        let mut g = self.running.lock().unwrap_or_else(|p| p.into_inner());
        // Restart if it died since the last call.
        if let Some(r) = g.as_mut() {
            if let Ok(Some(status)) = r.child.try_wait() {
                warn!("helper had exited ({status}); restarting");
                *g = None;
            }
        }
        if g.is_none() {
            *g = Some(self.spawn()?);
        }
        let r = g.as_mut().expect("just set");
        r.last_used = Instant::now();

        let sent = write_frame(&mut r.stdin, &Frame { kind: Some(frame::Kind::Request(req.clone())) }).and_then(|_| r.stdin.flush().map_err(FrameError::Io));
        if let Err(e) = sent {
            let mut dead = g.take().expect("running");
            stop(&mut dead);
            return Err(ApiError::new(ErrorCode::Internal, op, format!("helper is not accepting requests: {e}; see logs/helper.log")).backend("packagemanager"));
        }
        let res = r.frames.recv_timeout(timeout);
        r.last_used = Instant::now();
        let fail = |g: &mut Option<Running>, why: String, code: ErrorCode| -> Result<response::Result, ApiError> {
            if let Some(mut dead) = g.take() {
                stop(&mut dead);
            }
            Err(ApiError::new(code, op, why).backend("packagemanager"))
        };
        match res {
            Ok(Ok(Frame { kind: Some(frame::Kind::Response(resp)) })) => {
                if resp.request_id != req.request_id {
                    return fail(&mut g, "helper answered a different request".into(), ErrorCode::Internal);
                }
                match resp.result {
                    Some(response::Result::Error(e)) => Err(e.into()),
                    Some(other) => Ok(other),
                    None => Err(ApiError::new(ErrorCode::Internal, op, "helper sent an empty response")),
                }
            }
            Ok(Ok(_)) => fail(&mut g, "helper sent an unexpected frame".into(), ErrorCode::Internal),
            Ok(Err(e)) => fail(&mut g, format!("helper exited or broke the stream ({e}); see logs/helper.log"), ErrorCode::Internal),
            Err(RecvTimeoutError::Timeout) => fail(&mut g, format!("helper did not answer within {} s; restarted", timeout.as_secs()), ErrorCode::Timeout),
            Err(RecvTimeoutError::Disconnected) => fail(&mut g, "helper exited; see logs/helper.log".into(), ErrorCode::Internal),
        }
    }
}

fn stop(r: &mut Running) {
    let _ = r.child.kill();
    let _ = r.child.wait();
}

impl Drop for Helper {
    fn drop(&mut self) {
        if let Some(mut r) = self.running.get_mut().ok().and_then(|g| g.take()) {
            stop(&mut r);
        }
    }
}
