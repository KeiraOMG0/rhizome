//! No-root mode (docs/NOROOT.md): the daemon running as uid 2000 (shell) on a phone without
//! root, started from a computer (`rhizome noroot start`, over adb) or by the manager through
//! the Shizuku app (`newProcess`).
//!
//! What changes against the root daemon:
//! - **Capabilities** are detected for what uid 2000 can do ([`capabilities`]); every root-only
//!   one is undetected with a reason ([`reason`]): "needs root".
//! - **Peers:** the daemon holds no privilege beyond uid 2000, so host (adbd), root and shell
//!   peers get everything detected (`rhizome_core::peer::allowed_in_shell_mode`); apps get
//!   nothing.
//! - **Socket:** an abstract UNIX socket with a random name, published in
//!   `<state>/run.json` (0600). See `rhizome_core::noroot` for why.
//! - **Lifetime:** nothing restarts it; it ends at reboot (or `rhizome noroot stop`).
//!
//! Control commands run by the CLI over `adb exec:` and by the manager through Shizuku, each
//! printing one JSON [`Report`] line: `--detach` (start in the background, single instance),
//! `--noroot-status`, `--noroot-stop`. `--relay` pipes stdin/stdout to the running daemon's
//! socket (the manager's transport: apps may not connect to a shell-owned socket).

use std::path::Path;

use rhizome_core::capability::{Capability, CapabilitySet};
use rhizome_core::noroot::{Report, RunInfo, RUN_FILE_NAME};

/// What the shell-mode daemon found at start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Probe {
    /// The framework helper (helper.jar, or the manager APK) exists and app_process is there.
    pub helper: bool,
    /// `/proc/1/stat` is readable (shell is in the readproc group; hidepid=2 elsewhere).
    pub proc_readable: bool,
    /// Started with a state directory (logs, tmp, run.json).
    pub state_dir: bool,
}

/// Capabilities a shell-mode daemon offers, on top of device.read (detect.rs).
///
/// - files.read: lstat/readdir/open as uid 2000; the kernel and SELinux refuse what shell may
///   not read, and that refusal is the answer.
/// - network, performance: sysfs/procfs/getifaddrs and the platform perfetto, as root does.
/// - packages.read / packages.manage: the framework helper as shell (PackageManager,
///   PackageInstaller; shell holds INSTALL_PACKAGES, DELETE_PACKAGES, ...).
/// - process.read: /proc (shell is in AID_READPROC). process.control: `apps.stop` (shell holds
///   FORCE_STOP_PACKAGES); `process.signal` reaches only uid 2000's own processes.
/// - logs.read, boot.read: the daemon's own state directory.
pub fn capabilities(p: &Probe) -> CapabilitySet {
    let mut s = CapabilitySet::new();
    for c in [Capability::FilesRead, Capability::Network, Capability::Performance, Capability::BootRead] {
        s.insert(c);
    }
    if p.state_dir {
        s.insert(Capability::LogsRead);
    }
    if p.helper {
        s.insert(Capability::PackagesRead);
        s.insert(Capability::PackagesManage);
    }
    if p.proc_readable {
        s.insert(Capability::ProcessRead);
        s.insert(Capability::ProcessControl);
    }
    s
}

/// The reason given for every root-only capability.
pub const NEEDS_ROOT: &str = "needs root (the daemon runs without root, as shell: docs/NOROOT.md)";

