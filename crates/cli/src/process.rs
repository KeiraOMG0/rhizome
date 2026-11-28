//! `adb-ultimate process ...` (M3): list / info / tree / monitor / signal.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use adb_ultimate_core::adb::AdbServer;
use adb_ultimate_core::client::Client;
use adb_ultimate_core::connect::select_device;
use adb_ultimate_core::oplog::OperationLog;
use adb_ultimate_core::{ApiError, ErrorCode};
use adb_ultimate_protocol::v1::{self, request::Body, response};
use serde::Serialize;

use crate::{connect, Cli, ProcessCmd, SortKey};

fn list(c: &mut Client<std::net::TcpStream>, log: &dyn OperationLog) -> Result<Vec<v1::Process>, ApiError> {
    match c.call("process.list", Some(Body::ProcessList(v1::ProcessListRequest {})), log)? {
        response::Result::ProcessList(l) => Ok(l.processes),
        _ => Err(ApiError::new(ErrorCode::Transport, "process.list", "wrong result type")),
    }
}

fn matches(p: &v1::Process, filter: Option<&str>) -> bool {
    let Some(f) = filter else { return true };
    let f = f.to_lowercase();
    p.name.to_lowercase().contains(&f) || p.cmdline.to_lowercase().contains(&f) || p.package.to_lowercase().contains(&f) || p.pid.to_string() == f
}

fn display_name(p: &v1::Process) -> String {
    if !p.package.is_empty() && p.cmdline.starts_with(&p.package) {
        p.cmdline.clone()
    } else if p.cmdline.is_empty() {
        format!("[{}]", p.name)
    } else {
        p.cmdline.clone()
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).chain(std::iter::once('…')).collect()
    }
}

fn mem(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.1}G", kb as f64 / 1024.0 / 1024.0)
    } else if kb >= 1024 {
        format!("{:.0}M", kb as f64 / 1024.0)
    } else {
        format!("{kb}K")
    }
}

#[derive(Serialize)]
struct Row<'a> {
    pid: i32,
    ppid: i32,
    uid: u32,
    package: &'a str,
    name: &'a str,
    cmdline: &'a str,
    state: &'a str,
    rss_kb: u64,
    threads: u32,
    cpu_ms: u64,
    start_ms: u64,
    selinux_context: &'a str,
    kernel_thread: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_percent: Option<f64>,
}

fn row<'a>(p: &'a v1::Process, cpu: Option<f64>) -> Row<'a> {
    Row {
        pid: p.pid,
        ppid: p.ppid,
        uid: p.uid,
        package: &p.package,
        name: &p.name,
        cmdline: &p.cmdline,
        state: &p.state,
        rss_kb: p.rss_kb,
        threads: p.threads,
        cpu_ms: p.cpu_ms,
        start_ms: p.start_ms,
        selinux_context: &p.selinux_context,
        kernel_thread: p.kernel_thread,
        cpu_percent: cpu,
    }
}

fn print_table(ps: &[&v1::Process], cpu: Option<&BTreeMap<i32, f64>>) {
    match cpu {
        Some(_) => println!("{:>6} {:>6} {:>6} {:>6} {:>7} {:>4} {:<2} Name", "PID", "PPID", "UID", "CPU%", "RSS", "THR", "S"),
        None => println!("{:>6} {:>6} {:>6} {:>9} {:>7} {:>4} {:<2} Name", "PID", "PPID", "UID", "CPU time", "RSS", "THR", "S"),
    }
    for p in ps {
        let name = clip(&display_name(p), 60);
        match cpu {
            Some(m) => println!(
                "{:>6} {:>6} {:>6} {:>6.1} {:>7} {:>4} {:<2} {}",
                p.pid,
                p.ppid,
                p.uid,
                m.get(&p.pid).copied().unwrap_or(0.0),
                mem(p.rss_kb),
                p.threads,
                p.state,
                name
            ),
            None => {
                let s = p.cpu_ms / 1000;
                println!("{:>6} {:>6} {:>6} {:>9} {:>7} {:>4} {:<2} {}", p.pid, p.ppid, p.uid, format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60), mem(p.rss_kb), p.threads, p.state, name)
            }
        }
    }
}

