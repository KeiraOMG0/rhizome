//! `rhizome perf ...` (M6): one snapshot (default), `watch` (live, perf.stream) and `trace`
//! (Perfetto, perf.trace). See docs/PERFORMANCE.md.

use std::fs::{self, OpenOptions};
use std::io::{BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Args, Subcommand};
use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;
use serde_json::{json, Value};

use crate::{connect, Cli};

#[derive(Args, Debug)]
pub struct PerfArgs {
    #[command(subcommand)]
    pub cmd: Option<PerfCmd>,
    /// Busiest processes to show (0-50).
    #[arg(long, default_value_t = 10, global = true)]
    pub top: u32,
}

#[derive(Subcommand, Debug)]
pub enum PerfCmd {
    /// Live view (perf.stream), redrawn every interval. With --json: one JSON object per line.
    Watch {
        /// Time between samples, e.g. 500ms, 1s, 2s (0.1 s - 60 s).
        #[arg(long, default_value = "1s", value_parser = parse_duration)]
        interval: Duration,
        /// Stop after this many samples (0 = until Ctrl-C).
        #[arg(long, default_value_t = 0)]
        count: u32,
    },
    /// Record a system trace with the device's Perfetto and save it here.
    Trace {
        /// Trace length, e.g. 10s, 30s, 2m (at most 120 s). Also caps a --config's duration_ms.
        #[arg(long, default_value = "10s", value_parser = parse_duration)]
        duration: Duration,
        /// What to record (ignored with --config).
        #[arg(long, value_enum, default_value_t = Preset::Default)]
        preset: Preset,
        /// A Perfetto TraceConfig in text format (.pbtxt) instead of a preset.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Trace buffer in MiB (1-256; default 32).
        #[arg(long)]
        buffer_mb: Option<u32>,
        /// Output file. Default: rhizome-<time>.perfetto-trace in the current directory.
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        /// Overwrite an existing output file.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Preset {
    Default,
    Cpu,
    Memory,
    Power,
}

impl Preset {
    fn name(self) -> &'static str {
        match self {
            Preset::Default => "default",
            Preset::Cpu => "cpu",
            Preset::Memory => "memory",
            Preset::Power => "power",
        }
    }
}

/// `1s`, `500ms`, `2m`, `1.5s`, or a bare number of seconds.
pub fn parse_duration(s: &str) -> Result<Duration, String> {
    let t = s.trim();
    let (num, mult) = if let Some(v) = t.strip_suffix("ms") {
        (v, 0.001)
    } else if let Some(v) = t.strip_suffix('s') {
        (v, 1.0)
    } else if let Some(v) = t.strip_suffix('m') {
        (v, 60.0)
    } else {
        (t, 1.0)
    };
    let v: f64 = num.trim().parse().map_err(|_| format!("`{s}` is not a duration like 500ms, 1s or 2m"))?;
    if !v.is_finite() || v < 0.0 || v * mult > 86_400.0 {
        return Err(format!("`{s}` is out of range"));
    }
    Ok(Duration::from_secs_f64(v * mult))
}

fn ms(d: Duration) -> u32 {
    d.as_millis().min(u128::from(u32::MAX)) as u32
}

// ---------------------------------------------------------------- formatting

fn bytes(b: u64) -> String {
    let f = b as f64;
    if f >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1}G", f / 1024.0 / 1024.0 / 1024.0)
    } else if f >= 1024.0 * 1024.0 {
        format!("{:.1}M", f / 1024.0 / 1024.0)
    } else if f >= 1024.0 {
        format!("{:.0}K", f / 1024.0)
    } else {
        format!("{b}B")
    }
}

fn kb(k: u64) -> String {
    bytes(k.saturating_mul(1024))
}

fn bar(pct: f32, width: usize) -> String {
    let filled = ((pct.clamp(0.0, 100.0) / 100.0) * width as f32).round() as usize;
    format!("[{}{}]", "#".repeat(filled), ".".repeat(width - filled.min(width)))
}

fn ghz(khz: u32) -> String {
    if khz == 0 {
        "   -    ".into()
    } else {
        format!("{:.2} GHz", khz as f64 / 1e6)
    }
}

