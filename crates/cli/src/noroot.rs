//! `rhizome noroot start|stop|status` (docs/NOROOT.md): Rhizome on a phone without root.
//!
//! `start` pushes the daemon and the framework helper to /data/local/tmp/rhizome over adb and
//! starts the daemon there as shell (uid 2000) with `--shell-mode --detach`. It runs until the
//! phone reboots or `rhizome noroot stop`. Every other command then reaches it on its own: when
//! the root daemon's socket is not there, `connect` falls back to the no-root daemon.

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Subcommand;
use rhizome_core::adb::AdbServer;
use rhizome_core::connect::{connect_daemon, select_device};
use rhizome_core::noroot::{self, Report};
use rhizome_core::{ApiError, ErrorCode};
use serde::Serialize;

use crate::Cli;

#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub enum NorootCmd {
    /// Push the daemon and helper to /data/local/tmp/rhizome and start the daemon as shell.
    /// It stops when the phone reboots: run this again after a reboot.
    Start {
        /// A module zip (rhizome-module-*.zip) or a directory holding rhizome-daemon and
        /// helper.jar. Default: $RHIZOME_NOROOT_FROM, then module zips next to this program
        /// and in ./dist.
        #[arg(long, value_name = "PATH")]
        from: Option<PathBuf>,
        /// Stop a running no-root daemon first and push the files again.
        #[arg(long)]
        restart: bool,
        /// Start even though the root daemon is running on this device.
        #[arg(long)]
        force: bool,
    },
    /// Stop the no-root daemon.
    Stop {
        /// Also delete /data/local/tmp/rhizome (daemon, helper, logs and state).
        #[arg(long)]
        purge: bool,
    },
    /// Whether the no-root daemon runs, and what it can do.
    Status,
}

fn err(op: &str, reason: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::DaemonUnavailable, op, reason).backend("shell")
}

/// Device command: run the pushed daemon with `args`, or report it is not installed.
fn daemon_command(args: &str) -> String {
    let d = noroot::DAEMON_PATH;
    format!("if [ -x {d} ]; then {d} {args} 2>&1; else echo '{{\"running\":false,\"detail\":\"not installed\"}}'; fi")
}

fn control(adb: &AdbServer, serial: &str, op: &str, args: &str, timeout: Duration) -> Result<Report, ApiError> {
    let out = noroot::exec_output(adb, serial, op, &daemon_command(args), timeout)?;
    Report::parse(&out).map_err(|e| err(op, e).target(serial))
}

/// The daemon binary and helper to push.
struct Files {
    source: PathBuf,
    daemon: Vec<u8>,
    helper: Vec<u8>,
}

/// Limit for one extracted file (the daemon is ~3 MB).
const MAX_FILE: usize = 64 * 1024 * 1024;

fn read_source(path: &Path) -> Result<Files, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    if path.is_dir() {
        for base in [path.to_path_buf(), path.join("bin")] {
            let (d, h) = (base.join("rhizome-daemon"), base.join("helper.jar"));
            if d.is_file() && h.is_file() {
                return Ok(Files { source: path.into(), daemon: read(&d)?, helper: read(&h)? });
            }
        }
        return Err(format!("{}: no rhizome-daemon and helper.jar (or bin/...) in this directory", path.display()));
    }
    let zip = read(path)?;
    let entry = |name: &str| rhizome_store::apk::zip_entry_limited(&zip, name, MAX_FILE).map_err(|e| format!("{}: {e}", path.display()));
    Ok(Files { source: path.into(), daemon: entry("bin/rhizome-daemon")?, helper: entry("bin/helper.jar")? })
}

/// Module zips in `dir`, newest name first.
fn module_zips(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rhizome-module-") && n.ends_with(".zip")))
        .collect();
    v.sort();
    v.reverse();
    v
}

/// Where to look for the files when `--from` is not given.
fn default_sources() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os("RHIZOME_NOROOT_FROM").filter(|s| !s.is_empty()) {
        v.push(PathBuf::from(p));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.extend(module_zips(&dir));
    }
    v.extend(module_zips(Path::new("dist")));
    v
}

