//! Daemon config: `key = value` lines, `#` comments. Separate from code; no secrets.
//!
//! Any problem (unreadable file, bad value, unknown key) is reported and the daemon
//! falls back to safe defaults for that key — a corrupt config must never stop the
//! device from booting, and must never silently enable anything.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

impl LogLevel {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "error" => Some(Self::Error),
            "warn" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            _ => None,
        }
    }
    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub enabled: bool,
    pub autostart: bool,
    pub log_level: LogLevel,
    pub max_connections: usize,
    pub webui_enabled: bool,
    pub diagnostics_enabled: bool,
    /// Seconds an app's connection waits for the user to answer the manager's prompt.
    pub prompt_timeout_secs: u64,
    /// `files.allow_protected`: lets fs writes touch /data/adb, /data/system and /data/misc.
    /// Never lifts `/`, /proc, /sys, /dev, the partitions, pseudo filesystems or mount points.
    pub files_allow_protected: bool,
    /// `source.<topic> = a,b,c`: diagnostics source chains (M5, docs/DIAGNOSTICS.md), topic
    /// name -> source names. Names are checked by the source layer (unknown ones are skipped
    /// with a warning); a runtime chain from `diag.sources.set` overrides these.
    pub source_chains: BTreeMap<String, Vec<String>>,
    /// `terminal.enabled` / `terminal.root` / `terminal.max_sessions` / `terminal.idle_timeout`
    /// (advanced tier, docs/TERMINAL.md). Off unless set.
    pub terminal: crate::terminal::TerminalConfig,
    /// `manager.allow_self_advanced`: whether the manager app may turn manager advanced mode on
    /// itself (`manager.advanced.set`). Default true; an invalid value means false (the
    /// restrictive choice). Host and root can always change it; turning it off is always allowed.
    pub manager_allow_self_advanced: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { enabled: true, autostart: true, log_level: LogLevel::Info, max_connections: 8, webui_enabled: false, diagnostics_enabled: false, prompt_timeout_secs: 30, files_allow_protected: false, source_chains: BTreeMap::new(), manager_allow_self_advanced: true, terminal: Default::default() }
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Parses config text. Returns the config plus human-readable problems to log.
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let p = parse_detailed(text);
    (p.config, p.problems)
}

/// [`parse`] plus the keys whose (last) value was invalid, so a reload can keep the running
/// value for them instead of the default (docs/SETTINGS.md "Applying changes").
pub struct Parsed {
    pub config: Config,
    pub problems: Vec<String>,
    /// Keys whose last active line had an invalid value (`source.<topic>` included).
    pub invalid: std::collections::BTreeSet<String>,
}

