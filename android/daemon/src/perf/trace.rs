//! `perf.trace` (M6): system traces recorded by the platform's own Perfetto
//! (`/system/bin/perfetto`, the client of the `traced` service, Android 9+). Rhizome only
//! writes the TraceConfig, runs the binary, and streams the file; it implements no tracing.
//!
//! - Presets (`default`, `cpu`, `memory`, `power`) are generated as text-format TraceConfigs.
//! - A custom config (`PerfTraceRequest.config`) is checked before it runs: only a fixed set
//!   of top-level fields and of data sources (scheduling, frequency, counters, power, GPU) is
//!   accepted, the buffers must fit the 256 MiB limit, and every top-level `duration_ms` is
//!   replaced by one the daemon chose (`min(config's, request cap)`). Data sources that capture
//!   content (logcat, input events, network packets, heap dumps, perf call stacks) are refused:
//!   `performance` is not a dangerous capability.
//! - perfetto runs as `perfetto --txt -c - -o <file>` with the config on stdin. The output
//!   lives in `<state>/tmp` (mode 0700, daemon-owned) when the daemon has a state directory;
//!   if perfetto cannot create the file there (fails within seconds, file missing), the
//!   recording is retried once in `/data/misc/perfetto-traces`, the directory platform policy
//!   always lets perfetto write. It is killed if it runs [`TRACE_GRACE_MS`] past the duration.
//! - The file is opened and unlinked before streaming starts, so it disappears however the
//!   stream ends (done, error, client gone). One trace at a time per daemon.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rhizome_core::perf::{self as limits, BUFFER_MAX_KB, TRACE_GRACE_MS};
use rhizome_core::stream::Download;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;

const OP: &str = "perf.trace";
const BACKEND: &str = "perfetto";
pub const PERFETTO: &str = "/system/bin/perfetto";
pub const PLATFORM_TRACE_DIR: &str = "/data/misc/perfetto-traces";
pub const NOTE: &str = "open it at https://ui.perfetto.dev";
/// Longest custom config accepted.
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;

/// Top-level TraceConfig fields a custom config may set. Everything else (triggers, deferred
/// or delayed starts, output_path, incident/report uploads, ...) is refused because it would
/// change when the trace stops or where its data goes.
pub const ALLOWED_TOP_LEVEL: &[&str] = &[
    "buffers",
    "data_sources",
    "duration_ms",
    "builtin_data_sources",
    "write_into_file",
    "file_write_period_ms",
    "max_file_size_bytes",
    "flush_period_ms",
    "flush_timeout_ms",
    "data_source_stop_timeout_ms",
    "incremental_state_config",
    "unique_session_name",
    "compression_type",
    "enable_extra_guardrails",
    "lockdown_mode",
    "prefer_suspend_clock_for_duration",
    "trace_filter",
    "statsd_logging",
    "notify_traceur",
    "allow_user_build_tracing",
    "bugreport_score",
];

/// Data sources a custom config may use: scheduling, frequencies, counters, power, GPU.
pub const ALLOWED_DATA_SOURCES: &[&str] = &[
    "linux.ftrace",
    "linux.process_stats",
    "linux.sys_stats",
    "linux.system_info",
    "android.power",
    "android.gpu.memory",
    "android.surfaceflinger.frametimeline",
    "gpu.counters",
    "gpu.renderstages",
];

// ---------------------------------------------------------------- presets

fn ftrace(events: &[&str], compact: bool) -> String {
    let mut s = String::from("data_sources {\n  config {\n    name: \"linux.ftrace\"\n    ftrace_config {\n");
    for e in events {
        s.push_str(&format!("      ftrace_events: \"{e}\"\n"));
    }
    if compact {
        s.push_str("      compact_sched { enabled: true }\n");
    }
    s.push_str("    }\n  }\n}\n");
    s
}

const PROCESS_STATS: &str = "data_sources {\n  config {\n    name: \"linux.process_stats\"\n    process_stats_config {\n      scan_all_processes_on_start: true\n      proc_stats_poll_ms: 1000\n    }\n  }\n}\n";

