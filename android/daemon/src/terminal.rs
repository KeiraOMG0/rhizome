//! Terminal (advanced tier, docs/TERMINAL.md): `terminal.open` (uid 2000, shell) and
//! `terminal.open.root` (root). Off by default: the capabilities exist only when the daemon
//! config sets `terminal.enabled = true` (and `terminal.root = true` for root).
//!
//! A session is `/system/bin/sh` on a pseudo-terminal (or on pipes for non-interactive
//! commands), started with std's `Command` (fork + exec; the privilege changes run in its
//! `pre_exec` hook, between fork and exec, using only async-signal-safe syscalls on data
//! prepared before the fork). Nothing shells out to `su`, `run-as` or similar wrappers.
//!
//! * The shell is a session leader (`setsid`) with the pty as controlling terminal
//!   (`TIOCSCTTY`); closing the session signals its whole process group (HUP, then KILL).
//! * uid 2000: the supplementary groups `adbd` gives `adb shell` (AOSP
//!   `packages/modules/adb/daemon/main.cpp`), `setresgid`/`setresuid` 2000, the capability
//!   bounding set reduced to what adbd keeps (CAP_SETUID, CAP_SETGID, CAP_SYS_NICE; a non-root
//!   uid has no effective capabilities anyway), and the SELinux domain `u:r:shell:s0` set for
//!   the exec through `/proc/self/attr/exec`. KernelSU's (`allow ksu * * *`, `ksu` permissive,
//!   `allow domain ksu fd use`) and Magisk's (`magisk` permissive, `allow domain magisk fd use`)
//!   policies allow that transition; AOSP grants `shell shell_exec:file entrypoint` and
//!   `shell devpts:chr_file rw`. If the transition fails anyway (e.g. APatch's cut-down policy),
//!   the shell keeps uid 2000 in the root provider's domain and the session says so
//!   (`TerminalOpenInfo.shell_sandbox = false`): that is NOT the adb shell sandbox.
//! * Settings apply live (docs/SETTINGS.md): [`Terminals::set_config`] switches the levels,
//!   the session limit and the idle timeout of new sessions; switching a level off closes its
//!   open sessions at once (HUP, then KILL), with the reason in their `TerminalExit`.
//! * Audit: session start and end (peer, level, uid, domain, duration, exit) go to daemon.log.
//!   Keystrokes, the command text and output are never logged.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// The shell (adbd uses the same, `_PATH_BSHELL`).
pub const SHELL: &str = "/system/bin/sh";
pub const SHELL_UID: u32 = 2000;
pub const SHELL_CONTEXT: &str = "u:r:shell:s0";
/// Supplementary groups of `adb shell`: AID_ADB, LOG, INPUT, INET, NET_BT, NET_BT_ADMIN,
/// SDCARD_R, SDCARD_RW, NET_BW_STATS, READPROC, UHID, EXT_DATA_RW, EXT_OBB_RW, READTRACEFS
/// (adbd `drop_privileges`; values from libcutils `android_filesystem_config.h`).
pub const SHELL_GROUPS: &[u32] = &[1011, 1007, 1004, 3003, 3002, 3001, 1028, 1015, 3006, 3009, 3011, 1078, 1079, 3012];
/// Capabilities adbd keeps in the bounding set for `adb shell`: CAP_SETGID (6), CAP_SETUID
/// (7), CAP_SYS_NICE (23). Everything else is dropped from the bounding set.
pub const SHELL_KEPT_CAPS: &[u32] = &[6, 7, 23];
/// init's default PATH on current Android (`system/core/init`, `_PATH_DEFPATH`).
pub const ANDROID_PATH: &str = "/product/bin:/apex/com.android.runtime/bin:/apex/com.android.art/bin:/system_ext/bin:/system/bin:/system/xbin:/odm/bin:/vendor/bin:/vendor/xbin";
/// Root provider tool directories, put in front of PATH for root sessions when they exist.
pub const PROVIDER_BIN_DIRS: &[&str] = &["/data/adb/ksu/bin", "/data/adb/ap/bin", "/data/adb/magisk"];
/// Android runtime variables copied from the daemon's environment (set by init for every service).
pub const INHERITED_ENV: &[&str] = &[
    "ANDROID_ROOT",
    "ANDROID_DATA",
    "ANDROID_STORAGE",
    "ANDROID_ART_ROOT",
    "ANDROID_I18N_ROOT",
    "ANDROID_TZDATA_ROOT",
    "ANDROID_ASSETS",
    "ASEC_MOUNTPOINT",
    "EXTERNAL_STORAGE",
    "BOOTCLASSPATH",
    "DEX2OATBOOTCLASSPATH",
    "SYSTEMSERVERCLASSPATH",
    "STANDALONE_SYSTEMSERVER_JARS",
];
pub const SHELL_HOME: &str = "/data/local/tmp";
pub const TMPDIR: &str = "/data/local/tmp";

/// `terminal.*` config keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalConfig {
    /// `terminal.enabled`: the advanced-tier switch for the `terminal` capability.
    pub enabled: bool,
    /// `terminal.root`: also offer `terminal.root` (needs `terminal.enabled`).
    pub root: bool,
    /// `terminal.max_sessions` (1..=16).
    pub max_sessions: usize,
    /// `terminal.idle_timeout` seconds without input or output (0 = never, max 7 days).
    pub idle_timeout_secs: u64,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self { enabled: false, root: false, max_sessions: 4, idle_timeout_secs: 3600 }
    }
}

