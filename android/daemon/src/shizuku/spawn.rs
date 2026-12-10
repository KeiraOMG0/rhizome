//! Starting the Shizuku server processes (docs/SHIZUKU.md "Processes").
//!
//! - root: `CLASSPATH=<module>/bin/shizuku-server.jar app_process /system/bin
//!   dev.rhizome.shizuku.Main root`, as the daemon (uid 0, the provider's domain);
//! - shell: `rhizome-daemon --exec-as-shell -- app_process /system/bin dev.rhizome.shizuku.Main
//!   shell` with CLASSPATH pointing at a copy of the jar the shell domain can read
//!   (`/data/local/tmp/rhizome/`, the same place adb users put scrcpy-server.jar; the module
//!   directory is not readable from `u:r:shell:s0`). Whoever can write there is already shell,
//!   so a replaced copy gains nothing.
//!
//! stderr is a pipe read by the daemon into `logs/shizuku-<level>.log` (the shell domain may not
//! write the daemon's log files). Exit code 3 ([`super::drop::EXIT_UNAVAILABLE`]) marks the level
//! unavailable, with the process's last stderr line as the reason.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::read_frame;

use super::drop::{EXIT_UNAVAILABLE, FLAG};
use super::policy::Level;
use super::ServerSetup;
use crate::rotate::RotatingFile;
use crate::workers::{ProcessControl, Spawned, Spawner, WorkerSpec};

pub const JAR_NAME: &str = "shizuku-server.jar";
pub const MAIN_CLASS: &str = "dev.rhizome.shizuku.Main";
const APP_PROCESS: &str = "/system/bin/app_process";
/// Its own directory: /data/local/tmp/rhizome belongs to no-root mode (core::noroot::DIR), and
/// this one is wiped and recreated on every start.
const SHELL_DIR: &str = "/data/local/tmp/rhizome-shizuku";
/// v0.10.0 put the jar in no-root mode's directory; removed if that is all it holds.
const LEGACY_DIR: &str = "/data/local/tmp/rhizome";
const LOG_MAX: u64 = 512 * 1024;

/// `bin/shizuku-server.jar` next to the daemon, when installed (and app_process exists).
pub fn locate() -> Option<PathBuf> {
    let jar = std::env::current_exe().ok()?.parent()?.join(JAR_NAME);
    (jar.is_file() && Path::new(APP_PROCESS).exists()).then_some(jar)
}

/// Command line of the server of `level` (pure; tested).
pub fn command(level: Level, daemon: &Path, jar: &Path) -> (PathBuf, Vec<OsString>, OsString) {
    let server: Vec<OsString> = vec!["/system/bin".into(), MAIN_CLASS.into(), level.as_str().into()];
    match level {
        Level::Root => (APP_PROCESS.into(), server, jar.as_os_str().to_owned()),
        Level::Shell => {
            let mut args: Vec<OsString> = vec![FLAG.into(), "--".into(), APP_PROCESS.into()];
            args.extend(server);
            (daemon.to_path_buf(), args, Path::new(SHELL_DIR).join(JAR_NAME).into_os_string())
        }
    }
}

pub fn setups(jar: &Path, log_dir: Option<&Path>) -> Vec<ServerSetup> {
    let daemon = std::env::current_exe().unwrap_or_else(|_| "/proc/self/exe".into());
    Level::ALL
        .iter()
        .map(|&level| {
            let (program, args, classpath) = command(level, &daemon, jar);
            let unavailable: Arc<Mutex<Option<String>>> = Arc::default();
            let spec = WorkerSpec {
                name: format!("shizuku-{}", level.as_str()),
                label: format!("shizuku {} server", level.as_str()),
                program,
                args,
                env: vec![("CLASSPATH".into(), classpath)],
                log_path: log_dir.map(|d| d.join(format!("shizuku-{}.log", level.as_str()))),
                log_max: LOG_MAX,
                log_hint: format!("logs/shizuku-{}.log", level.as_str()),
                backend: "shizuku".into(),
                idle_timeout: Duration::MAX,
                default_call_timeout: Duration::from_secs(10),
            };
            let spawner = Arc::new(ServerSpawner { level, jar: jar.to_path_buf(), unavailable: unavailable.clone() });
            ServerSetup { level, spec, spawner, unavailable }
        })
        .collect()
}

/// Removes v0.10.0's root-owned `<dir>/shizuku-server.jar` and the directory, only when the
/// directory holds nothing else (it may be no-root mode's now).
fn remove_legacy_dir(dir: &Path) {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return };
    if !meta.is_dir() || meta.uid() != 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let names: Vec<_> = entries.filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
    if names.len() == 1 && names[0] == JAR_NAME {
        let _ = std::fs::remove_file(dir.join(JAR_NAME));
        let _ = std::fs::remove_dir(dir);
    }
}

/// Copies the jar where the shell domain can read it: root-owned 0755 dir, 0644 file,
/// `shell_data_file` label inherited from /data/local/tmp.
fn shell_copy(jar: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    remove_legacy_dir(Path::new(LEGACY_DIR));
    let dir = Path::new(SHELL_DIR);
    let _ = std::fs::remove_dir_all(dir); // whatever shell may have put there
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
    let dst = dir.join(JAR_NAME);
    std::fs::copy(jar, &dst)?;
    std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o644))?;
    // the label of files created by root under /data/local/tmp follows the parent
    // (shell_data_file); restorecon-like fix if the provider labels them otherwise
    let _ = Command::new("/system/bin/chcon").args(["-R", "u:object_r:shell_data_file:s0", SHELL_DIR]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    Ok(())
}

struct ServerSpawner {
    level: Level,
    jar: PathBuf,
    unavailable: Arc<Mutex<Option<String>>>,
}