fn sort(ps: &mut Vec<&v1::Process>, key: SortKey, cpu: Option<&BTreeMap<i32, f64>>) {
    match key {
        SortKey::Pid => ps.sort_by_key(|p| p.pid),
        SortKey::Mem => ps.sort_by_key(|p| std::cmp::Reverse(p.rss_kb)),
        SortKey::Cpu => match cpu {
            Some(m) => ps.sort_by(|a, b| m.get(&b.pid).unwrap_or(&0.0).total_cmp(m.get(&a.pid).unwrap_or(&0.0))),
            None => ps.sort_by_key(|p| std::cmp::Reverse(p.cpu_ms)),
        },
    }
}

fn print_tree(all: &[v1::Process], root: i32, filter: Option<&str>) {
    let mut kids: BTreeMap<i32, Vec<&v1::Process>> = BTreeMap::new();
    for p in all {
        kids.entry(p.ppid).or_default().push(p);
    }
    // With a filter: show matching processes and their ancestors.
    let by_pid: BTreeMap<i32, &v1::Process> = all.iter().map(|p| (p.pid, p)).collect();
    let mut keep = std::collections::BTreeSet::new();
    for p in all.iter().filter(|p| matches(p, filter)) {
        let mut cur: Option<&v1::Process> = Some(p);
        while let Some(c) = cur {
            if !keep.insert(c.pid) {
                break;
            }
            cur = by_pid.get(&c.ppid).copied();
        }
    }
    fn walk(pid: i32, depth: usize, kids: &BTreeMap<i32, Vec<&v1::Process>>, keep: &std::collections::BTreeSet<i32>) {
        for c in kids.get(&pid).map(Vec::as_slice).unwrap_or(&[]) {
            if !keep.contains(&c.pid) {
                continue;
            }
            println!("{:>6} {:>6} {:>7}  {}{}", c.pid, c.uid, mem(c.rss_kb), "  ".repeat(depth), clip(&display_name(c), 70));
            walk(c.pid, depth + 1, kids, keep);
        }
    }
    println!("{:>6} {:>6} {:>7}  Tree", "PID", "UID", "RSS");
    if root != 0 {
        if let Some(p) = by_pid.get(&root) {
            println!("{:>6} {:>6} {:>7}  {}", p.pid, p.uid, mem(p.rss_kb), clip(&display_name(p), 70));
            keep.insert(root);
        }
    }
    walk(root, if root != 0 { 1 } else { 0 }, &kids, &keep);
}

