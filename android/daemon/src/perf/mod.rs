//! Performance (M6, docs/PERFORMANCE.md): `perf.snapshot`, `perf.stream`, `perf.trace`.
//!
//! Metrics come straight from procfs/sysfs (no shelling out): /proc/stat, /proc/loadavg,
//! cpufreq, /proc/meminfo, zram mm_stat, /proc/pressure/memory, /proc/diskstats,
//! /sys/class/net statistics, the battery and thermal zones through the diagnostics sysfs
//! source (same battery sign normalisation as `diag.battery`), best-effort GPU files, and
//! per-process CPU from /proc/<pid>/stat. Traces are recorded by the platform's Perfetto
//! ([`trace`]).
//!
//! `perf.stream` is a live download: [`SampleStream`] is a `Read` that produces one
//! length-delimited `PerfSnapshot` per interval, sleeping in between, so the session writes
//! each sample as it is taken. It ends after `count` samples, at its deadline
//! (`count x interval` plus slack), or as soon as a write fails (client gone): the session
//! then drops the reader. Writes to a client that stops reading are bounded by the socket's
//! send timeout (server.rs).

pub mod parse;
pub mod sample;
pub mod trace;

use std::io::{self, Read};
use std::sync::Arc;
use std::time::{Duration, Instant};

use prost::Message;
use rhizome_core::perf as limits;
use rhizome_core::stream::Download;
use rhizome_core::ApiError;
use rhizome_protocol::v1;

pub use sample::{Raw, Sampler};

pub struct Perf {
    pub sampler: Arc<Sampler>,
    pub tracer: trace::Tracer,
}

impl Perf {
    pub fn new(sampler: Sampler, tracer: trace::Tracer) -> Self {
        Self { sampler: Arc::new(sampler), tracer }
    }

    /// `perf.snapshot`: two samples `window_ms` apart. Blocks for the window (at most 5 s).
    pub fn snapshot(&self, req: Option<&v1::PerfSnapshotRequest>) -> Result<v1::PerfSnapshot, ApiError> {
        let req = req.cloned().unwrap_or_default();
        let window = limits::window_ms(req.window_ms);
        let top = limits::top_processes(req.top_processes);
        let prev = self.sampler.raw(top > 0);
        std::thread::sleep(Duration::from_millis(u64::from(window)));
        let cur = self.sampler.raw(top > 0);
        Ok(self.sampler.snapshot(&prev, &cur, top))
    }

    /// `perf.stream`: the metadata plus a live sample source.
    pub fn stream(&self, req: Option<&v1::PerfStreamRequest>) -> Result<Download<'static>, ApiError> {
        let req = req.cloned().unwrap_or_default();
        let s = SampleStream::new(self.sampler.clone(), limits::interval_ms(req.interval_ms), limits::count(req.count), limits::top_processes(req.top_processes));
        let info = v1::PerfStreamInfo { interval_ms: s.interval.as_millis() as u32, count: s.remaining };
        Ok(Download::live(v1::response::Result::PerfStream(info), Box::new(s)))
    }

    /// `perf.trace`: records with perfetto, then streams the file.
    pub fn trace(&self, req: Option<&v1::PerfTraceRequest>) -> Result<Download<'static>, ApiError> {
        self.tracer.record(&req.cloned().unwrap_or_default())
    }
}

/// Extra time a stream may take beyond `count x interval` (sampling itself takes time).
const STREAM_SLACK: Duration = Duration::from_secs(10);

/// Lazily sampled `perf.stream` source (see the module docs).
pub struct SampleStream {
    sampler: Arc<Sampler>,
    interval: Duration,
    remaining: u32,
    top: u32,
    prev: Raw,
    next_due: Instant,
    deadline: Instant,
    buf: Vec<u8>,
    pos: usize,
}

impl SampleStream {
    pub fn new(sampler: Arc<Sampler>, interval_ms: u32, count: u32, top: u32) -> Self {
        let interval = Duration::from_millis(u64::from(interval_ms));
        let prev = sampler.raw(top > 0);
        let start = prev.at;
        let deadline = start + interval * count + STREAM_SLACK;
        Self { sampler, interval, remaining: count, top, prev, next_due: start + interval, deadline, buf: Vec::new(), pos: 0 }
    }