struct Control {
    child: Child,
    last_line: Arc<Mutex<String>>,
    unavailable: Arc<Mutex<Option<String>>>,
}

impl ProcessControl for Control {
    fn exited(&mut self) -> Option<String> {
        // stdout closes just before the exit status is available: wait briefly for it
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            match self.child.try_wait() {
                Ok(Some(st)) => {
                    if st.code() == Some(EXIT_UNAVAILABLE) {
                        let line = self.last_line.lock().map(|l| l.clone()).unwrap_or_default();
                        *self.unavailable.lock().unwrap_or_else(|p| p.into_inner()) = Some(if line.is_empty() { "the server cannot run at this level".into() } else { line });
                    }
                    return Some(match (st.code(), st.signal()) {
                        (Some(c), _) => format!("exit code {c}"),
                        (_, Some(s)) => format!("signal {s}"),
                        _ => st.to_string(),
                    });
                }
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
                _ => return None,
            }
        }
    }
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Spawner for ServerSpawner {
    fn spawn(&self, spec: &WorkerSpec) -> Result<Spawned, ApiError> {
        let fail = |why: String| ApiError::new(ErrorCode::CapabilityUnavailable, &spec.label, why).backend("shizuku");
        if self.level == Level::Shell {
            shell_copy(&self.jar).map_err(|e| fail(format!("cannot copy the server jar to {SHELL_DIR}: {e}")))?;
        }
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| fail(format!("cannot start {}: {e}", spec.program.display())))?;
        let input = BufWriter::new(child.stdin.take().expect("piped"));
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let last_line: Arc<Mutex<String>> = Arc::default();
        let (ll, log_path, max) = (last_line.clone(), spec.log_path.clone(), spec.log_max);
        let _ = std::thread::Builder::new().name(format!("{}-log", spec.name)).spawn(move || {
            let mut log = log_path.and_then(|p| RotatingFile::open(&p, max).ok());
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                if let Some(f) = log.as_mut() {
                    let _ = writeln!(f, "{line}");
                }
                if !line.trim().is_empty() {
                    if let Ok(mut l) = ll.lock() {
                        *l = line;
                    }
                }
            }
        });
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name(format!("{}-reader", spec.name)).spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let f = read_frame(&mut r);
                let end = f.is_err();
                if tx.send(f).is_err() || end {
                    return;
                }
            }
        });
        let pid = child.id();
        Ok(Spawned { pid, input: Box::new(input), frames: rx, control: Box::new(Control { child, last_line, unavailable: self.unavailable.clone() }) })
    }
}

/// Command line of the one-shot handover helper (pure; tested): `app_process ... Main handover
/// <package>:<uid> ...`, as root with the module's jar. It takes the Shizuku app's binder from
/// that app's own provider (`getBinder`, which ShizukuProvider answers for callers holding
/// INTERACT_ACROSS_USERS_FULL) and gives it to each app's provider with `sendBinder`.
pub fn handover_command(apps: &[(String, u32)]) -> (PathBuf, Vec<OsString>) {
    let mut args: Vec<OsString> = vec!["/system/bin".into(), MAIN_CLASS.into(), "handover".into()];
    args.extend(apps.iter().map(|(p, u)| OsString::from(format!("{p}:{u}"))));
    (APP_PROCESS.into(), args)
}

const HANDOVER_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs the handover helper (docs/SHIZUKU.md "Coexistence"); its output goes to daemon.log.
pub fn handover(jar: &Path) -> super::Handover {
    let jar = jar.to_path_buf();
    Box::new(move |apps: Vec<(String, u32)>| {
        let (program, args) = handover_command(&apps);
        let child = Command::new(&program).args(&args).env("CLASSPATH", &jar).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                crate::warn!("shizuku handover: cannot start {}: {e}", program.display());
                return;
            }
        };
        let stderr = child.stderr.take().expect("piped");
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if !line.trim().is_empty() {
                    crate::info!("shizuku handover: {line}");
                }
            }
        });
        let until = Instant::now() + HANDOVER_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
                _ => {
                    crate::warn!("shizuku handover: still running after {}s; killed", HANDOVER_TIMEOUT.as_secs());
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        let _ = reader.join();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handover_command_line() {
        let (p, a) = handover_command(&[("com.a".into(), 10100), ("com.b".into(), 1010200)]);
        assert_eq!(p, PathBuf::from("/system/bin/app_process"));
        assert_eq!(a, ["/system/bin", MAIN_CLASS, "handover", "com.a:10100", "com.b:1010200"].map(OsString::from).to_vec());
    }

    #[test]
    fn command_lines() {
        let (p, a, cp) = command(Level::Root, Path::new("/m/bin/rhizome-daemon"), Path::new("/m/bin/shizuku-server.jar"));
        assert_eq!(p, PathBuf::from("/system/bin/app_process"));
        assert_eq!(a, vec![OsString::from("/system/bin"), MAIN_CLASS.into(), "root".into()]);
        assert_eq!(cp, OsString::from("/m/bin/shizuku-server.jar"));

        let (p, a, cp) = command(Level::Shell, Path::new("/m/bin/rhizome-daemon"), Path::new("/m/bin/shizuku-server.jar"));
        assert_eq!(p, PathBuf::from("/m/bin/rhizome-daemon"));
        assert_eq!(a, ["--exec-as-shell", "--", "/system/bin/app_process", "/system/bin", MAIN_CLASS, "shell"].map(OsString::from).to_vec());
        assert_eq!(cp, OsString::from("/data/local/tmp/rhizome-shizuku/shizuku-server.jar"));
        // the shell server's command line parses back through drop::parse
        assert_eq!(super::super::drop::parse(&a).unwrap().unwrap()[0], OsString::from("/system/bin/app_process"));
    }
}