/// Picks the files whose daemon runs on `abi`: `--from`, else the first default source that fits.
fn pick(from: Option<&Path>, abi: &str) -> Result<Files, ApiError> {
    let op = "noroot.start";
    let want = noroot::abi_machine(abi).ok_or_else(|| err(op, format!("unsupported device ABI `{abi}`")))?;
    let fits = |f: &Files| noroot::elf_machine(&f.daemon) == Some(want);
    if let Some(p) = from {
        let f = read_source(p).map_err(|e| err(op, e))?;
        if !fits(&f) {
            return Err(err(op, format!("{}: the daemon in it is not built for {abi}", p.display())));
        }
        return Ok(f);
    }
    let mut tried = Vec::new();
    for p in default_sources() {
        match read_source(&p) {
            Ok(f) if fits(&f) => return Ok(f),
            Ok(_) => tried.push(format!("{} (not {abi})", p.display())),
            Err(e) => tried.push(e),
        }
    }
    let hint = if tried.is_empty() { "none found".to_string() } else { tried.join("; ") };
    Err(err(op, format!("no daemon build for {abi}; pass --from <rhizome-module-*.zip | dir> ({hint})")).backend("host"))
}

#[derive(Serialize)]
struct StatusView<'a> {
    serial: &'a str,
    root_daemon: bool,
    #[serde(flatten)]
    report: &'a Report,
    #[serde(skip_serializing_if = "Option::is_none")]
    capabilities: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    granted: Option<Vec<String>>,
}

fn print(v: &StatusView<'_>, json: bool, verb: &str) {
    if json {
        println!("{}", serde_json::to_string_pretty(v).unwrap());
        return;
    }
    let r = v.report;
    match (&r.run, r.running) {
        (Some(run), true) => println!("no-root daemon {verb}: pid {} (version {}, {})", run.pid, run.version, run.exe),
        _ => println!("no-root daemon: {}", if r.detail.is_empty() { "not running" } else { &r.detail }),
    }
    if v.root_daemon {
        println!("note: the root daemon is running on this device; commands use it first");
    }
    if let Some(caps) = &v.capabilities {
        println!("capabilities: {}", caps.join(", "));
    }
}

pub fn run(cli: &Cli, adb: &AdbServer, cmd: &NorootCmd, timeout: Duration) -> Result<(), ApiError> {
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let serial = dev.serial.as_str();
    let slow = timeout.max(Duration::from_secs(20));
    let root_daemon = connect_daemon(adb, serial, &[], timeout).is_ok();
    match cmd {
        NorootCmd::Status => {
            let report = control(adb, serial, "noroot.status", "--noroot-status", slow)?;
            let hello = if report.running { noroot::connect(adb, serial, &[], timeout).ok().map(|c| c.hello().clone()) } else { None };
            let v = StatusView { serial, root_daemon, report: &report, capabilities: hello.as_ref().map(|h| h.capabilities.clone()), granted: hello.map(|h| h.granted_capabilities) };
            print(&v, cli.json, "running");
            Ok(())
        }
        NorootCmd::Stop { purge } => {
            let mut report = control(adb, serial, "noroot.stop", "--noroot-stop", slow)?;
            if *purge {
                noroot::exec_output(adb, serial, "noroot.stop", &format!("rm -rf {}", noroot::DIR), slow)?;
                report.detail = format!("{}; removed {}", if report.detail.is_empty() { "not running" } else { &report.detail }, noroot::DIR);
            }
            let v = StatusView { serial, root_daemon, report: &report, capabilities: None, granted: None };
            if cli.json {
                print(&v, true, "");
            } else {
                println!("no-root daemon: {}", if report.stopped { "stopped" } else { &report.detail });
                if *purge {
                    println!("removed {}", noroot::DIR);
                }
            }
            Ok(())
        }
        NorootCmd::Start { from, restart, force } => start(cli, adb, serial, root_daemon, from.as_deref(), *restart, *force, timeout),
    }
}