/// Why `cap` is not detected in shell mode (for `capabilities.describe`).
pub fn reason(cap: &Capability, p: &Probe) -> String {
    match cap {
        Capability::DeviceRead => "model/API properties unreadable".into(),
        Capability::PackagesRead | Capability::PackagesManage if !p.helper => {
            "framework helper not found (bin/helper.jar next to the daemon, or --helper)".into()
        }
        Capability::ProcessRead | Capability::ProcessControl if !p.proc_readable => "/proc/1/stat is not readable as shell".into(),
        Capability::LogsRead if !p.state_dir => "daemon started without --state-dir (no log directory)".into(),
        Capability::FilesWrite => format!("{NEEDS_ROOT}; to put files where shell may write, use `adb push`"),
        Capability::GrantsManage => format!("{NEEDS_ROOT}: app grants, modules and source settings are root features"),
        Capability::Shizuku => format!("{NEEDS_ROOT}; without root use the Shizuku app itself"),
        Capability::Terminal | Capability::TerminalRoot => format!("{NEEDS_ROOT}; for a shell use `adb shell`"),
        Capability::SystemControl | Capability::KernelInterface => "not implemented yet (planned: later)".into(),
        Capability::Provider(_) => "not implemented by this daemon".into(),
        Capability::Module(_) => format!("{NEEDS_ROOT}: root modules run as root"),
        _ => NEEDS_ROOT.into(),
    }
}

/// Executable names a shell-mode daemon runs under: pushed by the CLI, or the manager APK's
/// native library.
pub const EXE_NAMES: &[&str] = &["rhizome-daemon", "librhizome_daemon.so"];

/// Whether the `/proc/<pid>/exe` link target names a Rhizome daemon (a replaced or deleted
/// binary shows as `<path> (deleted)`).
pub fn is_daemon_exe(target: &Path) -> bool {
    let s = target.to_string_lossy();
    let s = s.strip_suffix(" (deleted)").unwrap_or(&s);
    Path::new(s).file_name().and_then(|n| n.to_str()).is_some_and(|n| EXE_NAMES.contains(&n))
}

/// Status of the shell-mode daemon of `state`, from its `run.json`, the process behind its pid
/// (`proc_root`, normally `/proc`) and `answers` (does the socket accept a connection).
pub fn inspect(state: &Path, proc_root: &Path, answers: &dyn Fn(&RunInfo) -> bool) -> Report {
    let path = state.join(RUN_FILE_NAME);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Report { detail: "not running".into(), ..Default::default() },
        Err(e) => return Report { detail: format!("cannot read {}: {e}", path.display()), ..Default::default() },
    };
    let run = match RunInfo::parse(&text) {
        Ok(r) => r,
        Err(e) => return Report { detail: e, ..Default::default() },
    };
    let exe = std::fs::read_link(proc_root.join(run.pid.to_string()).join("exe"));
    if !exe.as_deref().is_ok_and(is_daemon_exe) {
        let detail = format!("not running (stale run.json: pid {} is not a Rhizome daemon)", run.pid);
        return Report { run: Some(run), detail, ..Default::default() };
    }
    if !answers(&run) {
        let detail = format!("pid {} is a Rhizome daemon but its socket does not answer", run.pid);
        return Report { run: Some(run), detail, ..Default::default() };
    }
    Report { running: true, run: Some(run), ..Default::default() }
}

#[cfg(unix)]
pub use sys::*;

#[cfg(unix)]
mod sys {
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
    use std::path::Path;
    use std::time::{Duration, Instant};

    #[cfg(target_os = "android")]
    use std::os::android::net::SocketAddrExt;
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;

    use rhizome_core::noroot::{socket_name, Report, RunInfo, RUN_FILE_NAME};

    use super::inspect;

    fn abstract_addr(name: &str) -> io::Result<SocketAddr> {
        SocketAddr::from_abstract_name(name.as_bytes())
    }

    /// Whether the daemon of `run` accepts a connection (a connect is enough; the daemon logs
    /// it and drops it when no Hello arrives).
    pub fn answers(run: &RunInfo) -> bool {
        abstract_addr(&run.socket).and_then(|a| UnixStream::connect_addr(&a)).is_ok()
    }

    /// Status of the daemon of `state` (reads `/proc`).
    pub fn status(state: &Path) -> Report {
        inspect(state, Path::new("/proc"), &answers)
    }