fn celsius(milli: i32) -> String {
    format!("{:.1}°C", milli as f64 / 1000.0)
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n.saturating_sub(1)).chain(std::iter::once('…')).collect()
    }
}

/// Human summary of one snapshot (CPU, cores, memory, GPU, disks, network, power, hottest
/// zones, top processes).
pub fn render(s: &v1::PerfSnapshot, top: usize) -> String {
    let mut o = String::new();
    let mut line = |l: String| {
        o.push_str(&l);
        o.push('\n');
    };
    let cpu = s.cpu.clone().unwrap_or_default();
    line(format!(
        "CPU      {:5.1}%  user {:.1}  sys {:.1}  iowait {:.1}  irq {:.1}  | load {:.2} {:.2} {:.2}  tasks {}/{}",
        cpu.usage_percent, cpu.user_percent, cpu.system_percent, cpu.iowait_percent, cpu.irq_percent, cpu.load1, cpu.load5, cpu.load15, cpu.running, cpu.total_tasks
    ));
    for c in &cpu.cores {
        if c.online {
            line(format!("  cpu{:<3} {} {:5.1}%  {}  (cluster {}{})", c.id, bar(c.usage_percent, 20), c.usage_percent, ghz(c.freq_khz), c.cluster, if c.governor.is_empty() { String::new() } else { format!(", {}", c.governor) }));
        } else {
            line(format!("  cpu{:<3} offline", c.id));
        }
    }
    if let Some(m) = &s.memory {
        let used = m.total_kb.saturating_sub(m.available_kb);
        let pct = if m.total_kb > 0 { used as f64 * 100.0 / m.total_kb as f64 } else { 0.0 };
        let mut l = format!("Memory   {} / {} used ({pct:.0}%)  available {}  cached {}", kb(used), kb(m.total_kb), kb(m.available_kb), kb(m.cached_kb));
        if m.swap_total_kb > 0 {
            l.push_str(&format!("  swap {} / {}", kb(m.swap_total_kb.saturating_sub(m.swap_free_kb)), kb(m.swap_total_kb)));
        }
        if m.zram_used_kb > 0 {
            l.push_str(&format!("  zram {}", kb(m.zram_used_kb)));
        }
        if m.psi_some_avg10 >= 0.0 {
            l.push_str(&format!("  PSI some {:.2} full {:.2}", m.psi_some_avg10, m.psi_full_avg10.max(0.0)));
        }
        line(l);
    }
    match &s.gpu {
        Some(g) if !g.source.is_empty() => {
            let freq = if g.max_freq_mhz > 0 { format!("{} / {} MHz", g.freq_mhz, g.max_freq_mhz) } else { format!("{} MHz", g.freq_mhz) };
            line(format!("GPU      {:5.1}%  {}  {freq}  ({})", g.busy_percent, g.name, g.source));
        }
        _ => line("GPU      unknown (no kgsl/mali/devfreq GPU files)".into()),
    }
    for d in &s.disks {
        line(format!("Disk     {:<10} read {:>7}/s  write {:>7}/s  busy {:4.1}%", d.device, bytes(d.read_bytes_per_s), bytes(d.write_bytes_per_s), d.busy_percent));
    }
    for n in &s.network {
        line(format!("Net      {:<10} rx {:>7}/s  tx {:>7}/s", n.interface, bytes(n.rx_bytes_per_s), bytes(n.tx_bytes_per_s)));
    }
    if let Some(p) = &s.power {
        let dir = if p.current_ua > 0 {
            "charging"
        } else if p.current_ua < 0 {
            "discharging"
        } else {
            "idle"
        };
        line(format!(
            "Power    {:+.2} W ({dir})  {:.2} V  {:+} mA  battery {}%  {:.1}°C",
            p.power_mw / 1000.0,
            p.voltage_mv as f64 / 1000.0,
            p.current_ua / 1000,
            p.level_percent,
            p.temperature_decicelsius as f64 / 10.0
        ));
    }
    if !s.thermal.is_empty() {
        let mut z: Vec<&v1::ThermalZone> = s.thermal.iter().collect();
        z.sort_by_key(|z| std::cmp::Reverse(z.temperature_millicelsius));
        let hot: Vec<String> = z.iter().take(5).map(|z| format!("{} {}", z.name, celsius(z.temperature_millicelsius))).collect();
        line(format!("Thermal  {}", hot.join(", ")));
    }
    if top > 0 && !s.top.is_empty() {
        line(format!("{:>7} {:>6} {:>7} {:>6}  Process", "PID", "CPU%", "RSS", "UID"));
        for p in s.top.iter().take(top) {
            let name = if p.package.is_empty() || p.name == p.package { p.name.clone() } else { format!("{} ({})", p.name, p.package) };
            line(format!("{:>7} {:>6.1} {:>7} {:>6}  {}", p.pid, p.cpu_percent, kb(p.rss_kb), p.uid, clip(&name, 60)));
        }
    }
    line(format!("(window {} ms)", s.window_ms));
    o
}