fn sys_stats(cpu: bool, mem: bool) -> String {
    let mut s = String::from("data_sources {\n  config {\n    name: \"linux.sys_stats\"\n    sys_stats_config {\n");
    if mem {
        s.push_str("      meminfo_period_ms: 1000\n      vmstat_period_ms: 1000\n");
    }
    if cpu {
        s.push_str("      stat_period_ms: 1000\n      stat_counters: STAT_CPU_TIMES\n      stat_counters: STAT_FORK_COUNT\n");
    }
    s.push_str("    }\n  }\n}\n");
    s
}

const SCHED: &[&str] = &["sched/sched_switch", "sched/sched_wakeup", "sched/sched_wakeup_new", "sched/sched_process_exit", "sched/sched_process_free", "task/task_newtask", "task/task_rename"];
const FREQ: &[&str] = &["power/cpu_frequency", "power/cpu_idle", "power/suspend_resume"];

/// Text-format TraceConfig of a preset. `compact_sched` (smaller sched data) needs the
/// Perfetto of Android 11+ (`api` >= 30); older text parsers reject the unknown field.
pub fn preset_config(preset: &str, duration_ms: u32, buffer_kb: u32, api: u32) -> String {
    let compact = api >= 30;
    let mut s = format!("buffers {{\n  size_kb: {buffer_kb}\n  fill_policy: RING_BUFFER\n}}\n");
    match preset {
        "cpu" => {
            let mut ev: Vec<&str> = SCHED.to_vec();
            ev.extend(["sched/sched_waking", "sched/sched_blocked_reason"]);
            ev.extend(FREQ);
            ev.extend(["irq/irq_handler_entry", "irq/irq_handler_exit"]);
            s.push_str(&ftrace(&ev, compact));
            s.push_str(PROCESS_STATS);
            s.push_str(&sys_stats(true, false));
        }
        "memory" => {
            s.push_str(&ftrace(&["kmem/rss_stat", "mm_event/mm_event_record", "lowmemorykiller/lowmemory_kill", "oom/oom_score_adj_update", "oom/mark_victim", "task/task_newtask", "task/task_rename", "sched/sched_process_exit"], false));
            s.push_str(PROCESS_STATS);
            s.push_str(&sys_stats(false, true));
        }
        "power" => {
            let mut ev: Vec<&str> = FREQ.to_vec();
            ev.extend(["power/gpu_frequency", "power/clock_set_rate", "sched/sched_switch"]);
            s.push_str(&ftrace(&ev, compact));
            s.push_str(
                "data_sources {\n  config {\n    name: \"android.power\"\n    android_power_config {\n      battery_poll_ms: 1000\n      battery_counters: BATTERY_COUNTER_CAPACITY_PERCENT\n      battery_counters: BATTERY_COUNTER_CHARGE\n      battery_counters: BATTERY_COUNTER_CURRENT\n      collect_power_rails: true\n    }\n  }\n}\n",
            );
            s.push_str(PROCESS_STATS);
        }
        _ => {
            let mut ev: Vec<&str> = SCHED.to_vec();
            ev.extend(FREQ);
            s.push_str(&ftrace(&ev, compact));
            s.push_str(PROCESS_STATS);
            s.push_str(&sys_stats(false, true));
        }
    }
    s.push_str(&format!("duration_ms: {duration_ms}\n"));
    s
}

// ---------------------------------------------------------------- custom configs

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Colon,
    Open,
    Close,
    ListOpen,
    ListClose,
    Sep,
}

/// Tokenizes protobuf text format: words, quoted strings, `:` `{` `}` `<` `>` `[` `]` `,`
/// `;`, `#` comments. Returns (token, byte span).
fn tokenize(text: &str) -> Result<Vec<(Tok, usize, usize)>, String> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b':' => {
                out.push((Tok::Colon, i, i + 1));
                i += 1;
            }
            b'{' | b'<' => {
                out.push((Tok::Open, i, i + 1));
                i += 1;
            }
            b'}' | b'>' => {
                out.push((Tok::Close, i, i + 1));
                i += 1;
            }
            b'[' => {
                out.push((Tok::ListOpen, i, i + 1));
                i += 1;
            }
            b']' => {
                out.push((Tok::ListClose, i, i + 1));
                i += 1;
            }
            b',' | b';' => {
                out.push((Tok::Sep, i, i + 1));
                i += 1;
            }
            b'"' | b'\'' => {
                let start = i;
                i += 1;
                let mut v = Vec::new();
                loop {
                    let Some(&ch) = b.get(i) else { return Err("unterminated string".into()) };
                    if ch == c {
                        i += 1;
                        break;
                    }
                    if ch == b'\\' {
                        let Some(&n) = b.get(i + 1) else { return Err("unterminated string".into()) };
                        v.push(n);
                        i += 2;
                        continue;
                    }
                    if ch == b'\n' {
                        return Err("newline inside a string".into());
                    }
                    v.push(ch);
                    i += 1;
                }
                out.push((Tok::Str(String::from_utf8_lossy(&v).into_owned()), start, i));
            }
            c if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-' | b'+') => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'.' | b'-' | b'+')) {
                    i += 1;
                }
                out.push((Tok::Word(text[start..i].to_string()), start, i));
            }
            other => return Err(format!("unexpected character `{}` at byte {i}", other as char)),
        }
    }
    Ok(out)
}