    /// Creates `state` (0700). The parent `/data/local/tmp/rhizome` is made 0700 too when it is ours.
    pub fn prepare_state_dir(state: &Path) -> io::Result<()> {
        fs::create_dir_all(state)?;
        fs::set_permissions(state, fs::Permissions::from_mode(0o700))?;
        if let Some(parent) = state.parent().filter(|p| p.file_name().is_some_and(|n| n == "rhizome")) {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
    }

    /// Writes `run.json` atomically, 0600.
    fn write_run(state: &Path, run: &RunInfo) -> io::Result<()> {
        let tmp = state.join("run.json.tmp");
        let _ = fs::remove_file(&tmp);
        let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(run.to_json().as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, state.join(RUN_FILE_NAME))
    }

    /// Binds a fresh abstract socket with a random name and publishes it in `run.json`.
    pub fn listen(state: &Path) -> io::Result<(UnixListener, RunInfo)> {
        let mut rnd = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut rnd)?;
        let name = socket_name(&rnd);
        let listener = UnixListener::bind_addr(&abstract_addr(&name)?)?;
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let run = RunInfo { pid: std::process::id(), socket: name, version: rhizome_core::VERSION.into(), started_ms: now_ms(), exe };
        write_run(state, &run)?;
        Ok((listener, run))
    }

    /// The write end of the start pipe: the detached daemon tells the waiting parent (and so
    /// `rhizome noroot start` or the manager) that it is listening, or why it could not start.
    pub struct Notifier(Option<File>);

    impl Notifier {
        pub fn send(&mut self, r: &Report) {
            if let Some(mut f) = self.0.take() {
                let _ = f.write_all(format!("{}\n", r.to_json()).as_bytes());
            }
        }
    }

