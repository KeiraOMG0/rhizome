//! Daemon settings: `settings.get` / `settings.set` (docs/SETTINGS.md).
//!
//! A whitelisted set of keys of the daemon config file can be read and changed through the
//! daemon, so the manager app can offer a Settings screen and the CLI `rhizome settings`.
//! The config file stays the single source of truth: a change rewrites one line of it
//! (comments and every other line are kept; tmp file + fsync + rename) and is applied to the
//! running daemon at once ("live" keys; the caller passes the function that pushes the new
//! values into the components). `daemon.enabled` / `daemon.autostart` are read when the daemon
//! starts ("next_start"). `settings.reload` (and the file watcher, watch.rs) re-reads a hand
//! edit and applies it the same way; an invalid value keeps the running value and is reported
//! (`manager.allow_self_advanced`: false, the restrictive choice), so a corrupt config never
//! enables anything.
//!
//! Who may change what is decided per key and per direction ([`authorize`]):
//! * `standard`: anyone holding `grants.manage` (host, root, the manager).
//! * `dangerous`: turning it on also needs the dangerous capability `settings.advanced` (the
//!   host/root name it in Hello; the manager gets it only through advanced mode, by name, after
//!   its device-credential check); turning it off needs only `grants.manage`.
//! * `restrict_only`: the manager may only choose the restrictive value; host/root either way.
//! * `host_only`: never the manager (see each key's reason); host/root, with
//!   `settings.advanced` for a dangerous value.
//!
//! Keys that are not listed (`source.<topic>`: use `diag.sources.set`; the reserved
//! `webui.enabled` / `diagnostics.enabled`) are refused.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock};

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;

use crate::config::{self, Config};

const GET: &str = "settings.get";
const SET: &str = "settings.set";
const RELOAD: &str = "settings.reload";
/// A config file larger than this is not rewritten (it is not a hand-written config).
const MAX_CONFIG: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Standard,
    Dangerous,
    RestrictOnly,
    HostOnly,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Standard => "standard",
            Class::Dangerous => "dangerous",
            Class::RestrictOnly => "restrict_only",
            Class::HostOnly => "host_only",
        }
    }
}

/// When a change takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applies {
    /// Pushed into the running daemon when saved (settings.set, settings.reload).
    Live,
    /// Read when the daemon starts (whether it runs, whether it starts at boot).
    NextStart,
}

impl Applies {
    pub fn as_str(self) -> &'static str {
        match self {
            Applies::Live => "live",
            Applies::NextStart => "next_start",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Bool,
    Int { min: u64, max: u64 },
    Enum(&'static [&'static str]),
}

#[derive(Debug)]
pub struct Key {
    pub name: &'static str,
    pub kind: Kind,
    pub class: Class,
    /// The value that needs `settings.advanced` (whoever sets it), if any.
    pub dangerous_value: Option<&'static str>,
    /// For `restrict_only`: the only value the manager may choose.
    pub restrictive_value: Option<&'static str>,
    pub description: &'static str,
    /// For `host_only`: why the manager may never change it.
    pub host_only_reason: &'static str,
    pub applies: Applies,
}

const fn key(name: &'static str, kind: Kind, class: Class, description: &'static str) -> Key {
    Key { name, kind, class, dangerous_value: None, restrictive_value: None, description, host_only_reason: "", applies: Applies::Live }
}

pub static KEYS: &[Key] = &[
    key("daemon.log_level", Kind::Enum(&["error", "warn", "info", "debug"]), Class::Standard, "How much the daemon writes to daemon.log."),
    key("grants.prompt_timeout", Kind::Int { min: 5, max: 120 }, Class::Standard, "Seconds an app waits for you to answer the access prompt."),
    key("daemon.max_connections", Kind::Int { min: 1, max: 64 }, Class::Standard, "Connections the daemon serves at once (apps, the manager, the PC)."),
    Key {
        dangerous_value: Some("true"),
        ..key("terminal.enabled", Kind::Bool, Class::Dangerous, "Offer the advanced-tier terminal (a shell as uid 2000; docs/TERMINAL.md). Still needs advanced mode for the manager.")
    },
    Key {
        dangerous_value: Some("true"),
        ..key("terminal.root", Kind::Bool, Class::Dangerous, "Also offer a root terminal (needs terminal.enabled).")
    },
    key("terminal.max_sessions", Kind::Int { min: 1, max: 16 }, Class::Standard, "Terminal sessions open at once."),
    key("terminal.idle_timeout", Kind::Int { min: 0, max: 7 * 24 * 3600 }, Class::Standard, "Seconds a terminal may stay idle before it is closed (0 = never)."),
    Key {
        restrictive_value: Some("false"),
        ..key(
            "manager.allow_self_advanced",
            Kind::Bool,
            Class::RestrictOnly,
            "Whether the manager app may turn advanced mode on by itself. The app may only turn this off; turning it back on needs the PC or root.",
        )
    },
    Key {
        dangerous_value: Some("true"),
        host_only_reason: "it lifts the protection of /data/adb (Rhizome's own config and grants), so an app holding files.write could rewrite its own permissions",
        ..key("files.allow_protected", Kind::Bool, Class::HostOnly, "Let file writes touch /data/adb, /data/system and /data/misc (boot-critical). Leave off.")
    },
    Key {
        host_only_reason: "turning the daemon off from the app would leave no way back from the app",
        applies: Applies::NextStart,
        ..key("daemon.enabled", Kind::Bool, Class::HostOnly, "Run the daemon at all (false: it exits at its next start; the running daemon keeps running).")
    },
    Key {
        host_only_reason: "turning autostart off from the app would leave no way back from the app after a reboot",
        applies: Applies::NextStart,
        ..key("daemon.autostart", Kind::Bool, Class::HostOnly, "Start the daemon at boot (read at the next boot).")
    },
];