/// Machine-readable form of one snapshot (stable field names).
pub fn snapshot_json(s: &v1::PerfSnapshot) -> Value {
    let cpu = s.cpu.clone().unwrap_or_default();
    let m = s.memory.unwrap_or_default();
    let g = s.gpu.clone().unwrap_or_default();
    json!({
        "timestamp_ms": s.timestamp_ms,
        "window_ms": s.window_ms,
        "cpu": {
            "usage_percent": cpu.usage_percent, "user_percent": cpu.user_percent, "system_percent": cpu.system_percent,
            "iowait_percent": cpu.iowait_percent, "irq_percent": cpu.irq_percent,
            "load1": cpu.load1, "load5": cpu.load5, "load15": cpu.load15, "running": cpu.running, "total_tasks": cpu.total_tasks,
            "cores": cpu.cores.iter().map(|c| json!({"id": c.id, "online": c.online, "usage_percent": c.usage_percent, "freq_khz": c.freq_khz, "min_khz": c.min_khz, "max_khz": c.max_khz, "governor": c.governor, "cluster": c.cluster})).collect::<Vec<_>>(),
        },
        "memory": {
            "total_kb": m.total_kb, "available_kb": m.available_kb, "free_kb": m.free_kb, "cached_kb": m.cached_kb, "buffers_kb": m.buffers_kb,
            "swap_total_kb": m.swap_total_kb, "swap_free_kb": m.swap_free_kb, "shmem_kb": m.shmem_kb, "slab_kb": m.slab_kb,
            "zram_used_kb": m.zram_used_kb, "psi_some_avg10": m.psi_some_avg10, "psi_full_avg10": m.psi_full_avg10,
        },
        "gpu": {"name": g.name, "freq_mhz": g.freq_mhz, "max_freq_mhz": g.max_freq_mhz, "busy_percent": g.busy_percent, "source": g.source},
        "disks": s.disks.iter().map(|d| json!({"device": d.device, "read_bytes_per_s": d.read_bytes_per_s, "write_bytes_per_s": d.write_bytes_per_s, "busy_percent": d.busy_percent})).collect::<Vec<_>>(),
        "network": s.network.iter().map(|n| json!({"interface": n.interface, "rx_bytes_per_s": n.rx_bytes_per_s, "tx_bytes_per_s": n.tx_bytes_per_s})).collect::<Vec<_>>(),
        "power": s.power.as_ref().map(|p| json!({"current_ua": p.current_ua, "voltage_mv": p.voltage_mv, "power_mw": p.power_mw, "level_percent": p.level_percent, "temperature_decicelsius": p.temperature_decicelsius})),
        "thermal": s.thermal.iter().map(|z| json!({"name": z.name, "kind": z.kind, "temperature_millicelsius": z.temperature_millicelsius})).collect::<Vec<_>>(),
        "top": s.top.iter().map(|p| json!({"pid": p.pid, "name": p.name, "uid": p.uid, "package": p.package, "cpu_percent": p.cpu_percent, "rss_kb": p.rss_kb})).collect::<Vec<_>>(),
    })
}