/// One scalar field occurrence: its message path, name, value and byte span.
#[derive(Debug)]
struct Field {
    path: Vec<String>,
    name: String,
    value: Tok,
    span: (usize, usize),
}

/// Walks the token stream: scalar fields with their paths, plus every message field name
/// opened at the top level.
fn fields(toks: &[(Tok, usize, usize)]) -> Result<(Vec<Field>, Vec<String>), String> {
    let mut path: Vec<String> = Vec::new();
    let mut scalars = Vec::new();
    let mut top_messages = Vec::new();
    let mut i = 0;
    let at = |i: usize| toks.get(i).map(|t| &t.0);
    while i < toks.len() {
        match &toks[i].0 {
            Tok::Close => {
                if path.pop().is_none() {
                    return Err("unbalanced closing brace".into());
                }
                i += 1;
            }
            Tok::Sep => i += 1,
            Tok::Word(name) => {
                let name = name.clone();
                let start = toks[i].1;
                i += 1;
                if at(i) == Some(&Tok::Colon) {
                    i += 1;
                }
                match at(i) {
                    Some(Tok::Open) => {
                        if path.is_empty() {
                            top_messages.push(name.clone());
                        }
                        path.push(name);
                        i += 1;
                    }
                    Some(Tok::ListOpen) => {
                        // `field: [v1, v2]` (scalars) or `field: [{...}, {...}]` (messages).
                        i += 1;
                        loop {
                            match at(i) {
                                Some(Tok::ListClose) => {
                                    i += 1;
                                    break;
                                }
                                Some(Tok::Sep) => i += 1,
                                Some(Tok::Word(_)) | Some(Tok::Str(_)) => {
                                    scalars.push(Field { path: path.clone(), name: name.clone(), value: toks[i].0.clone(), span: (start, toks[i].2) });
                                    i += 1;
                                }
                                Some(Tok::Open) => return Err(format!("lists of messages (`{name}: [{{...}}]`) are not supported; repeat the field instead")),
                                _ => return Err(format!("malformed list for `{name}`")),
                            }
                        }
                    }
                    Some(v @ (Tok::Word(_) | Tok::Str(_))) => {
                        let mut value = v.clone();
                        let mut end = toks[i].2;
                        i += 1;
                        // Adjacent string literals concatenate.
                        while let (Tok::Str(acc), Some(Tok::Str(more))) = (&mut value, at(i)) {
                            acc.push_str(more);
                            end = toks[i].2;
                            i += 1;
                        }
                        scalars.push(Field { path: path.clone(), name, value, span: (start, end) });
                    }
                    _ => return Err(format!("field `{name}` has no value")),
                }
            }
            _ => return Err(format!("unexpected token at byte {}", toks[i].1)),
        }
    }
    if !path.is_empty() {
        return Err("unbalanced opening brace".into());
    }
    Ok((scalars, top_messages))
}

/// A custom config checked and rewritten: the text to run and its effective duration.
#[derive(Debug, PartialEq)]
pub struct Prepared {
    pub text: String,
    pub duration_ms: u32,
}