pub fn run(cli: &Cli, adb: &AdbServer, cmd: &ProcessCmd, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let cap = match cmd {
        ProcessCmd::Signal { pid, confirm, .. } => {
            if !confirm {
                return Err(ApiError::new(ErrorCode::PermissionDenied, "process.signal", "this changes the device; add --confirm to proceed")
                    .target(pid.to_string())
                    .capability("process.control"));
            }
            "process.control"
        }
        _ => "process.read",
    };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut c = connect(cli, adb, &dev.serial, &[cap], timeout.max(Duration::from_secs(30)))?;

    match cmd {
        ProcessCmd::List { filter, sort: key, no_kernel } => {
            let all = list(&mut c, log)?;
            let mut ps: Vec<&v1::Process> = all.iter().filter(|p| matches(p, filter.as_deref()) && !(*no_kernel && p.kernel_thread)).collect();
            sort(&mut ps, *key, None);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&ps.iter().map(|p| row(p, None)).collect::<Vec<_>>()).unwrap());
            } else {
                print_table(&ps, None);
                println!("{} processes", ps.len());
            }
        }
        ProcessCmd::Tree { pid, filter } => {
            let all = list(&mut c, log)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&all.iter().map(|p| row(p, None)).collect::<Vec<_>>()).unwrap());
            } else {
                print_tree(&all, pid.unwrap_or(0), filter.as_deref());
            }
        }
        ProcessCmd::Info { pid } => {
            let d = match c.call("process.info", Some(Body::ProcessInfo(v1::ProcessInfoRequest { pid: *pid })), log)? {
                response::Result::ProcessDetail(d) => d,
                _ => return Err(ApiError::new(ErrorCode::Transport, "process.info", "wrong result type")),
            };
            let p = d.process.clone().unwrap_or_default();
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"process": row(&p, None), "exe": d.exe, "cwd": d.cwd, "fd_count": d.fd_count, "vm_size_kb": d.vm_size_kb, "oom_score_adj": d.oom_score_adj})
                );
            } else {
                println!("PID:       {} (parent {})", p.pid, p.ppid);
                println!("Name:      {}", p.name);
                println!("Command:   {}", if p.cmdline.is_empty() { "-" } else { &p.cmdline });
                println!("UID:       {}{}", p.uid, if p.package.is_empty() { String::new() } else { format!(" ({})", p.package) });
                println!("SELinux:   {}", p.selinux_context);
                println!("State:     {} | {} threads{}", p.state, p.threads, if p.kernel_thread { " | kernel thread" } else { "" });
                println!("Memory:    RSS {} | virtual {}", mem(p.rss_kb), mem(d.vm_size_kb));
                println!("CPU time:  {:.1} s", p.cpu_ms as f64 / 1000.0);
                println!("Started:   {}", crate::output::ms_to_datetime(p.start_ms));
                println!("Exe:       {}", d.exe);
                println!("Cwd:       {}", d.cwd);
                println!("Open fds:  {} | oom_score_adj {}", d.fd_count, d.oom_score_adj);
            }
        }
        ProcessCmd::Monitor { interval, count, top, filter } => {
            let interval = Duration::from_secs_f64(interval.max(0.5));
            let mut prev: BTreeMap<i32, u64> = list(&mut c, log)?.iter().map(|p| (p.pid, p.cpu_ms)).collect();
            let mut t_prev = Instant::now();
            let mut n = 0u32;
            loop {
                std::thread::sleep(interval);
                let all = list(&mut c, log)?;
                let dt_ms = t_prev.elapsed().as_millis().max(1) as f64;
                t_prev = Instant::now();
                // CPU% of one core over the interval (like top's per-process %CPU).
                let cpu: BTreeMap<i32, f64> = all.iter().map(|p| (p.pid, p.cpu_ms.saturating_sub(*prev.get(&p.pid).unwrap_or(&p.cpu_ms)) as f64 * 100.0 / dt_ms)).collect();
                prev = all.iter().map(|p| (p.pid, p.cpu_ms)).collect();
                let mut ps: Vec<&v1::Process> = all.iter().filter(|p| matches(p, filter.as_deref())).collect();
                sort(&mut ps, SortKey::Cpu, Some(&cpu));
                ps.truncate(*top);
                if cli.json {
                    println!("{}", serde_json::to_string(&ps.iter().map(|p| row(p, cpu.get(&p.pid).copied())).collect::<Vec<_>>()).unwrap());
                } else {
                    let total: f64 = cpu.values().sum();
                    println!("--- {} processes | total CPU {:.0}% (100% = one core) | every {:.1} s", all.len(), total, interval.as_secs_f64());
                    print_table(&ps, Some(&cpu));
                }
                n += 1;
                if *count > 0 && n >= *count {
                    break;
                }
            }
        }
        ProcessCmd::Signal { pid, signal, .. } => {
            let r = match c.call("process.signal", Some(Body::ProcessSignal(v1::ProcessSignalRequest { pid: *pid, signal: signal.clone() })), log)? {
                response::Result::ProcessSignal(r) => r,
                _ => return Err(ApiError::new(ErrorCode::Transport, "process.signal", "wrong result type")),
            };
            if cli.json {
                println!("{}", serde_json::json!({"pid": r.pid, "signal": r.signal, "name": r.name}));
            } else {
                println!("Sent SIG{} to {} ({})", r.signal, r.pid, r.name);
            }
        }
    }
    Ok(())
}
