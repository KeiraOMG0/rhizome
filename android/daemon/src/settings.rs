//! Daemon settings: `settings.get` / `settings.set` (docs/SETTINGS.md).
//!
//! A whitelisted set of keys of the daemon config file can be read and changed through the
//! daemon, so the manager app can offer a Settings screen and the CLI `rhizome settings`.
//! The config file stays the single source of truth: a change rewrites one line of it
//! (comments and every other line are kept; tmp file + fsync + rename) and applies when the
//! daemon next starts, like a hand edit. Nothing is applied live.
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
use std::sync::Mutex;

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;

use crate::config::{self, Config};

const GET: &str = "settings.get";
const SET: &str = "settings.set";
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
}

const fn key(name: &'static str, kind: Kind, class: Class, description: &'static str) -> Key {
    Key { name, kind, class, dangerous_value: None, restrictive_value: None, description, host_only_reason: "" }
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
        ..key("daemon.enabled", Kind::Bool, Class::HostOnly, "Run the daemon at all (false: it exits at its next start).")
    },
    Key {
        host_only_reason: "turning autostart off from the app would leave no way back from the app after a reboot",
        ..key("daemon.autostart", Kind::Bool, Class::HostOnly, "Start the daemon at boot.")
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

/// The daemon side: the config path and the config the running daemon was started with.
pub struct Settings {
    pub path: Option<PathBuf>,
    pub running: Config,
    lock: Mutex<()>,
}

impl Settings {
    pub fn new(path: Option<PathBuf>, running: Config) -> Self {
        Self { path, running, lock: Mutex::new(()) }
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

    /// The list for this session; `changed` names the key a set just changed.
    fn list(&self, op: &str, peer_class: &str, has_advanced: bool, changed: &str) -> Result<v1::SettingsList, ApiError> {
        let text = self.read_text(op)?;
        let (file, problems) = config::parse(&text);
        let mut restart = false;
        let settings = KEYS
            .iter()
            .map(|k| {
                let value = value_of(&file, k.name);
                let running = value_of(&self.running, k.name);
                restart |= value != running;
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
                }
            })
            .collect();
        Ok(v1::SettingsList {
            settings,
            config_path: self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            writable: self.path.is_some(),
            restart_required: restart,
            problems,
            changed_key: changed.into(),
        })
    }

    pub fn get(&self, peer_class: &str, has_advanced: bool) -> Result<v1::SettingsList, ApiError> {
        self.list(GET, peer_class, has_advanced, "")
    }

    pub fn set(&self, r: &v1::SettingsSetRequest, peer_class: &str, has_advanced: bool) -> Result<v1::SettingsList, ApiError> {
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
        drop(guard);
        self.list(SET, peer_class, has_advanced, k.name)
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

    #[test]
    fn set_rewrites_the_file_and_reports_restart() {
        let d = tmp_dir("set");
        let p = d.join("config");
        std::fs::write(&p, DEFAULT_CONF).unwrap();
        let s = Settings::new(Some(p.clone()), config::parse(DEFAULT_CONF).0);
        let l = s.get("manager", false).unwrap();
        assert!(!l.restart_required && l.writable);
        let term = l.settings.iter().find(|e| e.key == "terminal.enabled").unwrap();
        assert_eq!((term.value.as_str(), term.class.as_str(), term.settable), ("false", "dangerous", true));
        assert!(term.note.contains("settings.advanced"));
        let prot = l.settings.iter().find(|e| e.key == "files.allow_protected").unwrap();
        assert!(!prot.settable && prot.note.contains("PC"));

        let e = s.set(&v1::SettingsSetRequest { key: "terminal.enabled".into(), value: "true".into() }, "manager", false).unwrap_err();
        assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "settings.advanced"));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), DEFAULT_CONF, "a refusal changes nothing");

        let l = s.set(&v1::SettingsSetRequest { key: "terminal.enabled".into(), value: "yes".into() }, "manager", true).unwrap();
        assert_eq!(l.changed_key, "terminal.enabled");
        assert!(l.restart_required);
        let e = l.settings.iter().find(|e| e.key == "terminal.enabled").unwrap();
        assert_eq!((e.value.as_str(), e.running.as_str(), e.set_in_file), ("true", "false", true));
        assert!(config::parse(&std::fs::read_to_string(&p).unwrap()).0.terminal.enabled);

        let e = s.set(&v1::SettingsSetRequest { key: "source.battery".into(), value: "sysfs".into() }, "host", true).unwrap_err();
        assert!(e.reason.contains("diag.sources.set"));
        let e = s.set(&v1::SettingsSetRequest { key: "grants.prompt_timeout".into(), value: "500".into() }, "host", true).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidRequest);
        // a missing file is created
        std::fs::remove_file(&p).unwrap();
        s.set(&v1::SettingsSetRequest { key: "daemon.log_level".into(), value: "debug".into() }, "root", false).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "daemon.log_level = debug\n");
        // no temporary file is left behind
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn without_a_config_path_nothing_is_settable() {
        let s = Settings::new(None, Config::default());
        let l = s.get("host", true).unwrap();
        assert!(!l.writable && l.settings.iter().all(|e| !e.settable));
        let e = s.set(&v1::SettingsSetRequest { key: "daemon.log_level".into(), value: "debug".into() }, "host", true).unwrap_err();
        assert_eq!(e.code, ErrorCode::CapabilityUnavailable);
    }
}
