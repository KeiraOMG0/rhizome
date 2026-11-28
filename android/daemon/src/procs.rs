//! Processes (M3), read from procfs: the kernel's own structured interface, not `ps` output.
//!
//! Per pid: `stat` (state, ppid, times, threads, rss pages, start time), `status` (real uid),
//! `cmdline` (NUL-separated argv), `attr/current` (SELinux context), plus `exe`, `cwd`, `fd/`,
//! `oom_score_adj` for details. Boot time from `/proc/stat` (`btime`). A process can vanish while
//! being read; such entries are skipped.
//!
//! Signals are restricted (see [`check_signal_target`]): this version only signals app
//! processes (uid >= 10000), never init, kernel threads, system daemons or the daemon itself.

use std::fs;
use std::path::PathBuf;

use adb_ultimate_core::{ApiError, ErrorCode};
use adb_ultimate_protocol::v1;

/// First app uid (Process.FIRST_APPLICATION_UID).
pub const FIRST_APP_UID: u32 = 10_000;

pub struct ProcFs {
    pub root: PathBuf,
    /// Clock ticks per second (sysconf(_SC_CLK_TCK); 100 on Android).
    pub clk_tck: u64,
    pub page_kb: u64,
}

impl Default for ProcFs {
    fn default() -> Self {
        #[cfg(unix)]
        let (tck, page) = unsafe { (libc::sysconf(libc::_SC_CLK_TCK), libc::sysconf(libc::_SC_PAGESIZE)) };
        #[cfg(not(unix))]
        let (tck, page) = (100i64, 4096i64);
        Self { root: "/proc".into(), clk_tck: if tck > 0 { tck as u64 } else { 100 }, page_kb: if page > 0 { page as u64 / 1024 } else { 4 } }
    }
}

/// Fields of /proc/<pid>/stat we use. `comm` may contain spaces and ')' so it is delimited by
/// the first '(' and the LAST ')'.
#[derive(Debug, PartialEq, Eq)]
pub struct Stat {
    pub comm: String,
    pub state: String,
    pub ppid: i32,
    pub flags: u64,
    pub utime: u64,
    pub stime: u64,
    pub threads: u32,
    pub starttime: u64,
    pub rss_pages: u64,
}

pub fn parse_stat(s: &str) -> Option<Stat> {
    let open = s.find('(')?;
    let close = s.rfind(')')?;
    let comm = s.get(open + 1..close)?.to_string();
    let rest: Vec<&str> = s.get(close + 1..)?.split_ascii_whitespace().collect();
    // rest[0] = field 3 (state); field N is rest[N - 3]
    let f = |n: usize| rest.get(n - 3).copied();
    Some(Stat {
        comm,
        state: f(3)?.to_string(),
        ppid: f(4)?.parse().ok()?,
        flags: f(9)?.parse().ok()?,
        utime: f(14)?.parse().ok()?,
        stime: f(15)?.parse().ok()?,
        threads: f(20)?.parse().ok()?,
        starttime: f(22)?.parse().ok()?,
        rss_pages: f(24)?.parse().ok()?,
    })
}

/// Real uid from /proc/<pid>/status (`Uid:\treal\teffective\tsaved\tfs`).
pub fn parse_status_uid(s: &str) -> Option<u32> {
    s.lines().find_map(|l| l.strip_prefix("Uid:")).and_then(|v| v.split_ascii_whitespace().next()).and_then(|u| u.parse().ok())
}

pub fn parse_btime(proc_stat: &str) -> Option<u64> {
    proc_stat.lines().find_map(|l| l.strip_prefix("btime ")).and_then(|v| v.trim().parse().ok())
}

const PF_KTHREAD: u64 = 0x0020_0000;