pub fn find(name: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.name == name)
}

fn bool_str(b: bool) -> String {
    if b { "true" } else { "false" }.into()
}

/// The effective value of `key` in `c`, as the canonical string.
pub fn value_of(c: &Config, key: &str) -> String {
    match key {
        "daemon.log_level" => c.log_level.as_str().into(),
        "grants.prompt_timeout" => c.prompt_timeout_secs.to_string(),
        "daemon.max_connections" => c.max_connections.to_string(),
        "terminal.enabled" => bool_str(c.terminal.enabled),
        "terminal.root" => bool_str(c.terminal.root),
        "terminal.max_sessions" => c.terminal.max_sessions.to_string(),
        "terminal.idle_timeout" => c.terminal.idle_timeout_secs.to_string(),
        "manager.allow_self_advanced" => bool_str(c.manager_allow_self_advanced),
        "files.allow_protected" => bool_str(c.files_allow_protected),
        "daemon.enabled" => bool_str(c.enabled),
        "daemon.autostart" => bool_str(c.autostart),
        _ => String::new(),
    }
}

/// Copies the value of `key` from `src` into `dst` (the whitelisted keys only).
pub fn copy_key(dst: &mut Config, src: &Config, key: &str) {
    match key {
        "daemon.log_level" => dst.log_level = src.log_level,
        "grants.prompt_timeout" => dst.prompt_timeout_secs = src.prompt_timeout_secs,
        "daemon.max_connections" => dst.max_connections = src.max_connections,
        "terminal.enabled" => dst.terminal.enabled = src.terminal.enabled,
        "terminal.root" => dst.terminal.root = src.terminal.root,
        "terminal.max_sessions" => dst.terminal.max_sessions = src.terminal.max_sessions,
        "terminal.idle_timeout" => dst.terminal.idle_timeout_secs = src.terminal.idle_timeout_secs,
        "manager.allow_self_advanced" => dst.manager_allow_self_advanced = src.manager_allow_self_advanced,
        "files.allow_protected" => dst.files_allow_protected = src.files_allow_protected,
        "daemon.enabled" => dst.enabled = src.enabled,
        "daemon.autostart" => dst.autostart = src.autostart,
        _ => {}
    }
}

fn allowed_str(k: &Key) -> String {
    match k.kind {
        Kind::Bool => "true,false".into(),
        Kind::Int { min, max } => format!("{min}-{max}"),
        Kind::Enum(v) => v.join(","),
    }
}

fn kind_str(k: &Key) -> &'static str {
    match k.kind {
        Kind::Bool => "bool",
        Kind::Int { .. } => "int",
        Kind::Enum(_) => "enum",
    }
}

/// Checks and canonicalises a value for `k` (bools as true/false, ints in range, enum names).
pub fn normalize(k: &Key, value: &str) -> Result<String, String> {
    let v = value.trim();
    match k.kind {
        Kind::Bool => match v {
            "true" | "1" | "yes" | "on" => Ok("true".into()),
            "false" | "0" | "no" | "off" => Ok("false".into()),
            _ => Err(format!("`{v}` is not a boolean (true or false)")),
        },
        Kind::Int { min, max } => match v.parse::<u64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(n.to_string()),
            _ => Err(format!("`{v}` is not a number from {min} to {max}")),
        },
        Kind::Enum(names) => names.iter().find(|n| **n == v).map(|n| n.to_string()).ok_or_else(|| format!("`{v}` is not one of {}", names.join(", "))),
    }
}

fn is_host(peer_class: &str) -> bool {
    matches!(peer_class, "host" | "root")
}