/// Checks a custom text-format TraceConfig and caps its duration at `cap_ms` (see the module
/// docs). `Err` is the reason it is refused.
pub fn prepare_custom(config: &str, cap_ms: u32) -> Result<Prepared, String> {
    if config.len() > MAX_CONFIG_BYTES {
        return Err(format!("config is larger than {MAX_CONFIG_BYTES} bytes"));
    }
    let toks = tokenize(config)?;
    let (scalars, top_messages) = fields(&toks)?;
    for name in top_messages.iter().chain(scalars.iter().filter(|f| f.path.is_empty()).map(|f| &f.name)) {
        if !ALLOWED_TOP_LEVEL.contains(&name.as_str()) {
            return Err(format!("top-level field `{name}` is not allowed (allowed: {})", ALLOWED_TOP_LEVEL.join(", ")));
        }
    }
    let mut sources = 0;
    let mut buffers_kb: u64 = 0;
    let mut config_duration: Option<u32> = None;
    let mut cut: Vec<(usize, usize)> = Vec::new();
    for f in &scalars {
        let p: Vec<&str> = f.path.iter().map(String::as_str).collect();
        match (p.as_slice(), f.name.as_str(), &f.value) {
            (["data_sources", "config"], "name", Tok::Str(n)) => {
                if !ALLOWED_DATA_SOURCES.contains(&n.as_str()) {
                    return Err(format!("data source `{n}` is not allowed (allowed: {})", ALLOWED_DATA_SOURCES.join(", ")));
                }
                sources += 1;
            }
            (["buffers"], "size_kb", Tok::Word(v)) => buffers_kb += v.parse::<u64>().map_err(|_| format!("bad buffers.size_kb `{v}`"))?,
            ([], "duration_ms", Tok::Word(v)) => {
                config_duration = Some(v.parse().map_err(|_| format!("bad duration_ms `{v}`"))?);
                cut.push(f.span);
            }
            ([], "duration_ms", _) => return Err("duration_ms must be a number".into()),
            _ => {}
        }
    }
    if sources == 0 {
        return Err("config has no data source (data_sources { config { name: \"...\" } })".into());
    }
    if buffers_kb > u64::from(BUFFER_MAX_KB) {
        return Err(format!("buffers total {buffers_kb} KiB; at most {BUFFER_MAX_KB} KiB"));
    }
    let duration_ms = match config_duration {
        Some(d) if d > 0 => d.min(cap_ms),
        _ => cap_ms,
    };
    let mut text = String::with_capacity(config.len() + 32);
    let mut pos = 0;
    for (a, b) in cut {
        text.push_str(&config[pos..a]);
        pos = b;
    }
    text.push_str(&config[pos..]);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("duration_ms: {duration_ms}\n"));
    Ok(Prepared { text, duration_ms })
}

// ---------------------------------------------------------------- recording

/// What to record, after validation.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub config: String,
    pub duration_ms: u32,
    /// Preset name, or "custom".
    pub preset: String,
}

/// Validates and clamps a request into a [`Plan`].
pub fn plan(req: &v1::PerfTraceRequest, api: u32) -> Result<Plan, ApiError> {
    let cap = limits::trace_duration_ms(req.duration_ms);
    let bad = |why: String| ApiError::new(ErrorCode::InvalidRequest, OP, why).backend(BACKEND);
    if !req.config.trim().is_empty() {
        let p = prepare_custom(&req.config, cap).map_err(|e| bad(format!("custom config refused: {e}")))?;
        return Ok(Plan { config: p.text, duration_ms: p.duration_ms, preset: "custom".into() });
    }
    let preset = limits::preset(&req.preset).map_err(bad)?;
    Ok(Plan { config: preset_config(preset, cap, limits::buffer_kb(req.buffer_kb), api), duration_ms: cap, preset: preset.into() })
}

/// Records traces with the platform perfetto, one at a time.
pub struct Tracer {
    pub perfetto: PathBuf,
    /// `<state>/tmp`, when the daemon has a state directory.
    pub state_tmp: Option<PathBuf>,
    pub fallback_dir: PathBuf,
    /// Android API level (for preset features).
    pub api: u32,
    busy: Arc<AtomicBool>,
}

impl Tracer {
    pub fn new(state_tmp: Option<PathBuf>, api: u32) -> Self {
        Self { perfetto: PERFETTO.into(), state_tmp, fallback_dir: PLATFORM_TRACE_DIR.into(), api, busy: Arc::default() }
    }