impl ProcFs {
    fn read(&self, pid: i32, file: &str) -> Option<String> {
        fs::read(self.root.join(pid.to_string()).join(file)).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn btime(&self) -> u64 {
        fs::read_to_string(self.root.join("stat")).ok().and_then(|s| parse_btime(&s)).unwrap_or(0)
    }

    /// One process, or None if it vanished / is unreadable.
    pub fn process(&self, pid: i32, btime: u64, packages: &[(String, u32)]) -> Option<v1::Process> {
        let st = parse_stat(&self.read(pid, "stat")?)?;
        let uid = self.read(pid, "status").and_then(|s| parse_status_uid(&s)).unwrap_or(u32::MAX);
        let cmdline = self
            .read(pid, "cmdline")
            .map(|c| c.split('\0').filter(|a| !a.is_empty()).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let ctx = self.read(pid, "attr/current").map(|c| c.trim_end_matches(['\0', '\n']).to_string()).unwrap_or_default();
        let kernel_thread = st.flags & PF_KTHREAD != 0 || pid == 2 || st.ppid == 2;
        let package = if uid >= FIRST_APP_UID {
            crate::apps::packages_for_uid(packages, uid).first().map(|s| s.to_string()).unwrap_or_default()
        } else {
            String::new()
        };
        Some(v1::Process {
            pid,
            ppid: st.ppid,
            uid,
            name: st.comm,
            cmdline,
            state: st.state,
            rss_kb: st.rss_pages * self.page_kb,
            threads: st.threads,
            cpu_ms: (st.utime + st.stime) * 1000 / self.clk_tck,
            start_ms: (btime * 1000).saturating_add(st.starttime * 1000 / self.clk_tck),
            selinux_context: ctx,
            package,
            kernel_thread,
        })
    }

    pub fn list(&self, packages: &[(String, u32)]) -> Result<v1::ProcessList, ApiError> {
        let btime = self.btime();
        let dir = fs::read_dir(&self.root).map_err(|e| ApiError::new(ErrorCode::Internal, "process.list", format!("cannot read {}: {e}", self.root.display())))?;
        let mut pids: Vec<i32> = dir.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok())).collect();
        pids.sort_unstable();
        let processes = pids.into_iter().filter_map(|p| self.process(p, btime, packages)).collect();
        Ok(v1::ProcessList { processes })
    }

    pub fn detail(&self, pid: i32, packages: &[(String, u32)]) -> Result<v1::ProcessDetail, ApiError> {
        let p = self
            .process(pid, self.btime(), packages)
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "process.info", "no such process").target(pid.to_string()))?;
        let base = self.root.join(pid.to_string());
        let link = |name: &str| fs::read_link(base.join(name)).map(|p| p.display().to_string()).unwrap_or_default();
        let vm_size_kb = self
            .read(pid, "status")
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("VmSize:")).and_then(|v| v.split_ascii_whitespace().next()).and_then(|v| v.parse().ok()))
            .unwrap_or(0);
        Ok(v1::ProcessDetail {
            exe: link("exe"),
            cwd: link("cwd"),
            fd_count: fs::read_dir(base.join("fd")).map(|d| d.count() as u32).unwrap_or(0),
            vm_size_kb,
            oom_score_adj: self.read(pid, "oom_score_adj").and_then(|s| s.trim().parse().ok()).unwrap_or(0),
            process: Some(p),
        })
    }
}

pub fn signal_number(name: &str) -> Option<i32> {
    // Linux numbers (same on all Android ABIs).
    Some(match name.trim_start_matches("SIG") {
        "" | "TERM" => 15,
        "KILL" => 9,
        "INT" => 2,
        "HUP" => 1,
        "STOP" => 19,
        "CONT" => 18,
        _ => return None,
    })
}

/// Refuses targets whose death would break the device or the connection.
pub fn check_signal_target(p: &v1::Process, self_pid: i32) -> Result<(), String> {
    if p.pid <= 1 {
        return Err("refusing to signal init".into());
    }
    if p.kernel_thread {
        return Err("refusing to signal a kernel thread".into());
    }
    if p.pid == self_pid {
        return Err("refusing to signal the ADB Ultimate daemon itself".into());
    }
    if p.uid < FIRST_APP_UID {
        return Err(format!(
            "refusing to signal a system process (uid {}); this version only signals app processes, as killing system daemons can reboot or break the device",
            p.uid
        ));
    }
    Ok(())
}