    /// Takes the next sample (sleeping until it is due) and encodes it. `false` = done.
    fn fill(&mut self) -> bool {
        if self.remaining == 0 {
            return false;
        }
        let now = Instant::now();
        if self.next_due > now {
            std::thread::sleep(self.next_due - now);
        }
        if Instant::now() > self.deadline {
            self.remaining = 0;
            return false;
        }
        let cur = self.sampler.raw(self.top > 0);
        let snap = self.sampler.snapshot(&self.prev, &cur, self.top);
        self.prev = cur;
        // Keep the cadence; after a stall (slow client) restart it from now.
        self.next_due += self.interval;
        if self.next_due < Instant::now() {
            self.next_due = Instant::now() + self.interval;
        }
        self.remaining -= 1;
        self.buf = snap.encode_length_delimited_to_vec();
        self.pos = 0;
        true
    }
}

impl Read for SampleStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pos >= self.buf.len() && !self.fill() {
            return Ok(0);
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::sample::{raw_with, Roots};
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn w(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// A fake /proc + /sys tree resembling a Pixel (mali GPU, two clusters, cpu3 offline).
    fn fixture(name: &str) -> (PathBuf, Sampler) {
        let root = std::env::temp_dir().join(format!("rhizome-perf-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (proc_, sys) = (root.join("proc"), root.join("sys"));
        w(&proc_, "stat", "cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\ncpu1 50 0 50 400 0 0 0 0 0 0\ncpu2 0 0 0 0 0 0 0 0 0 0\nbtime 1000\n");
        w(&proc_, "loadavg", "1.50 1.00 0.50 3/900 1234\n");
        w(&proc_, "meminfo", "MemTotal: 8000000 kB\nMemFree: 1000000 kB\nMemAvailable: 4000000 kB\nBuffers: 1000 kB\nCached: 2000000 kB\nSwapTotal: 4000000 kB\nSwapFree: 3000000 kB\nShmem: 5000 kB\nSlab: 300000 kB\n");
        w(&proc_, "pressure/memory", "some avg10=2.50 avg60=1.00 avg300=0.50 total=1\nfull avg10=0.25 avg60=0.10 avg300=0.00 total=1\n");
        w(&proc_, "diskstats", " 254 40 dm-40 1 0 8 0 1 0 8 0 0 1 1 0 0 0 0\n 7 0 loop0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n");
        w(&proc_, "4321/stat", "4321 (com.example.app) S 1 1 0 0 -1 4194624 0 0 0 0 30 20 0 0 20 0 10 0 100 0 5000 0");
        w(&proc_, "4321/status", "Name:\tx\nUid:\t10123\t10123\t10123\t10123\n");
        fs::write(proc_.join("4321/cmdline"), b"com.example.app\0").unwrap();
        w(&root, "mountinfo", "40 1 254:40 / /data rw - f2fs /dev/block/dm-40 rw\n");
        w(&root, "packages.list", "com.example.app 10123 0 /data/user/0/com.example.app default:targetSdkVersion=34 none 0 1\n");
        let cpu = sys.join("devices/system/cpu");
        w(&cpu, "possible", "0-3\n");
        for (c, on) in [(0, None), (1, Some("1")), (2, Some("1")), (3, Some("0"))] {
            if let Some(v) = on {
                w(&cpu, &format!("cpu{c}/online"), v);
            }
        }
        w(&cpu, "cpufreq/policy0/related_cpus", "0 1\n");
        w(&cpu, "cpufreq/policy2/related_cpus", "2 3\n");
        for c in [0, 1, 2] {
            w(&cpu, &format!("cpu{c}/cpufreq/scaling_cur_freq"), &format!("{}\n", 1_000_000 + c * 100_000));
            w(&cpu, &format!("cpu{c}/cpufreq/scaling_min_freq"), "300000\n");
            w(&cpu, &format!("cpu{c}/cpufreq/scaling_max_freq"), "2400000\n");
            w(&cpu, &format!("cpu{c}/cpufreq/scaling_governor"), "sched_pixel\n");
        }
        w(&cpu, "cpufreq/policy2/scaling_max_freq", "2900000\n");
        w(&sys, "block/zram0/mm_stat", "1000000 524288 600000 0 700000 1 2 3 4\n");
        w(&sys, "class/net/wlan0/operstate", "up\n");
        w(&sys, "class/net/wlan0/statistics/rx_bytes", "1000\n");
        w(&sys, "class/net/wlan0/statistics/tx_bytes", "500\n");
        w(&sys, "class/net/rmnet0/operstate", "down\n");
        w(&sys, "class/power_supply/battery/uevent", "POWER_SUPPLY_TYPE=Battery\nPOWER_SUPPLY_STATUS=Discharging\nPOWER_SUPPLY_CAPACITY=77\nPOWER_SUPPLY_VOLTAGE_NOW=4000000\nPOWER_SUPPLY_CURRENT_NOW=500000\nPOWER_SUPPLY_TEMP=301\n");
        w(&sys, "class/thermal/thermal_zone0/type", "BIG\n");
        w(&sys, "class/thermal/thermal_zone0/temp", "45000\n");
        w(&sys, "devices/platform/1f000000.mali/cur_freq", "848000\n");
        w(&sys, "devices/platform/1f000000.mali/max_freq", "890000\n");
        w(&sys, "devices/platform/1f000000.mali/utilization", "37\n");
        let roots = Roots { proc: proc_, sys, mountinfo: root.join("mountinfo"), packages_list: root.join("packages.list") };
        (root, Sampler::with_roots(roots))
    }

    #[test]
    fn snapshot_from_fixture_tree() {
        let (root, s) = fixture("snap");
        let t0 = Instant::now();
        let prev = s.raw(true);
        // Second sample: change counters by rewriting the files.
        w(&s.roots.proc, "stat", "cpu  200 0 150 850 0 0 0 0 0 0\ncpu0 100 0 75 425 0 0 0 0 0 0\ncpu1 100 0 75 425 0 0 0 0 0 0\nbtime 1000\n");
        w(&s.roots.proc, "diskstats", " 254 40 dm-40 1 0 2056 0 1 0 8 0 0 101 1 0 0 0 0\n 7 0 loop0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n");
        w(&s.roots.proc, "4321/stat", "4321 (com.example.app) S 1 1 0 0 -1 4194624 0 0 0 0 60 40 0 0 20 0 10 0 100 0 5000 0");
        w(&s.roots.sys, "class/net/wlan0/statistics/rx_bytes", "3000\n");
        let mut cur = s.raw(true);
        cur.at = prev.at + Duration::from_millis(200);
        let snap = s.snapshot(&prev, &cur, 10);
        assert_eq!(snap.window_ms, 200);
        let cpu = snap.cpu.unwrap();
        // aggregate delta: user 100, system 50, idle 50 -> 75 % busy
        assert!((cpu.usage_percent - 75.0).abs() < 0.01, "{cpu:?}");
        assert!((cpu.user_percent - 50.0).abs() < 0.01 && (cpu.system_percent - 25.0).abs() < 0.01);
        assert_eq!((cpu.load1, cpu.running, cpu.total_tasks), (1.5, 3, 900));
        assert_eq!(cpu.cores.len(), 4);
        let c0 = &cpu.cores[0];
        assert!(c0.online && (c0.usage_percent - 75.0).abs() < 0.01);
        assert_eq!((c0.freq_khz, c0.min_khz, c0.max_khz, c0.governor.as_str(), c0.cluster), (1_000_000, 300_000, 2_400_000, "sched_pixel", 0));
        assert_eq!(cpu.cores[2].cluster, 2);
        assert_eq!(cpu.cores[2].usage_percent, 0.0, "cpu2 vanished from /proc/stat in the 2nd sample");
        let c3 = &cpu.cores[3];
        assert!(!c3.online);
        assert_eq!((c3.freq_khz, c3.max_khz, c3.cluster), (0, 2_900_000, 2), "offline core: policy files, no current freq");
        let m = snap.memory.unwrap();
        assert_eq!((m.total_kb, m.available_kb, m.swap_free_kb, m.zram_used_kb), (8_000_000, 4_000_000, 3_000_000, 512));
        assert_eq!((m.psi_some_avg10, m.psi_full_avg10), (2.5, 0.25));
        let g = snap.gpu.unwrap();
        assert_eq!((g.source.as_str(), g.freq_mhz, g.max_freq_mhz, g.busy_percent), ("mali", 848, 890, 37.0));
        // dm-40 holds /data: 2048 sectors = 1 MiB in 200 ms; loop0 idle: skipped
        assert_eq!(snap.disks.len(), 1);
        assert_eq!(snap.disks[0].device, "dm-40");
        assert_eq!(snap.disks[0].read_bytes_per_s, 5 * 1024 * 1024);
        assert!((snap.disks[0].busy_percent - 50.0).abs() < 0.01);
        assert_eq!(snap.network.len(), 1, "only up interfaces");
        assert_eq!((snap.network[0].interface.as_str(), snap.network[0].rx_bytes_per_s, snap.network[0].tx_bytes_per_s), ("wlan0", 10_000, 0));
        let p = snap.power.unwrap();
        assert_eq!((p.current_ua, p.voltage_mv, p.level_percent, p.temperature_decicelsius), (-500_000, 4000, 77, 301));
        assert!((p.power_mw + 2000.0).abs() < 0.01, "4 V x -0.5 A = -2 W (discharging)");
        assert_eq!(snap.thermal.len(), 1);
        assert_eq!(snap.top.len(), 1);
        let t = &snap.top[0];
        // 50 ticks at 100 Hz in 200 ms = 250 % of one core
        assert_eq!((t.pid, t.uid, t.name.as_str(), t.package.as_str(), t.rss_kb), (4321, 10123, "com.example.app", "com.example.app", 20_000));
        assert!((t.cpu_percent - 250.0).abs() < 0.01);
        // no processes requested: none read
        assert!(s.snapshot(&prev, &cur, 0).top.is_empty());
        assert!(t0.elapsed() < Duration::from_secs(5));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn gpu_kgsl_devfreq_and_none() {
        let (root, s) = fixture("gpu");
        let _ = fs::remove_dir_all(s.roots.sys.join("devices/platform"));
        assert_eq!(s.gpu(), v1::GpuInfo::default(), "nothing known: empty");
        w(&s.roots.sys, "class/devfreq/soc-qcom-cpubw/cur_freq", "100\n");
        w(&s.roots.sys, "class/devfreq/3d00000.gpu/cur_freq", "500000000\n");
        w(&s.roots.sys, "class/devfreq/3d00000.gpu/max_freq", "900000000\n");
        w(&s.roots.sys, "class/devfreq/3d00000.gpu/load", "12@500000000Hz\n");
        let g = s.gpu();
        assert_eq!((g.source.as_str(), g.freq_mhz, g.max_freq_mhz, g.busy_percent), ("devfreq:3d00000.gpu", 500, 900, 12.0));
        w(&s.roots.sys, "class/kgsl/kgsl-3d0/gpuclk", "680000000\n");
        w(&s.roots.sys, "class/kgsl/kgsl-3d0/max_gpuclk", "903000000\n");
        w(&s.roots.sys, "class/kgsl/kgsl-3d0/gpubusy", "  300  1000\n");
        w(&s.roots.sys, "class/kgsl/kgsl-3d0/gpu_model", "Adreno740v2\n");
        let g = s.gpu();
        assert_eq!((g.name.as_str(), g.source.as_str(), g.freq_mhz, g.max_freq_mhz, g.busy_percent), ("Adreno740v2", "kgsl", 680, 903, 30.0));
        w(&s.roots.sys, "class/kgsl/kgsl-3d0/gpu_busy_percentage", "64 %\n");
        assert_eq!(s.gpu().busy_percent, 64.0, "gpu_busy_percentage preferred over gpubusy");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rates_from_explicit_raws() {
        let (root, s) = fixture("raws");
        let t = Instant::now();
        let a = raw_with(t, "cpu 0 0 0 0 0 0 0 0\n", "", &[("wlan0", 0, 0), ("new0", 0, 0)], &[(1, 100, 1, "a"), (2, 50, 1, "b"), (3, 999, 1, "recycled")]);
        let b = raw_with(t + Duration::from_millis(500), "cpu 50 0 0 50 0 0 0 0\n", "", &[("wlan0", 1_000_000, 500_000), ("late0", 7, 7)], &[(1, 110, 2, "a"), (2, 100, 3, "b"), (3, 5, 1, "recycled"), (4, 10, 1, "born")]);
        let snap = s.snapshot(&a, &b, 5);
        assert_eq!(snap.window_ms, 500);
        assert!((snap.cpu.unwrap().usage_percent - 50.0).abs() < 0.01);
        let rates: Vec<_> = snap.network.iter().map(|n| (n.interface.as_str(), n.rx_bytes_per_s, n.tx_bytes_per_s)).collect();
        assert_eq!(rates, vec![("late0", 0, 0), ("wlan0", 2_000_000, 1_000_000)], "a new interface starts at 0/s");
        let top: Vec<_> = snap.top.iter().map(|p| (p.pid, p.cpu_percent.round() as i32)).collect();
        assert_eq!(top, vec![(2, 100), (1, 20)], "sorted by CPU; recycled and newborn pids skipped");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn stream_produces_count_delimited_snapshots() {
        let (root, s) = fixture("stream");
        let mut st = SampleStream::new(Arc::new(s), 5, 4, 3);
        let started = Instant::now();
        let mut bytes = Vec::new();
        // Small reads exercise partial copies of one snapshot.
        let mut buf = [0u8; 7];
        loop {
            let n = st.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
        }
        let snaps = rhizome_core::perf::decode_snapshots(&bytes).unwrap();
        assert_eq!(snaps.len(), 4);
        assert!(snaps.iter().all(|s| s.window_ms >= 4 && s.cpu.is_some() && s.top.len() <= 3));
        assert!(started.elapsed() >= Duration::from_millis(15), "samples are paced by the interval");
        assert_eq!(st.read(&mut buf).unwrap(), 0, "stays ended");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn stream_stops_at_its_deadline() {
        let (root, s) = fixture("deadline");
        let mut st = SampleStream::new(Arc::new(s), 5, 1000, 0);
        st.deadline = Instant::now();
        let mut buf = vec![0u8; 1 << 16];
        assert_eq!(st.read(&mut buf).unwrap(), 0);
        let _ = fs::remove_dir_all(root);
    }

    /// The real /proc and /sys of the machine running the test (the lead runs it on the
    /// emulator / device as root): sane, non-empty readings and a timely snapshot.
    #[cfg(unix)]
    #[test]
    fn live_system_snapshot() {
        let p = Perf::new(Sampler::default(), trace::Tracer::new(None, 36));
        let t = Instant::now();
        let s = p.snapshot(Some(&v1::PerfSnapshotRequest { window_ms: 200, top_processes: 5 })).unwrap();
        assert!(t.elapsed() < Duration::from_secs(3));
        assert!(s.window_ms >= 200 && s.timestamp_ms > 0);
        let cpu = s.cpu.unwrap();
        assert!(!cpu.cores.is_empty() && cpu.cores.iter().any(|c| c.online));
        assert!((0.0..=100.0).contains(&cpu.usage_percent));
        assert!(s.memory.unwrap().total_kb > 0);
        assert!(s.top.len() <= 5);
        let mut st = SampleStream::new(p.sampler.clone(), 100, 2, 0);
        let mut v = Vec::new();
        st.read_to_end(&mut v).unwrap();
        assert_eq!(rhizome_core::perf::decode_snapshots(&v).unwrap().len(), 2);
    }

    #[test]
    fn requests_are_clamped() {
        let (root, s) = fixture("clamp");
        let p = Perf::new(s, trace::Tracer::new(None, 36));
        let dl = p.stream(Some(&v1::PerfStreamRequest { interval_ms: 1, count: 99_999, top_processes: 999 })).unwrap();
        assert!(dl.live);
        match dl.result {
            v1::response::Result::PerfStream(i) => assert_eq!((i.interval_ms, i.count), (100, 3600)),
            _ => panic!(),
        }
        let dl = p.stream(None).unwrap();
        match dl.result {
            v1::response::Result::PerfStream(i) => assert_eq!((i.interval_ms, i.count), (1000, 60)),
            _ => panic!(),
        }
        let snap = p.snapshot(Some(&v1::PerfSnapshotRequest { window_ms: 1, top_processes: 0 })).unwrap();
        assert!(snap.window_ms >= 50, "minimum window");
        let _ = fs::remove_dir_all(root);
    }
}