impl TerminalConfig {
    pub fn shell_enabled(&self) -> bool {
        self.enabled
    }
    pub fn root_enabled(&self) -> bool {
        self.enabled && self.root
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Shell,
    Root,
}

impl Level {
    pub fn of(operation: &str) -> Self {
        if operation == "terminal.open.root" {
            Level::Root
        } else {
            Level::Shell
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Shell => "shell",
            Level::Root => "root",
        }
    }
    pub fn uid(self) -> u32 {
        match self {
            Level::Shell => SHELL_UID,
            Level::Root => 0,
        }
    }
}

/// argv after the shell path: `sh -` (interactive, like adbd) or `sh -c <command>`.
pub fn shell_args(command: &str) -> Vec<String> {
    if command.is_empty() {
        vec!["-".into()]
    } else {
        vec!["-c".into(), command.into()]
    }
}

/// The session's environment, built from scratch (never the daemon's own environment, except
/// the Android runtime variables in [`INHERITED_ENV`]).
pub fn environment(level: Level, term: &str, root_home: &Path, inherited: &dyn Fn(&str) -> Option<String>, is_dir: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = INHERITED_ENV.iter().filter_map(|k| inherited(k).map(|v| (k.to_string(), v))).collect();
    let path = match level {
        Level::Shell => ANDROID_PATH.to_string(),
        Level::Root => PROVIDER_BIN_DIRS.iter().copied().filter(|d| is_dir(d)).chain([ANDROID_PATH]).collect::<Vec<_>>().join(":"),
    };
    let (user, home) = match level {
        Level::Shell => ("shell", SHELL_HOME.to_string()),
        Level::Root => ("root", root_home.to_string_lossy().into_owned()),
    };
    env.extend([
        ("PATH".to_string(), path),
        ("HOME".to_string(), home),
        ("USER".to_string(), user.to_string()),
        ("LOGNAME".to_string(), user.to_string()),
        ("SHELL".to_string(), SHELL.to_string()),
        ("TERM".to_string(), term.to_string()),
        ("TMPDIR".to_string(), TMPDIR.to_string()),
    ]);
    env
}

/// Counts running sessions against `terminal.max_sessions`.
#[derive(Debug, Default)]
pub struct Slots {
    active: Arc<AtomicUsize>,
}

/// One taken slot; released on drop.
#[derive(Debug)]
pub struct Slot(Arc<AtomicUsize>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Slots {
    pub fn try_take(&self, max: usize) -> Option<Slot> {
        if self.active.fetch_add(1, Ordering::SeqCst) >= max {
            self.active.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot(self.active.clone()))
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn active(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }
}

/// Root sessions' HOME: `<state-dir>/home`, or `/` without a state dir.
pub fn root_home(state_dir: Option<&Path>) -> PathBuf {
    state_dir.map(|d| d.join("home")).unwrap_or_else(|| PathBuf::from("/"))
}

/// What the start line of the audit log says about the command: never the text itself.
pub fn command_summary(command: &str) -> String {
    if command.is_empty() {
        "interactive".into()
    } else {
        format!("command ({} bytes)", command.len())
    }
}

/// Whether readlink(/proc/<pid>/fd/0) shows the shell really got its terminal / pipe (and not
/// the SELinux null device that replaces fds a new domain may not use).
pub fn stdin_link_ok(link: &str, pty: bool) -> bool {
    if pty {
        link.starts_with("/dev/pts/")
    } else {
        link.starts_with("pipe:")
    }
}

/// The session id (field 6) of a `/proc/<pid>/stat` line; the command name may contain spaces
/// and parentheses, so fields are counted after the last `)`.
pub fn stat_session(stat: &str) -> Option<i32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // state ppid pgrp session
    rest.split_whitespace().nth(3)?.parse().ok()
}

#[cfg(unix)]
pub use sys::Terminals;

#[cfg(unix)]
mod sys {
    use std::ffi::{CStr, CString};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, RwLock, Weak};
    use std::time::{Duration, Instant};

    use rhizome_core::terminal::{self, TerminalControl, TerminalEvent, TerminalOutput, TerminalSession};
    use rhizome_core::{ApiError, ErrorCode};
    use rhizome_protocol::v1;

    use super::*;
    use crate::{info, warn};

    const BACKEND: &str = "terminal";
    /// After `terminate`: SIGHUP, then SIGKILL after this long.
    const KILL_AFTER: Duration = Duration::from_secs(1);
    /// After SIGKILL, give up waiting for the reap after this long (reaped in the background).
    const GIVE_UP_AFTER: Duration = Duration::from_secs(6);
    /// Output still read after the shell exited (background jobs on the pty).
    const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(500);
    /// stdin the shell does not consume within this long is dropped.
    const STDIN_STALL: Duration = Duration::from_secs(5);
    const READ_BUF: usize = 64 * 1024;

    pub struct Terminals {
        /// The live `terminal.*` settings, read at every open ([`Terminals::set_config`]).
        cfg: RwLock<TerminalConfig>,
        slots: Slots,
        next_id: AtomicU64,
        root_home: PathBuf,
        /// Whether root sessions get `<state>/home` (created when the root level is switched on).
        has_state_dir: bool,
        /// Open sessions, so switching a level off can close them.
        sessions: Mutex<Vec<(Level, Weak<Inner>)>>,
        /// `/system/bin/sh`; tests on a Linux host use /bin/sh.
        pub shell: PathBuf,
        /// Whether to attempt the `u:r:shell:s0` transition for uid 2000 sessions.
        selinux: bool,
    }

    fn err(op: &str, code: ErrorCode, reason: impl Into<String>) -> ApiError {
        ApiError::new(code, op, reason).backend(BACKEND)
    }

    fn last() -> io::Error {
        io::Error::last_os_error()
    }

    fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
        if r < 0 {
            Err(last())
        } else {
            Ok(r)
        }
    }