    /// Records per `req` (blocking for its duration) and returns the file as a download.
    pub fn record(&self, req: &v1::PerfTraceRequest) -> Result<Download<'static>, ApiError> {
        let plan = plan(req, self.api)?;
        if !self.perfetto.is_file() {
            return Err(ApiError::new(ErrorCode::CapabilityUnavailable, OP, format!("{} not found: this Android build has no Perfetto", self.perfetto.display())).backend(BACKEND));
        }
        let guard = Busy::acquire(&self.busy).ok_or_else(|| {
            ApiError::new(ErrorCode::DaemonUnavailable, OP, "another trace is being recorded (one at a time); retry when it finishes").backend(BACKEND)
        })?;
        let version = self.version();
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(d) = &self.state_tmp {
            if prepare_dir(d).is_ok() {
                dirs.push(d.clone());
            }
        }
        dirs.push(self.fallback_dir.clone());
        let mut last_err = None;
        for (i, dir) in dirs.iter().enumerate() {
            let path = dir.join(format!("trace-{}.pftrace", rhizome_core::request_id::new_request_id()));
            let _cleanup = Remove(path.clone());
            match self.run(&plan, &path) {
                Ok(()) => {
                    let (file, size) = open_and_unlink(&path)?;
                    let info = v1::PerfTraceInfo { size, duration_ms: plan.duration_ms, preset: plan.preset.clone(), perfetto_version: version, note: NOTE.into() };
                    return Ok(Download::new(v1::response::Result::PerfTrace(info), Box::new(TraceReader { file: file.take(size), _busy: guard })));
                }
                // Could not create the output file here: try the next directory.
                Err(Failure::NoOutput(e)) if i + 1 < dirs.len() => last_err = Some(e),
                Err(Failure::NoOutput(e)) | Err(Failure::Other(e)) => return Err(e),
            }
        }
        Err(last_err.unwrap_or_else(|| ApiError::new(ErrorCode::Internal, OP, "no directory to record into").backend(BACKEND)))
    }

    fn version(&self) -> String {
        let out = Command::new(&self.perfetto).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output();
        out.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).lines().next().map(|l| l.trim().to_string())).unwrap_or_default()
    }

    fn run(&self, plan: &Plan, out: &Path) -> Result<(), Failure> {
        let err = |code: ErrorCode, why: String| ApiError::new(code, OP, why).backend(BACKEND);
        let started = Instant::now();
        let mut child = Command::new(&self.perfetto)
            .args(["--txt", "-c", "-", "-o"])
            .arg(out)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Failure::Other(err(ErrorCode::Internal, format!("cannot start {}: {e}", self.perfetto.display()))))?;
        if let Some(mut stdin) = child.stdin.take() {
            // perfetto reads the whole config before it starts; a failure shows in its exit.
            let _ = stdin.write_all(plan.config.as_bytes());
        }
        let stderr = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(mut e) = stderr {
                let _ = e.read_to_end(&mut s);
            }
            tail(&String::from_utf8_lossy(&s), 600)
        });
        let deadline = Duration::from_millis(u64::from(plan.duration_ms) + u64::from(TRACE_GRACE_MS));
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if started.elapsed() > deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(Failure::Other(err(ErrorCode::Internal, format!("waiting for perfetto failed: {e}")))),
            }
        };
        let log = reader.join().unwrap_or_default();
        let Some(status) = status else {
            return Err(Failure::Other(err(ErrorCode::Timeout, format!("perfetto ran {} ms past the trace duration and was killed; {log}", TRACE_GRACE_MS))));
        };
        let produced = fs::symlink_metadata(out).map(|m| m.is_file() && m.len() > 0).unwrap_or(false);
        if status.success() && produced {
            return Ok(());
        }
        let why = format!("perfetto failed ({status}): {}", if log.is_empty() { "no output" } else { &log });
        if !produced && started.elapsed() < Duration::from_secs(5) && !status.success() {
            return Err(Failure::NoOutput(err(ErrorCode::Internal, why)));
        }
        Err(Failure::Other(err(ErrorCode::Internal, why)))
    }
}

enum Failure {
    /// perfetto failed at once without producing the file (e.g. the directory is denied).
    NoOutput(ApiError),
    Other(ApiError),
}

/// Last `n` bytes of `s` (on a char boundary), single line.
fn tail(s: &str, n: usize) -> String {
    let t = s.trim();
    let mut start = t.len().saturating_sub(n);
    while !t.is_char_boundary(start) {
        start += 1;
    }
    t[start..].replace('\n', " | ")
}

