//! No-root mode (docs/NOROOT.md): the daemon runs as uid 2000 (shell) on a phone without root.
//!
//! Shared by the host CLI (`rhizome noroot start|stop|status`, and the fallback in `connect`)
//! and the daemon (`--shell-mode`). Layout on the device, all owned by shell:
//!
//! ```text
//! /data/local/tmp/rhizome/            0700
//!   bin/rhizome-daemon                0700  pushed by `rhizome noroot start`
//!   bin/helper.jar                    0600  framework helper (app_process as shell)
//!   state/                            0700  --state-dir: logs/, tmp/, manager.json, ...
//!   state/run.json                    0600  written by the running daemon (RunInfo)
//! ```
//!
//! The daemon listens on an **abstract** UNIX socket whose name carries 128 random bits and is
//! published only in `run.json` (0600 in a 0700 directory, so only uid 2000 and root can read
//! it). Why abstract: a shell process can create a filesystem socket only in shell-owned
//! directories (`shell_data_file`), and stock SELinux denies adbd `write` on that sock_file;
//! but `adbd` may `connectto` any `appdomain` process, `shell` included, and an abstract socket
//! has no file to check (AOSP system/sepolicy private/adbd.te, private/shell.te `app_domain(shell)`).
//! The random name is what keeps an app from binding the name first and impersonating the
//! daemon; see docs/NOROOT.md "Socket".

use std::io::Read;
use std::net::TcpStream;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::adb::AdbServer;
use crate::client::Client;
use crate::error::{ApiError, ErrorCode};

/// Base directory on the device (shell-owned; see the module docs).
pub const DIR: &str = "/data/local/tmp/rhizome";
pub const BIN_DIR: &str = "/data/local/tmp/rhizome/bin";
pub const DAEMON_PATH: &str = "/data/local/tmp/rhizome/bin/rhizome-daemon";
pub const HELPER_PATH: &str = "/data/local/tmp/rhizome/bin/helper.jar";
pub const STATE_DIR: &str = "/data/local/tmp/rhizome/state";
/// Written by the running shell-mode daemon; read by the CLI, the relay and `--noroot-status`.
pub const RUN_FILE: &str = "/data/local/tmp/rhizome/state/run.json";
/// File name of [`RUN_FILE`] inside a state directory.
pub const RUN_FILE_NAME: &str = "run.json";
/// Abstract socket names are this prefix + 32 lowercase hex digits (128 random bits).
pub const SOCKET_PREFIX: &str = "rhizome-noroot-";
/// uid of the shell user (AID_SHELL).
pub const SHELL_UID: u32 = crate::peer::AID_SHELL;

/// What a running shell-mode daemon publishes in `run.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInfo {
    pub pid: u32,
    /// Abstract socket name, without the leading NUL (adb: `localabstract:<socket>`).
    pub socket: String,
    /// Daemon version (`rhizome_core::VERSION` of the daemon build).
    pub version: String,
    pub started_ms: u64,
    /// The daemon executable, for `noroot status` and the stop check.
    pub exe: String,
}

impl RunInfo {
    /// Parses and validates `run.json`. A file anyone could have edited is checked strictly:
    /// the socket name must have the exact generated shape.
    pub fn parse(text: &str) -> Result<Self, String> {
        let r: RunInfo = serde_json::from_str(text).map_err(|e| format!("run.json is not valid: {e}"))?;
        if !valid_socket_name(&r.socket) {
            return Err(format!("run.json names an invalid socket `{}`", r.socket));
        }
        if r.pid <= 1 {
            return Err("run.json names an invalid pid".into());
        }
        Ok(r)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("RunInfo serializes")
    }
}

/// What the daemon's control commands (`--detach` start, `--noroot-status`, `--noroot-stop`)
/// print as one JSON line on stdout, for the CLI and the manager.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// A shell-mode daemon is running (after the command).
    pub running: bool,
    /// This command started it (start only; false when one was already running).
    #[serde(default)]
    pub started: bool,
    /// This command stopped it (stop only).
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub run: Option<RunInfo>,
    /// Human-readable detail (why it is not running, what failed).
    #[serde(default)]
    pub detail: String,
}

impl Report {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("Report serializes")
    }

    /// Parses the last JSON line of a control command's output (anything before it is ignored).
    pub fn parse(output: &str) -> Result<Self, String> {
        let line = output.lines().rev().map(str::trim).find(|l| l.starts_with('{')).ok_or_else(|| {
            let t = output.trim();
            if t.is_empty() { "no output".to_string() } else { t.chars().take(300).collect() }
        })?;
        serde_json::from_str(line).map_err(|e| format!("unexpected output ({e}): {}", line.chars().take(300).collect::<String>()))
    }
}