/// Whether `peer_class` (holding `settings.advanced` or not) may set `k` to the canonical
/// `value`. Err = the reason.
pub fn authorize(k: &Key, value: &str, peer_class: &str, has_advanced: bool) -> Result<(), String> {
    if !is_host(peer_class) && peer_class != "manager" {
        return Err("only the host, root or the manager app may change daemon settings".into());
    }
    if peer_class == "manager" {
        match k.class {
            Class::HostOnly => return Err(format!("`{}` can only be changed from the PC or as root: {}", k.name, k.host_only_reason)),
            Class::RestrictOnly if Some(value) != k.restrictive_value => {
                return Err(format!("the manager may only set `{}` to {}; change it from the PC (rhizome settings set {} {value})", k.name, k.restrictive_value.unwrap_or("?"), k.name));
            }
            _ => {}
        }
    }
    if k.dangerous_value == Some(value) && !has_advanced {
        let how = if peer_class == "manager" { "turn on advanced mode with settings.advanced ticked" } else { "the CLI asks for it with `rhizome settings set`" };
        return Err(format!("setting `{}` to {value} needs the dangerous capability settings.advanced ({how})", k.name));
    }
    Ok(())
}

/// Why this peer cannot change `k` (or can only one way); empty when it can freely.
fn note_for(k: &Key, peer_class: &str, has_advanced: bool) -> (bool, String) {
    if !is_host(peer_class) && peer_class != "manager" {
        return (false, "only the host, root or the manager app may change daemon settings".into());
    }
    if peer_class == "manager" {
        match k.class {
            Class::HostOnly => return (false, format!("only from the PC or as root: {}", k.host_only_reason)),
            Class::RestrictOnly => return (true, format!("the app may only set it to {}", k.restrictive_value.unwrap_or("?"))),
            _ => {}
        }
    }
    match k.dangerous_value {
        Some(v) if !has_advanced => (true, format!("setting it to {v} needs settings.advanced")),
        _ => (true, String::new()),
    }
}

/// Whether `line` is an active `key = ...` line for `key`.
fn active_key(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    t.split_once('=').map(|(k, _)| k.trim())
}

/// Whether `line` is a commented-out `# key = ...` line for `key`.
fn commented_key(line: &str, key: &str) -> bool {
    let t = line.trim_start();
    let Some(rest) = t.strip_prefix('#') else { return false };
    matches!(rest.split_once('='), Some((k, _)) if k.trim() == key)
}

