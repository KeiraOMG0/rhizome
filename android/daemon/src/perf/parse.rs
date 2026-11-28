//! Pure parsers for the procfs/sysfs files behind `perf.*` (Windows-testable) and the rate
//! math between two samples. No I/O here.

use std::collections::BTreeMap;

/// Jiffies of one `cpu`/`cpuN` line of /proc/stat (user nice system idle iowait irq softirq
/// steal; guest time is already included in user/nice).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    #[cfg(test)]
    pub fn total(&self) -> u64 {
        self.user + self.nice + self.system + self.idle + self.iowait + self.irq + self.softirq + self.steal
    }
    fn fields(&self) -> [u64; 8] {
        [self.user, self.nice, self.system, self.idle, self.iowait, self.irq, self.softirq, self.steal]
    }
}

/// /proc/stat: the aggregate `cpu` line and the per-core `cpuN` lines (offline cores have
/// no line).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcStat {
    pub total: CpuTimes,
    pub cores: BTreeMap<u32, CpuTimes>,
}

pub fn parse_proc_stat(text: &str) -> ProcStat {
    let mut out = ProcStat::default();
    for line in text.lines() {
        let mut it = line.split_ascii_whitespace();
        let Some(label) = it.next() else { continue };
        let Some(rest) = label.strip_prefix("cpu") else { continue };
        let v: Vec<u64> = it.map(|x| x.parse().unwrap_or(0)).collect();
        if v.len() < 4 {
            continue;
        }
        let g = |i: usize| v.get(i).copied().unwrap_or(0);
        let t = CpuTimes { user: g(0), nice: g(1), system: g(2), idle: g(3), iowait: g(4), irq: g(5), softirq: g(6), steal: g(7) };
        if rest.is_empty() {
            out.total = t;
        } else if let Ok(id) = rest.parse::<u32>() {
            out.cores.insert(id, t);
        }
    }
    out
}

/// Shares of one CPU (or the aggregate) between two samples, in percent.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuUsage {
    pub busy: f32,
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    pub irq: f32,
}

/// Usage between `prev` and `cur`. A counter that went backwards (the core was hot-unplugged
/// and its counters reset, or a 32-bit counter wrapped) makes the interval meaningless: all
/// zero. An interval without ticks is all zero too.
pub fn cpu_usage(prev: &CpuTimes, cur: &CpuTimes) -> CpuUsage {
    let (p, c) = (prev.fields(), cur.fields());
    if p.iter().zip(c.iter()).any(|(a, b)| b < a) {
        return CpuUsage::default();
    }
    let d: Vec<u64> = p.iter().zip(c.iter()).map(|(a, b)| b - a).collect();
    let total: u64 = d.iter().sum();
    if total == 0 {
        return CpuUsage::default();
    }
    let pct = |x: u64| (x as f64 * 100.0 / total as f64) as f32;
    let idle = d[3] + d[4];
    CpuUsage { busy: pct(total - idle), user: pct(d[0] + d[1]), system: pct(d[2]), iowait: pct(d[4]), irq: pct(d[5] + d[6]) }
}

/// /proc/loadavg: `0.52 0.58 0.59 2/1234 5678` -> (load1, load5, load15, running, total).
pub fn parse_loadavg(text: &str) -> Option<(f32, f32, f32, u32, u32)> {
    let mut it = text.split_ascii_whitespace();
    let l1 = it.next()?.parse().ok()?;
    let l5 = it.next()?.parse().ok()?;
    let l15 = it.next()?.parse().ok()?;
    let (r, t) = it.next()?.split_once('/')?;
    Some((l1, l5, l15, r.parse().ok()?, t.parse().ok()?))
}

/// /proc/meminfo -> key (without ':') -> value in KiB.
pub fn parse_meminfo(text: &str) -> BTreeMap<String, u64> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            Some((k.trim().to_string(), v.split_ascii_whitespace().next()?.parse().ok()?))
        })
        .collect()
}

