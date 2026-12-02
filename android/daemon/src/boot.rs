//! `boot.report` (docs/RESCUE.md) and the per-boot archive of Rhizome's logs.
//!
//! Sources (no shelling out, no `getprop`/`dmesg` parsing):
//! - kernel start: `/proc/stat` `btime` (unix seconds) and `/proc/uptime`;
//! - init stages and service starts: the `ro.boottime.*` properties AOSP init sets
//!   (system/core/init: `ro.boottime.init` = first-stage start, `.init.first_stage` and
//!   `.init.selinux` = stage durations, all in ns; other `ro.boottime.init.*` durations in ms;
//!   `ro.boottime.<service>` = the service's start time in ns of the boot clock);
//! - bootloader stages: `ro.boot.boottime` (`KEY:ms,...`, set by some bootloaders, e.g. Pixel);
//! - boot reasons: `ro.boot.bootreason`, `sys.boot.reason`, `sys.boot.reason.last`,
//!   `persist.sys.boot.reason` and `persist.sys.boot.reason.history` (bootstat);
//! - Rhizome: the supervisor's and the daemon's own logs, the reboot-loop guard and kill switch;
//! - last kernel log: pstore (`/sys/fs/pstore/console-ramoops*`, `dmesg-ramoops*`) or
//!   `/proc/last_kmsg` on old kernels. The previous boot's logcat (`pmsg-ramoops*`, what
//!   `logcat -L` reads) is a binary liblog format and is only reported, not decoded.
//!
//! Archive: at the first daemon start of each boot (`--boot`, detected by a new
//! `/proc/sys/kernel/random/boot_id`) the previous boot's logs move to `<state>/boots/1/`
//! (older archives shift up, at most [`KEEP_BOOTS`]), so daemon.log and supervisor.log then
//! hold only the current boot. Directories 0700, files 0600, each log capped.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use rhizome_core::rescue::{parse_guard, GUARD_LIMIT};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;

const OP: &str = "boot.report";
const BACKEND: &str = "boot";

/// Archived boots kept under `<state>/boots/<n>/` (1 = the previous boot).
pub const KEEP_BOOTS: u32 = 5;
/// Cap of the archived daemon log (the end is kept).
pub const ARCHIVE_DAEMON_CAP: u64 = 1024 * 1024;
/// Cap of the archived supervisor log.
pub const ARCHIVE_SUPERVISOR_CAP: u64 = 256 * 1024;
/// Default and largest `BootReportRequest.max_bytes`.
pub const DEFAULT_MAX_BYTES: u32 = 64 * 1024;
pub const MAX_MAX_BYTES: u32 = 1024 * 1024;
/// Never read more than this from one kernel log file (pstore files are small; this bounds a
/// misbehaving one).
const KMSG_READ_MAX: u64 = 8 * 1024 * 1024;
/// At most this many events from each log in a timeline (the newest are kept).
const LOG_EVENTS_MAX: usize = 80;
/// The supervisor writes this at the start of every boot (module/service.sh).
pub const SUPERVISOR_MARK: &str = "--- boot: supervisor start";

pub const PSTORE_DIR: &str = "/sys/fs/pstore";
pub const LAST_KMSG: &str = "/proc/last_kmsg";

// ------------------------------------------------------------------ records

/// One timeline event as stored in `boot.json` (mirrors `v1::BootEvent`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub name: String,
    pub source: String,
    pub since_boot_ms: i64,
    #[serde(default = "minus_one")]
    pub duration_ms: i64,
    #[serde(default)]
    pub wall_ms: i64,
    #[serde(default)]
    pub wall_text: String,
    #[serde(default)]
    pub detail: String,
}

fn minus_one() -> i64 {
    -1
}

impl Event {
    pub fn new(name: impl Into<String>, source: &str) -> Self {
        Self { name: name.into(), source: source.into(), since_boot_ms: -1, duration_ms: -1, ..Default::default() }
    }
    fn at(mut self, ms: i64) -> Self {
        self.since_boot_ms = ms;
        self
    }
    fn lasting(mut self, ms: i64) -> Self {
        self.duration_ms = ms;
        self
    }
    fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = d.into();
        self
    }
    pub fn to_proto(&self) -> v1::BootEvent {
        v1::BootEvent {
            name: self.name.clone(),
            source: self.source.clone(),
            since_boot_ms: self.since_boot_ms,
            duration_ms: self.duration_ms,
            wall_ms: self.wall_ms,
            wall_text: self.wall_text.clone(),
            detail: self.detail.clone(),
        }
    }
}

/// Boot reasons (mirrors `v1::BootReason`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reasons {
    #[serde(default)]
    pub bootloader: String,
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub last: String,
    #[serde(default)]
    pub persist: String,
    /// (reason, unix seconds), newest first.
    #[serde(default)]
    pub history: Vec<(String, i64)>,
}

impl Reasons {
    pub fn to_proto(&self) -> v1::BootReason {
        v1::BootReason {
            bootloader: self.bootloader.clone(),
            system: self.system.clone(),
            last: self.last.clone(),
            persist: self.persist.clone(),
            history: self.history.iter().map(|(r, t)| v1::BootReasonEntry { reason: r.clone(), time_s: *t }).collect(),
        }
    }
}

/// `<state>/boots/current.json` (this boot) and `<state>/boots/<n>/boot.json` (archived).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootMeta {
    #[serde(default)]
    pub boot_id: String,
    #[serde(default)]
    pub btime_s: i64,
    #[serde(default)]
    pub reasons: Reasons,
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub archived_ms: i64,
    #[serde(default)]
    pub last_log_ms: i64,
}

impl BootMeta {
    pub fn summary(&self, index: u32) -> v1::BootSummary {
        v1::BootSummary {
            index,
            boot_id: self.boot_id.clone(),
            btime_s: self.btime_s,
            boot_reason: self.reasons.system.clone(),
            last_log_ms: self.last_log_ms,
            archived_ms: self.archived_ms,
        }
    }
}

// ------------------------------------------------------------------ pure parsing

/// `btime` (kernel start, unix seconds) from /proc/stat.
pub fn parse_btime(stat: &str) -> Option<i64> {
    stat.lines().find_map(|l| l.strip_prefix("btime ")).and_then(|v| v.trim().parse().ok())
}

