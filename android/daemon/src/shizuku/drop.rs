//! `rhizome-daemon --exec-as-shell -- PROGRAM ARGS...`: become the adb shell identity, then
//! exec PROGRAM. Used to start the shell-level Shizuku server (docs/SHIZUKU.md "Shell level").
//!
//! Binder identifies a caller by the credentials the process had when it opened /dev/binder,
//! so the shell server must *be* uid 2000 before app_process starts. Steps, in this order,
//! while the daemon process is still single-threaded (handled first thing in `main`):
//!
//! 1. supplementary groups = adbd's list for `adb shell` (packages/modules/adb daemon/main.cpp,
//!    `drop_privileges`), gid 2000, uid 2000 (setresgid/setresuid, so root cannot be regained;
//!    all capabilities are dropped by the uid change);
//! 2. SELinux domain `u:r:shell:s0` through /proc/thread-self/attr/current (a dyntransition from
//!    the root provider's domain: KernelSU's `ksu` and Magisk's `magisk` domains are permissive
//!    and allowed everything; the uid change comes first because the shell domain has no
//!    setuid/setgid capability);
//! 3. verify both, then execv.
//!
//! Any failure exits with [`EXIT_UNAVAILABLE`] and one line on stderr; the daemon then marks the
//! shell level unavailable (with that line as the reason) and does not retry it.

use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;

pub const FLAG: &str = "--exec-as-shell";
pub const EXIT_UNAVAILABLE: i32 = 3;
pub const SHELL_UID: u32 = 2000;
pub const SHELL_CONTEXT: &str = "u:r:shell:s0";

/// adbd's groups for the shell user: ADB LOG INPUT INET NET_BT NET_BT_ADMIN SDCARD_R SDCARD_RW
/// NET_BW_STATS READPROC UHID EXT_DATA_RW EXT_OBB_RW READTRACEFS (android_filesystem_config.h).
pub const SHELL_GROUPS: [u32; 14] = [1011, 1007, 1004, 3003, 3002, 3001, 1028, 1015, 3006, 3009, 3011, 1078, 1079, 3012];

/// `Some(program and args)` when the daemon was started as `--exec-as-shell -- PROG ARGS...`.
pub fn parse(args: &[OsString]) -> Option<Result<Vec<OsString>, String>> {
    if args.first().map(|a| a.as_os_str()) != Some(FLAG.as_ref()) {
        return None;
    }
    Some(match args.get(1) {
        Some(sep) if sep == "--" && args.len() > 2 => Ok(args[2..].to_vec()),
        _ => Err(format!("usage: {FLAG} -- PROGRAM [ARGS...]")),
    })
}

fn fail(msg: String) -> i32 {
    eprintln!("rhizome shell level unavailable: {msg}");
    EXIT_UNAVAILABLE
}

fn errno() -> std::io::Error {
    std::io::Error::last_os_error()
}

/// Switches to the shell identity and execs `argv`; returns an exit code only on failure.
pub fn exec_as_shell(argv: &[OsString]) -> i32 {
    // SAFETY: plain syscalls with valid pointers; the process is single-threaded here.
    unsafe {
        if libc::setgroups(SHELL_GROUPS.len() as _, SHELL_GROUPS.as_ptr()) != 0 {
            return fail(format!("setgroups: {}", errno()));
        }
        if libc::setresgid(SHELL_UID, SHELL_UID, SHELL_UID) != 0 {
            return fail(format!("setresgid: {}", errno()));
        }
        if libc::setresuid(SHELL_UID, SHELL_UID, SHELL_UID) != 0 {
            return fail(format!("setresuid: {}", errno()));
        }
        if libc::getuid() != SHELL_UID || libc::geteuid() != SHELL_UID || libc::setresuid(0, 0, 0) == 0 {
            return fail("uid change did not stick".into());
        }
    }
    if let Err(e) = std::fs::write("/proc/thread-self/attr/current", SHELL_CONTEXT) {
        return fail(format!("cannot switch to {SHELL_CONTEXT}: {e} (the root provider's SELinux policy does not allow it)"));
    }
    let now = std::fs::read("/proc/thread-self/attr/current").unwrap_or_default();
    let now = String::from_utf8_lossy(&now).trim_end_matches(['\0', '\n']).to_string();
    if now != SHELL_CONTEXT {
        return fail(format!("SELinux context is {now:?} after switching, not {SHELL_CONTEXT}"));
    }
    let c: Result<Vec<CString>, _> = argv.iter().map(|a| CString::new(a.as_bytes())).collect();
    let Ok(c) = c else { return fail("argument contains a NUL byte".into()) };
    let mut ptrs: Vec<*const libc::c_char> = c.iter().map(|s| s.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: NUL-terminated strings kept alive by `c`, null-terminated pointer array.
    unsafe {
        libc::execv(ptrs[0], ptrs.as_ptr());
    }
    fail(format!("exec {}: {}", argv[0].to_string_lossy(), errno()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_only_the_exact_form() {
        assert!(parse(&os(&["--foreground"])).is_none());
        assert!(parse(&[]).is_none());
        assert_eq!(parse(&os(&[FLAG, "--", "/system/bin/app_process", "/system/bin", "X"])).unwrap().unwrap(), os(&["/system/bin/app_process", "/system/bin", "X"]));
        assert!(parse(&os(&[FLAG, "/system/bin/app_process"])).unwrap().is_err());
        assert!(parse(&os(&[FLAG, "--"])).unwrap().is_err());
    }

    #[test]
    fn groups_match_adbd() {
        // no root-equivalent groups (root 0, system 1000, shell's own gid is the primary gid)
        assert!(!SHELL_GROUPS.iter().any(|g| *g == 0 || *g == 1000 || *g == SHELL_UID));
        assert!(SHELL_GROUPS.contains(&3009) && SHELL_GROUPS.contains(&1007), "readproc, log");
    }
}