#[allow(clippy::too_many_arguments)]
fn start(cli: &Cli, adb: &AdbServer, serial: &str, root_daemon: bool, from: Option<&Path>, restart: bool, force: bool, timeout: Duration) -> Result<(), ApiError> {
    let op = "noroot.start";
    let slow = timeout.max(Duration::from_secs(30));
    if root_daemon && !force {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, "the root daemon is running on this device; no-root mode is for phones without root (--force starts it anyway)")
            .target(serial)
            .backend("host"));
    }
    let current = control(adb, serial, op, "--noroot-status", slow)?;
    if current.running {
        let same = current.run.as_ref().is_some_and(|r| r.version == rhizome_core::VERSION);
        if same && !restart {
            let v = StatusView { serial, root_daemon, report: &current, capabilities: None, granted: None };
            print(&v, cli.json, "already running");
            return Ok(());
        }
        control(adb, serial, op, "--noroot-stop", slow)?;
    }
    let abi = noroot::exec_output(adb, serial, op, "getprop ro.product.cpu.abi", slow)?;
    let abi = abi.trim();
    let files = pick(from, abi)?;
    if !cli.json {
        eprintln!("pushing the daemon and helper from {} ...", files.source.display());
    }
    let (dir, bin, state) = (noroot::DIR, noroot::BIN_DIR, noroot::STATE_DIR);
    let out = noroot::exec_output(adb, serial, op, &format!("mkdir -p {bin} {state} && chmod 700 {dir} {bin} {state} && echo ok"), slow)?;
    if out.trim() != "ok" {
        return Err(err(op, format!("cannot create {dir}: {}", out.trim())).target(serial));
    }
    adb.push(serial, &mut &files.daemon[..], noroot::DAEMON_PATH, 0o700)?;
    adb.push(serial, &mut &files.helper[..], noroot::HELPER_PATH, 0o600)?;
    let args = format!("--shell-mode --detach --state-dir {state} --helper {}", noroot::HELPER_PATH);
    let report = control(adb, serial, op, &args, slow)?;
    if !report.running {
        return Err(err(op, format!("the daemon did not start: {}", report.detail)).target(serial));
    }
    let hello = noroot::connect(adb, serial, &[], timeout)?.hello().clone();
    let v = StatusView { serial, root_daemon, report: &report, capabilities: Some(hello.capabilities.clone()), granted: Some(hello.granted_capabilities) };
    print(&v, cli.json, "started");
    if !cli.json {
        println!("it stops when the phone reboots; run `rhizome noroot start` again then");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rhizome-noroot-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn elf(machine: u16) -> Vec<u8> {
        let mut e = vec![0u8; 64];
        e[..4].copy_from_slice(b"\x7fELF");
        e[5] = 1;
        e[18..20].copy_from_slice(&machine.to_le_bytes());
        e
    }

    #[test]
    fn device_commands_are_plain() {
        let c = daemon_command("--noroot-status");
        assert!(c.contains(noroot::DAEMON_PATH) && c.contains("--noroot-status") && c.contains("not installed"));
        // the fallback line parses as a report
        assert!(!Report::parse(r#"{"running":false,"detail":"not installed"}"#).unwrap().running);
    }

    #[test]
    fn sources_from_a_directory() {
        let d = dir("src");
        assert!(read_source(&d).is_err());
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::write(d.join("bin/rhizome-daemon"), elf(183)).unwrap();
        std::fs::write(d.join("bin/helper.jar"), b"PK").unwrap();
        let f = pick(Some(&d), "arm64-v8a").unwrap();
        assert_eq!(f.helper, b"PK");
        let e = pick(Some(&d), "x86_64").err().unwrap();
        assert!(e.reason.contains("not built for x86_64"), "{}", e.reason);
        assert!(pick(Some(&d), "mips").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn module_zips_newest_first() {
        let d = dir("zips");
        for n in ["rhizome-module-v0.10.0.zip", "rhizome-module-v0.11.0.zip", "other.zip", "rhizome-module-v0.11.0-x86_64.zip"] {
            std::fs::write(d.join(n), b"").unwrap();
        }
        let names: Vec<String> = module_zips(&d).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["rhizome-module-v0.11.0.zip", "rhizome-module-v0.11.0-x86_64.zip", "rhizome-module-v0.10.0.zip"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