/// Sends `signal` to `pid` after re-reading it and applying the safety checks.
#[cfg(unix)]
pub fn send_signal(fs: &ProcFs, pid: i32, signal: &str, packages: &[(String, u32)]) -> Result<v1::ProcessSignalResult, ApiError> {
    let op = "process.signal";
    let sig_name = if signal.is_empty() { "TERM" } else { signal.trim_start_matches("SIG") };
    let sig = signal_number(sig_name).ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, op, format!("unsupported signal `{signal}` (TERM, KILL, INT, HUP, STOP, CONT)")))?;
    let p = fs.process(pid, 0, packages).ok_or_else(|| ApiError::new(ErrorCode::NotFound, op, "no such process").target(pid.to_string()))?;
    check_signal_target(&p, std::process::id() as i32).map_err(|why| ApiError::new(ErrorCode::PermissionDenied, op, why).target(format!("{pid} ({})", p.name)))?;
    // SAFETY: plain syscall.
    if unsafe { libc::kill(pid, sig) } != 0 {
        let e = std::io::Error::last_os_error();
        return Err(ApiError::new(ErrorCode::Internal, op, format!("kill failed: {e}")).target(pid.to_string()));
    }
    Ok(v1::ProcessSignalResult { pid, signal: sig_name.to_string(), name: p.name })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "1234 (my (weird) app) S 567 1234 0 0 -1 4194624 100 0 0 0 250 50 0 0 20 0 17 0 4200 12345678 3000 18446744073709551615 0 0 0 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0";

    #[test]
    fn stat_with_parens_in_comm() {
        let s = parse_stat(STAT).unwrap();
        assert_eq!(s.comm, "my (weird) app");
        assert_eq!(s.state, "S");
        assert_eq!(s.ppid, 567);
        assert_eq!(s.utime, 250);
        assert_eq!(s.stime, 50);
        assert_eq!(s.threads, 17);
        assert_eq!(s.starttime, 4200);
        assert_eq!(s.rss_pages, 3000);
    }

    #[test]
    fn garbage_stat_is_none() {
        assert!(parse_stat("").is_none());
        assert!(parse_stat("12 (x) S").is_none());
        assert!(parse_stat("12 x S 1 2 3").is_none());
    }

    #[test]
    fn status_and_btime() {
        assert_eq!(parse_status_uid("Name:\tx\nUid:\t10234\t10234\t10234\t10234\n"), Some(10234));
        assert_eq!(parse_btime("cpu  1 2 3\nbtime 1795830000\nprocesses 5\n"), Some(1_795_830_000));
    }

    fn fake_proc(name: &str) -> (PathBuf, ProcFs) {
        let root = std::env::temp_dir().join(format!("au-proc-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let p = root.join("1234");
        fs::create_dir_all(p.join("attr")).unwrap();
        fs::write(p.join("stat"), STAT).unwrap();
        fs::write(p.join("status"), "Name:\tx\nUid:\t10234\t10234\t10234\t10234\nVmSize:\t  2048 kB\n").unwrap();
        fs::write(p.join("cmdline"), b"com.example.app\0--flag\0").unwrap();
        fs::write(p.join("attr/current"), b"u:r:untrusted_app:s0:c1,c2\0").unwrap();
        fs::write(p.join("oom_score_adj"), "905\n").unwrap();
        fs::create_dir_all(root.join("self")).unwrap(); // non-numeric entries are skipped
        fs::write(root.join("stat"), "btime 1000\n").unwrap();
        (root.clone(), ProcFs { root, clk_tck: 100, page_kb: 4 })
    }

    #[test]
    fn list_and_detail_from_fake_proc() {
        let (root, pf) = fake_proc("list");
        let pkgs = vec![("com.example.app".to_string(), 10234)];
        let l = pf.list(&pkgs).unwrap();
        assert_eq!(l.processes.len(), 1);
        let p = &l.processes[0];
        assert_eq!((p.pid, p.ppid, p.uid), (1234, 567, 10234));
        assert_eq!(p.cmdline, "com.example.app --flag");
        assert_eq!(p.selinux_context, "u:r:untrusted_app:s0:c1,c2");
        assert_eq!(p.rss_kb, 12000);
        assert_eq!(p.cpu_ms, 3000);
        assert_eq!(p.start_ms, 1000 * 1000 + 42_000);
        assert_eq!(p.package, "com.example.app");
        assert!(!p.kernel_thread);
        let d = pf.detail(1234, &pkgs).unwrap();
        assert_eq!(d.vm_size_kb, 2048);
        assert_eq!(d.oom_score_adj, 905);
        assert_eq!(pf.detail(99, &pkgs).unwrap_err().code, ErrorCode::NotFound);
        let _ = fs::remove_dir_all(root);
    }

    fn proc_(pid: i32, uid: u32, kthread: bool) -> v1::Process {
        v1::Process { pid, uid, kernel_thread: kthread, name: "x".into(), ..Default::default() }
    }

    #[test]
    fn signal_safety() {
        assert!(check_signal_target(&proc_(1, 0, false), 99).is_err());
        assert!(check_signal_target(&proc_(55, 0, true), 99).is_err());
        assert!(check_signal_target(&proc_(99, 10234, false), 99).is_err());
        assert!(check_signal_target(&proc_(600, 1000, false), 99).is_err()); // system_server-like
        assert!(check_signal_target(&proc_(700, 2000, false), 99).is_err()); // shell / adbd
        assert!(check_signal_target(&proc_(800, 10234, false), 99).is_ok());
        assert_eq!(signal_number("SIGKILL"), Some(9));
        assert_eq!(signal_number(""), Some(15));
        assert_eq!(signal_number("SEGV"), None);
    }
}