/// Milliseconds since boot from /proc/uptime (`"12345.67 23456.78"`).
pub fn parse_uptime_ms(s: &str) -> Option<i64> {
    let f: f64 = s.split_whitespace().next()?.parse().ok()?;
    (f.is_finite() && f >= 0.0).then_some((f * 1000.0) as i64)
}

/// `persist.sys.boot.reason.history`: lines `reason,unix_seconds` (a reason may itself contain
/// commas, e.g. `reboot,ota`). Newest first; entries without a time keep their order at the end.
pub fn parse_reason_history(s: &str) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = s
        .split(['\n', '\r'])
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| match l.rsplit_once(',') {
            Some((r, t)) if !r.is_empty() && t.trim().bytes().all(|b| b.is_ascii_digit()) && !t.trim().is_empty() => (r.to_string(), t.trim().parse().unwrap_or(0)),
            _ => (l.to_string(), 0),
        })
        .take(50)
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.1)); // stable: untimed entries keep their order
    out
}

pub fn reasons_from(props: &BTreeMap<String, String>) -> Reasons {
    let p = |k: &str| props.get(k).cloned().unwrap_or_default();
    Reasons {
        bootloader: p("ro.boot.bootreason"),
        system: p("sys.boot.reason"),
        last: p("sys.boot.reason.last"),
        persist: p("persist.sys.boot.reason"),
        history: parse_reason_history(&p("persist.sys.boot.reason.history")),
    }
}

fn num(s: &str) -> Option<i64> {
    s.trim().parse::<i64>().ok().filter(|v| *v >= 0)
}

/// Timeline events from properties: bootloader stages, init stages, service starts and
/// `sys.boot_completed`. Sorted by time; untimed events (durations of unknown start) last.
pub fn prop_events(props: &BTreeMap<String, String>) -> Vec<Event> {
    let mut ev = Vec::new();
    if let Some(bt) = props.get("ro.boot.boottime") {
        for part in bt.split(',') {
            if let Some((k, v)) = part.split_once(':') {
                if let (false, Some(ms)) = (k.trim().is_empty(), num(v)) {
                    ev.push(Event::new(format!("bootloader {}", k.trim()), "bootloader").lasting(ms));
                }
            }
        }
    }
    let init_ns = props.get("ro.boottime.init").and_then(|v| num(v));
    if let Some(ns) = init_ns {
        ev.push(Event::new("init started (first stage)", "props").at(ns / 1_000_000));
    }
    let first = props.get("ro.boottime.init.first_stage").and_then(|v| num(v));
    if let Some(d) = first {
        let mut e = Event::new("init first stage", "props").lasting(d / 1_000_000);
        if let Some(ns) = init_ns {
            e = e.at(ns / 1_000_000);
        }
        ev.push(e);
    }
    if let Some(d) = props.get("ro.boottime.init.selinux").and_then(|v| num(v)) {
        let mut e = Event::new("SELinux setup", "props").lasting(d / 1_000_000);
        if let (Some(ns), Some(f)) = (init_ns, first) {
            e = e.at((ns + f) / 1_000_000);
        }
        ev.push(e);
    }
    for (k, v) in props.range("ro.boottime.".to_string()..) {
        let Some(rest) = k.strip_prefix("ro.boottime.") else { break };
        let Some(val) = num(v) else { continue };
        if let Some(stage) = rest.strip_prefix("init.") {
            if stage != "first_stage" && stage != "selinux" {
                ev.push(Event::new(format!("init {stage}"), "props").lasting(val));
            }
        } else if rest != "init" {
            ev.push(Event::new(format!("service {rest}"), "props").at(val / 1_000_000));
        }
    }
    let done = props.get("sys.boot_completed").map(String::as_str) == Some("1");
    ev.push(Event::new("sys.boot_completed", "props").detail(if done { "1 (boot finished; the daemon starts within about 2 s of it)" } else { "not set: Android has not finished booting" }));
    sort_events(&mut ev);
    ev
}

/// Sorts by `since_boot_ms`; events without a time keep their relative order after the timed ones.
pub fn sort_events(ev: &mut [Event]) {
    ev.sort_by_key(|e| if e.since_boot_ms < 0 { i64::MAX } else { e.since_boot_ms });
}

/// Splits supervisor.log into (everything before the last boot marker, the last boot's section).
pub fn split_supervisor(text: &str) -> (&str, &str) {
    let mut start = None;
    let mut off = 0;
    for line in text.split_inclusive('\n') {
        if line.contains(SUPERVISOR_MARK) {
            start = Some(off);
        }
        off += line.len();
    }
    match start {
        Some(i) => text.split_at(i),
        None => ("", text),
    }
}

/// Events from one boot's supervisor section. Lines are `YYYY-mm-dd HH:MM:SS [up N.NNs] msg`
/// (older lines lack the uptime). The local time is kept as text.
pub fn supervisor_events(section: &str) -> Vec<Event> {
    let mut ev: Vec<Event> = section
        .lines()
        .filter_map(|l| {
            let (ts, rest) = (l.get(..19)?, l.get(19..)?.trim_start());
            if !ts.as_bytes().iter().enumerate().all(|(i, b)| match i {
                4 | 7 => *b == b'-',
                10 => *b == b' ',
                13 | 16 => *b == b':',
                _ => b.is_ascii_digit(),
            }) {
                return None;
            }
            let (since, msg) = match rest.strip_prefix("[up ").and_then(|r| r.split_once("s]")) {
                Some((up, msg)) => (up.trim().parse::<f64>().ok().filter(|f| f.is_finite() && *f >= 0.0).map(|f| (f * 1000.0) as i64).unwrap_or(-1), msg.trim()),
                None => (-1, rest),
            };
            let mut e = Event::new(supervisor_label(msg), "supervisor.log").at(since).detail(msg.chars().take(300).collect::<String>());
            e.wall_text = ts.to_string();
            Some(e)
        })
        .collect();
    let n = ev.len();
    ev.drain(..n.saturating_sub(LOG_EVENTS_MAX));
    ev
}

fn supervisor_label(msg: &str) -> &'static str {
    if msg.contains(SUPERVISOR_MARK) {
        "supervisor start"
    } else if msg.contains("reboot-loop guard") {
        "reboot-loop guard tripped"
    } else if msg.contains("crash loop") {
        "crash loop: gave up"
    } else if msg.starts_with("daemon exited") {
        "daemon exited"
    } else if msg.contains("disable") {
        "kill switch"
    } else if msg.contains("sepolicy") {
        "sepolicy"
    } else {
        "supervisor"
    }
}