/// `/sys/block/zramN/mm_stat`: orig_data_size compr_data_size mem_used_total ... (bytes).
/// Returns the compressed size in bytes.
pub fn parse_zram_mm_stat(text: &str) -> Option<u64> {
    text.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// /proc/pressure/<resource>: `some avg10=0.12 avg60=...` / `full avg10=...` -> avg10 values.
pub fn parse_psi(text: &str) -> (Option<f32>, Option<f32>) {
    let mut some = None;
    let mut full = None;
    for l in text.lines() {
        let mut it = l.split_ascii_whitespace();
        let kind = it.next();
        let avg10 = it.find_map(|f| f.strip_prefix("avg10=")).and_then(|v| v.parse().ok());
        match kind {
            Some("some") => some = avg10,
            Some("full") => full = avg10,
            _ => {}
        }
    }
    (some, full)
}

/// One /proc/diskstats line's counters we use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskCounters {
    pub major: u32,
    pub minor: u32,
    pub sectors_read: u64,
    pub sectors_written: u64,
    /// Milliseconds the device had I/O in flight.
    pub io_ticks_ms: u64,
}

/// /proc/diskstats -> name -> counters.
pub fn parse_diskstats(text: &str) -> BTreeMap<String, DiskCounters> {
    let mut out = BTreeMap::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split_ascii_whitespace().collect();
        if f.len() < 14 {
            continue;
        }
        let n = |i: usize| f[i].parse::<u64>().unwrap_or(0);
        out.insert(
            f[2].to_string(),
            DiskCounters { major: n(0) as u32, minor: n(1) as u32, sectors_read: n(5), sectors_written: n(9), io_ticks_ms: n(12) },
        );
    }
    out
}

/// Devices never worth reporting unless they did I/O: loop and RAM disks.
pub fn is_virtual_disk(name: &str) -> bool {
    name.starts_with("loop") || name.starts_with("ram")
}

/// `count` units over `window_ms` -> units per second (0 for an empty window or a counter
/// that went backwards).
pub fn per_second(prev: u64, cur: u64, window_ms: u64) -> u64 {
    if window_ms == 0 || cur < prev {
        return 0;
    }
    ((cur - prev) as u128 * 1000 / window_ms as u128) as u64
}

/// Busy share of a disk from its io_ticks delta (capped at 100).
pub fn busy_percent(prev_ticks_ms: u64, cur_ticks_ms: u64, window_ms: u64) -> f32 {
    if window_ms == 0 || cur_ticks_ms < prev_ticks_ms {
        return 0.0;
    }
    ((cur_ticks_ms - prev_ticks_ms) as f64 * 100.0 / window_ms as f64).min(100.0) as f32
}

/// CPU share of one core used by a process: `ticks` of utime+stime over `window_ms`.
pub fn process_cpu_percent(ticks: u64, clk_tck: u64, window_ms: u64) -> f32 {
    if window_ms == 0 || clk_tck == 0 {
        return 0.0;
    }
    (ticks as f64 * 1000.0 * 100.0 / clk_tck as f64 / window_ms as f64) as f32
}

