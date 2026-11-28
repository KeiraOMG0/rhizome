//! The sampler: raw counters at one instant ([`Raw`]) and the snapshot between two of them.
//! Every path hangs off [`Roots`] so tests run against fixture trees.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rhizome_protocol::v1;

use super::parse::{self, DiskCounters, ProcStat};
use crate::diag::sysfs::{interface_from, SysfsSource};
use crate::diag::{Ctx, Source, Topic};

/// Where the kernel interfaces live (`/proc`, `/sys`, ...).
#[derive(Debug, Clone)]
pub struct Roots {
    pub proc: PathBuf,
    pub sys: PathBuf,
    pub mountinfo: PathBuf,
    pub packages_list: PathBuf,
}

impl Default for Roots {
    fn default() -> Self {
        Self { proc: "/proc".into(), sys: "/sys".into(), mountinfo: crate::fsops::MOUNTINFO.into(), packages_list: crate::apps::PACKAGES_LIST.into() }
    }
}

/// Per-process counters from /proc/<pid>/stat.
#[derive(Debug, Clone)]
pub struct ProcTimes {
    pub ticks: u64,
    pub rss_pages: u64,
    pub comm: String,
}

/// Counters at one instant; rates come from two of these.
#[derive(Debug, Clone)]
pub struct Raw {
    pub at: Instant,
    pub stat: ProcStat,
    pub disks: BTreeMap<String, DiskCounters>,
    /// Up interfaces: (rx_bytes, tx_bytes).
    pub net: BTreeMap<String, (u64, u64)>,
    /// pid -> times; empty unless processes were sampled.
    pub procs: HashMap<i32, ProcTimes>,
}

pub struct Sampler {
    pub roots: Roots,
    pub clk_tck: u64,
    pub page_kb: u64,
}

impl Default for Sampler {
    fn default() -> Self {
        let p = crate::procs::ProcFs::default();
        Self { roots: Roots::default(), clk_tck: p.clk_tck, page_kb: p.page_kb }
    }
}

fn read(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| String::from_utf8_lossy(&b).trim_end_matches(['\0', '\n']).to_string())
}