pub fn parse_detailed(text: &str) -> Parsed {
    let mut cfg = Config::default();
    let mut problems = Vec::new();
    let mut invalid = std::collections::BTreeSet::new();
    let mut seen = BTreeMap::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            problems.push(format!("line {}: expected `key = value`", n + 1));
            continue;
        };
        let (k, v) = (k.trim(), v.trim().trim_matches('"'));
        if seen.insert(k.to_string(), n + 1).is_some() {
            problems.push(format!("line {}: duplicate key `{k}`, later value wins", n + 1));
        }
        // A later valid line for the key makes it valid again.
        invalid.remove(k);
        let bad = |problems: &mut Vec<String>| problems.push(format!("line {}: invalid value `{v}` for `{k}`, using default", n + 1));
        let before = problems.len();
        match k {
            "daemon.enabled" => match parse_bool(v) {
                Some(b) => cfg.enabled = b,
                None => bad(&mut problems),
            },
            "daemon.autostart" => match parse_bool(v) {
                Some(b) => cfg.autostart = b,
                None => bad(&mut problems),
            },
            "daemon.log_level" => match LogLevel::parse(v) {
                Some(l) => cfg.log_level = l,
                None => bad(&mut problems),
            },
            "daemon.max_connections" => match v.parse::<usize>() {
                Ok(m) if (1..=64).contains(&m) => cfg.max_connections = m,
                _ => bad(&mut problems),
            },
            "webui.enabled" => match parse_bool(v) {
                Some(b) => cfg.webui_enabled = b,
                None => bad(&mut problems),
            },
            "diagnostics.enabled" => match parse_bool(v) {
                Some(b) => cfg.diagnostics_enabled = b,
                None => bad(&mut problems),
            },
            "grants.prompt_timeout" => match v.parse::<u64>() {
                Ok(t) if (5..=120).contains(&t) => cfg.prompt_timeout_secs = t,
                _ => bad(&mut problems),
            },
            "files.allow_protected" => match parse_bool(v) {
                Some(b) => cfg.files_allow_protected = b,
                None => bad(&mut problems),
            },
            "terminal.enabled" => match parse_bool(v) {
                Some(b) => cfg.terminal.enabled = b,
                None => bad(&mut problems),
            },
            "terminal.root" => match parse_bool(v) {
                Some(b) => cfg.terminal.root = b,
                None => bad(&mut problems),
            },
            "terminal.max_sessions" => match v.parse::<usize>() {
                Ok(m) if (1..=16).contains(&m) => cfg.terminal.max_sessions = m,
                _ => bad(&mut problems),
            },
            "terminal.idle_timeout" => match v.parse::<u64>() {
                Ok(t) if t <= 7 * 24 * 3600 => cfg.terminal.idle_timeout_secs = t,
                _ => bad(&mut problems),
            },
            "manager.allow_self_advanced" => match parse_bool(v) {
                Some(b) => cfg.manager_allow_self_advanced = b,
                None => {
                    // Fail restrictive: a typo must not leave self-enable on.
                    cfg.manager_allow_self_advanced = false;
                    problems.push(format!("line {}: invalid value `{v}` for `{k}`, using false", n + 1));
                }
            },
            other if other.starts_with("source.") => {
                let topic = &other["source.".len()..];
                let chain: Vec<String> = v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect();
                if crate::diag::Topic::parse(topic).is_none() {
                    problems.push(format!("line {}: unknown diagnostics topic in `{other}` ignored", n + 1));
                } else if chain.is_empty() {
                    bad(&mut problems);
                } else {
                    cfg.source_chains.insert(topic.to_string(), chain);
                }
            }
            other => {
                problems.push(format!("line {}: unknown key `{other}` ignored", n + 1));
                continue;
            }
        }
        if problems.len() > before {
            invalid.insert(k.to_string());
        }
    }
    Parsed { config: cfg, problems, invalid }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_default() {
        assert_eq!(parse(""), (Config::default(), vec![]));
    }

    #[test]
    fn valid_config() {
        let (c, p) = parse("# comment\ndaemon.enabled = false\ndaemon.log_level = debug\ndaemon.max_connections = 2\n");
        assert!(p.is_empty(), "{p:?}");
        assert!(!c.enabled);
        assert_eq!(c.log_level, LogLevel::Debug);
        assert_eq!(c.max_connections, 2);
    }

    #[test]
    fn garbage_falls_back_to_defaults_with_problems() {
        let (c, p) = parse("\u{0}\u{1}binary junk\ndaemon.max_connections = 99999\ndaemon.enabled = maybe\nfoo.bar = 1\n");
        assert_eq!(c, Config::default());
        assert_eq!(p.len(), 4, "{p:?}");
    }

    #[test]
    fn corrupt_config_never_enables_optional_features() {
        let (c, _) = parse("webui.enabled = ???\ndiagnostics.enabled\n");
        assert!(!c.webui_enabled && !c.diagnostics_enabled);
        let (c, p) = parse("files.allow_protected = maybe");
        assert!(!c.files_allow_protected && p.len() == 1);
    }

    #[test]
    fn source_chains() {
        let (c, p) = parse("source.battery = sysfs, android\nsource.thermal=dumpsys\nsource.weather = sysfs\nsource.display =\n");
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(c.source_chains.get("battery").unwrap(), &vec!["sysfs".to_string(), "android".to_string()]);
        assert_eq!(c.source_chains.get("thermal").unwrap(), &vec!["dumpsys".to_string()]);
        assert!(!c.source_chains.contains_key("weather") && !c.source_chains.contains_key("display"));
        assert!(Config::default().source_chains.is_empty());
    }

    #[test]
    fn terminal_is_off_unless_set() {
        let d = Config::default().terminal;
        assert!(!d.enabled && !d.root && d.max_sessions == 4 && d.idle_timeout_secs == 3600);
        let (c, p) = parse("terminal.enabled = true
terminal.root = yes
terminal.max_sessions = 2
terminal.idle_timeout = 0
");
        assert!(p.is_empty(), "{p:?}");
        assert!(c.terminal.root_enabled() && c.terminal.max_sessions == 2 && c.terminal.idle_timeout_secs == 0);
        // A corrupt value never switches the terminal on.
        let (c, p) = parse("terminal.enabled = maybe
terminal.root = 1
terminal.max_sessions = 99
terminal.idle_timeout = -1
");
        assert_eq!(p.len(), 3, "{p:?}");
        assert!(!c.terminal.shell_enabled() && !c.terminal.root_enabled(), "root alone does not enable it");
        assert_eq!(c.terminal.max_sessions, 4);
    }

    #[test]
    fn parse_detailed_names_the_invalid_keys() {
        let p = parse_detailed("daemon.log_level = loud
terminal.max_sessions = 0
terminal.max_sessions = 2
foo = 1
source.weather = x
manager.allow_self_advanced = ?
");
        let invalid: Vec<_> = p.invalid.iter().map(String::as_str).collect();
        // A later valid line repairs a key; unknown keys are problems, not invalid values.
        assert_eq!(invalid, ["daemon.log_level", "manager.allow_self_advanced", "source.weather"]);
        assert_eq!(p.problems.len(), 6, "{:?}", p.problems);
        assert_eq!(p.config.terminal.max_sessions, 2);
    }

    #[test]
    fn allow_protected_is_off_unless_set() {
        assert!(!Config::default().files_allow_protected);
        assert!(parse("files.allow_protected = true").0.files_allow_protected);
        assert!(!parse("files.allow_protected = false").0.files_allow_protected);
    }

    #[test]
    fn manager_self_advanced_defaults_on_and_fails_restrictive() {
        assert!(Config::default().manager_allow_self_advanced);
        assert!(!parse("manager.allow_self_advanced = false").0.manager_allow_self_advanced);
        assert!(parse("manager.allow_self_advanced = true").0.manager_allow_self_advanced);
        let (c, p) = parse("manager.allow_self_advanced = perhaps");
        assert!(!c.manager_allow_self_advanced);
        assert_eq!(p.len(), 1);
    }
}