/// Sets `key = value` in config text: replaces the last active line for the key (the one that
/// wins), else adds the line after a commented-out `# key = ...` line, else at the end. Every
/// other line is kept as it was.
pub fn set_in_text(text: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let new_line = format!("{key} = {value}");
    if let Some(i) = lines.iter().rposition(|l| active_key(l) == Some(key)) {
        lines[i] = new_line;
    } else if let Some(i) = lines.iter().rposition(|l| commented_key(l, key)) {
        lines.insert(i + 1, new_line);
    } else {
        lines.push(new_line);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn has_active_line(text: &str, key: &str) -> bool {
    text.lines().any(|l| active_key(l) == Some(key))
}

/// Pushes a new running config into the daemon's components: `(old, new)` -> what it did
/// beyond the value changes (e.g. "closed 1 open root terminal session(s)"), for the answer
/// and the log. Called with the settings lock held, before the new config becomes `running`.
pub type Apply<'a> = &'a dyn Fn(&Config, &Config) -> Vec<String>;

/// The daemon side: the config path and the config the running daemon uses now.
pub struct Settings {
    pub path: Option<PathBuf>,
    running: RwLock<Config>,
    lock: Mutex<()>,
    /// Whether the file watcher (watch.rs) is running.
    watching: AtomicBool,
    /// The file's problems as last logged by the watcher (logged again only when they change).
    reported: Mutex<Vec<String>>,
}

impl Settings {
    pub fn new(path: Option<PathBuf>, running: Config) -> Self {
        Self { path, running: RwLock::new(running), lock: Mutex::new(()), watching: AtomicBool::new(false), reported: Mutex::new(Vec::new()) }
    }

    /// `problems` unless they are the ones reported last time (the watcher sees the file after
    /// every save, including the daemon's own; the same problems need not be logged again).
    pub fn changed_problems(&self, problems: Vec<String>) -> Vec<String> {
        let mut last = self.reported.lock().unwrap_or_else(|p| p.into_inner());
        if *last == problems {
            return Vec::new();
        }
        *last = problems.clone();
        problems
    }

    /// The config in force now (live keys as last applied; next-start keys as at the start).
    pub fn running(&self) -> Config {
        self.running.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn set_watching(&self, on: bool) {
        self.watching.store(on, Ordering::SeqCst);
    }

    fn read_text(&self, op: &str) -> Result<String, ApiError> {
        let Some(p) = &self.path else { return Ok(String::new()) };
        match std::fs::symlink_metadata(p) {
            Ok(m) if !m.is_file() => return Err(ApiError::new(ErrorCode::PermissionDenied, op, "the config path is not a regular file; edit it by hand").target(p.to_string_lossy())),
            Ok(m) if m.len() > MAX_CONFIG => return Err(ApiError::new(ErrorCode::InvalidRequest, op, "the config file is too large to rewrite").target(p.to_string_lossy())),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
            Err(e) => return Err(ApiError::new(ErrorCode::Internal, op, format!("cannot read the config: {e}")).target(p.to_string_lossy())),
        }
        std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| ApiError::new(ErrorCode::Internal, op, format!("cannot read the config: {e}")).target(p.to_string_lossy()))
    }

    /// What the file asks for, as the daemon would apply it: an invalid value keeps the running
    /// value (`manager.allow_self_advanced`: false, as the parser decides), a `source.<topic>`
    /// line with an unusable chain keeps the running chain. Plus the parse problems.
    fn wanted(&self, text: &str) -> (Config, Vec<String>) {
        let parsed = config::parse_detailed(text);
        let running = self.running();
        let mut c = parsed.config;
        for k in KEYS {
            if parsed.invalid.contains(k.name) && k.name != "manager.allow_self_advanced" {
                copy_key(&mut c, &running, k.name);
            }
        }
        for key in &parsed.invalid {
            if let Some(topic) = key.strip_prefix("source.") {
                if let Some(chain) = running.source_chains.get(topic) {
                    c.source_chains.insert(topic.to_string(), chain.clone());
                }
            }
        }
        // At start an invalid value means the default; here the running value stays.
        let problems = parsed.problems.into_iter().map(|p| p.replace(", using default", ", keeping the running value")).collect();
        (c, problems)
    }

    /// Makes `target`'s live keys (only `only`, if given; else also the diagnostics source
    /// chains) the running config: the components first (`apply`), then `running`. Returns the
    /// lines describing what changed. Call with `self.lock` held.
    fn apply_locked(&self, target: &Config, apply: Apply<'_>, only: Option<&str>) -> Vec<String> {
        let old = self.running();
        let mut new = old.clone();
        match only {
            Some(k) => copy_key(&mut new, target, k),
            None => {
                for k in KEYS.iter().filter(|k| k.applies == Applies::Live) {
                    copy_key(&mut new, target, k.name);
                }
                new.source_chains = target.source_chains.clone();
            }
        }
        if new == old {
            return Vec::new();
        }
        let mut lines: Vec<String> = KEYS
            .iter()
            .filter(|k| value_of(&old, k.name) != value_of(&new, k.name))
            .map(|k| format!("{}: {} -> {}", k.name, value_of(&old, k.name), value_of(&new, k.name)))
            .collect();
        if old.source_chains != new.source_chains {
            lines.push("diagnostics source chains (source.<topic>) replaced".into());
        }
        lines.extend(apply(&old, &new));
        *self.running.write().unwrap_or_else(|p| p.into_inner()) = new;
        lines
    }

    /// The list for this session; `changed` names the key a set just changed, `applied` what
    /// a set or reload applied.
    fn list(&self, op: &str, peer_class: &str, has_advanced: bool, changed: &str, applied: Vec<String>) -> Result<v1::SettingsList, ApiError> {
        let text = self.read_text(op)?;
        let (file, problems) = self.wanted(&text);
        let running_cfg = self.running();
        let mut pending = running_cfg.source_chains != file.source_chains;
        let settings = KEYS
            .iter()
            .map(|k| {
                let value = value_of(&file, k.name);
                let running = value_of(&running_cfg, k.name);
                pending |= k.applies == Applies::Live && value != running;
                let (settable, note) = note_for(k, peer_class, has_advanced);
                v1::SettingEntry {
                    key: k.name.into(),
                    value,
                    running,
                    default_value: value_of(&Config::default(), k.name),
                    kind: kind_str(k).into(),
                    allowed: allowed_str(k),
                    class: k.class.as_str().into(),
                    description: k.description.into(),
                    settable: settable && self.path.is_some(),
                    set_in_file: has_active_line(&text, k.name),
                    note: if self.path.is_none() { "the daemon was started without --config".into() } else { note },
                    applies: k.applies.as_str().into(),
                }
            })
            .collect();
        Ok(v1::SettingsList {
            settings,
            config_path: self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            writable: self.path.is_some(),
            // Every key applies live or is a start-time key by nature: nothing needs a restart.
            restart_required: false,
            problems,
            changed_key: changed.into(),
            live_apply: true,
            applied,
            watching: self.watching.load(Ordering::SeqCst),
            reload_pending: pending,
        })
    }

    pub fn get(&self, peer_class: &str, has_advanced: bool) -> Result<v1::SettingsList, ApiError> {
        self.list(GET, peer_class, has_advanced, "", Vec::new())
    }

    pub fn set(&self, r: &v1::SettingsSetRequest, peer_class: &str, has_advanced: bool, apply: Apply<'_>) -> Result<v1::SettingsList, ApiError> {
        let name = r.key.trim();
        let Some(k) = find(name) else {
            let why = if name.starts_with("source.") {
                "diagnostics source chains are changed with diag.sources.set (rhizome device sources set)".to_string()
            } else {
                format!("`{name}` is not a setting that can be changed through the daemon (see docs/SETTINGS.md)")
            };
            return Err(ApiError::new(ErrorCode::InvalidRequest, SET, why).target(name));
        };
        let value = normalize(k, &r.value).map_err(|e| ApiError::new(ErrorCode::InvalidRequest, SET, e).target(name))?;
        authorize(k, &value, peer_class, has_advanced).map_err(|e| {
            let mut err = ApiError::new(ErrorCode::PermissionDenied, SET, e).target(name);
            if k.dangerous_value == Some(value.as_str()) && !has_advanced {
                err = err.capability("settings.advanced");
            }
            err
        })?;
        let Some(path) = self.path.clone() else {
            return Err(ApiError::new(ErrorCode::CapabilityUnavailable, SET, "the daemon was started without --config; there is no config file to change").target(name));
        };
        let guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let text = self.read_text(SET)?;
        let new_text = set_in_text(&text, k.name, &value);
        // The new file must say exactly what was asked (no other key changes meaning).
        let (before, _) = config::parse(&text);
        let (after, _) = config::parse(&new_text);
        if value_of(&after, k.name) != value || KEYS.iter().any(|o| o.name != k.name && value_of(&before, o.name) != value_of(&after, o.name)) {
            return Err(ApiError::new(ErrorCode::Internal, SET, "the rewritten config would not read back as requested; edit it by hand").target(name));
        }
        write_atomic(&path, new_text.as_bytes()).map_err(|e| ApiError::new(ErrorCode::Internal, SET, format!("cannot write the config: {e}")).target(path.to_string_lossy()))?;
        // Saved: apply this key now (only this one; other hand edits wait for a reload).
        let applied = match k.applies {
            Applies::Live => self.apply_locked(&after, apply, Some(k.name)),
            Applies::NextStart => Vec::new(),
        };
        drop(guard);
        self.list(SET, peer_class, has_advanced, k.name, applied)
    }

    /// Re-reads the config file and applies every live key (and the source chains) that differs
    /// from the running config. Returns (applied, problems); nothing changes on a read error.
    pub fn reload_apply(&self, apply: Apply<'_>) -> Result<(Vec<String>, Vec<String>), ApiError> {
        if self.path.is_none() {
            return Err(ApiError::new(ErrorCode::CapabilityUnavailable, RELOAD, "the daemon was started without --config; there is no config file to read"));
        }
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let text = self.read_text(RELOAD)?;
        let (target, problems) = self.wanted(&text);
        Ok((self.apply_locked(&target, apply, None), problems))
    }

    /// `settings.reload`: [`Settings::reload_apply`], answered with the list.
    pub fn reload(&self, peer_class: &str, has_advanced: bool, apply: Apply<'_>) -> Result<v1::SettingsList, ApiError> {
        let (applied, _) = self.reload_apply(apply)?;
        self.list(RELOAD, peer_class, has_advanced, "", applied)
    }
}

/// Writes `bytes` to `path` through a temporary file in the same directory (0600, created
/// exclusively, never following a symlink), fsync, then rename over the target.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or_else(|| std::io::Error::other("the config path has no directory"))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("config");
    let tmp = dir.join(format!(".{name}.rhizome-tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let res = (|| {
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_CONF: &str = include_str!("../../../module/config/daemon.conf");

    #[test]
    fn every_key_reads_back_from_its_default_and_parses() {
        let d = Config::default();
        for k in KEYS {
            let v = value_of(&d, k.name);
            assert!(!v.is_empty(), "{}", k.name);
            assert_eq!(normalize(k, &v).unwrap(), v, "{}", k.name);
            // Setting the default in the shipped config keeps it a valid config.
            let t = set_in_text(DEFAULT_CONF, k.name, &v);
            let (c, p) = config::parse(&t);
            assert!(p.is_empty(), "{}: {p:?}", k.name);
            assert_eq!(value_of(&c, k.name), v);
        }
    }

    #[test]
    fn set_in_text_keeps_comments_and_uses_the_commented_slot() {
        let t = set_in_text(DEFAULT_CONF, "terminal.enabled", "true");
        assert_eq!(t.lines().count(), DEFAULT_CONF.lines().count() + 1);
        let i = t.lines().position(|l| l == "terminal.enabled = true").unwrap();
        assert_eq!(t.lines().nth(i - 1).unwrap(), "# terminal.enabled = false");
        // Replacing an active line keeps the line count.
        let t2 = set_in_text(&t, "terminal.enabled", "false");
        assert_eq!(t2.lines().count(), t.lines().count());
        assert!(t2.contains("\nterminal.enabled = false\n"));
        assert!(!config::parse(&t2).0.terminal.enabled);
        // The last active line (the one that wins) is the one replaced.
        let dup = "daemon.log_level = warn\ndaemon.log_level = error\n";
        let t3 = set_in_text(dup, "daemon.log_level", "debug");
        assert_eq!(t3, "daemon.log_level = warn\ndaemon.log_level = debug\n");
        assert_eq!(config::parse(&t3).0.log_level.as_str(), "debug");
        // A missing key is appended; text without a final newline gets one.
        assert_eq!(set_in_text("# hi", "terminal.root", "true"), "# hi\nterminal.root = true\n");
        assert_eq!(set_in_text("", "terminal.root", "true"), "terminal.root = true\n");
        // `# terminal.enabledx = ` is not the slot for terminal.enabled.
        assert_eq!(set_in_text("# terminal.enabledx = 1\n", "terminal.enabled", "true"), "# terminal.enabledx = 1\nterminal.enabled = true\n");
    }

    #[test]
    fn normalize_values() {
        let b = find("terminal.enabled").unwrap();
        assert_eq!(normalize(b, " on ").unwrap(), "true");
        assert_eq!(normalize(b, "0").unwrap(), "false");
        assert!(normalize(b, "maybe").is_err());
        let i = find("grants.prompt_timeout").unwrap();
        assert_eq!(normalize(i, "030").unwrap(), "30");
        assert!(normalize(i, "4").is_err() && normalize(i, "121").is_err() && normalize(i, "-1").is_err());
        let e = find("daemon.log_level").unwrap();
        assert_eq!(normalize(e, "debug").unwrap(), "debug");
        assert!(normalize(e, "DEBUG").is_err());
    }

    #[test]
    fn who_may_set_what() {
        let term = find("terminal.enabled").unwrap();
        // the manager: off always, on only with settings.advanced
        assert!(authorize(term, "false", "manager", false).is_ok());
        assert!(authorize(term, "true", "manager", false).unwrap_err().contains("settings.advanced"));
        assert!(authorize(term, "true", "manager", true).is_ok());
        // host: the same rule (the CLI names settings.advanced for it)
        assert!(authorize(term, "true", "host", false).is_err());
        assert!(authorize(term, "true", "host", true).is_ok());
        // restrict-only
        let selfadv = find("manager.allow_self_advanced").unwrap();
        assert!(authorize(selfadv, "false", "manager", false).is_ok());
        assert!(authorize(selfadv, "true", "manager", true).is_err(), "not even with settings.advanced");
        assert!(authorize(selfadv, "true", "host", false).is_ok());
        // host-only
        for name in ["files.allow_protected", "daemon.enabled", "daemon.autostart"] {
            let k = find(name).unwrap();
            assert!(authorize(k, "false", "manager", true).is_err(), "{name}");
            assert!(authorize(k, "true", "manager", true).is_err(), "{name}");
        }
        let prot = find("files.allow_protected").unwrap();
        assert!(authorize(prot, "true", "root", false).is_err());
        assert!(authorize(prot, "true", "root", true).is_ok());
        assert!(authorize(prot, "false", "root", false).is_ok());
        assert!(authorize(find("daemon.enabled").unwrap(), "false", "host", false).is_ok());
        // standard
        let lvl = find("daemon.log_level").unwrap();
        assert!(authorize(lvl, "debug", "manager", false).is_ok());
        // nobody else
        for p in ["app", "shell", ""] {
            assert!(authorize(lvl, "debug", p, true).is_err(), "{p}");
        }
    }

    #[test]
    fn unlisted_keys_are_not_settings() {
        for name in ["source.battery", "webui.enabled", "diagnostics.enabled", "daemon.socket", ""] {
            assert!(find(name).is_none(), "{name}");
        }
        // every listed key is one the config parser knows (no silent "unknown key")
        for k in KEYS {
            let (_, p) = config::parse(&format!("{} = {}", k.name, value_of(&Config::default(), k.name)));
            assert!(p.is_empty(), "{}: {p:?}", k.name);
        }
        // only the terminal and files.allow_protected need settings.advanced
        let dangerous: Vec<_> = KEYS.iter().filter(|k| k.dangerous_value.is_some()).map(|k| k.name).collect();
        assert_eq!(dangerous, ["terminal.enabled", "terminal.root", "files.allow_protected"]);
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rhizome-settings-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An `apply` that records every call (old -> new) and reports one line.
    type Calls = std::sync::Arc<Mutex<Vec<(Config, Config)>>>;

    fn recorder() -> (Calls, impl Fn(&Config, &Config) -> Vec<String>) {
        let calls = std::sync::Arc::new(Mutex::new(Vec::new()));
        let c = calls.clone();
        (calls, move |old: &Config, new: &Config| {
            c.lock().unwrap().push((old.clone(), new.clone()));
            vec!["components updated".to_string()]
        })
    }

    fn set_req(key: &str, value: &str) -> v1::SettingsSetRequest {
        v1::SettingsSetRequest { key: key.into(), value: value.into() }
    }

    #[test]
    fn set_rewrites_the_file_and_applies_it_live() {
        let d = tmp_dir("set");
        let p = d.join("config");
        std::fs::write(&p, DEFAULT_CONF).unwrap();
        let s = Settings::new(Some(p.clone()), config::parse(DEFAULT_CONF).0);
        let (calls, apply) = recorder();
        let l = s.get("manager", false).unwrap();
        assert!(!l.restart_required && l.writable && l.live_apply && !l.reload_pending);
        let term = l.settings.iter().find(|e| e.key == "terminal.enabled").unwrap();
        assert_eq!((term.value.as_str(), term.class.as_str(), term.settable, term.applies.as_str()), ("false", "dangerous", true, "live"));
        assert!(term.note.contains("settings.advanced"));
        let prot = l.settings.iter().find(|e| e.key == "files.allow_protected").unwrap();
        assert!(!prot.settable && prot.note.contains("PC"));

        let e = s.set(&set_req("terminal.enabled", "true"), "manager", false, &apply).unwrap_err();
        assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "settings.advanced"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), DEFAULT_CONF, "a refusal changes nothing");
        assert!(calls.lock().unwrap().is_empty(), "nor applies anything");

        let l = s.set(&set_req("terminal.enabled", "yes"), "manager", true, &apply).unwrap();
        assert_eq!(l.changed_key, "terminal.enabled");
        assert!(!l.restart_required && !l.reload_pending);
        assert_eq!(l.applied, vec!["terminal.enabled: false -> true", "components updated"]);
        let e = l.settings.iter().find(|e| e.key == "terminal.enabled").unwrap();
        assert_eq!((e.value.as_str(), e.running.as_str(), e.set_in_file), ("true", "true", true));
        assert!(config::parse(&std::fs::read_to_string(&p).unwrap()).0.terminal.enabled);
        assert!(s.running().terminal.enabled);
        {
            let c = calls.lock().unwrap();
            assert_eq!(c.len(), 1);
            assert!(!c[0].0.terminal.enabled && c[0].1.terminal.enabled);
        }
        // The same value again: saved, nothing to apply.
        assert!(s.set(&set_req("terminal.enabled", "true"), "manager", true, &apply).unwrap().applied.is_empty());
        assert_eq!(calls.lock().unwrap().len(), 1);

        let e = s.set(&set_req("source.battery", "sysfs"), "host", true, &apply).unwrap_err();
        assert!(e.reason.contains("diag.sources.set"));
        let e = s.set(&set_req("grants.prompt_timeout", "500"), "host", true, &apply).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidRequest);
        // a missing file is created
        std::fs::remove_file(&p).unwrap();
        s.set(&set_req("daemon.log_level", "debug"), "root", false, &apply).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "daemon.log_level = debug\n");
        assert_eq!(s.running().log_level.as_str(), "debug");
        // no temporary file is left behind
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_live_key_is_applied_by_set() {
        let d = tmp_dir("everykey");
        let p = d.join("config");
        let s = Settings::new(Some(p.clone()), Config::default());
        let (calls, apply) = recorder();
        let changes = [
            ("daemon.log_level", "debug"),
            ("grants.prompt_timeout", "60"),
            ("daemon.max_connections", "3"),
            ("terminal.enabled", "true"),
            ("terminal.root", "true"),
            ("terminal.max_sessions", "2"),
            ("terminal.idle_timeout", "0"),
            ("manager.allow_self_advanced", "false"),
            ("files.allow_protected", "true"),
        ];
        for (i, (key, value)) in changes.iter().enumerate() {
            let l = s.set(&set_req(key, value), "host", true, &apply).unwrap();
            assert_eq!(l.applied[0], format!("{key}: {} -> {value}", value_of(&Config::default(), key)), "{key}");
            assert_eq!(value_of(&s.running(), key), *value, "{key}");
            let c = calls.lock().unwrap();
            assert_eq!(c.len(), i + 1, "{key}");
            assert_eq!(value_of(&c[i].1, key), *value, "{key}: the components got the new value");
        }
        // Start-time keys are saved, not applied: the running daemon keeps running.
        for (key, value) in [("daemon.enabled", "false"), ("daemon.autostart", "false")] {
            let l = s.set(&set_req(key, value), "host", true, &apply).unwrap();
            assert!(l.applied.is_empty(), "{key}");
            let e = l.settings.iter().find(|e| e.key == key).unwrap();
            assert_eq!((e.value.as_str(), e.running.as_str(), e.applies.as_str()), ("false", "true", "next_start"));
            assert!(!l.restart_required && !l.reload_pending, "a start-time key needs no restart or reload");
        }
        assert_eq!(calls.lock().unwrap().len(), changes.len());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reload_applies_a_hand_edit_and_reports_it() {
        let d = tmp_dir("reload");
        let p = d.join("config");
        std::fs::write(&p, DEFAULT_CONF).unwrap();
        let s = Settings::new(Some(p.clone()), config::parse(DEFAULT_CONF).0);
        let (calls, apply) = recorder();
        // Nothing changed: nothing applied, no call.
        let l = s.reload("host", false, &apply).unwrap();
        assert!(l.applied.is_empty() && calls.lock().unwrap().is_empty());
        // A hand edit: pending until reloaded.
        std::fs::write(&p, format!("{DEFAULT_CONF}\ndaemon.log_level = warn\nterminal.max_sessions = 9\nsource.battery = sysfs\ndaemon.autostart = false\n")).unwrap();
        let l = s.get("host", false).unwrap();
        assert!(l.reload_pending && !l.restart_required);
        let l = s.reload("host", false, &apply).unwrap();
        assert_eq!(l.applied, vec!["daemon.log_level: info -> warn", "terminal.max_sessions: 4 -> 9", "diagnostics source chains (source.<topic>) replaced", "components updated"]);
        assert!(!l.reload_pending);
        let r = s.running();
        assert_eq!((r.log_level.as_str(), r.terminal.max_sessions), ("warn", 9));
        assert_eq!(r.source_chains.get("battery").unwrap(), &vec!["sysfs".to_string()]);
        assert!(r.autostart, "a start-time key is not applied by a reload");
        // Removing the lines goes back to the defaults.
        std::fs::write(&p, DEFAULT_CONF).unwrap();
        let (applied, problems) = s.reload_apply(&apply).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(applied.len(), 4, "{applied:?}");
        assert!(s.running().source_chains.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_invalid_hand_edit_keeps_the_running_value_and_never_enables_anything() {
        let d = tmp_dir("invalid");
        let p = d.join("config");
        let start = "terminal.enabled = true\nterminal.max_sessions = 3\ndaemon.log_level = debug\nmanager.allow_self_advanced = true\nsource.battery = sysfs\n";
        std::fs::write(&p, start).unwrap();
        let s = Settings::new(Some(p.clone()), config::parse(start).0);
        let (calls, apply) = recorder();
        // Garbage for every key: the running values stay (not the defaults), except
        // allow_self_advanced, which fails restrictive; dangerous keys are never switched on.
        std::fs::write(&p, "terminal.enabled = maybe\nterminal.root = ???\nterminal.max_sessions = 99\ndaemon.log_level = loud\nmanager.allow_self_advanced = perhaps\nfiles.allow_protected = sure\nsource.battery =\n\0\x01junk\n").unwrap();
        let (applied, problems) = s.reload_apply(&apply).unwrap();
        assert_eq!(applied, vec!["manager.allow_self_advanced: true -> false", "components updated"]);
        assert_eq!(problems.len(), 8, "{problems:?}");
        let r = s.running();
        assert!(r.terminal.enabled && !r.terminal.root && !r.files_allow_protected && !r.manager_allow_self_advanced);
        assert_eq!((r.terminal.max_sessions, r.log_level.as_str()), (3, "debug"));
        assert_eq!(r.source_chains.get("battery").unwrap(), &vec!["sysfs".to_string()], "an empty chain keeps the running one");
        let l = s.get("host", true).unwrap();
        assert!(!l.reload_pending, "invalid lines are reported, not pending");
        assert_eq!(l.problems.len(), 8);
        assert_eq!(l.settings.iter().find(|e| e.key == "terminal.max_sessions").unwrap().value, "3");
        // A later valid line for the same key wins over an earlier bad one.
        std::fs::write(&p, "terminal.max_sessions = x\nterminal.max_sessions = 5\n").unwrap();
        s.reload_apply(&apply).unwrap();
        assert_eq!(s.running().terminal.max_sessions, 5);
        assert_eq!(calls.lock().unwrap().len(), 2);
        // An unreadable config (a directory) changes nothing.
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert!(s.reload_apply(&apply).is_err());
        assert_eq!(s.running().terminal.max_sessions, 5);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_same_problems_are_reported_once() {
        let s = Settings::new(None, Config::default());
        let p = vec!["line 1: x".to_string()];
        assert_eq!(s.changed_problems(p.clone()), p);
        assert!(s.changed_problems(p.clone()).is_empty());
        assert!(s.changed_problems(vec![]).is_empty(), "no problems: nothing to log");
        assert_eq!(s.changed_problems(p.clone()), p, "back again: logged again");
    }

    #[test]
    fn without_a_config_path_nothing_is_settable() {
        let s = Settings::new(None, Config::default());
        let l = s.get("host", true).unwrap();
        assert!(!l.writable && l.settings.iter().all(|e| !e.settable));
        let e = s.set(&set_req("daemon.log_level", "debug"), "host", true, &|_, _| vec![]).unwrap_err();
        assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
        assert_eq!(s.reload("host", true, &|_, _| vec![]).unwrap_err().code, ErrorCode::CapabilityUnavailable);
    }
}