/// Notable lines of the daemon log (`<unix ms> <level> <msg>`): starts, the listener, module
/// restores, warnings and errors. Lines before `btime_s` (an earlier boot) are skipped.
pub fn daemon_events(text: &str, btime_s: Option<i64>) -> Vec<Event> {
    let mut ev: Vec<Event> = text
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, ' ');
            let ms: i64 = it.next()?.parse().ok()?;
            let level = it.next()?;
            let msg = it.next().unwrap_or("").trim();
            if btime_s.is_some_and(|b| ms < b * 1000) {
                return None;
            }
            let name = if msg.starts_with("rhizome-daemon") && msg.contains("starting") {
                "daemon start"
            } else if msg.starts_with("listening on") {
                "daemon listening"
            } else if msg.starts_with("modules:") {
                "module"
            } else if level == "warn" || level == "error" {
                if level == "warn" {
                    "daemon warning"
                } else {
                    "daemon error"
                }
            } else {
                return None;
            };
            let mut e = Event::new(name, "daemon.log").detail(msg.chars().take(300).collect::<String>());
            e.wall_ms = ms;
            if let Some(b) = btime_s {
                e.since_boot_ms = ms - b * 1000;
            }
            Some(e)
        })
        .collect();
    let n = ev.len();
    ev.drain(..n.saturating_sub(LOG_EVENTS_MAX));
    ev
}

/// The last `cap` bytes of `data`, starting at a line boundary when one is near (lossy UTF-8).
/// Returns (text, truncated).
pub fn tail_text(data: &[u8], cap: usize) -> (String, bool) {
    if data.len() <= cap {
        return (String::from_utf8_lossy(data).into_owned(), false);
    }
    let mut cut = &data[data.len() - cap..];
    if let Some(nl) = cut.iter().position(|b| *b == b'\n') {
        if nl + 1 < cut.len() {
            cut = &cut[nl + 1..];
        }
    }
    (String::from_utf8_lossy(cut).into_owned(), true)
}

// ------------------------------------------------------------------ files

/// Creates `dir` (and parents) owner-only.
fn private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Writes `body` to `path` (replacing it), owner-only.
fn write_private(path: &Path, body: &[u8]) -> io::Result<()> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(body)
}

/// Opens a regular file for reading without following a final symlink. `Ok(None)` = absent.
fn open_regular(path: &Path) -> io::Result<Option<(File, u64)>> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let f = match o.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(Some((f, m.len())))
}

/// Reads at most the last `cap` bytes of a regular file. For files whose size is not known
/// (some pseudo files report 0) up to `KMSG_READ_MAX` is read and the end kept.
fn read_tail(path: &Path, cap: u64) -> io::Result<Option<(Vec<u8>, u64)>> {
    let Some((mut f, len)) = open_regular(path)? else { return Ok(None) };
    let mut buf = Vec::new();
    if len > cap && f.seek(SeekFrom::Start(len - cap - 1)).is_ok() {
        // one byte before the cap so tail_text can tell whether it starts mid-line
        f.take(cap + 1).read_to_end(&mut buf)?;
    } else {
        f.take(KMSG_READ_MAX).read_to_end(&mut buf)?;
    }
    let size = len.max(buf.len() as u64);
    Ok(Some((buf, size)))
}