/// A CPU list like `0-3,6 7` (cpufreq related_cpus, /sys/devices/system/cpu/possible).
pub fn parse_cpu_list(text: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for part in text.split([',', ' ', '\n', '\t']).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
                    if b >= a && b - a < 4096 {
                        out.extend(a..=b);
                    }
                }
            }
            None => {
                if let Ok(v) = part.trim().parse() {
                    out.push(v);
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// A frequency in any of Hz / kHz / MHz -> MHz, judged by magnitude (GPU clocks are
/// 100 MHz - 3 GHz: > 50 000 000 is Hz, > 50 000 is kHz, else MHz).
pub fn freq_to_mhz(v: u64) -> u32 {
    if v > 50_000_000 {
        (v / 1_000_000) as u32
    } else if v > 50_000 {
        (v / 1000) as u32
    } else {
        v as u32
    }
}

/// A leading unsigned number in a sysfs value (`"23 %"`, `"300000000\n"`, `"50@600000000Hz"`).
pub fn leading_u64(text: &str) -> Option<u64> {
    let t = text.trim();
    let end = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    t[..end].parse().ok()
}

/// kgsl `gpubusy`: `busy total` (cycles over the driver's last window) -> percent.
pub fn parse_gpubusy(text: &str) -> Option<f32> {
    let mut it = text.split_ascii_whitespace();
    let busy: u64 = it.next()?.parse().ok()?;
    let total: u64 = it.next()?.parse().ok()?;
    if total == 0 {
        return Some(0.0);
    }
    Some((busy as f64 * 100.0 / total as f64).min(100.0) as f32)
}

/// GPU busy percent from a kgsl `gpu_busy_percentage` / mali `utilization` / devfreq `load`
/// style value (`"23 %"`, `"23"`, `"23@500000000"`), capped at 100.
pub fn parse_percent(text: &str) -> Option<f32> {
    leading_u64(text).map(|v| v.min(100) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT_A: &str = "cpu  1000 100 500 8000 200 50 50 0 0 0
cpu0 250 25 125 2000 50 12 13 0 0 0
cpu1 250 25 125 2000 50 13 12 0 0 0
cpu2 500 50 250 4000 100 25 25 0 0 0
intr 12345 0 0
ctxt 999
btime 1795830000
processes 4321
procs_running 3
";
    // cpu1 went offline (no line); cpu2's counters were reset (hot-plug).
    const STAT_B: &str = "cpu  1300 100 600 8500 220 60 60 0 0 0
cpu0 400 25 175 2200 60 17 18 0 0 0
cpu2 10 0 5 40 0 0 0 0 0 0
";

    #[test]
    fn proc_stat_and_usage() {
        let a = parse_proc_stat(STAT_A);
        let b = parse_proc_stat(STAT_B);
        assert_eq!(a.cores.len(), 3);
        assert_eq!(b.cores.keys().copied().collect::<Vec<_>>(), vec![0, 2]);
        assert_eq!(a.total.total(), 9900);
        // aggregate: delta user 300, system 100, idle 500, iowait 20, irq 10, softirq 10 = 940
        let u = cpu_usage(&a.total, &b.total);
        assert!((u.busy - 420.0 / 940.0 * 100.0).abs() < 0.01, "{u:?}");
        assert!((u.user - 300.0 / 940.0 * 100.0).abs() < 0.01);
        assert!((u.system - 100.0 / 940.0 * 100.0).abs() < 0.01);
        assert!((u.iowait - 20.0 / 940.0 * 100.0).abs() < 0.01);
        assert!((u.irq - 20.0 / 940.0 * 100.0).abs() < 0.01);
        // core 0: delta 150+50+200+10+5+5 = 420, idle 210 -> 50 %
        let c0 = cpu_usage(&a.cores[&0], &b.cores[&0]);
        assert!((c0.busy - 50.0).abs() < 0.01, "{c0:?}");
        // core 2 reset: zero, not garbage
        assert_eq!(cpu_usage(&a.cores[&2], &b.cores[&2]), CpuUsage::default());
        // no ticks
        assert_eq!(cpu_usage(&a.total, &a.total), CpuUsage::default());
        // a 32-bit style wrap of a single counter is treated the same way
        let mut w = a.total;
        w.user = 5;
        assert_eq!(cpu_usage(&a.total, &w), CpuUsage::default());
        // garbage lines are skipped
        assert_eq!(parse_proc_stat("cpu 1 2\ncpuX 1 2 3 4\n").cores.len(), 0);
    }

    #[test]
    fn loadavg_meminfo_psi_zram() {
        assert_eq!(parse_loadavg("0.52 0.58 1.59 2/1234 5678\n"), Some((0.52, 0.58, 1.59, 2, 1234)));
        assert_eq!(parse_loadavg("garbage"), None);
        let m = parse_meminfo("MemTotal:       11811164 kB\nMemFree:          301620 kB\nMemAvailable:    4519612 kB\nHugePages_Total:       0\nbad line\n");
        assert_eq!(m["MemTotal"], 11_811_164);
        assert_eq!(m["MemAvailable"], 4_519_612);
        assert_eq!(m["HugePages_Total"], 0);
        assert_eq!(m.len(), 4);
        let (s, f) = parse_psi("some avg10=1.25 avg60=0.80 avg300=0.40 total=123456\nfull avg10=0.50 avg60=0.10 avg300=0.00 total=2345\n");
        assert_eq!((s, f), (Some(1.25), Some(0.5)));
        assert_eq!(parse_psi("some avg10=3.00 avg60=0 avg300=0 total=1\n"), (Some(3.0), None), "old kernels: no full line");
        assert_eq!(parse_psi(""), (None, None));
        assert_eq!(parse_zram_mm_stat("  1209204736  311095433  329437184        0  418496512    51034   174127    15298    13617\n"), Some(311_095_433));
        assert_eq!(parse_zram_mm_stat("1"), None);
    }

    #[test]
    fn diskstats_and_rates() {
        let a = parse_diskstats(
            "   7       0 loop0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n 254      40 dm-40 1000 0 80000 500 2000 0 160000 900 0 1500 1400 0 0 0 0 0 0\n   8       0 sda 10 0 20 0 30 0 40 0 0 50 0\n",
        );
        let b = parse_diskstats(" 254      40 dm-40 1010 0 82048 505 2010 0 164096 910 1 1750 1420 0 0 0 0 0 0\n");
        assert_eq!(a.len(), 3);
        let (p, c) = (a["dm-40"], b["dm-40"]);
        assert_eq!((p.major, p.minor), (254, 40));
        // 2048 sectors * 512 = 1 MiB in 500 ms -> 2 MiB/s
        assert_eq!(per_second(p.sectors_read * 512, c.sectors_read * 512, 500), 2 * 1024 * 1024);
        assert_eq!(per_second(p.sectors_written * 512, c.sectors_written * 512, 500), 4 * 1024 * 1024);
        assert!((busy_percent(p.io_ticks_ms, c.io_ticks_ms, 500) - 50.0).abs() < 0.01);
        assert_eq!(busy_percent(0, 10_000, 500), 100.0, "capped");
        assert_eq!(per_second(10, 5, 500), 0, "counter went backwards");
        assert_eq!(per_second(0, 10, 0), 0);
        assert!(is_virtual_disk("loop12") && is_virtual_disk("ram0") && !is_virtual_disk("dm-5") && !is_virtual_disk("zram0"));
    }

    #[test]
    fn process_cpu_and_cpu_lists() {
        // 25 ticks at 100 Hz = 250 ms of CPU in 500 ms = 50 % of one core
        assert!((process_cpu_percent(25, 100, 500) - 50.0).abs() < 0.001);
        assert!((process_cpu_percent(300, 100, 1000) - 300.0).abs() < 0.001, "multi-threaded: above 100");
        assert_eq!(process_cpu_percent(5, 100, 0), 0.0);
        assert_eq!(parse_cpu_list("0-3\n"), vec![0, 1, 2, 3]);
        assert_eq!(parse_cpu_list("4 5 6"), vec![4, 5, 6]);
        assert_eq!(parse_cpu_list("0-1,6,8-9"), vec![0, 1, 6, 8, 9]);
        assert_eq!(parse_cpu_list(""), Vec::<u32>::new());
        assert_eq!(parse_cpu_list("3-1,x"), Vec::<u32>::new());
    }

    #[test]
    fn gpu_values() {
        assert_eq!(freq_to_mhz(585_000_000), 585);
        assert_eq!(freq_to_mhz(890_000), 890);
        assert_eq!(freq_to_mhz(1_100), 1100);
        assert_eq!(freq_to_mhz(0), 0);
        assert_eq!(parse_percent("23 %\n"), Some(23.0));
        assert_eq!(parse_percent("7"), Some(7.0));
        assert_eq!(parse_percent("45@600000000Hz"), Some(45.0));
        assert_eq!(parse_percent("250"), Some(100.0));
        assert_eq!(parse_percent("n/a"), None);
        assert_eq!(parse_gpubusy("  250000  1000000\n"), Some(25.0));
        assert_eq!(parse_gpubusy("0 0"), Some(0.0));
        assert_eq!(parse_gpubusy("x"), None);
        assert_eq!(leading_u64("300000000\n"), Some(300_000_000));
    }
}