fn prepare_dir(d: &Path) -> io::Result<()> {
    fs::create_dir_all(d)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(d, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Opens the finished trace (never through a symlink) and unlinks it, so it is gone whatever
/// happens to the stream. Returns the open file and its size.
fn open_and_unlink(path: &Path) -> Result<(File, u64), ApiError> {
    let err = |why: String| ApiError::new(ErrorCode::Internal, OP, why).target(path.display().to_string()).backend(BACKEND);
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let f = o.open(path).map_err(|e| err(format!("cannot open the trace: {e}")))?;
    let m = f.metadata().map_err(|e| err(format!("cannot stat the trace: {e}")))?;
    if !m.is_file() {
        return Err(err("trace output is not a regular file".into()));
    }
    let _ = fs::remove_file(path);
    Ok((f, m.len()))
}

/// Deletes a path when dropped (the trace file on every exit path).
struct Remove(PathBuf);
impl Drop for Remove {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Holds the one-trace-at-a-time flag until dropped.
struct Busy(Arc<AtomicBool>);
impl Busy {
    fn acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| Busy(flag.clone()))
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Streams the (already unlinked) trace; releases the busy flag when the stream is dropped.
struct TraceReader {
    file: io::Take<File>,
    _busy: Busy,
}
impl Read for TraceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_sources(cfg: &str) -> Vec<String> {
        let (f, _) = fields(&tokenize(cfg).unwrap()).unwrap();
        f.into_iter()
            .filter(|f| f.path == ["data_sources", "config"] && f.name == "name")
            .map(|f| match f.value {
                Tok::Str(s) => s,
                _ => panic!(),
            })
            .collect()
    }

    #[test]
    fn presets_are_valid_and_capped() {
        for p in limits::PRESETS {
            let c = preset_config(p, 10_000, 32_768, 36);
            assert!(c.contains("size_kb: 32768"), "{p}");
            assert!(c.ends_with("duration_ms: 10000\n"), "{p}");
            // Every preset passes the custom-config checks itself (allowed sources/fields only).
            let prepared = prepare_custom(&c, 10_000).unwrap_or_else(|e| panic!("{p}: {e}"));
            assert_eq!(prepared.duration_ms, 10_000);
            assert_eq!(prepared.text.matches("duration_ms").count(), 1, "{p}");
        }
        let d = preset_config("default", 5000, 1024, 36);
        assert_eq!(data_sources(&d), vec!["linux.ftrace", "linux.process_stats", "linux.sys_stats"]);
        for ev in ["sched/sched_switch", "sched/sched_wakeup", "power/cpu_frequency", "power/cpu_idle", "meminfo_period_ms", "vmstat_period_ms", "compact_sched"] {
            assert!(d.contains(ev), "default lacks {ev}");
        }
        assert!(!preset_config("default", 5000, 1024, 29).contains("compact_sched"), "Android 10 perfetto does not know compact_sched");
        let c = preset_config("cpu", 5000, 1024, 36);
        assert!(c.contains("STAT_CPU_TIMES") && c.contains("sched_waking"));
        let m = preset_config("memory", 5000, 1024, 36);
        assert!(m.contains("kmem/rss_stat") && m.contains("meminfo_period_ms") && !m.contains("heapprofd"));
        let p = preset_config("power", 5000, 1024, 36);
        assert_eq!(data_sources(&p), vec!["linux.ftrace", "android.power", "linux.process_stats"]);
        assert!(p.contains("BATTERY_COUNTER_CURRENT") && p.contains("collect_power_rails: true"));
    }

    #[test]
    fn plan_clamps_and_validates() {
        let p = plan(&v1::PerfTraceRequest::default(), 36).unwrap();
        assert_eq!((p.duration_ms, p.preset.as_str()), (10_000, "default"));
        assert!(p.config.contains("size_kb: 32768"));
        let p = plan(&v1::PerfTraceRequest { duration_ms: 999_999, buffer_kb: 1 << 30, preset: "cpu".into(), ..Default::default() }, 36).unwrap();
        assert_eq!(p.duration_ms, 120_000);
        assert!(p.config.contains("size_kb: 262144") && p.config.contains("duration_ms: 120000"));
        let e = plan(&v1::PerfTraceRequest { preset: "all".into(), ..Default::default() }, 36).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidRequest);
        // a custom config wins over the preset
        let cfg = "buffers { size_kb: 4096 }\ndata_sources { config { name: \"linux.sys_stats\" } }\nduration_ms: 60000\n";
        let p = plan(&v1::PerfTraceRequest { preset: "nonsense".into(), config: cfg.into(), duration_ms: 20_000, ..Default::default() }, 36).unwrap();
        assert_eq!((p.duration_ms, p.preset.as_str()), (20_000, "custom"));
    }

    #[test]
    fn custom_duration_is_capped_or_injected() {
        let base = "buffers {\n  size_kb: 8192\n}\ndata_sources {\n  config {\n    name: \"linux.ftrace\"\n    ftrace_config { ftrace_events: \"sched/sched_switch\" }\n  }\n}\n";
        // none: injected
        let p = prepare_custom(base, 10_000).unwrap();
        assert_eq!(p.duration_ms, 10_000);
        assert!(p.text.ends_with("duration_ms: 10000\n"));
        // larger: capped (and the original removed, also when given twice)
        let p = prepare_custom(&format!("duration_ms: 3600000\n{base}duration_ms:999999 # again\n"), 10_000).unwrap();
        assert_eq!(p.duration_ms, 10_000);
        assert_eq!(p.text.matches("duration_ms").count(), 1);
        assert!(!p.text.contains("3600000") && !p.text.contains("999999"));
        assert!(p.text.contains("# again"), "comments are kept");
        // smaller: kept
        let p = prepare_custom(&format!("{base}duration_ms: 3000"), 10_000).unwrap();
        assert_eq!(p.duration_ms, 3000);
        // a nested duration_ms-like field is not touched
        let nested = format!("{base}data_sources {{ config {{ name: \"android.power\" android_power_config {{ battery_poll_ms: 500 }} }} }}\n");
        assert_eq!(prepare_custom(&nested, 10_000).unwrap().duration_ms, 10_000);
        // angle brackets and list syntax
        let alt = "buffers < size_kb: 1024 >\ndata_sources < config < name: 'linux.ftrace' ftrace_config < ftrace_events: [\"sched/sched_switch\", \"power/cpu_idle\"] > > >\nduration_ms: 2000;\n";
        assert_eq!(prepare_custom(alt, 10_000).unwrap().duration_ms, 2000);
    }

    #[test]
    fn custom_configs_are_restricted() {
        let ds = |n: &str| format!("buffers {{ size_kb: 1024 }}\ndata_sources {{ config {{ name: \"{n}\" }} }}\n");
        for bad in ["android.log", "android.heapprofd", "android.java_hprof", "linux.perf", "android.input.inputevent", "android.network_packets", "android.packages_list"] {
            let e = prepare_custom(&ds(bad), 10_000).unwrap_err();
            assert!(e.contains("not allowed"), "{bad}: {e}");
        }
        for good in ALLOWED_DATA_SOURCES {
            assert!(prepare_custom(&ds(good), 10_000).is_ok(), "{good}");
        }
        let with = |extra: &str| format!("{}{extra}\n", ds("linux.ftrace"));
        for bad in ["trigger_config { trigger_mode: STOP_TRACING trigger_timeout_ms: 600000 }", "output_path: \"/data/local/tmp/x\"", "deferred_start: true", "cmd_trace_start_delay { min_delay_ms: 1000 }", "incident_report_config { destination_package: \"x\" }"] {
            assert!(prepare_custom(&with(bad), 10_000).unwrap_err().contains("not allowed"), "{bad}");
        }
        assert!(prepare_custom(&with("buffers { size_kb: 300000 }"), 10_000).unwrap_err().contains("at most"));
        assert!(prepare_custom("buffers { size_kb: 1024 }", 10_000).unwrap_err().contains("no data source"));
        assert!(prepare_custom(&with("duration_ms: \"10\""), 10_000).is_err());
        assert!(prepare_custom(&with("duration_ms: 1e9"), 10_000).is_err());
        for broken in ["data_sources { config { name: \"linux.ftrace\" }", "}", "name: \"unterminated", "buffers { size_kb }", "a: @"] {
            assert!(prepare_custom(broken, 10_000).is_err(), "{broken}");
        }
        assert!(prepare_custom(&"#".repeat(MAX_CONFIG_BYTES + 1), 10_000).is_err());
        // a data source name hidden in a string elsewhere does not count, nor does a comment
        let sneaky = "# data_sources { config { name: \"linux.ftrace\" } }\nbuffers { size_kb: 1024 }\n";
        assert!(prepare_custom(sneaky, 10_000).unwrap_err().contains("no data source"));
    }

    #[test]
    fn busy_flag_is_exclusive_and_released() {
        let flag = Arc::new(AtomicBool::new(false));
        let a = Busy::acquire(&flag).unwrap();
        assert!(Busy::acquire(&flag).is_none());
        drop(a);
        assert!(Busy::acquire(&flag).is_some());
    }

    #[test]
    fn missing_perfetto_is_capability_unavailable() {
        let mut t = Tracer::new(None, 36);
        t.perfetto = std::env::temp_dir().join("rhizome-no-such-perfetto");
        let e = t.record(&v1::PerfTraceRequest::default()).err().unwrap();
        assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
        // validation comes first
        let e = t.record(&v1::PerfTraceRequest { preset: "x".into(), ..Default::default() }).err().unwrap();
        assert_eq!(e.code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn unlinked_file_still_streams() {
        let dir = std::env::temp_dir().join(format!("rhizome-trace-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.pftrace");
        fs::write(&p, b"0123456789").unwrap();
        let (f, size) = open_and_unlink(&p).unwrap();
        assert_eq!(size, 10);
        #[cfg(unix)]
        assert!(!p.exists(), "unlinked before streaming");
        let mut r = TraceReader { file: f.take(size), _busy: Busy::acquire(&Arc::default()).unwrap() };
        let mut v = Vec::new();
        r.read_to_end(&mut v).unwrap();
        assert_eq!(v, b"0123456789");
        drop(r);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_is_bounded() {
        assert_eq!(tail("a\nb\n", 100), "a | b");
        assert_eq!(tail(&"é".repeat(400), 11).chars().count(), 5);
    }

    /// Runs a fake `perfetto` (a shell script) end to end: config on stdin, output file,
    /// streaming, deletion, and the overrun kill. Unix only (the lead runs it on the emulator).
    #[cfg(unix)]
    #[test]
    fn fake_perfetto_end_to_end() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rhizome-fakeperfetto-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("perfetto");
        // --version prints a line; otherwise copy stdin (the config) to the -o file.
        fs::write(&bin, "#!/system/bin/sh\n[ \"$1\" = --version ] && { echo 'Perfetto v99.0 (fake)'; exit 0; }\nout=\"$5\"\ncat > \"$out\"\n").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        if !Path::new("/system/bin/sh").exists() {
            fs::write(&bin, fs::read_to_string(&bin).unwrap().replace("/system/bin/sh", "/bin/sh")).unwrap();
        }
        let mut t = Tracer::new(Some(dir.join("tmp")), 36);
        t.perfetto = bin.clone();
        let dl = t.record(&v1::PerfTraceRequest { duration_ms: 1000, ..Default::default() }).unwrap();
        let info = match dl.result {
            v1::response::Result::PerfTrace(i) => i,
            _ => panic!(),
        };
        assert_eq!((info.duration_ms, info.preset.as_str(), info.perfetto_version.as_str()), (1000, "default", "Perfetto v99.0 (fake)"));
        // second trace while the first is still streaming: refused
        assert_eq!(t.record(&v1::PerfTraceRequest::default()).err().unwrap().code, ErrorCode::DaemonUnavailable);
        let mut body = String::new();
        let mut data = dl.data;
        data.read_to_string(&mut body).unwrap();
        assert_eq!(body.len() as u64, info.size);
        assert!(body.contains("linux.ftrace") && body.contains("duration_ms: 1000"));
        drop(data);
        assert_eq!(fs::read_dir(dir.join("tmp")).unwrap().count(), 0, "trace file deleted");
        // failing perfetto: error with its stderr
        fs::write(&bin, "#!/bin/sh\necho 'boom: traced not running' >&2\nexit 1\n").unwrap();
        t.fallback_dir = dir.join("fallback");
        let e = t.record(&v1::PerfTraceRequest { duration_ms: 1000, ..Default::default() }).err().unwrap();
        assert!(e.reason.contains("boom"), "{}", e.reason);
        let _ = fs::remove_dir_all(&dir);
    }
}