/// A friendlier error when the daemon predates M6.
fn older_daemon(e: ApiError) -> ApiError {
    if e.code == ErrorCode::UnsupportedOperation {
        let reason = format!("{}; the daemon on the device is older than this CLI: update the Rhizome module", e.reason);
        return ApiError { reason, ..e };
    }
    e
}

/// Default trace file name: rhizome-<UTC time>.perfetto-trace.
fn default_trace_name() -> PathBuf {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let stamp: String = crate::output::ms_to_datetime(ms).chars().map(|c| if c.is_ascii_digit() { c } else { '-' }).collect();
    PathBuf::from(format!("rhizome-{}.perfetto-trace", stamp.trim_matches('-')))
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".rhizome-part");
    PathBuf::from(s)
}

fn host_err(path: &Path, what: &str, e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, "perf.trace", format!("{what}: {e}")).target(path.display().to_string()).backend("host")
}

// ---------------------------------------------------------------- commands

pub fn run(cli: &Cli, adb: &AdbServer, args: &PerfArgs, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let top = args.top.min(rhizome_core::perf::TOP_MAX);
    // Local checks before touching the device.
    let trace_input = match &args.cmd {
        Some(PerfCmd::Trace { output, force, config, .. }) => {
            let dest = output.clone().unwrap_or_else(default_trace_name);
            if dest.exists() && !force {
                return Err(ApiError::new(ErrorCode::InvalidRequest, "perf.trace", "output file already exists; add --force to overwrite").target(dest.display().to_string()));
            }
            let config = match config {
                Some(p) => fs::read_to_string(p).map_err(|e| host_err(p, "cannot read the config", e))?,
                None => String::new(),
            };
            Some((dest, config))
        }
        _ => None,
    };
    // The connection must outlive one interval / the whole recording.
    let wait = match &args.cmd {
        None => Duration::from_secs(30),
        Some(PerfCmd::Watch { interval, .. }) => *interval + Duration::from_secs(30),
        Some(PerfCmd::Trace { duration, .. }) => *duration + Duration::from_millis(u64::from(rhizome_core::perf::TRACE_GRACE_MS)) + Duration::from_secs(60),
    };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut c = connect(cli, adb, &dev.serial, &["performance"], timeout.max(wait))?;

    match &args.cmd {
        None => {
            let s = c.perf_snapshot(v1::PerfSnapshotRequest { window_ms: 500, top_processes: top }, log).map_err(older_daemon)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&snapshot_json(&s)).unwrap());
            } else {
                print!("{}", render(&s, top as usize));
            }
        }
        Some(PerfCmd::Watch { interval, count }) => {
            let redraw = !cli.json && std::io::stdout().is_terminal();
            let mut left = *count;
            // The daemon sends at most 3600 samples per stream; "until Ctrl-C" chains streams.
            loop {
                let n = if *count == 0 { rhizome_core::perf::COUNT_MAX } else { left.min(rhizome_core::perf::COUNT_MAX) };
                let req = v1::PerfStreamRequest { interval_ms: ms(*interval), count: n, top_processes: top };
                c.perf_stream(
                    req,
                    |s| {
                        if cli.json {
                            println!("{}", snapshot_json(&s));
                        } else {
                            let frame = render(&s, top as usize);
                            if redraw {
                                print!("\x1b[H\x1b[2J{frame}");
                            } else {
                                println!("--- {}\n{frame}", crate::output::ms_to_datetime(s.timestamp_ms));
                            }
                        }
                        let _ = std::io::stdout().flush();
                        Ok(())
                    },
                    log,
                )
                .map_err(older_daemon)?;
                if *count > 0 {
                    left -= n;
                    if left == 0 {
                        break;
                    }
                }
            }
        }
        Some(PerfCmd::Trace { duration, preset, buffer_mb, .. }) => {
            let (dest, config) = trace_input.expect("trace input checked above");
            let req = v1::PerfTraceRequest { duration_ms: ms(*duration), preset: preset.name().into(), config, buffer_kb: buffer_mb.map(|m| m.saturating_mul(1024)).unwrap_or(0) };
            let part = part_path(&dest);
            let file = OpenOptions::new().write(true).create(true).truncate(true).open(&part).map_err(|e| host_err(&part, "cannot create the output file", e))?;
            let mut w = BufWriter::with_capacity(1 << 20, file);
            let progress = !cli.json && std::io::stderr().is_terminal();
            let got = Arc::new(AtomicU64::new(0));
            let done = Arc::new(AtomicBool::new(false));
            let ticker = progress.then(|| {
                let (got, done, total) = (got.clone(), done.clone(), duration.as_secs_f64().min(120.0));
                std::thread::spawn(move || {
                    let t0 = Instant::now();
                    while !done.load(Ordering::SeqCst) {
                        let n = got.load(Ordering::SeqCst);
                        if n == 0 {
                            let t = t0.elapsed().as_secs_f64();
                            if t <= total {
                                eprint!("\r\x1b[Krecording on the device ... {t:.0} / {total:.0} s");
                            } else {
                                eprint!("\r\x1b[Kstopping perfetto ... {t:.0} s");
                            }
                        } else {
                            eprint!("\r\x1b[Kdownloading ... {}", bytes(n));
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    eprint!("\r\x1b[K");
                })
            });
            let started = Instant::now();
            let r = c.perf_trace(
                req,
                |chunk| {
                    w.write_all(chunk).map_err(|e| host_err(&part, "write failed", e))?;
                    got.fetch_add(chunk.len() as u64, Ordering::SeqCst);
                    Ok(())
                },
                log,
            );
            done.store(true, Ordering::SeqCst);
            if let Some(t) = ticker {
                let _ = t.join();
            }
            let finish = || -> Result<(), ApiError> {
                let file = w.into_inner().map_err(|e| host_err(&part, "write failed", e.error()))?;
                file.sync_all().map_err(|e| host_err(&part, "flush failed", e))?;
                drop(file);
                if dest.exists() {
                    fs::remove_file(&dest).map_err(|e| host_err(&dest, "cannot replace the existing file", e))?;
                }
                fs::rename(&part, &dest).map_err(|e| host_err(&dest, "cannot move the trace into place", e))
            };
            let info = match r.map_err(older_daemon).and_then(|i| finish().map(|()| i)) {
                Ok(i) => i,
                Err(e) => {
                    let _ = fs::remove_file(&part);
                    return Err(e);
                }
            };
            if cli.json {
                println!(
                    "{}",
                    json!({"path": dest.display().to_string(), "size": info.size, "duration_ms": info.duration_ms, "preset": info.preset, "perfetto_version": info.perfetto_version, "note": info.note, "seconds": started.elapsed().as_secs_f64(), "open": "https://ui.perfetto.dev"})
                );
            } else {
                let v = if info.perfetto_version.is_empty() { String::new() } else { format!(", {}", info.perfetto_version) };
                println!("Saved {} ({}, {} s, preset {}{v})", dest.display(), bytes(info.size), info.duration_ms / 1000, info.preset);
                println!("Open it at https://ui.perfetto.dev");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1s"), Ok(Duration::from_secs(1)));
        assert_eq!(parse_duration("500ms"), Ok(Duration::from_millis(500)));
        assert_eq!(parse_duration("2m"), Ok(Duration::from_secs(120)));
        assert_eq!(parse_duration("1.5s"), Ok(Duration::from_millis(1500)));
        assert_eq!(parse_duration("10"), Ok(Duration::from_secs(10)));
        for bad in ["", "fast", "-1s", "1h", "1e9"] {
            assert!(parse_duration(bad).is_err(), "{bad}");
        }
    }

    fn sample() -> v1::PerfSnapshot {
        v1::PerfSnapshot {
            timestamp_ms: 1_795_830_000_000,
            window_ms: 500,
            cpu: Some(v1::CpuInfo {
                usage_percent: 43.2,
                user_percent: 30.0,
                cores: vec![
                    v1::CpuCore { id: 0, online: true, usage_percent: 50.0, freq_khz: 1_800_000, governor: "sched_pixel".into(), ..Default::default() },
                    v1::CpuCore { id: 1, online: false, ..Default::default() },
                ],
                load1: 1.5,
                ..Default::default()
            }),
            memory: Some(v1::MemoryInfo { total_kb: 8 << 20, available_kb: 4 << 20, swap_total_kb: 1 << 20, swap_free_kb: 1 << 19, zram_used_kb: 300 << 10, psi_some_avg10: -1.0, psi_full_avg10: -1.0, ..Default::default() }),
            gpu: Some(v1::GpuInfo { name: "Mali".into(), freq_mhz: 848, max_freq_mhz: 890, busy_percent: 37.0, source: "mali".into() }),
            disks: vec![v1::DiskRate { device: "dm-40".into(), read_bytes_per_s: 1 << 20, write_bytes_per_s: 0, busy_percent: 5.0 }],
            network: vec![v1::NetRate { interface: "wlan0".into(), rx_bytes_per_s: 10_240, tx_bytes_per_s: 0 }],
            power: Some(v1::PowerInfo { current_ua: -500_000, voltage_mv: 4000, power_mw: -2000.0, level_percent: 77, temperature_decicelsius: 301 }),
            thermal: (0..7).map(|i| v1::ThermalZone { name: format!("z{i}"), kind: "cpu".into(), temperature_millicelsius: 30_000 + i * 1000 }).collect(),
            top: vec![v1::ProcessCpu { pid: 4321, name: "com.example.app".into(), uid: 10123, package: "com.example.app".into(), cpu_percent: 125.0, rss_kb: 200_000 }],
        }
    }

    #[test]
    fn render_summary() {
        let r = render(&sample(), 10);
        assert!(r.contains("CPU       43.2%"), "{r}");
        assert!(r.contains("cpu0   [##########..........]  50.0%  1.80 GHz  (cluster 0, sched_pixel)"), "{r}");
        assert!(r.contains("cpu1   offline"));
        assert!(r.contains("Memory   4.0G / 8.0G used (50%)") && r.contains("swap 512.0M / 1.0G") && r.contains("zram 300.0M") && !r.contains("PSI"));
        assert!(r.contains("GPU       37.0%  Mali  848 / 890 MHz  (mali)"));
        assert!(r.contains("dm-40") && r.contains("read    1.0M/s"));
        assert!(r.contains("wlan0") && r.contains("rx     10K/s"));
        assert!(r.contains("Power    -2.00 W (discharging)  4.00 V  -500 mA  battery 77%  30.1°C"), "{r}");
        assert!(r.contains("Thermal  z6 36.0°C, z5 35.0°C, z4 34.0°C, z3 33.0°C, z2 32.0°C\n"), "hottest five, hottest first");
        assert!(r.contains("   4321  125.0  195.3M  10123  com.example.app\n"), "{r}");
        assert!(!render(&sample(), 0).contains("Process"));
        let empty = render(&v1::PerfSnapshot::default(), 10);
        assert!(empty.contains("GPU      unknown"));
    }

    #[test]
    fn json_shape() {
        let v = snapshot_json(&sample());
        assert_eq!(v["cpu"]["cores"][0]["freq_khz"], 1_800_000);
        assert_eq!(v["memory"]["zram_used_kb"], 300 << 10);
        assert_eq!(v["gpu"]["source"], "mali");
        assert_eq!(v["power"]["current_ua"], -500_000);
        assert_eq!(v["top"][0]["package"], "com.example.app");
        assert_eq!(v["thermal"].as_array().unwrap().len(), 7);
        assert!(snapshot_json(&v1::PerfSnapshot::default())["power"].is_null());
    }

    #[test]
    fn trace_names_and_older_daemons() {
        let n = default_trace_name();
        let s = n.to_string_lossy();
        assert!(s.starts_with("rhizome-") && s.ends_with(".perfetto-trace") && !s.contains(':') && !s.contains(' '), "{s}");
        let e = older_daemon(ApiError::new(ErrorCode::UnsupportedOperation, "perf.snapshot", "this daemon does not implement the operation"));
        assert!(e.reason.contains("update the Rhizome module"));
        let e = older_daemon(ApiError::new(ErrorCode::PermissionDenied, "perf.snapshot", "x"));
        assert_eq!(e.reason, "x");
    }
}