/// Whether `s` is a socket name the daemon generates: [`SOCKET_PREFIX`] + 32 lowercase hex digits.
pub fn valid_socket_name(s: &str) -> bool {
    s.strip_prefix(SOCKET_PREFIX).is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// The socket name for 16 random bytes.
pub fn socket_name(random: &[u8; 16]) -> String {
    let mut s = String::from(SOCKET_PREFIX);
    for b in random {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Device command that prints `run.json`, or nothing when there is none. Runs as adbd's user
/// (uid 2000 on an unrooted phone: the owner of the file).
pub fn read_run_command() -> String {
    format!("cat {RUN_FILE} 2>/dev/null")
}

/// Runs `command` on the device over adb's `exec:` service and returns its output.
pub fn exec_output(adb: &AdbServer, serial: &str, op: &str, command: &str, timeout: Duration) -> Result<String, ApiError> {
    let mut s = adb.open_service(serial, &format!("exec:{command}"))?;
    s.set_read_timeout(Some(timeout)).ok();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| ApiError::new(ErrorCode::Transport, op, e.to_string()).backend("adb").target(serial))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Reads the running shell-mode daemon's `run.json` through adb. `Ok(None)`: none is running
/// (or it never published one).
pub fn read_run_info(adb: &AdbServer, serial: &str, timeout: Duration) -> Result<Option<RunInfo>, ApiError> {
    let text = exec_output(adb, serial, "noroot.status", &read_run_command(), timeout)?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    RunInfo::parse(text.trim()).map(Some).map_err(|e| ApiError::new(ErrorCode::Internal, "noroot.status", e).target(RUN_FILE).backend("shell"))
}

/// Connects to the shell-mode daemon on `serial` (adb `localabstract:` service; adbd is the
/// peer, so the daemon classifies the session as `host`) and performs the handshake.
pub fn connect(adb: &AdbServer, serial: &str, requested: &[&str], timeout: Duration) -> Result<Client<TcpStream>, ApiError> {
    let Some(run) = read_run_info(adb, serial, timeout)? else {
        return Err(ApiError::new(ErrorCode::DaemonUnavailable, "daemon.connect", "no no-root daemon is running (start it with `rhizome noroot start`)")
            .target(serial)
            .backend("shell"));
    };
    let stream = adb.open_service(serial, &format!("localabstract:{}", run.socket)).map_err(|e| {
        ApiError::new(ErrorCode::DaemonUnavailable, "daemon.connect", format!("the no-root daemon (pid {}) does not answer: {}; run `rhizome noroot start` again", run.pid, e.reason))
            .target(serial)
            .backend("shell")
    })?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.set_write_timeout(Some(timeout)).ok();
    Client::handshake(stream, serial, requested)
}

/// ELF machine of an executable (`e_machine`), to check a daemon build against the device ABI
/// before pushing it. `None` if `data` is not an ELF file.
pub fn elf_machine(data: &[u8]) -> Option<u16> {
    if data.len() < 20 || &data[..4] != b"\x7fELF" {
        return None;
    }
    // EI_DATA: 1 = little endian (every Android ABI).
    if data[5] != 1 {
        return None;
    }
    Some(u16::from_le_bytes([data[18], data[19]]))
}

/// The ELF machine an Android ABI (`ro.product.cpu.abi`) runs.
pub fn abi_machine(abi: &str) -> Option<u16> {
    match abi.trim() {
        "arm64-v8a" => Some(183),   // EM_AARCH64
        "x86_64" => Some(62),       // EM_X86_64
        "armeabi-v7a" => Some(40),  // EM_ARM
        "x86" => Some(3),           // EM_386
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_names() {
        let n = socket_name(&[0xab; 16]);
        assert_eq!(n, format!("{SOCKET_PREFIX}{}", "ab".repeat(16)));
        assert!(valid_socket_name(&n));
        for bad in ["", "rhizome-noroot-", "rhizome-noroot-AB", &format!("{SOCKET_PREFIX}{}", "AB".repeat(16)), &format!("x{n}"), &format!("{n}0"), "rhizome-noroot-../../x"] {
            assert!(!valid_socket_name(bad), "{bad}");
        }
    }

    #[test]
    fn run_info_roundtrip_and_validation() {
        let r = RunInfo { pid: 4242, socket: socket_name(&[1; 16]), version: "0.11.0".into(), started_ms: 5, exe: DAEMON_PATH.into() };
        assert_eq!(RunInfo::parse(&r.to_json()).unwrap(), r);
        let mut bad = r.clone();
        bad.socket = "evil".into();
        assert!(RunInfo::parse(&bad.to_json()).is_err());
        bad = r.clone();
        bad.pid = 1;
        assert!(RunInfo::parse(&bad.to_json()).is_err());
        assert!(RunInfo::parse("garbage").is_err());
        assert!(RunInfo::parse("{}").is_err());
    }

    #[test]
    fn reports_parse_from_the_last_json_line() {
        let r = Report { running: true, started: true, run: None, detail: "x".into(), ..Default::default() };
        let out = format!("WARNING: linker noise\n{}\n", r.to_json());
        assert_eq!(Report::parse(&out).unwrap(), r);
        assert_eq!(Report::parse(r#"{"running":false}"#).unwrap(), Report::default());
        assert_eq!(Report::parse("").unwrap_err(), "no output");
        assert!(Report::parse("/system/bin/sh: x: not found").unwrap_err().contains("not found"));
        assert!(Report::parse("{broken").is_err());
    }

    #[test]
    fn elf_checks() {
        let mut elf = vec![0u8; 64];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[5] = 1;
        elf[18..20].copy_from_slice(&183u16.to_le_bytes());
        assert_eq!(elf_machine(&elf), abi_machine("arm64-v8a"));
        assert_ne!(elf_machine(&elf), abi_machine("x86_64"));
        assert_eq!(elf_machine(b"PK\x03\x04 not an elf at all"), None);
        assert_eq!(abi_machine("mips"), None);
        assert_eq!(abi_machine("x86_64\n"), Some(62));
    }

    #[test]
    fn paths_are_consistent() {
        assert!(DAEMON_PATH.starts_with(BIN_DIR) && HELPER_PATH.starts_with(BIN_DIR) && BIN_DIR.starts_with(DIR));
        assert_eq!(RUN_FILE, format!("{STATE_DIR}/{RUN_FILE_NAME}"));
        assert!(!read_run_command().contains('\''));
    }
}