    /// `--detach`: starts the daemon in the background, once. Must run while the process is
    /// single-threaded (fork). If a daemon of `state` is already running, prints its report
    /// and returns `Err(0)`. Otherwise forks: the parent waits until the child reports (or
    /// exits), prints the report and exits; the child starts a new session, points stdio at
    /// /dev/null and returns the [`Notifier`].
    pub fn detach(state: &Path) -> Result<Notifier, i32> {
        let running = status(state);
        if running.running {
            println!("{}", Report { detail: "already running".into(), ..running }.to_json());
            return Err(0);
        }
        let mut fds = [0i32; 2];
        // SAFETY: fds is a valid 2-element array.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            println!("{}", Report { detail: format!("pipe: {}", io::Error::last_os_error()), ..Default::default() }.to_json());
            return Err(1);
        }
        // SAFETY: single-threaded at this point (called first thing in run()).
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            println!("{}", Report { detail: format!("fork: {}", io::Error::last_os_error()), ..Default::default() }.to_json());
            return Err(1);
        }
        if pid > 0 {
            // Parent: wait for the child's one line (EOF if it exits without reporting).
            // SAFETY: fds come from pipe2 above; each end is owned and closed exactly once.
            unsafe { libc::close(fds[1]) };
            let mut r = unsafe { File::from_raw_fd(fds[0]) };
            let mut text = String::new();
            let _ = r.read_to_string(&mut text);
            let rep = Report::parse(&text).unwrap_or_else(|_| Report {
                detail: format!("the daemon exited before it was ready; see {}/logs/daemon.log", state.display()),
                ..Default::default()
            });
            println!("{}", rep.to_json());
            return Err(if rep.running { 0 } else { 1 });
        }
        // Child.
        // SAFETY: plain syscalls on fds we own; /dev/null is opened fresh.
        unsafe {
            libc::close(fds[0]);
            libc::setsid();
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
            if null >= 0 {
                libc::dup2(null, 0);
                libc::dup2(null, 1);
                libc::dup2(null, 2);
                if null > 2 {
                    libc::close(null);
                }
            }
            Ok(Notifier(Some(File::from_raw_fd(fds[1]))))
        }
    }

    /// `--noroot-stop`: stops the daemon of `state` (SIGTERM, SIGKILL after 3 s) after checking
    /// that its pid really is a Rhizome daemon, and removes `run.json`.
    pub fn stop(state: &Path) -> Report {
        let st = status(state);
        let Some(run) = st.run.clone() else { return st };
        let proc_dir = Path::new("/proc").join(run.pid.to_string());
        let is_ours = fs::read_link(proc_dir.join("exe")).as_deref().is_ok_and(super::is_daemon_exe);
        if !is_ours {
            let _ = fs::remove_file(state.join(RUN_FILE_NAME));
            return Report { detail: format!("{}; removed run.json", st.detail), ..Default::default() };
        }
        // SAFETY: plain kill(2) on a pid we just checked.
        unsafe { libc::kill(run.pid as i32, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(3);
        while proc_dir.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if proc_dir.exists() {
            // SAFETY: as above.
            unsafe { libc::kill(run.pid as i32, libc::SIGKILL) };
        }
        let _ = fs::remove_file(state.join(RUN_FILE_NAME));
        Report { stopped: true, run: Some(run), detail: "stopped".into(), ..Default::default() }
    }

    /// `--relay`: pipes stdin -> the running daemon's socket -> stdout. The manager starts it
    /// through Shizuku for each session (it may not connect to a shell-owned socket itself).
    /// The daemon must run as our own uid: anything else is refused.
    pub fn relay(state: &Path) -> i32 {
        let st = status(state);
        let Some(run) = st.run.filter(|_| st.running) else {
            let _ = writeln!(io::stderr(), "relay: no running daemon: {}", st.detail);
            return 1;
        };
        let stream = match abstract_addr(&run.socket).and_then(|a| UnixStream::connect_addr(&a)) {
            Ok(s) => s,
            Err(e) => {
                let _ = writeln!(io::stderr(), "relay: connect: {e}");
                return 1;
            }
        };
        // SAFETY: geteuid cannot fail.
        let me = unsafe { libc::geteuid() };
        match crate::server::peer_cred(&stream) {
            Ok(c) if c.uid == me => {}
            Ok(c) => {
                let _ = writeln!(io::stderr(), "relay: the socket belongs to uid {}, not {me}; refusing", c.uid);
                return 1;
            }
            Err(e) => {
                let _ = writeln!(io::stderr(), "relay: SO_PEERCRED: {e}");
                return 1;
            }
        }
        let Ok(mut up) = stream.try_clone() else { return 1 };
        std::thread::spawn(move || {
            // Unbuffered stdin (fd 0); ends the daemon's read side at EOF.
            let mut stdin = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(0) });
            let _ = pump(&mut *stdin, &mut up);
            let _ = up.shutdown(std::net::Shutdown::Write);
        });
        // Unbuffered stdout (fd 1): frames must not wait in a line buffer.
        let mut stdout = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(1) });
        let mut down = stream;
        let _ = pump(&mut down, &mut *stdout);
        0
    }

    /// Plain read/write copy. Not `io::copy`: between a pipe and a socket it uses `splice(2)`,
    /// and a splice blocked on the empty stdin pipe that Shizuku's server writes to was never
    /// woken by the later write (seen on Android 16, kernel 6.x: the manager's hello sat
    /// unread until the session timed out; attaching strace restarted the call and it went on).
    fn pump(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = match from.read(&mut buf) {
                Ok(0) => return Ok(()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            to.write_all(&buf[..n])?;
            to.flush()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(p: Probe) -> Vec<String> {
        capabilities(&p).to_strings()
    }

    #[test]
    fn shell_capabilities_follow_the_probe() {
        let none = Probe::default();
        assert_eq!(caps(none), vec!["files.read", "performance", "network", "boot.read"]);
        let all = Probe { helper: true, proc_readable: true, state_dir: true };
        assert_eq!(
            caps(all),
            vec!["packages.read", "packages.manage", "files.read", "process.read", "process.control", "performance", "network", "logs.read", "boot.read"]
        );
    }

    #[test]
    fn root_only_capabilities_are_never_detected_in_shell_mode() {
        let all = capabilities(&Probe { helper: true, proc_readable: true, state_dir: true });
        for c in [
            Capability::FilesWrite,
            Capability::GrantsManage,
            Capability::Shizuku,
            Capability::Terminal,
            Capability::TerminalRoot,
            Capability::Rescue,
            Capability::Backup,
            Capability::SystemControl,
            Capability::KernelInterface,
        ] {
            assert!(!all.contains(&c), "{c}");
            assert!(reason(&c, &Probe::default()).contains("needs root") || reason(&c, &Probe::default()).contains("not implemented"), "{c}");
        }
        assert!(reason(&Capability::module("dev.x.y"), &Probe::default()).starts_with("needs root"));
        assert!(reason(&Capability::FilesWrite, &Probe::default()).contains("adb push"));
    }

    #[test]
    fn reasons_for_undetected_shell_capabilities() {
        let p = Probe::default();
        assert!(reason(&Capability::PackagesRead, &p).contains("helper"));
        assert!(reason(&Capability::ProcessRead, &p).contains("/proc/1/stat"));
        assert!(reason(&Capability::LogsRead, &p).contains("--state-dir"));
        for c in Capability::core() {
            assert!(!reason(c, &p).is_empty(), "{c}");
        }
    }

    #[test]
    fn daemon_exe_names() {
        assert!(is_daemon_exe(Path::new("/data/local/tmp/rhizome/bin/rhizome-daemon")));
        assert!(is_daemon_exe(Path::new("/data/local/tmp/rhizome/bin/rhizome-daemon (deleted)")));
        assert!(is_daemon_exe(Path::new("/data/app/~~a/dev.rhizome.manager-b/lib/arm64/librhizome_daemon.so")));
        assert!(!is_daemon_exe(Path::new("/system/bin/sh")));
        assert!(!is_daemon_exe(Path::new("/data/local/tmp/rhizome-daemon-evil")));
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rhizome-shellmode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn inspect_reads_run_json_and_checks_the_process() {
        let state = tmp("state");
        let procs = tmp("proc");
        let yes = |_: &RunInfo| true;
        // nothing there
        let r = inspect(&state, &procs, &yes);
        assert!(!r.running && r.run.is_none() && r.detail == "not running");
        // garbage
        std::fs::write(state.join(RUN_FILE_NAME), "garbage").unwrap();
        assert!(!inspect(&state, &procs, &yes).running);
        // valid run.json, but no such process
        let run = RunInfo { pid: 4242, socket: rhizome_core::noroot::socket_name(&[7; 16]), version: "x".into(), started_ms: 1, exe: "/x/rhizome-daemon".into() };
        std::fs::write(state.join(RUN_FILE_NAME), run.to_json()).unwrap();
        let r = inspect(&state, &procs, &yes);
        assert!(!r.running && r.detail.contains("stale"), "{r:?}");
        #[cfg(unix)]
        {
            let no = |_: &RunInfo| false;
            // pid 4242 is a rhizome-daemon (fake /proc), socket answers / does not
            std::fs::create_dir_all(procs.join("4242")).unwrap();
            std::os::unix::fs::symlink("/data/local/tmp/rhizome/bin/rhizome-daemon", procs.join("4242/exe")).unwrap();
            assert!(inspect(&state, &procs, &yes).running);
            let r = inspect(&state, &procs, &no);
            assert!(!r.running && r.detail.contains("does not answer"), "{r:?}");
            // pid reused by something else
            std::fs::remove_file(procs.join("4242/exe")).unwrap();
            std::os::unix::fs::symlink("/system/bin/app_process64", procs.join("4242/exe")).unwrap();
            assert!(!inspect(&state, &procs, &yes).running);
        }
        let _ = (std::fs::remove_dir_all(&state), std::fs::remove_dir_all(&procs));
    }
}