fn dir_names(p: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(p).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

static NO_DIAG_REQUEST: v1::DiagRequest = v1::DiagRequest { source: String::new(), filter: String::new() };

impl Sampler {
    #[cfg(test)]
    pub fn with_roots(roots: Roots) -> Self {
        Self { roots, clk_tck: 100, page_kb: 4 }
    }

    fn sysfs(&self) -> SysfsSource {
        let class = self.roots.sys.join("class");
        SysfsSource { mountinfo: self.roots.mountinfo.clone(), thermal: class.join("thermal"), power_supply: class.join("power_supply"), net: class.join("net") }
    }

    /// Reads the counters now. `with_procs`: also every process's CPU time.
    pub fn raw(&self, with_procs: bool) -> Raw {
        let stat = read(&self.roots.proc.join("stat")).map(|t| parse::parse_proc_stat(&t)).unwrap_or_default();
        let disks = read(&self.roots.proc.join("diskstats")).map(|t| parse::parse_diskstats(&t)).unwrap_or_default();
        let net_dir = self.roots.sys.join("class/net");
        let mut net = BTreeMap::new();
        for n in dir_names(&net_dir) {
            let d = net_dir.join(&n);
            let r = |f: &str| read(&d.join(f)).unwrap_or_default();
            let i = interface_from(&n, &r("operstate"), "", "", &r("statistics/rx_bytes"), &r("statistics/tx_bytes"), &r("flags"));
            if i.up {
                net.insert(n, (i.rx_bytes, i.tx_bytes));
            }
        }
        let mut procs = HashMap::new();
        if with_procs {
            for name in dir_names(&self.roots.proc) {
                let Ok(pid) = name.parse::<i32>() else { continue };
                let Some(st) = read(&self.roots.proc.join(&name).join("stat")).and_then(|t| crate::procs::parse_stat(&t)) else { continue };
                procs.insert(pid, ProcTimes { ticks: st.utime + st.stime, rss_pages: st.rss_pages, comm: st.comm });
            }
        }
        Raw { at: Instant::now(), stat, disks, net, procs }
    }

    /// The snapshot between `prev` and `cur` (rates), plus the instantaneous readings taken
    /// now (frequencies, memory, load, GPU, power, thermal).
    pub fn snapshot(&self, prev: &Raw, cur: &Raw, top: u32) -> v1::PerfSnapshot {
        let window = cur.at.saturating_duration_since(prev.at).as_millis().max(1) as u64;
        v1::PerfSnapshot {
            timestamp_ms: now_ms(),
            window_ms: window.min(u64::from(u32::MAX)) as u32,
            cpu: Some(self.cpu(prev, cur)),
            memory: Some(self.memory()),
            gpu: Some(self.gpu()),
            disks: self.disks(prev, cur, window),
            network: net_rates(prev, cur, window),
            power: self.power(),
            thermal: self.thermal(),
            top: if top > 0 { self.top(prev, cur, window, top as usize) } else { vec![] },
        }
    }

    fn cpu(&self, prev: &Raw, cur: &Raw) -> v1::CpuInfo {
        let u = parse::cpu_usage(&prev.stat.total, &cur.stat.total);
        let cpu_dir = self.roots.sys.join("devices/system/cpu");
        // policyN/related_cpus -> cluster N
        let mut cluster: BTreeMap<u32, u32> = BTreeMap::new();
        for p in dir_names(&cpu_dir.join("cpufreq")) {
            let Some(n) = p.strip_prefix("policy").and_then(|n| n.parse::<u32>().ok()) else { continue };
            let d = cpu_dir.join("cpufreq").join(&p);
            let cpus = read(&d.join("related_cpus")).or_else(|| read(&d.join("affected_cpus"))).unwrap_or_default();
            for c in parse::parse_cpu_list(&cpus) {
                cluster.insert(c, n);
            }
        }
        let mut ids = read(&cpu_dir.join("possible")).map(|t| parse::parse_cpu_list(&t)).unwrap_or_default();
        if ids.is_empty() {
            ids = dir_names(&cpu_dir).iter().filter_map(|n| n.strip_prefix("cpu").and_then(|i| i.parse().ok())).collect();
        }
        ids.extend(cur.stat.cores.keys());
        ids.sort_unstable();
        ids.dedup();
        let cores = ids
            .into_iter()
            .map(|id| {
                let d = cpu_dir.join(format!("cpu{id}"));
                let online = match read(&d.join("online")) {
                    Some(v) => v.trim() == "1",
                    None => cur.stat.cores.contains_key(&id),
                };
                let usage = match (prev.stat.cores.get(&id), cur.stat.cores.get(&id)) {
                    (Some(a), Some(b)) if online => parse::cpu_usage(a, b).busy,
                    _ => 0.0,
                };
                let cl = cluster.get(&id).copied().unwrap_or(0);
                let mut f = d.join("cpufreq");
                if !f.exists() {
                    f = cpu_dir.join(format!("cpufreq/policy{cl}"));
                }
                let khz = |name: &str| read(&f.join(name)).and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0);
                v1::CpuCore {
                    id,
                    online,
                    usage_percent: usage,
                    freq_khz: if online { khz("scaling_cur_freq") } else { 0 },
                    min_khz: khz("scaling_min_freq"),
                    max_khz: khz("scaling_max_freq"),
                    governor: read(&f.join("scaling_governor")).unwrap_or_default().trim().to_string(),
                    cluster: cl,
                }
            })
            .collect();
        let (load1, load5, load15, running, total_tasks) = read(&self.roots.proc.join("loadavg")).and_then(|t| parse::parse_loadavg(&t)).unwrap_or_default();
        v1::CpuInfo { usage_percent: u.busy, user_percent: u.user, system_percent: u.system, iowait_percent: u.iowait, irq_percent: u.irq, cores, load1, load5, load15, running, total_tasks }
    }

    fn memory(&self) -> v1::MemoryInfo {
        let m = read(&self.roots.proc.join("meminfo")).map(|t| parse::parse_meminfo(&t)).unwrap_or_default();
        let g = |k: &str| m.get(k).copied().unwrap_or(0);
        let block = self.roots.sys.join("block");
        let zram: u64 = dir_names(&block).iter().filter(|n| n.starts_with("zram")).filter_map(|n| read(&block.join(n).join("mm_stat")).and_then(|t| parse::parse_zram_mm_stat(&t))).sum();
        let (some, full) = read(&self.roots.proc.join("pressure/memory")).map(|t| parse::parse_psi(&t)).unwrap_or((None, None));
        v1::MemoryInfo {
            total_kb: g("MemTotal"),
            available_kb: g("MemAvailable"),
            free_kb: g("MemFree"),
            cached_kb: g("Cached"),
            buffers_kb: g("Buffers"),
            swap_total_kb: g("SwapTotal"),
            swap_free_kb: g("SwapFree"),
            shmem_kb: g("Shmem"),
            slab_kb: g("Slab"),
            zram_used_kb: zram / 1024,
            psi_some_avg10: some.unwrap_or(-1.0),
            psi_full_avg10: full.unwrap_or(-1.0),
        }
    }

    /// Best-effort GPU reading: kgsl (Adreno), then mali, then a GPU-looking devfreq device.
    pub fn gpu(&self) -> v1::GpuInfo {
        let kgsl = self.roots.sys.join("class/kgsl/kgsl-3d0");
        if kgsl.is_dir() {
            let num = |f: &str| read(&kgsl.join(f)).and_then(|v| parse::leading_u64(&v));
            let busy = read(&kgsl.join("gpu_busy_percentage")).and_then(|v| parse::parse_percent(&v)).or_else(|| read(&kgsl.join("gpubusy")).and_then(|v| parse::parse_gpubusy(&v)));
            let freq = num("gpuclk").or_else(|| num("devfreq/cur_freq")).unwrap_or(0);
            let max = num("max_gpuclk").or_else(|| num("devfreq/max_freq")).unwrap_or(0);
            let name = read(&kgsl.join("gpu_model")).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Adreno".into());
            return v1::GpuInfo { name, freq_mhz: parse::freq_to_mhz(freq), max_freq_mhz: parse::freq_to_mhz(max), busy_percent: busy.unwrap_or(0.0), source: "kgsl".into() };
        }
        let platform = self.roots.sys.join("devices/platform");
        for n in dir_names(&platform).into_iter().filter(|n| n.to_ascii_lowercase().contains("mali")) {
            let d = platform.join(&n);
            let devfreq = dir_names(&d.join("devfreq")).into_iter().next().map(|x| d.join("devfreq").join(x));
            let num = |f: &str| read(&d.join(f)).and_then(|v| parse::leading_u64(&v)).or_else(|| devfreq.as_ref().and_then(|df| read(&df.join(f))).and_then(|v| parse::leading_u64(&v)));
            let busy = ["utilization", "gpu_utilization", "utilisation", "load"].iter().find_map(|f| read(&d.join(f)).and_then(|v| parse::parse_percent(&v)));
            let (freq, max) = (num("cur_freq"), num("max_freq"));
            if freq.is_none() && busy.is_none() {
                continue;
            }
            return v1::GpuInfo { name: "Mali".into(), freq_mhz: parse::freq_to_mhz(freq.unwrap_or(0)), max_freq_mhz: parse::freq_to_mhz(max.unwrap_or(0)), busy_percent: busy.unwrap_or(0.0), source: "mali".into() };
        }
        let devfreq = self.roots.sys.join("class/devfreq");
        for n in dir_names(&devfreq) {
            let d = devfreq.join(&n);
            let dev_name = read(&d.join("name")).unwrap_or_default();
            let hay = format!("{n} {dev_name}").to_ascii_lowercase();
            if !["gpu", "mali", "kgsl"].iter().any(|k| hay.contains(k)) {
                continue;
            }
            let num = |f: &str| read(&d.join(f)).and_then(|v| parse::leading_u64(&v)).unwrap_or(0);
            let busy = read(&d.join("load")).or_else(|| read(&d.join("gpu_load"))).and_then(|v| parse::parse_percent(&v)).unwrap_or(0.0);
            return v1::GpuInfo { name: n.clone(), freq_mhz: parse::freq_to_mhz(num("cur_freq")), max_freq_mhz: parse::freq_to_mhz(num("max_freq")), busy_percent: busy, source: format!("devfreq:{n}") };
        }
        v1::GpuInfo::default()
    }

    fn data_device(&self) -> Option<(u32, u32)> {
        let text = read(&self.roots.mountinfo)?;
        let mounts = crate::fsops::parse_mountinfo(&text);
        mounts.iter().rev().find(|m| m.mount_point == "/data").map(|m| m.dev)
    }

    fn disks(&self, prev: &Raw, cur: &Raw, window: u64) -> Vec<v1::DiskRate> {
        let data = self.data_device();
        let block = self.roots.sys.join("class/block");
        cur.disks
            .iter()
            .filter_map(|(name, c)| {
                let p = prev.disks.get(name)?;
                let rd = parse::per_second(p.sectors_read * 512, c.sectors_read * 512, window);
                let wr = parse::per_second(p.sectors_written * 512, c.sectors_written * 512, window);
                let busy = parse::busy_percent(p.io_ticks_ms, c.io_ticks_ms, window);
                let active = rd > 0 || wr > 0 || busy > 0.0;
                let holds_data = data == Some((c.major, c.minor));
                // Partitions double-count their disk; loop/ram devices are noise unless busy.
                if !holds_data && (!active || block.join(name).join("partition").exists()) {
                    return None;
                }
                if parse::is_virtual_disk(name) && !active {
                    return None;
                }
                Some(v1::DiskRate { device: name.clone(), read_bytes_per_s: rd, write_bytes_per_s: wr, busy_percent: busy })
            })
            .collect()
    }

    fn power(&self) -> Option<v1::PowerInfo> {
        let ctx = Ctx { op: "perf.snapshot", topic: Topic::Battery, req: &NO_DIAG_REQUEST, peer_class: "root" };
        match self.sysfs().fetch(&ctx) {
            Ok(v1::response::Result::DiagBattery(b)) => Some(power_from(&b)),
            _ => None,
        }
    }

    fn thermal(&self) -> Vec<v1::ThermalZone> {
        let ctx = Ctx { op: "perf.snapshot", topic: Topic::Thermal, req: &NO_DIAG_REQUEST, peer_class: "root" };
        match self.sysfs().fetch(&ctx) {
            Ok(v1::response::Result::DiagThermal(t)) => t.zones,
            _ => vec![],
        }
    }

    fn top(&self, prev: &Raw, cur: &Raw, window: u64, n: usize) -> Vec<v1::ProcessCpu> {
        let mut busy: Vec<(i32, f32)> = cur
            .procs
            .iter()
            .filter_map(|(pid, c)| {
                let p = prev.procs.get(pid)?;
                // A recycled pid (fewer ticks than before) is skipped for this window.
                let d = c.ticks.checked_sub(p.ticks)?;
                Some((*pid, parse::process_cpu_percent(d, self.clk_tck, window)))
            })
            .collect();
        busy.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        busy.truncate(n);
        let pkgs = if busy.is_empty() { vec![] } else { read(&self.roots.packages_list).map(|t| crate::apps::parse_packages_list(&t)).unwrap_or_default() };
        busy.into_iter()
            .map(|(pid, cpu)| {
                let c = &cur.procs[&pid];
                let dir = self.roots.proc.join(pid.to_string());
                let uid = read(&dir.join("status")).and_then(|s| crate::procs::parse_status_uid(&s)).unwrap_or(0);
                // comm is cut at 15 bytes ("com.google.andr"): prefer argv[0].
                let argv0 = read(&dir.join("cmdline")).and_then(|c| c.split('\0').next().map(str::to_string)).filter(|s| !s.is_empty());
                let package = if uid >= crate::procs::FIRST_APP_UID {
                    match crate::apps::packages_for_uid(&pkgs, uid).as_slice() {
                        [one] => (*one).to_string(),
                        _ => String::new(),
                    }
                } else {
                    String::new()
                };
                v1::ProcessCpu { pid, name: argv0.unwrap_or_else(|| c.comm.clone()), uid, package, cpu_percent: cpu, rss_kb: c.rss_pages * self.page_kb }
            })
            .collect()
    }
}