    fn set_nonblocking(fd: RawFd) -> io::Result<()> {
        // SAFETY: fcntl on a valid fd.
        let fl = cvt(unsafe { libc::fcntl(fd, libc::F_GETFL) })?;
        cvt(unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) }).map(|_| ())
    }

    fn set_winsize(fd: RawFd, rows: u16, cols: u16) -> io::Result<()> {
        let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: valid fd and winsize.
        cvt(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) }).map(|_| ())
    }

    /// A new pty pair (master, slave), both close-on-exec.
    fn open_pty(rows: u16, cols: u16) -> io::Result<(OwnedFd, OwnedFd)> {
        // SAFETY: plain libc calls; every returned fd is checked and owned at once.
        unsafe {
            let m = cvt(libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?;
            let master = OwnedFd::from_raw_fd(m);
            cvt(libc::grantpt(m))?;
            cvt(libc::unlockpt(m))?;
            let mut name = [0 as libc::c_char; 128];
            let r = libc::ptsname_r(m, name.as_mut_ptr(), name.len());
            if r != 0 {
                return Err(io::Error::from_raw_os_error(r));
            }
            let s = cvt(libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?;
            let slave = OwnedFd::from_raw_fd(s);
            set_winsize(m, rows, cols)?;
            Ok((master, slave))
        }
    }

    fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [0; 2];
        // SAFETY: fds is a valid 2-element array.
        cvt(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) })?;
        // SAFETY: pipe2 returned two fresh fds.
        Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
    }

    fn read_link(p: &str) -> String {
        std::fs::read_link(p).map(|l| l.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn context_of(pid: u32) -> String {
        std::fs::read_to_string(format!("/proc/{pid}/attr/current")).map(|s| s.trim_end_matches(['\0', '\n']).to_string()).unwrap_or_default()
    }

    /// The parent's side of a started shell.
    struct Started {
        child: Child,
        /// pty master (read + write) or the output pipe's read end.
        output: OwnedFd,
        /// pipe mode: stdin's write end. pty mode: None (stdin goes to `output`, the master).
        stdin: Option<OwnedFd>,
    }

    struct Prepared {
        args: Vec<String>,
        env: Vec<(String, String)>,
        level: Level,
        pty: bool,
        rows: u16,
        cols: u16,
    }

    impl Terminals {
        pub fn new(cfg: TerminalConfig, state_dir: Option<&Path>, selinux: bool) -> Self {
            let t = Self {
                cfg: RwLock::new(TerminalConfig::default()),
                slots: Slots::default(),
                next_id: AtomicU64::new(1),
                root_home: root_home(state_dir),
                has_state_dir: state_dir.is_some(),
                sessions: Mutex::new(Vec::new()),
                shell: PathBuf::from(SHELL),
                selinux,
            };
            t.set_config(cfg);
            t
        }

        /// The settings in force now.
        pub fn config(&self) -> TerminalConfig {
            self.cfg.read().unwrap_or_else(|p| p.into_inner()).clone()
        }

        /// Applies new `terminal.*` settings at once. New sessions follow them (levels, limit,
        /// idle timeout); open sessions of a level that is now off are closed; a lower limit
        /// closes nothing but refuses new sessions until enough have ended. Returns what was
        /// done, for the log.
        pub fn set_config(&self, new: TerminalConfig) -> Vec<String> {
            let old = std::mem::replace(&mut *self.cfg.write().unwrap_or_else(|p| p.into_inner()), new.clone());
            let mut done = Vec::new();
            if new.root_enabled() && self.has_state_dir {
                // What the start used to do for a root terminal: its HOME, 0700.
                if let Err(e) = std::fs::create_dir_all(&self.root_home).and_then(|_| {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&self.root_home, std::fs::Permissions::from_mode(0o700))
                }) {
                    warn!("terminal: cannot create {}: {e}", self.root_home.display());
                }
            }
            let (close_shell, close_root) = (!new.shell_enabled(), !new.root_enabled());
            let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            sessions.retain(|(_, w)| w.strong_count() > 0);
            for level in [Level::Shell, Level::Root] {
                let close = match level {
                    Level::Shell => close_shell && old.shell_enabled(),
                    Level::Root => close_root && old.root_enabled(),
                };
                if !close {
                    continue;
                }
                let reason = match level {
                    Level::Shell => "closed: terminal.enabled was switched off",
                    Level::Root if !new.shell_enabled() => "closed: terminal.enabled was switched off",
                    Level::Root => "closed: terminal.root was switched off",
                };
                let n = sessions.iter().filter(|(l, _)| *l == level).filter_map(|(_, w)| w.upgrade()).filter(|i| i.close(reason)).count();
                if n > 0 {
                    done.push(format!("closed {n} open {} terminal session(s)", level.as_str()));
                }
            }
            done
        }

        /// Open sessions per level (shell, root).
        #[cfg_attr(not(test), allow(dead_code))]
        pub fn open_sessions(&self) -> (usize, usize) {
            let s = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            let live = |l: Level| s.iter().filter(|(x, w)| *x == l && w.upgrade().is_some_and(|i| i.closed_by.lock().unwrap_or_else(|p| p.into_inner()).is_none())).count();
            (live(Level::Shell), live(Level::Root))
        }

        /// Starts a session for a request that passed the capability checks. `peer` describes the
        /// client for the audit log.
        pub fn open(&self, req: &v1::Request, peer: &str) -> Result<TerminalSession, ApiError> {
            let op = req.operation.as_str();
            let level = Level::of(op);
            let r = match &req.body {
                Some(v1::request::Body::TerminalOpen(r)) => r,
                _ => return Err(err(op, ErrorCode::InvalidRequest, "request body does not match the operation")),
            };
            let res = self.open_inner(op, level, r, peer);
            if let Err(e) = &res {
                info!("audit terminal.open peer={peer} level={} result={} reason={}", level.as_str(), e.code.as_str(), e.reason);
            }
            res
        }

        fn open_inner(&self, op: &str, level: Level, r: &v1::TerminalOpenRequest, peer: &str) -> Result<TerminalSession, ApiError> {
            let cfg = self.config();
            let enabled = match level {
                Level::Shell => cfg.shell_enabled(),
                Level::Root => cfg.root_enabled(),
            };
            if !enabled {
                return Err(err(op, ErrorCode::CapabilityUnavailable, "the terminal is off (advanced tier): set terminal.enabled (and terminal.root for root) in the daemon settings"));
            }
            let term = terminal::check_open(op, r)?;
            let slot = self.slots.try_take(cfg.max_sessions).ok_or_else(|| err(op, ErrorCode::DaemonUnavailable, format!("{} terminal sessions are running (terminal.max_sessions)", cfg.max_sessions)))?;
            let (rows, cols) = terminal::window_size(r.rows, r.cols);
            let is_dir = |d: &str| Path::new(d).is_dir();
            let env = environment(level, &term, &self.root_home, &|k| std::env::var(k).ok(), &is_dir);
            let prep = Prepared { args: shell_args(&r.command), env, level, pty: r.pty, rows, cols };

            let mut note = String::new();
            let own = crate::detect::own_selinux_context().unwrap_or_default();
            let want_transition = level == Level::Shell && self.selinux && !own.is_empty();
            let started = if want_transition {
                match self.spawn_checked(&prep, &own) {
                    Ok(s) => Ok(s),
                    Err(why) => {
                        note = format!("the SELinux transition to {SHELL_CONTEXT} failed ({why}); uid 2000 runs in the root provider's domain, NOT the adb shell sandbox");
                        warn!("terminal: {note}");
                        self.spawn(&prep, None)
                    }
                }
            } else {
                if level == Level::Shell {
                    note = "SELinux is off or the daemon's context is unknown: no domain transition".into();
                }
                self.spawn(&prep, None)
            }
            .map_err(|e| err(op, ErrorCode::Internal, format!("cannot start {}: {e}", self.shell.display())))?;

            let pid = started.child.id();
            let context = context_of(pid);
            let shell_sandbox = level == Level::Shell && context == SHELL_CONTEXT;
            let id = format!("t{}", self.next_id.fetch_add(1, Ordering::SeqCst));
            let idle = Duration::from_secs(cfg.idle_timeout_secs);
            info!(
                "audit terminal.open session={id} peer={peer} level={} uid={} pid={pid} context={} sandbox={shell_sandbox} pty={} {} result=ok",
                level.as_str(),
                level.uid(),
                if context.is_empty() { "-" } else { &context },
                prep.pty,
                command_summary(&r.command)
            );
            let info = v1::TerminalOpenInfo {
                session_id: id.clone(),
                pid,
                uid: level.uid(),
                selinux_context: context,
                shell_sandbox,
                note,
                pty: prep.pty,
                rows: if prep.pty { rows.into() } else { 0 },
                cols: if prep.pty { cols.into() } else { 0 },
                idle_timeout_secs: cfg.idle_timeout_secs as u32,
            };
            let Started { child, output, stdin } = started;
            set_nonblocking(output.as_raw_fd()).map_err(|e| err(op, ErrorCode::Internal, format!("pty: {e}")))?;
            if let Some(s) = &stdin {
                set_nonblocking(s.as_raw_fd()).map_err(|e| err(op, ErrorCode::Internal, format!("pipe: {e}")))?;
            }
            let shared = Arc::new(Inner {
                pid: pid as i32,
                output,
                stdin: Mutex::new(stdin),
                pty: prep.pty,
                reaped: AtomicBool::new(false),
                terminate_at: Mutex::new(None),
                audit: format!("session={id} peer={peer} level={}", level.as_str()),
                closed_by: Mutex::new(None),
                _slot: slot,
            });
            {
                let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
                sessions.retain(|(_, w)| w.strong_count() > 0);
                sessions.push((level, Arc::downgrade(&shared)));
            }
            // A level switched off while this session was starting: do not let it slip through.
            let now = self.config();
            if !(match level {
                Level::Shell => now.shell_enabled(),
                Level::Root => now.root_enabled(),
            }) {
                shared.close("closed: the terminal was switched off");
            }
            Ok(TerminalSession {
                info,
                output: Box::new(Output { inner: shared.clone(), child: Some(child), status: None, exited_at: None, eof: false, killed: false }),
                control: Box::new(Control { inner: shared }),
                idle_timeout: idle,
            })
        }

        /// Spawns with the shell domain transition and checks it took effect with working fds.
        fn spawn_checked(&self, prep: &Prepared, own: &str) -> Result<Started, String> {
            let ctx = CString::new(SHELL_CONTEXT).expect("no NUL");
            let mut s = self.spawn(prep, Some(&ctx)).map_err(|e| e.to_string())?;
            let pid = s.child.id();
            // The new domain is committed during exec, right after the exec-status pipe closed.
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut ctx_now = context_of(pid);
            while ctx_now == own && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
                ctx_now = context_of(pid);
            }
            let link = read_link(&format!("/proc/{pid}/fd/0"));
            let fail = if ctx_now != SHELL_CONTEXT {
                Some(format!("the shell runs in {}", if ctx_now.is_empty() { "an unknown context" } else { &ctx_now }))
            } else if !link.is_empty() && !stdin_link_ok(&link, prep.pty) {
                Some(format!("the shell domain may not use the terminal (stdin is {link})"))
            } else {
                None
            };
            if let Some(why) = fail {
                // SAFETY: plain kill of our own child's process group.
                unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
                let _ = s.child.wait();
                return Err(why);
            }
            Ok(s)
        }

        fn spawn(&self, prep: &Prepared, context: Option<&CStr>) -> io::Result<Started> {
            let mut cmd = Command::new(&self.shell);
            cmd.args(&prep.args).env_clear().envs(prep.env.iter().map(|(k, v)| (k, v))).current_dir("/");
            let (output, stdin_parent) = if prep.pty {
                let (master, slave) = open_pty(prep.rows, prep.cols)?;
                cmd.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave));
                (master, None)
            } else {
                let (in_r, in_w) = pipe()?;
                let (out_r, out_w) = pipe()?;
                cmd.stdin(Stdio::from(in_r)).stdout(Stdio::from(out_w.try_clone()?)).stderr(Stdio::from(out_w));
                (out_r, Some(in_w))
            };
            // Everything the child needs is prepared here, before the fork.
            let pty = prep.pty;
            let shell = prep.level == Level::Shell;
            let groups: Vec<libc::gid_t> = SHELL_GROUPS.iter().map(|g| *g as libc::gid_t).collect();
            let attr_path = c"/proc/self/attr/exec";
            let ctx: Option<Vec<u8>> = context.map(|c| c.to_bytes().to_vec());
            // SAFETY: the hook runs between fork and exec in the child and only makes
            // async-signal-safe syscalls on memory prepared above (no allocation, no locks).
            unsafe {
                cmd.pre_exec(move || {
                    cvt(libc::setsid())?;
                    if pty {
                        cvt(libc::ioctl(0, libc::TIOCSCTTY as _, 0))?;
                    }
                    if let Some(c) = &ctx {
                        let fd = cvt(libc::open(attr_path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC))?;
                        let n = libc::write(fd, c.as_ptr() as *const libc::c_void, c.len());
                        libc::close(fd);
                        if n != c.len() as isize {
                            return Err(io::Error::other("cannot set the exec SELinux context"));
                        }
                    }
                    if shell {
                        for cap in 0..64u32 {
                            if !SHELL_KEPT_CAPS.contains(&cap) {
                                // EINVAL past the kernel's last capability: ignored.
                                libc::prctl(libc::PR_CAPBSET_DROP, cap as libc::c_ulong, 0, 0, 0);
                            }
                        }
                        cvt(libc::setgroups(groups.len() as _, groups.as_ptr()))?;
                        cvt(libc::setresgid(SHELL_UID, SHELL_UID, SHELL_UID))?;
                        cvt(libc::setresuid(SHELL_UID, SHELL_UID, SHELL_UID))?;
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn()?;
            drop(cmd); // closes the parent's copies of the slave / child pipe ends
            Ok(Started { child, output, stdin: stdin_parent })
        }
    }

    struct Inner {
        pid: i32,
        output: OwnedFd,
        stdin: Mutex<Option<OwnedFd>>,
        pty: bool,
        reaped: AtomicBool,
        terminate_at: Mutex<Option<Instant>>,
        audit: String,
        /// Set when the daemon closed the session (a settings change); the exit reason.
        closed_by: Mutex<Option<String>>,
        _slot: Slot,
    }

    impl Inner {
        /// Ends the session like the host's `close`: HUP (+CONT) to the session now, KILL after
        /// [`KILL_AFTER`] (the output half escalates). Idempotent.
        fn terminate(&self) {
            let mut t = self.terminate_at.lock().unwrap_or_else(|p| p.into_inner());
            if t.is_none() {
                *t = Some(Instant::now());
                self.kill_session(libc::SIGHUP);
                self.kill_session(libc::SIGCONT);
            }
        }

        /// Closed by the daemon with `reason` (reported as the exit reason). False when the
        /// shell has already ended.
        fn close(&self, reason: &str) -> bool {
            if self.reaped.load(Ordering::SeqCst) {
                return false;
            }
            self.closed_by.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(|| reason.to_string());
            info!("audit terminal.close {} reason={reason}", self.audit);
            self.terminate();
            true
        }

        /// Signals the process group, unless the shell was already reaped (pid reuse).
        fn kill_group(&self, sig: libc::c_int) {
            if !self.reaped.load(Ordering::SeqCst) {
                // SAFETY: plain kill(2) on the session's process group.
                unsafe { libc::kill(-self.pid, sig) };
            }
        }

        /// Signals every process of the shell's session (the process group, plus job-control
        /// groups such as `cmd &` in an interactive shell). A process that called setsid()
        /// itself has left the session and is not found (documented).
        fn kill_session(&self, sig: libc::c_int) {
            self.kill_group(sig);
            let Ok(dir) = std::fs::read_dir("/proc") else { return };
            for e in dir.flatten() {
                let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
                if pid == self.pid {
                    continue;
                }
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
                if stat_session(&stat) == Some(self.pid) {
                    // SAFETY: plain kill(2) of a member of the session we started.
                    unsafe { libc::kill(pid, sig) };
                }
            }
        }
    }

    fn poll_fd(fd: RawFd, events: libc::c_short, wait: Duration) -> io::Result<libc::c_short> {
        let mut p = libc::pollfd { fd, events, revents: 0 };
        let ms = wait.as_millis().min(i32::MAX as u128) as libc::c_int;
        // SAFETY: one valid pollfd.
        match unsafe { libc::poll(&mut p, 1, ms) } {
            r if r < 0 => {
                let e = last();
                if e.kind() == io::ErrorKind::Interrupted {
                    Ok(0)
                } else {
                    Err(e)
                }
            }
            0 => Ok(0),
            _ => Ok(p.revents),
        }
    }

    struct Output {
        inner: Arc<Inner>,
        child: Option<Child>,
        status: Option<ExitStatus>,
        exited_at: Option<Instant>,
        eof: bool,
        killed: bool,
    }

    fn exit_of(st: Option<ExitStatus>) -> v1::TerminalExit {
        match st {
            Some(s) if s.signal().is_some() => v1::TerminalExit { exit_code: -1, signal: s.signal().unwrap_or(0) as u32, reason: "signaled".into(), duration_ms: 0 },
            Some(s) => v1::TerminalExit { exit_code: s.code().unwrap_or(-1), signal: 0, reason: "exited".into(), duration_ms: 0 },
            None => v1::TerminalExit { exit_code: -1, signal: 0, reason: "not reaped".into(), duration_ms: 0 },
        }
    }

    impl Output {
        /// The exit to report: [`exit_of`], with the daemon's reason when it closed the session.
        fn exit(&self, st: Option<ExitStatus>) -> v1::TerminalExit {
            let mut e = exit_of(st);
            if let Some(r) = self.inner.closed_by.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
                e.reason = r.clone();
            }
            e
        }

        fn reap(&mut self) -> io::Result<()> {
            if self.status.is_some() {
                return Ok(());
            }
            let Some(c) = self.child.as_mut() else { return Ok(()) };
            if let Some(st) = c.try_wait()? {
                self.inner.reaped.store(true, Ordering::SeqCst);
                self.status = Some(st);
                self.exited_at = Some(Instant::now());
                // Like a closing terminal: hang up what is left of the session's group.
                // SAFETY: plain kill(2); the group id stays reserved while members exist.
                unsafe { libc::kill(-self.inner.pid, libc::SIGHUP) };
            }
            Ok(())
        }

        /// SIGKILL after KILL_AFTER, give up after GIVE_UP_AFTER (then reap in the background).
        fn escalate(&mut self) -> Option<TerminalEvent> {
            let at = (*self.inner.terminate_at.lock().unwrap_or_else(|p| p.into_inner()))?;
            if self.status.is_some() {
                return None;
            }
            let waited = at.elapsed();
            if waited >= KILL_AFTER && !self.killed {
                self.killed = true;
                self.inner.kill_session(libc::SIGKILL);
            }
            if waited >= GIVE_UP_AFTER {
                if let Some(mut c) = self.child.take() {
                    warn!("terminal {}: shell not reaped {}s after SIGKILL; reaping in the background", self.inner.audit, GIVE_UP_AFTER.as_secs());
                    std::thread::spawn(move || {
                        let _ = c.wait();
                    });
                }
                self.inner.reaped.store(true, Ordering::SeqCst);
                self.exited_at = Some(Instant::now());
                return Some(TerminalEvent::Exited(self.exit(None)));
            }
            None
        }
    }

    impl TerminalOutput for Output {
        fn poll(&mut self, wait: Duration) -> io::Result<Option<TerminalEvent>> {
            if self.child.is_none() && self.status.is_none() {
                return Ok(Some(TerminalEvent::Exited(self.exit(None))));
            }
            self.reap()?;
            if let Some(ev) = self.escalate() {
                return Ok(Some(ev));
            }
            let exited = self.status.is_some();
            let drained = self.exited_at.is_some_and(|t| t.elapsed() >= DRAIN_AFTER_EXIT);
            if exited && (self.eof || drained) {
                return Ok(Some(TerminalEvent::Exited(self.exit(self.status))));
            }
            if self.eof {
                // Output closed, shell still running: wait for its exit.
                std::thread::sleep(wait.min(Duration::from_millis(50)));
                return Ok(None);
            }
            let fd = self.inner.output.as_raw_fd();
            let wait = if exited { wait.min(Duration::from_millis(50)) } else { wait };
            if poll_fd(fd, libc::POLLIN, wait)? == 0 {
                return Ok(None);
            }
            let mut buf = vec![0u8; READ_BUF];
            // SAFETY: buf is valid for READ_BUF bytes.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n > 0 {
                buf.truncate(n as usize);
                return Ok(Some(TerminalEvent::Output(buf)));
            }
            if n == 0 {
                self.eof = true;
                return Ok(None);
            }
            let e = last();
            match e.raw_os_error() {
                Some(libc::EAGAIN) | Some(libc::EINTR) => Ok(None),
                // pty: EIO once no process has the slave open any more.
                Some(libc::EIO) => {
                    self.eof = true;
                    Ok(None)
                }
                _ => Err(e),
            }
        }
    }

    impl Drop for Output {
        fn drop(&mut self) {
            if let Some(mut c) = self.child.take() {
                if self.status.is_none() {
                    // Never leave a shell behind (e.g. the session ended on a transport error).
                    self.inner.kill_session(libc::SIGKILL);
                    std::thread::spawn(move || {
                        let _ = c.wait();
                    });
                }
            }
        }
    }

    struct Control {
        inner: Arc<Inner>,
    }

    /// Writes all of `data` to a non-blocking fd within STDIN_STALL; the rest is dropped.
    fn write_bounded(fd: RawFd, mut data: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + STDIN_STALL;
        while !data.is_empty() {
            // SAFETY: data is valid for its length.
            let n = unsafe { libc::write(fd, data.as_ptr() as *const libc::c_void, data.len()) };
            if n > 0 {
                data = &data[n as usize..];
                continue;
            }
            let e = last();
            match e.raw_os_error() {
                Some(libc::EAGAIN) | Some(libc::EINTR) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, format!("the shell does not read its input; {} bytes dropped", data.len())));
                    }
                    poll_fd(fd, libc::POLLOUT, left.min(Duration::from_millis(100)))?;
                }
                _ => return Err(e),
            }
        }
        Ok(())
    }

    impl TerminalControl for Control {
        fn write_stdin(&mut self, data: &[u8]) -> io::Result<()> {
            if self.inner.pty {
                return write_bounded(self.inner.output.as_raw_fd(), data);
            }
            let g = self.inner.stdin.lock().unwrap_or_else(|p| p.into_inner());
            match g.as_ref() {
                Some(fd) => write_bounded(fd.as_raw_fd(), data),
                None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "stdin was closed")),
            }
        }
        fn stdin_eof(&mut self) -> io::Result<()> {
            // pty: ^D is the host's job (the line discipline decides what EOF means).
            self.inner.stdin.lock().unwrap_or_else(|p| p.into_inner()).take();
            Ok(())
        }
        fn resize(&mut self, rows: u16, cols: u16) -> io::Result<()> {
            if !self.inner.pty {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "no pty"));
            }
            // The kernel sends SIGWINCH to the foreground process group.
            set_winsize(self.inner.output.as_raw_fd(), rows, cols)
        }
        fn signal(&mut self, sig: v1::TerminalSignal) -> io::Result<()> {
            let s = match sig {
                v1::TerminalSignal::Int => libc::SIGINT,
                v1::TerminalSignal::Term => libc::SIGTERM,
                v1::TerminalSignal::Kill => libc::SIGKILL,
                v1::TerminalSignal::Hup => libc::SIGHUP,
                v1::TerminalSignal::Unspecified => return Ok(()),
            };
            self.inner.kill_group(s);
            Ok(())
        }
        fn terminate(&mut self) {
            self.inner.terminate();
        }
        fn ended(&mut self, exit: &v1::TerminalExit) {
            info!("audit terminal.end {} duration_ms={} exit_code={} signal={} reason={}", self.inner.audit, exit.duration_ms, exit.exit_code, exit.signal, exit.reason);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The host's /bin/sh (Linux) or the device's /system/bin/sh (emulator).
        fn terminals(root: bool, idle: u64) -> Terminals {
            let cfg = TerminalConfig { enabled: true, root, max_sessions: 2, idle_timeout_secs: idle };
            let mut t = Terminals::new(cfg, None, false);
            if !Path::new(SHELL).exists() {
                t.shell = PathBuf::from("/bin/sh");
            }
            t
        }

        /// The session PATH is Android's; on a Linux host the tools live in /bin and /usr/bin.
        const HOST_PATH: &str = "PATH=$PATH:/usr/bin:/bin; ";

        fn req(op: &str, command: &str, pty: bool) -> v1::Request {
            let command = if command.is_empty() { String::new() } else { format!("{HOST_PATH}{command}") };
            v1::Request { request_id: "r".into(), operation: op.into(), device: String::new(), body: Some(v1::request::Body::TerminalOpen(v1::TerminalOpenRequest { command, pty, rows: 30, cols: 100, term: String::new() })) }
        }

        fn run_to_exit(s: &mut TerminalSession) -> (Vec<u8>, v1::TerminalExit) {
            let mut out = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                assert!(Instant::now() < deadline, "no exit; output so far: {:?}", String::from_utf8_lossy(&out));
                match s.output.poll(Duration::from_millis(100)).unwrap() {
                    Some(TerminalEvent::Output(d)) => out.extend(d),
                    Some(TerminalEvent::Exited(e)) => return (out, e),
                    None => {}
                }
            }
        }

        /// Root-level sessions need no privileges: they run as the test user on a host.
        #[test]
        fn pty_command_output_and_exit_code() {
            let t = terminals(true, 0);
            let mut s = t.open(&req("terminal.open.root", "echo hi; stty size; exit 3", true), "test").unwrap();
            assert!(s.info.pty && s.info.rows == 30 && s.info.cols == 100);
            let (out, e) = run_to_exit(&mut s);
            let text = String::from_utf8_lossy(&out);
            assert!(text.contains("hi\r\n"), "{text:?}");
            assert!(text.contains("30 100"), "{text:?}");
            assert_eq!((e.exit_code, e.signal, e.reason.as_str()), (3, 0, "exited"));
        }

        #[test]
        fn pipe_mode_stdin_eof_and_merged_stderr() {
            let t = terminals(true, 0);
            let mut s = t.open(&req("terminal.open.root", "cat; echo err >&2; exit 5", false), "test").unwrap();
            s.control.write_stdin(b"from stdin\n").unwrap();
            s.control.stdin_eof().unwrap();
            assert!(s.control.resize(10, 10).is_err());
            let (out, e) = run_to_exit(&mut s);
            assert_eq!(String::from_utf8_lossy(&out), "from stdin\nerr\n");
            assert_eq!(e.exit_code, 5);
        }

        #[test]
        fn interactive_shell_input_and_terminate_kills_the_group() {
            let t = terminals(true, 0);
            let mut s = t.open(&req("terminal.open.root", "", true), "test").unwrap();
            s.control.write_stdin(HOST_PATH.as_bytes()).unwrap();
            s.control.write_stdin(b"echo $TERM $USER\n").unwrap();
            s.control.write_stdin(b"sleep 300 &\n").unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut out = Vec::new();
            while !String::from_utf8_lossy(&out).contains("xterm-256color root") {
                assert!(Instant::now() < deadline, "{:?}", String::from_utf8_lossy(&out));
                if let Some(TerminalEvent::Output(d)) = s.output.poll(Duration::from_millis(100)).unwrap() {
                    out.extend(d);
                }
            }
            let sid = s.info.pid as i32;
            s.control.terminate();
            let (_, e) = run_to_exit(&mut s);
            assert!(e.signal != 0 || e.exit_code != 0, "{e:?}");
            // The background job (its own process group under job control) is gone too.
            std::thread::sleep(Duration::from_millis(1500));
            let left = std::fs::read_dir("/proc").unwrap().flatten().filter(|e| {
                let stat = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
                stat_session(&stat) == Some(sid) && !stat.contains(") Z ")
            }).count();
            assert_eq!(left, 0, "processes of the session survived");
        }

        #[test]
        fn signal_reaches_the_foreground_command() {
            let t = terminals(true, 0);
            let mut s = t.open(&req("terminal.open.root", "sleep 300", false), "test").unwrap();
            std::thread::sleep(Duration::from_millis(200));
            s.control.signal(v1::TerminalSignal::Term).unwrap();
            let (_, e) = run_to_exit(&mut s);
            assert_eq!(e.signal, libc::SIGTERM as u32, "{e:?}");
        }

        #[test]
        fn switching_a_level_off_closes_its_sessions_and_on_works_at_once() {
            let t = terminals(false, 0);
            // Root off: refused; switched on live: opens without a restart.
            assert!(t.open(&req("terminal.open.root", "true", false), "test").is_err());
            t.set_config(TerminalConfig { enabled: true, root: true, max_sessions: 4, idle_timeout_secs: 0 });
            let mut root = t.open(&req("terminal.open.root", "sleep 300", false), "test").unwrap();
            let mut root2 = t.open(&req("terminal.open.root", "sleep 300", true), "test").unwrap();
            assert_eq!(t.open_sessions(), (0, 2));
            // terminal.root off: both root sessions are closed, with the reason in their exit.
            let done = t.set_config(TerminalConfig { enabled: true, root: false, max_sessions: 4, idle_timeout_secs: 0 });
            assert_eq!(done, vec!["closed 2 open root terminal session(s)"]);
            for s in [&mut root, &mut root2] {
                let (_, e) = run_to_exit(s);
                assert_eq!(e.reason, "closed: terminal.root was switched off", "{e:?}");
            }
            assert_eq!(t.open_sessions(), (0, 0));
            assert_eq!(t.open(&req("terminal.open.root", "true", false), "test").err().unwrap().code, ErrorCode::CapabilityUnavailable);
            // Nothing else to close: no message.
            assert!(t.set_config(TerminalConfig { enabled: false, ..Default::default() }).is_empty());
        }

        #[test]
        fn lowering_max_sessions_keeps_open_ones_and_blocks_new_ones() {
            let t = terminals(true, 0);
            let a = t.open(&req("terminal.open.root", "sleep 5", false), "test").unwrap();
            let b = t.open(&req("terminal.open.root", "sleep 5", false), "test").unwrap();
            let done = t.set_config(TerminalConfig { enabled: true, root: true, max_sessions: 1, idle_timeout_secs: 7 });
            assert!(done.is_empty(), "a lower limit closes nothing");
            assert_eq!(t.open_sessions(), (0, 2));
            assert_eq!(t.open(&req("terminal.open.root", "true", false), "test").err().unwrap().code, ErrorCode::DaemonUnavailable);
            drop(a);
            assert_eq!(t.open(&req("terminal.open.root", "true", false), "test").err().unwrap().code, ErrorCode::DaemonUnavailable, "still 1 of 1");
            drop(b);
            let c = t.open(&req("terminal.open.root", "true", false), "test").unwrap();
            assert_eq!(c.info.idle_timeout_secs, 7, "new sessions get the new idle timeout");
        }

        #[test]
        fn limits_and_switches() {
            let t = terminals(false, 0);
            // terminal.root is off: refused even though the request reached the backend.
            let e = t.open(&req("terminal.open.root", "true", false), "test").err().unwrap();
            assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
            let t = terminals(true, 0);
            let a = t.open(&req("terminal.open.root", "sleep 5", false), "test").unwrap();
            let b = t.open(&req("terminal.open.root", "sleep 5", false), "test").unwrap();
            let e = t.open(&req("terminal.open.root", "true", false), "test").err().unwrap();
            assert_eq!(e.code, ErrorCode::DaemonUnavailable);
            drop(a); // dropping a session kills its shell and frees its slot
            drop(b);
            assert_eq!(t.slots.active(), 0);
            let bad = v1::Request { body: Some(v1::request::Body::TerminalOpen(v1::TerminalOpenRequest { term: "a b".into(), ..Default::default() })), ..req("terminal.open.root", "", true) };
            assert_eq!(t.open(&bad, "test").err().unwrap().code, ErrorCode::InvalidRequest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        assert_eq!(shell_args(""), vec!["-"]);
        assert_eq!(shell_args("echo hi; exit 3"), vec!["-c", "echo hi; exit 3"]);
    }

    fn get(env: &[(String, String)], k: &str) -> Option<String> {
        env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    }

    #[test]
    fn environment_per_level() {
        let inherited = |k: &str| match k {
            "ANDROID_ROOT" => Some("/system".to_string()),
            "BOOTCLASSPATH" => Some("/apex/x.jar".to_string()),
            _ => None,
        };
        let is_dir = |d: &str| d == "/data/adb/ksu/bin";
        let home = Path::new("/data/adb/rhizome/home");
        let sh = environment(Level::Shell, "xterm-256color", home, &inherited, &is_dir);
        assert_eq!(get(&sh, "PATH").unwrap(), ANDROID_PATH, "no provider dirs for uid 2000");
        assert_eq!(get(&sh, "HOME").unwrap(), "/data/local/tmp");
        assert_eq!(get(&sh, "USER").unwrap(), "shell");
        assert_eq!(get(&sh, "TERM").unwrap(), "xterm-256color");
        assert_eq!(get(&sh, "SHELL").unwrap(), "/system/bin/sh");
        assert_eq!(get(&sh, "ANDROID_ROOT").unwrap(), "/system");
        assert_eq!(get(&sh, "BOOTCLASSPATH").unwrap(), "/apex/x.jar");
        assert!(get(&sh, "LD_PRELOAD").is_none() && get(&sh, "ANDROID_DATA").is_none());
        let root = environment(Level::Root, "vt100", home, &inherited, &is_dir);
        assert_eq!(get(&root, "PATH").unwrap(), format!("/data/adb/ksu/bin:{ANDROID_PATH}"));
        assert_eq!(get(&root, "HOME").unwrap(), "/data/adb/rhizome/home");
        assert_eq!((get(&root, "USER").unwrap(), get(&root, "LOGNAME").unwrap()), ("root".to_string(), "root".to_string()));
        assert_eq!(get(&root, "TERM").unwrap(), "vt100");
        // Only allow-listed variables are inherited: never LD_PRELOAD and friends.
        let all = |_: &str| Some("x".to_string());
        let env = environment(Level::Root, "t", home, &all, &|_| false);
        assert_eq!(env.len(), INHERITED_ENV.len() + 7);
    }

    #[test]
    fn shell_identity_matches_adbd() {
        assert_eq!(Level::of("terminal.open"), Level::Shell);
        assert_eq!(Level::of("terminal.open.root"), Level::Root);
        assert_eq!((Level::Shell.uid(), Level::Root.uid()), (2000, 0));
        assert_eq!(SHELL_GROUPS.len(), 14);
        assert!(SHELL_GROUPS.contains(&1011) && SHELL_GROUPS.contains(&3009) && SHELL_GROUPS.contains(&3012));
        assert!(!SHELL_GROUPS.contains(&0) && !SHELL_GROUPS.contains(&1000));
        assert_eq!(SHELL_KEPT_CAPS, &[6, 7, 23]);
    }

    #[test]
    fn slots_limit_and_release() {
        let s = Slots::default();
        let a = s.try_take(2).unwrap();
        let b = s.try_take(2).unwrap();
        assert!(s.try_take(2).is_none());
        assert_eq!(s.active(), 2);
        drop(a);
        let c = s.try_take(2).unwrap();
        drop((b, c));
        assert_eq!(s.active(), 0);
    }

    #[test]
    fn config_switches() {
        let c = TerminalConfig::default();
        assert!(!c.shell_enabled() && !c.root_enabled(), "off by default");
        let c = TerminalConfig { root: true, ..Default::default() };
        assert!(!c.root_enabled(), "terminal.root alone does nothing");
        let c = TerminalConfig { enabled: true, ..Default::default() };
        assert!(c.shell_enabled() && !c.root_enabled());
    }

    #[test]
    fn audit_never_has_the_command_text() {
        assert_eq!(command_summary(""), "interactive");
        assert_eq!(command_summary("cat /secret"), "command (11 bytes)");
    }

    #[test]
    fn session_field_of_proc_stat() {
        assert_eq!(stat_session("123 (sh) S 1 123 123 34816 123 4194560 0"), Some(123));
        assert_eq!(stat_session("9 (a b) c)) R 5 7 42 0"), Some(42));
        assert_eq!(stat_session("garbage"), None);
    }

    #[test]
    fn stdin_checks() {
        assert!(stdin_link_ok("/dev/pts/3", true));
        assert!(!stdin_link_ok("/sys/fs/selinux/null", true));
        assert!(stdin_link_ok("pipe:[1234]", false));
        assert!(!stdin_link_ok("/dev/null", false));
        assert_eq!(root_home(None), PathBuf::from("/"));
        assert_eq!(root_home(Some(Path::new("/data/adb/rhizome"))), PathBuf::from("/data/adb/rhizome/home"));
    }
}