fn mtime_ms(path: &Path) -> i64 {
    fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn read_all_capped(path: &Path, cap: u64) -> Vec<u8> {
    match read_tail(path, cap) {
        Ok(Some((b, _))) => b,
        _ => Vec::new(),
    }
}

/// One log file as a `BootLog` with at most `cap` bytes of text. `None` when it does not exist.
fn boot_log(name: &str, path: &Path, cap: u32) -> Result<Option<v1::BootLog>, String> {
    match read_tail(path, cap as u64) {
        Ok(Some((bytes, size))) => {
            let (text, truncated) = tail_text(&bytes, cap as usize);
            Ok(Some(v1::BootLog { name: name.into(), path: path.display().to_string(), size, truncated, text }))
        }
        Ok(None) => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// What [`Archive::rotate`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Rotation {
    /// Same boot as the recorded one (a daemon restart): nothing moved.
    SameBoot,
    /// A new boot: the previous boot's logs are in `boots/1` (`had_logs` = something was moved).
    NewBoot { had_logs: bool },
}

/// `<state>/boots` and `<state>/logs`.
pub struct Archive {
    pub boots: PathBuf,
    pub logs: PathBuf,
}

impl Archive {
    pub fn new(state: &Path) -> Self {
        Self { boots: state.join("boots"), logs: state.join("logs") }
    }

    fn current_path(&self) -> PathBuf {
        self.boots.join("current.json")
    }

    pub fn boot_dir(&self, n: u32) -> PathBuf {
        self.boots.join(n.to_string())
    }

    pub fn current(&self) -> Option<BootMeta> {
        fs::read(self.current_path()).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }

    pub fn write_current(&self, meta: &BootMeta) -> io::Result<()> {
        private_dir(&self.boots)?;
        write_private(&self.current_path(), &serde_json::to_vec_pretty(meta).map_err(io::Error::other)?)
    }

    /// Run at the first daemon start of a boot, before the daemon opens its log. A new
    /// `boot_id` shifts the archives (`boots/1` -> `boots/2`, ..., the oldest beyond
    /// [`KEEP_BOOTS`] deleted) and moves the previous boot into `boots/1`: its `current.json`,
    /// the daemon log (`daemon.log.1` + `daemon.log`, the end capped) and the part of
    /// supervisor.log before the current boot's marker. daemon.log then starts empty and
    /// supervisor.log keeps only the current boot.
    pub fn rotate(&self, boot_id: &str, now_ms: i64) -> io::Result<Rotation> {
        if self.current().is_some_and(|c| !boot_id.is_empty() && c.boot_id == boot_id) {
            return Ok(Rotation::SameBoot);
        }
        private_dir(&self.boots)?;
        let oldest = self.boot_dir(KEEP_BOOTS);
        if oldest.exists() {
            fs::remove_dir_all(&oldest)?;
        }
        for n in (1..KEEP_BOOTS).rev() {
            let d = self.boot_dir(n);
            if d.exists() {
                fs::rename(&d, self.boot_dir(n + 1))?;
            }
        }
        let dst = self.boot_dir(1);
        private_dir(&dst)?;

        let daemon_log = self.logs.join("daemon.log");
        let daemon_old = crate::rotate::backup(&daemon_log);
        let sup_log = self.logs.join("supervisor.log");
        let sup_old = crate::rotate::backup(&sup_log);
        let last_log_ms = [&daemon_log, &daemon_old].iter().map(|p| mtime_ms(p)).max().unwrap_or(0);

        let mut meta = self.current().unwrap_or_default();
        meta.archived_ms = now_ms;
        meta.last_log_ms = last_log_ms;

        // daemon log: the whole previous boot (both files), end capped.
        let mut daemon = read_all_capped(&daemon_old, ARCHIVE_DAEMON_CAP);
        daemon.extend(read_all_capped(&daemon_log, ARCHIVE_DAEMON_CAP));
        let (daemon_text, _) = tail_text(&daemon, ARCHIVE_DAEMON_CAP as usize);
        let mut had_logs = !daemon_text.is_empty();
        write_private(&dst.join("daemon.log"), daemon_text.as_bytes())?;
        for p in [&daemon_log, &daemon_old] {
            match fs::remove_file(p) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }

        // supervisor log: everything before this boot's marker (or, when the supervisor rotated
        // its log at this boot's start, the last section of the rotated copy).
        let sup = String::from_utf8_lossy(&read_all_capped(&sup_log, 4 * ARCHIVE_SUPERVISOR_CAP)).into_owned();
        let (before, current) = split_supervisor(&sup);
        let previous = if before.trim().is_empty() {
            let old = String::from_utf8_lossy(&read_all_capped(&sup_old, 4 * ARCHIVE_SUPERVISOR_CAP)).into_owned();
            split_supervisor(&old).1.to_string()
        } else {
            before.to_string()
        };
        let (sup_text, _) = tail_text(previous.as_bytes(), ARCHIVE_SUPERVISOR_CAP as usize);
        had_logs |= !sup_text.is_empty();
        write_private(&dst.join("supervisor.log"), sup_text.as_bytes())?;
        if !before.is_empty() {
            // In place (not a rename): the supervisor's shell opens the file by name for every
            // line, and this daemon's own stderr is appended to the same inode.
            let mut f = OpenOptions::new().write(true).open(&sup_log)?;
            f.set_len(0)?;
            f.write_all(current.as_bytes())?;
        }
        meta.last_log_ms = meta.last_log_ms.max(mtime_ms(&sup_log).min(now_ms));

        write_private(&dst.join("boot.json"), &serde_json::to_vec_pretty(&meta).map_err(io::Error::other)?)?;
        match fs::remove_file(self.current_path()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        Ok(Rotation::NewBoot { had_logs })
    }

    /// Archived boots, newest first.
    pub fn archived(&self) -> Vec<v1::BootSummary> {
        (1..=KEEP_BOOTS)
            .filter_map(|n| {
                let d = self.boot_dir(n);
                d.is_dir().then(|| self.meta(n).summary(n))
            })
            .collect()
    }

    fn meta(&self, n: u32) -> BootMeta {
        fs::read(self.boot_dir(n).join("boot.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// The archived supervisor and daemon logs of boot `n`.
    fn logs_of(&self, n: u32, cap: u32, notes: &mut Vec<String>) -> Vec<v1::BootLog> {
        let d = self.boot_dir(n);
        let mut out = Vec::new();
        for (name, file) in [("supervisor", "supervisor.log"), ("daemon", "daemon.log")] {
            match boot_log(name, &d.join(file), cap) {
                Ok(Some(l)) => out.push(l),
                Ok(None) => {}
                Err(e) => notes.push(format!("cannot read archived {name} log: {e}")),
            }
        }
        out
    }
}

// ------------------------------------------------------------------ live facts and report

/// What the report reads from the running system (injected for tests).
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub props: BTreeMap<String, String>,
    pub btime_s: Option<i64>,
    pub uptime_ms: Option<i64>,
    pub boot_id: String,
    pub now_ms: i64,
}

impl Live {
    /// Reads /proc and the system properties. Never fails: missing facts stay empty.
    pub fn read(props: BTreeMap<String, String>) -> Self {
        let rd = |p: &str| fs::read_to_string(p).unwrap_or_default();
        Self {
            props,
            btime_s: parse_btime(&rd("/proc/stat")),
            uptime_ms: parse_uptime_ms(&rd("/proc/uptime")),
            boot_id: rd("/proc/sys/kernel/random/boot_id").trim().to_string(),
            now_ms: now_ms(),
        }
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// The record written to `current.json` at the daemon's first start in a boot.
pub fn current_meta(live: &Live) -> BootMeta {
    let mut events = prop_events(&live.props);
    events.push(daemon_start_event(live, "daemon start"));
    sort_events(&mut events);
    BootMeta { boot_id: live.boot_id.clone(), btime_s: live.btime_s.unwrap_or(0), reasons: reasons_from(&live.props), events, archived_ms: 0, last_log_ms: 0 }
}

pub fn daemon_start_event(live: &Live, name: &str) -> Event {
    let mut e = Event::new(name, "daemon").at(live.uptime_ms.unwrap_or(-1)).detail(format!("rhizome-daemon {}", rhizome_core::VERSION));
    e.wall_ms = live.now_ms;
    e
}

/// Serves `boot.report`.
pub struct Boot {
    /// `<state>`; `None` = the daemon runs without a state dir (no logs, no archive).
    pub state: Option<PathBuf>,
    pub pstore: PathBuf,
    pub last_kmsg: PathBuf,
    /// The daemon's own start (when there is no `current.json`, e.g. started by hand).
    pub started: Event,
}

fn clamp_max(m: u32) -> u32 {
    match m {
        0 => DEFAULT_MAX_BYTES,
        m => m.clamp(1024, MAX_MAX_BYTES),
    }
}

/// The reboot-loop guard and kill switch under `state`.
pub fn guard(state: &Path) -> v1::BootGuard {
    v1::BootGuard {
        count: parse_guard(&fs::read_to_string(state.join("boot_guard")).unwrap_or_default()),
        limit: GUARD_LIMIT,
        killswitch: fs::symlink_metadata(state.join("disable")).is_ok(),
    }
}

impl Boot {
    pub fn report(&self, req: &v1::BootReportRequest, peer_class: &str, live: &Live) -> Result<v1::BootReport, ApiError> {
        if req.previous > KEEP_BOOTS {
            return Err(ApiError::new(ErrorCode::InvalidRequest, OP, format!("previous must be 0..={KEEP_BOOTS} (archives kept)")).backend(BACKEND));
        }
        let cap = clamp_max(req.max_bytes);
        let mut notes = Vec::new();
        let mut r = v1::BootReport::default();
        let archive = self.state.as_deref().map(Archive::new);
        match &archive {
            Some(a) => {
                r.archived = a.archived();
                r.guard = Some(guard(self.state.as_deref().expect("archive implies state")));
            }
            None => notes.push("the daemon runs without a state directory: no logs, archives or guard state".into()),
        }

        if req.previous == 0 {
            let meta = archive.as_ref().and_then(Archive::current);
            r.boot = Some(v1::BootSummary {
                index: 0,
                boot_id: live.boot_id.clone(),
                btime_s: live.btime_s.unwrap_or(0),
                boot_reason: live.props.get("sys.boot.reason").cloned().unwrap_or_default(),
                last_log_ms: 0,
                archived_ms: 0,
            });
            r.reason = Some(reasons_from(&live.props).to_proto());
            let mut ev = Vec::new();
            if let Some(b) = live.btime_s {
                let mut k = Event::new("kernel start", "proc").at(0);
                k.wall_ms = b * 1000;
                ev.push(k);
            } else {
                notes.push("/proc/stat has no btime: kernel start time unknown".into());
            }
            ev.extend(prop_events(&live.props));
            if live.props.is_empty() {
                notes.push("system properties are not readable here: no init stages or boot reasons".into());
            }
            // the daemon's starts in this boot (first start + restarts), else this process
            match meta.filter(|m| m.boot_id == live.boot_id) {
                Some(m) => ev.extend(m.events.into_iter().filter(|e| e.source == "daemon")),
                None => ev.push(self.started.clone()),
            }
            if let Some(a) = &archive {
                let sup = String::from_utf8_lossy(&read_all_capped(&a.logs.join("supervisor.log"), 4 * ARCHIVE_SUPERVISOR_CAP)).into_owned();
                ev.extend(supervisor_events(split_supervisor(&sup).1));
                let daemon = read_all_capped(&a.logs.join("daemon.log"), ARCHIVE_DAEMON_CAP);
                ev.extend(daemon_events(&String::from_utf8_lossy(&daemon), live.btime_s).into_iter().filter(|e| e.name != "daemon start"));
            }
            if let Some(up) = live.uptime_ms {
                let mut now = Event::new("report", "proc").at(up);
                now.wall_ms = live.now_ms;
                ev.push(now);
            }
            sort_events(&mut ev);
            r.timeline = ev.iter().map(Event::to_proto).collect();
            match &archive {
                Some(a) if a.boot_dir(1).is_dir() => {
                    r.logs_from = 1;
                    r.logs = a.logs_of(1, cap, &mut notes);
                }
                Some(_) => notes.push("no archived previous boot yet: archives start with the first reboot after installing this version".into()),
                None => {}
            }
        } else {
            let a = archive.as_ref().ok_or_else(|| ApiError::new(ErrorCode::CapabilityUnavailable, OP, "no state directory, so no archived boots").backend(BACKEND))?;
            if !a.boot_dir(req.previous).is_dir() {
                return Err(ApiError::new(ErrorCode::NotFound, OP, format!("no archive for boot {} ({} archived)", req.previous, r.archived.len())).target(req.previous.to_string()).backend(BACKEND));
            }
            let meta = a.meta(req.previous);
            if meta.boot_id.is_empty() {
                notes.push("this archive has no recorded boot facts (the daemon did not start in that boot, or it predates this version); its logs may span several boots".into());
            }
            r.boot = Some(meta.summary(req.previous));
            r.reason = Some(meta.reasons.to_proto());
            let mut ev = meta.events.clone();
            if meta.btime_s > 0 {
                let mut k = Event::new("kernel start", "proc").at(0);
                k.wall_ms = meta.btime_s * 1000;
                ev.push(k);
            }
            let sup = String::from_utf8_lossy(&read_all_capped(&a.boot_dir(req.previous).join("supervisor.log"), ARCHIVE_SUPERVISOR_CAP)).into_owned();
            ev.extend(supervisor_events(split_supervisor(&sup).1));
            let daemon = read_all_capped(&a.boot_dir(req.previous).join("daemon.log"), ARCHIVE_DAEMON_CAP);
            let btime = (meta.btime_s > 0).then_some(meta.btime_s);
            ev.extend(daemon_events(&String::from_utf8_lossy(&daemon), btime).into_iter().filter(|e| e.name != "daemon start" || meta.events.is_empty()));
            if meta.last_log_ms > 0 {
                let mut end = Event::new("last log write", "daemon").detail("about when this boot ended");
                end.wall_ms = meta.last_log_ms;
                if meta.btime_s > 0 {
                    end.since_boot_ms = meta.last_log_ms - meta.btime_s * 1000;
                }
                ev.push(end);
            }
            sort_events(&mut ev);
            r.timeline = ev.iter().map(Event::to_proto).collect();
            r.logs_from = req.previous;
            r.logs = a.logs_of(req.previous, cap, &mut notes);
        }

        if req.include_kmsg {
            if peer_class == "app" {
                notes.push("the last kernel log is withheld from apps".into());
            } else if req.previous > 1 {
                notes.push("the last kernel log belongs to the previous boot (--previous 1 or the current report)".into());
            } else {
                let (k, n) = read_kmsg(&self.pstore, &self.last_kmsg, cap);
                r.kmsg = k;
                notes.extend(n);
            }
        }
        r.notes = notes;
        Ok(r)
    }
}

/// The last kernel log: pstore console and panic records (console-ramoops*, dmesg-ramoops*),
/// else /proc/last_kmsg. Also notes a pstore logcat (pmsg-ramoops*) without decoding it.
pub fn read_kmsg(pstore: &Path, last_kmsg: &Path, cap: u32) -> (Vec<v1::BootLog>, Vec<String>) {
    let mut logs = Vec::new();
    let mut notes = Vec::new();
    let mut names: Vec<String> = match fs::read_dir(pstore) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            notes.push(format!("{} is not readable: {e}", pstore.display()));
            Vec::new()
        }
    };
    names.sort();
    for n in &names {
        if n.starts_with("console-ramoops") || n.starts_with("dmesg-ramoops") {
            match boot_log(n, &pstore.join(n), cap) {
                Ok(Some(l)) => logs.push(l),
                Ok(None) => {}
                Err(e) => notes.push(format!("cannot read {e}")),
            }
        } else if n.starts_with("pmsg-ramoops") {
            let size = fs::metadata(pstore.join(n)).map(|m| m.len()).unwrap_or(0);
            notes.push(format!("{n} ({size} bytes) holds the previous boot's logcat in liblog's binary pstore format; read it with `adb logcat -L` (not decoded by the daemon)"));
        }
    }
    if logs.is_empty() {
        match boot_log("last_kmsg", last_kmsg, cap) {
            Ok(Some(l)) => logs.push(l),
            Ok(None) => notes.push(format!("no last kernel log: nothing in {} (no ramoops records, or pstore is not mounted) and no {}", pstore.display(), last_kmsg.display())),
            Err(e) => notes.push(format!("cannot read {e}")),
        }
    }
    (logs, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rz-boot-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("logs")).unwrap();
        d
    }

    fn props(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// Captured from an Android 16 Pixel-style property set (values shortened).
    fn fixture_props() -> BTreeMap<String, String> {
        props(&[
            ("ro.boot.boottime", "1BLL:85,1BLE:669,2BLL:0,2BLE:1777,SW:6,KL:3,KD:303,ODT:4,AVB:118"),
            ("ro.boottime.init", "1730000000"),
            ("ro.boottime.init.first_stage", "520000000"),
            ("ro.boottime.init.selinux", "180000000"),
            ("ro.boottime.init.cold_boot_wait", "260"),
            ("ro.boottime.init.modules", "410"),
            ("ro.boottime.zygote", "4870000000"),
            ("ro.boottime.surfaceflinger", "4120000000"),
            ("ro.boottime.logd", "2600000000"),
            ("ro.boottime.bogus", "-5"),
            ("sys.boot_completed", "1"),
            ("ro.boot.bootreason", "reboot"),
            ("sys.boot.reason", "reboot,userrequested"),
            ("sys.boot.reason.last", "reboot,userrequested"),
            ("persist.sys.boot.reason", ""),
            ("persist.sys.boot.reason.history", "reboot,userrequested,1764300000\nkernel_panic,1764200000\nshutdown,battery,1764250000\ngarbage"),
        ])
    }

    #[test]
    fn proc_parsing() {
        assert_eq!(parse_btime("cpu  1 2 3\nintr 5\nbtime 1764310000\nprocesses 9\n"), Some(1_764_310_000));
        assert_eq!(parse_btime("cpu 1\n"), None);
        assert_eq!(parse_uptime_ms("12345.67 99999.00\n"), Some(12_345_670));
        assert_eq!(parse_uptime_ms(""), None);
        assert_eq!(parse_uptime_ms("nan 1"), None);
    }

    #[test]
    fn reasons_and_history() {
        let r = reasons_from(&fixture_props());
        assert_eq!(r.bootloader, "reboot");
        assert_eq!(r.system, "reboot,userrequested");
        assert_eq!(r.last, "reboot,userrequested");
        assert_eq!(
            r.history,
            vec![("reboot,userrequested".into(), 1_764_300_000), ("shutdown,battery".into(), 1_764_250_000), ("kernel_panic".into(), 1_764_200_000), ("garbage".into(), 0)]
        );
        assert!(parse_reason_history("").is_empty());
        assert_eq!(parse_reason_history(",123"), vec![(",123".to_string(), 0)]);
        assert_eq!(reasons_from(&BTreeMap::new()), Reasons::default());
    }

    #[test]
    fn timeline_from_props() {
        let ev = prop_events(&fixture_props());
        let find = |n: &str| ev.iter().find(|e| e.name == n).unwrap_or_else(|| panic!("{n}: {ev:?}"));
        assert_eq!(find("init started (first stage)").since_boot_ms, 1730);
        let fs = find("init first stage");
        assert_eq!((fs.since_boot_ms, fs.duration_ms), (1730, 520));
        let se = find("SELinux setup");
        assert_eq!((se.since_boot_ms, se.duration_ms), (2250, 180));
        assert_eq!(find("init cold_boot_wait").duration_ms, 260);
        assert_eq!(find("init modules").duration_ms, 410);
        assert_eq!(find("service zygote").since_boot_ms, 4870);
        assert_eq!(find("bootloader AVB").duration_ms, 118);
        assert!(find("sys.boot_completed").detail.starts_with('1'));
        assert!(!ev.iter().any(|e| e.name.contains("bogus")), "negative values are dropped");
        // timed events ascending, untimed after them
        let timed: Vec<i64> = ev.iter().map(|e| e.since_boot_ms).take_while(|t| *t >= 0).collect();
        assert!(timed.windows(2).all(|w| w[0] <= w[1]), "{timed:?}");
        assert_eq!(timed.len(), 6);
        assert!(ev[timed.len()..].iter().all(|e| e.since_boot_ms < 0));
        let none = prop_events(&BTreeMap::new());
        assert_eq!(none.len(), 1);
        assert!(none[0].detail.starts_with("not set"));
    }

    const SUP: &str = "2026-11-27 10:00:00 --- boot: supervisor start (module v0.9.0)\n\
2026-11-27 10:00:31 daemon exited rc=101 after 3s: panic (failure 1/5)\n\
2026-11-28 09:00:00 [up 9.50s] --- boot: supervisor start (module v0.9.1)\n\
2026-11-28 09:00:40 [up 49.25s] sepolicy.rule applied to the live policy\n\
2026-11-28 09:01:00 [up 69.00s] reboot-loop guard: the last 3 boots ...\n\
not a log line\n";

    #[test]
    fn supervisor_split_and_events() {
        let (before, cur) = split_supervisor(SUP);
        assert!(before.ends_with("(failure 1/5)\n"));
        assert!(cur.starts_with("2026-11-28 09:00:00"));
        assert_eq!(split_supervisor("no marker\n"), ("", "no marker\n"));
        let ev = supervisor_events(cur);
        assert_eq!(ev.len(), 3);
        assert_eq!((ev[0].name.as_str(), ev[0].since_boot_ms, ev[0].wall_text.as_str()), ("supervisor start", 9500, "2026-11-28 09:00:00"));
        assert_eq!((ev[1].name.as_str(), ev[1].since_boot_ms), ("sepolicy", 49250));
        assert_eq!(ev[2].name, "reboot-loop guard tripped");
        let old = supervisor_events(before);
        assert_eq!((old[1].name.as_str(), old[1].since_boot_ms), ("daemon exited", -1), "old lines have no uptime");
    }

    #[test]
    fn daemon_log_events() {
        let btime = 1_764_310_000;
        let log = format!(
            "{} info rhizome-daemon 0.9.0 starting: provider=KernelSU\n{} info listening on /dev/rhizome/daemon.sock\n{} info app uid=10234 allowed\n{} warn grants: x\n{} error boom\n{} info modules: module dev.x.y: root worker registered\n1 info from an older boot\ngarbage\n",
            btime * 1000 + 20_000,
            btime * 1000 + 20_050,
            btime * 1000 + 30_000,
            btime * 1000 + 31_000,
            btime * 1000 + 32_000,
            btime * 1000 + 20_040
        );
        let ev = daemon_events(&log, Some(btime));
        let names: Vec<&str> = ev.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["daemon start", "daemon listening", "daemon warning", "daemon error", "module"]);
        assert_eq!(ev[0].since_boot_ms, 20_000);
        assert_eq!(ev[0].wall_ms, btime * 1000 + 20_000);
        assert_eq!(daemon_events(&log, None).len(), 5, "without btime nothing is filtered");
    }

    #[test]
    fn tails_cut_at_lines() {
        assert_eq!(tail_text(b"abc", 10), ("abc".into(), false));
        let (t, cut) = tail_text(b"line1\nline2\nline3\n", 9);
        assert!(cut);
        assert_eq!(t, "line3\n");
        let (t, _) = tail_text(b"xxxxxxxxxxxxxxxx", 4);
        assert_eq!(t, "xxxx", "no newline: plain byte cut");
    }

    #[test]
    fn kmsg_caps_and_sources() {
        let d = tmp("kmsg");
        let ps = d.join("pstore");
        fs::create_dir_all(&ps).unwrap();
        let big: String = (0..5000).map(|i| format!("[{i:5}] kernel line\n")).collect();
        fs::write(ps.join("console-ramoops-0"), &big).unwrap();
        fs::write(ps.join("dmesg-ramoops-0"), "Kernel panic - not syncing\n").unwrap();
        fs::write(ps.join("pmsg-ramoops-0"), [0u8; 64]).unwrap();
        let (logs, notes) = read_kmsg(&ps, &d.join("last_kmsg"), 4096);
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].name, "console-ramoops-0");
        assert!(logs[0].truncated && logs[0].text.len() <= 4096);
        assert!(logs[0].text.ends_with("[ 4999] kernel line\n"));
        assert!(logs[0].text.starts_with('['), "starts at a line: {:?}", &logs[0].text[..20]);
        assert_eq!(logs[0].size, big.len() as u64);
        assert!(!logs[1].truncated);
        assert!(notes.iter().any(|n| n.contains("pmsg-ramoops-0 (64 bytes)") && n.contains("logcat -L")));
        // no pstore records: /proc/last_kmsg
        let empty = d.join("empty");
        fs::create_dir_all(&empty).unwrap();
        fs::write(d.join("last_kmsg"), "old kernel\n").unwrap();
        let (logs, _) = read_kmsg(&empty, &d.join("last_kmsg"), 4096);
        assert_eq!((logs.len(), logs[0].name.as_str()), (1, "last_kmsg"));
        let (logs, notes) = read_kmsg(&d.join("nope"), &d.join("nope2"), 4096);
        assert!(logs.is_empty() && notes[0].starts_with("no last kernel log"));
        let _ = fs::remove_dir_all(&d);
    }

    fn write(p: &Path, s: &str) {
        fs::write(p, s).unwrap();
    }

    #[test]
    fn rotation_keeps_n_boots_and_splits_supervisor() {
        let d = tmp("rotate");
        let a = Archive::new(&d);
        let logs = d.join("logs");
        for boot in 1..=7u32 {
            let id = format!("boot-{boot}");
            // what the previous boot left behind
            write(&logs.join("daemon.log"), &format!("{boot}000 info daemon of boot {}\n", boot - 1));
            write(&logs.join("supervisor.log"), &format!("2026-11-28 09:00:00 [up 1.00s] --- boot: supervisor start {}\nold line\n2026-11-28 10:00:00 [up 1.00s] --- boot: supervisor start {boot}\n", boot - 1));
            let r = a.rotate(&id, 1000 * boot as i64).unwrap();
            assert_eq!(r, Rotation::NewBoot { had_logs: true });
            // a restart in the same boot changes nothing
            a.write_current(&BootMeta { boot_id: id.clone(), btime_s: boot as i64, ..Default::default() }).unwrap();
            assert_eq!(a.rotate(&id, 5).unwrap(), Rotation::SameBoot);
            // the current boot's supervisor section stays, daemon.log starts over
            assert_eq!(fs::read_to_string(logs.join("supervisor.log")).unwrap(), format!("2026-11-28 10:00:00 [up 1.00s] --- boot: supervisor start {boot}\n"));
            assert!(!logs.join("daemon.log").exists());
            let arch = fs::read_to_string(a.boot_dir(1).join("supervisor.log")).unwrap();
            assert!(arch.contains(&format!("supervisor start {}\nold line\n", boot - 1)), "{arch}");
            assert_eq!(fs::read_to_string(a.boot_dir(1).join("daemon.log")).unwrap(), format!("{boot}000 info daemon of boot {}\n", boot - 1));
        }
        let archived = a.archived();
        assert_eq!(archived.len() as u32, KEEP_BOOTS);
        assert_eq!(archived.iter().map(|s| s.index).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5]);
        // boots/1 holds boot-6's record (written as current during boot 6), boots/5 boot-2's
        assert_eq!(archived[0].boot_id, "boot-6");
        assert_eq!(archived[4].boot_id, "boot-2");
        assert_eq!(archived[0].archived_ms, 7000);
        assert!(!a.boot_dir(6).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&a.boots).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(fs::metadata(a.boot_dir(1)).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(fs::metadata(a.boot_dir(1).join("daemon.log")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn rotation_caps_and_uses_rotated_supervisor_copy() {
        let d = tmp("rotate-cap");
        let a = Archive::new(&d);
        let logs = d.join("logs");
        let big = "x".repeat(700_000) + "\n";
        write(&logs.join("daemon.log.1"), &big);
        write(&logs.join("daemon.log"), &(big.clone() + "last daemon line\n"));
        // service.sh rotated supervisor.log at this boot's start: the previous boot is in .1
        write(&logs.join("supervisor.log.1"), "2026-01-01 00:00:00 --- boot: supervisor start A\na-line\n2026-01-02 00:00:00 --- boot: supervisor start B\nb-line\n");
        write(&logs.join("supervisor.log"), "2026-01-03 00:00:00 --- boot: supervisor start C\n");
        a.rotate("C", 1).unwrap();
        let dl = fs::read(a.boot_dir(1).join("daemon.log")).unwrap();
        assert!(dl.len() as u64 <= ARCHIVE_DAEMON_CAP);
        assert!(dl.ends_with(b"last daemon line\n"));
        assert!(!logs.join("daemon.log.1").exists());
        assert_eq!(fs::read_to_string(a.boot_dir(1).join("supervisor.log")).unwrap(), "2026-01-02 00:00:00 --- boot: supervisor start B\nb-line\n");
        assert_eq!(fs::read_to_string(logs.join("supervisor.log")).unwrap(), "2026-01-03 00:00:00 --- boot: supervisor start C\n", "untouched");
        let meta: BootMeta = serde_json::from_slice(&fs::read(a.boot_dir(1).join("boot.json")).unwrap()).unwrap();
        assert!(meta.boot_id.is_empty(), "no current.json before: unknown boot");
        let _ = fs::remove_dir_all(&d);
    }

    fn boot_for(d: &Path) -> Boot {
        Boot { state: Some(d.to_path_buf()), pstore: d.join("pstore"), last_kmsg: d.join("last_kmsg"), started: Event::new("daemon start", "daemon").at(20_000) }
    }

    fn live() -> Live {
        Live { props: fixture_props(), btime_s: Some(1_764_310_000), uptime_ms: Some(60_000), boot_id: "B2".into(), now_ms: 1_764_310_060_000 }
    }

    #[test]
    fn report_current_boot_with_previous_logs_and_guard() {
        let d = tmp("report");
        let a = Archive::new(&d);
        write(&d.join("logs/daemon.log"), "1 info rhizome-daemon starting\n");
        write(&d.join("logs/supervisor.log"), "2026-11-27 10:00:00 --- boot: supervisor start\n2026-11-27 10:00:01 daemon exited rc=101 after 1s\n2026-11-28 09:00:00 [up 9.00s] --- boot: supervisor start\n");
        a.write_current(&current_meta(&Live { boot_id: "B1".into(), ..live() })).unwrap();
        a.rotate("B2", 5).unwrap();
        let mut l = live();
        let started = daemon_start_event(&l, "daemon start");
        a.write_current(&BootMeta { boot_id: "B2".into(), events: vec![started], ..Default::default() }).unwrap();
        write(&d.join("logs/supervisor.log"), "2026-11-28 09:00:00 [up 9.00s] --- boot: supervisor start\n");
        write(&d.join("boot_guard"), "2\n");
        write(&d.join("disable"), "");
        let b = boot_for(&d);
        let r = b.report(&v1::BootReportRequest::default(), "host", &l).unwrap();
        assert_eq!(r.boot.as_ref().unwrap().boot_id, "B2");
        assert_eq!(r.reason.as_ref().unwrap().system, "reboot,userrequested");
        assert_eq!(r.logs_from, 1);
        assert_eq!(r.logs.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), vec!["supervisor", "daemon"]);
        assert!(r.logs[0].text.contains("rc=101"));
        let g = r.guard.unwrap();
        assert_eq!((g.count, g.limit, g.killswitch), (2, 3, true));
        assert_eq!(r.archived.len(), 1);
        assert_eq!(r.archived[0].boot_id, "B1");
        let names: Vec<&str> = r.timeline.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names[0], "kernel start");
        for n in ["service zygote", "supervisor start", "daemon start", "report"] {
            assert!(names.contains(&n), "{n} in {names:?}");
        }
        // kmsg: host gets it (or a note), apps never
        l.props.clear();
        let r = b.report(&v1::BootReportRequest { include_kmsg: true, ..Default::default() }, "app", &l).unwrap();
        assert!(r.kmsg.is_empty() && r.notes.iter().any(|n| n.contains("withheld from apps")));
        assert!(r.notes.iter().any(|n| n.contains("system properties are not readable")));
        let r = b.report(&v1::BootReportRequest { include_kmsg: true, ..Default::default() }, "manager", &l).unwrap();
        assert!(r.notes.iter().any(|n| n.starts_with("no last kernel log")));

        // previous boot
        let p = b.report(&v1::BootReportRequest { previous: 1, ..Default::default() }, "host", &l).unwrap();
        assert_eq!(p.boot.as_ref().unwrap().boot_id, "B1");
        assert_eq!(p.boot.as_ref().unwrap().index, 1);
        assert_eq!(p.logs_from, 1);
        assert!(p.timeline.iter().any(|e| e.name == "service zygote"), "recorded timeline");
        assert_eq!(b.report(&v1::BootReportRequest { previous: 2, ..Default::default() }, "host", &l).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(b.report(&v1::BootReportRequest { previous: 6, ..Default::default() }, "host", &l).unwrap_err().code, ErrorCode::InvalidRequest);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn report_without_state_dir() {
        let b = Boot { state: None, pstore: "/nonexistent".into(), last_kmsg: "/nonexistent2".into(), started: Event::new("daemon start", "daemon") };
        let r = b.report(&v1::BootReportRequest::default(), "host", &live()).unwrap();
        assert!(r.guard.is_none() && r.logs.is_empty());
        assert!(r.notes[0].contains("without a state directory"));
        assert_eq!(b.report(&v1::BootReportRequest { previous: 1, ..Default::default() }, "host", &live()).unwrap_err().code, ErrorCode::CapabilityUnavailable);
    }

    #[test]
    fn max_bytes_is_clamped() {
        assert_eq!(clamp_max(0), DEFAULT_MAX_BYTES);
        assert_eq!(clamp_max(10), 1024);
        assert_eq!(clamp_max(u32::MAX), MAX_MAX_BYTES);
    }
}