/// PowerInfo from the (sign-normalised) battery reading: power = V x I, positive = charging.
pub fn power_from(b: &v1::BatteryInfo) -> v1::PowerInfo {
    v1::PowerInfo {
        current_ua: b.current_now_ua,
        voltage_mv: b.voltage_mv,
        power_mw: (f64::from(b.voltage_mv) * f64::from(b.current_now_ua) / 1_000_000.0) as f32,
        level_percent: b.level_percent,
        temperature_decicelsius: b.temperature_decicelsius,
    }
}

fn net_rates(prev: &Raw, cur: &Raw, window: u64) -> Vec<v1::NetRate> {
    cur.net
        .iter()
        .map(|(name, (rx, tx))| {
            let (prx, ptx) = prev.net.get(name).copied().unwrap_or((*rx, *tx));
            v1::NetRate { interface: name.clone(), rx_bytes_per_s: parse::per_second(prx, *rx, window), tx_bytes_per_s: parse::per_second(ptx, *tx, window) }
        })
        .collect()
}

/// For tests: a Raw with explicit counters.
#[cfg(test)]
pub fn raw_with(at: Instant, stat: &str, diskstats: &str, net: &[(&str, u64, u64)], procs: &[(i32, u64, u64, &str)]) -> Raw {
    Raw {
        at,
        stat: parse::parse_proc_stat(stat),
        disks: parse::parse_diskstats(diskstats),
        net: net.iter().map(|(n, r, t)| (n.to_string(), (*r, *t))).collect(),
        procs: procs.iter().map(|(pid, ticks, rss, comm)| (*pid, ProcTimes { ticks: *ticks, rss_pages: *rss, comm: comm.to_string() })).collect(),
    }
}
