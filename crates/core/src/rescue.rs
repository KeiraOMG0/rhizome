//! Boot & rescue (docs/RESCUE.md): the pieces shared by the daemon (`rescue.*`) and the CLI's
//! offline fallback (`rhizome rescue` over adb when the daemon is down), so both plan the same
//! changes and read and write the same undo record.
//!
//! Everything here is pure: no filesystem access. The daemon applies a plan with syscalls, the
//! CLI with a generated root shell script.

use serde::{Deserialize, Serialize};

use rhizome_protocol::v1;

/// Rhizome's state directory on the device.
pub const STATE_DIR: &str = "/data/adb/rhizome";
/// Kill switch: while this file exists the supervisor does not start (or restart) the daemon.
pub const KILLSWITCH: &str = "/data/adb/rhizome/disable";
/// Reboot-loop guard counter written by the module's service.sh.
pub const BOOT_GUARD: &str = "/data/adb/rhizome/boot_guard";
/// The supervisor auto-disables the daemon when the guard reaches this count (service.sh).
pub const GUARD_LIMIT: u32 = 3;
/// Where KernelSU, Magisk and APatch keep installed modules, one directory per module id.
pub const MODULES_DIR: &str = "/data/adb/modules";
/// Rhizome's own module id (module/module.prop). Rescue never disables it.
pub const OWN_MODULE_ID: &str = "rhizome";
/// The undo record, relative to the state directory.
pub const RECORD_FILE: &str = "rescue/last.json";
/// Marker file name honoured by all three providers: the module is skipped from the next boot.
pub const DISABLE_MARKER: &str = "disable";
/// Marker file name: the provider deletes the module at the next boot.
pub const REMOVE_MARKER: &str = "remove";

pub const SCOPE_RHIZOME: &str = "rhizome";
pub const SCOPE_PROVIDER: &str = "provider";

/// Whether `s` is a module id as KernelSU and Magisk define it: `^[a-zA-Z][a-zA-Z0-9._-]+$`.
/// Anything else (`.`, `..`, names with `/`, odd bytes) is never touched by rescue.
pub fn is_module_id(s: &str) -> bool {
    let mut b = s.bytes();
    s.len() >= 2 && s.len() <= 255 && matches!(b.next(), Some(c) if c.is_ascii_alphabetic()) && b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// One provider module directory as found on the device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleDir {
    pub id: String,
    pub name: String,
    pub version: String,
    pub disabled: bool,
    pub remove: bool,
}

/// What `rescue.disable_modules` scope `provider` will do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderPlan {
    /// Module ids that get a new `disable` marker (in order).
    pub disable: Vec<String>,
    /// Modules left alone, with the reason.
    pub skipped: Vec<(String, String)>,
}

/// Plans the provider-wide disable: every module except `own_id` that is not already disabled
/// and not about to be removed. Modules that were already disabled are not recorded, so an undo
/// never re-enables a module the user had switched off themselves.
pub fn plan_provider_disable(mods: &[ModuleDir], own_id: &str) -> ProviderPlan {
    let mut plan = ProviderPlan::default();
    for m in mods {
        let why = if m.id == own_id {
            Some("Rhizome's own module (rescue never disables it; use the kill switch)")
        } else if !is_module_id(&m.id) {
            Some("not a valid module id; left alone")
        } else if m.disabled {
            Some("already disabled (not recorded: restore leaves it disabled)")
        } else if m.remove {
            Some("marked for removal at the next boot")
        } else {
            None
        };
        match why {
            Some(w) => plan.skipped.push((m.id.clone(), w.to_string())),
            None => plan.disable.push(m.id.clone()),
        }
    }
    plan
}

/// `name=` and `version=` from a module.prop (`key=value` lines). Missing keys are empty.
pub fn parse_module_prop(text: &str) -> (String, String) {
    let mut name = String::new();
    let mut version = String::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "name" if name.is_empty() => name = v.trim().chars().take(200).collect(),
                "version" if version.is_empty() => version = v.trim().chars().take(100).collect(),
                _ => {}
            }
        }
    }
    (name, version)
}

/// The reboot-loop guard counter (service.sh writes a bare number). Anything else reads as 0,
/// exactly as service.sh treats it.
pub fn parse_guard(text: &str) -> u32 {
    text.trim().parse().unwrap_or(0)
}

/// `<state>/rescue/last.json`: everything rescue disabled since the last restore. Several
/// disables add up (e.g. Rhizome modules, then provider modules); `rescue.restore` undoes all
/// of it and deletes the file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RescueRecord {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub created_ms: u64,
    /// Module ids whose `disable` marker rescue created.
    #[serde(default)]
    pub provider_modules: Vec<String>,
    /// The Rhizome module records rescue removed (the daemon's modules.json entries, kept
    /// verbatim so restore can put them back exactly). Opaque to the CLI.
    #[serde(default)]
    pub rhizome_modules: Vec<serde_json::Value>,
}

impl RescueRecord {
    pub const VERSION: u32 = 1;

    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|e| format!("rescue record is not valid JSON: {e}"))
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("plain data serializes")
    }

    pub fn is_empty(&self) -> bool {
        self.provider_modules.is_empty() && self.rhizome_modules.is_empty()
    }

    /// Adds provider module ids (no duplicates). `now_ms` stamps a new record.
    pub fn add_provider(&mut self, ids: &[String], now_ms: u64) {
        self.stamp(now_ms);
        for id in ids {
            if !self.provider_modules.contains(id) {
                self.provider_modules.push(id.clone());
            }
        }
    }

    /// Adds Rhizome module records (a later record for the same package replaces the older).
    pub fn add_rhizome(&mut self, recs: Vec<serde_json::Value>, now_ms: u64) {
        self.stamp(now_ms);
        for r in recs {
            let pkg = package_of(&r);
            self.rhizome_modules.retain(|x| package_of(x) != pkg);
            self.rhizome_modules.push(r);
        }
    }

    fn stamp(&mut self, now_ms: u64) {
        self.version = Self::VERSION;
        if self.created_ms == 0 {
            self.created_ms = now_ms;
        }
    }

    /// Packages of the recorded Rhizome modules.
    pub fn rhizome_packages(&self) -> Vec<String> {
        self.rhizome_modules.iter().map(package_of).filter(|p| !p.is_empty()).collect()
    }

    pub fn to_proto(&self) -> v1::RescueRecord {
        v1::RescueRecord { created_ms: self.created_ms as i64, provider_modules: self.provider_modules.clone(), rhizome_modules: self.rhizome_packages() }
    }
}

fn package_of(v: &serde_json::Value) -> String {
    v.get("package").and_then(|p| p.as_str()).unwrap_or_default().to_string()
}

/// The wire form of one module directory.
pub fn provider_module(m: &ModuleDir, own_id: &str, record: Option<&RescueRecord>) -> v1::ProviderModule {
    v1::ProviderModule {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        disabled: m.disabled,
        remove: m.remove,
        rhizome: m.id == own_id,
        disabled_by_rescue: record.is_some_and(|r| r.provider_modules.contains(&m.id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, disabled: bool, remove: bool) -> ModuleDir {
        ModuleDir { id: id.into(), disabled, remove, ..Default::default() }
    }

    #[test]
    fn module_ids() {
        for ok in ["rhizome", "zygisk_lsposed", "a1", "Shamiko", "busybox-ndk", "x.y"] {
            assert!(is_module_id(ok), "{ok}");
        }
        for bad in ["", "a", ".", "..", "1abc", "_x", "a/b", "a b", "a\0b", "../x", "é"] {
            assert!(!is_module_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn provider_plan_skips_own_disabled_removed_and_invalid() {
        let mods = [m("rhizome", false, false), m("lsposed", false, false), m("shamiko", true, false), m("old", false, true), m("..", false, false), m("busybox", false, false)];
        let p = plan_provider_disable(&mods, OWN_MODULE_ID);
        assert_eq!(p.disable, vec!["lsposed", "busybox"]);
        let skipped: Vec<&str> = p.skipped.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(skipped, vec!["rhizome", "shamiko", "old", ".."]);
        assert!(p.skipped[0].1.contains("own module"));
        // a renamed own module id is honoured
        assert_eq!(plan_provider_disable(&mods, "lsposed").disable, vec!["rhizome", "busybox"]);
    }

    #[test]
    fn module_prop_and_guard() {
        assert_eq!(parse_module_prop("id=x\nname=LSPosed\nversion=v1.9.2 (7024)\nversionCode=7024\n"), ("LSPosed".into(), "v1.9.2 (7024)".into()));
        assert_eq!(parse_module_prop("garbage"), (String::new(), String::new()));
        assert_eq!(parse_guard("2\n"), 2);
        assert_eq!(parse_guard(""), 0);
        assert_eq!(parse_guard("x"), 0);
    }

    #[test]
    fn record_accumulates_and_round_trips() {
        let mut r = RescueRecord::default();
        assert!(r.is_empty());
        r.add_provider(&["a1".into(), "b2".into()], 1000);
        r.add_provider(&["b2".into(), "c3".into()], 2000);
        assert_eq!(r.provider_modules, vec!["a1", "b2", "c3"]);
        assert_eq!(r.created_ms, 1000, "first disable stamps the record");
        r.add_rhizome(vec![serde_json::json!({"package": "dev.x.y", "enabled": true}), serde_json::json!({"package": "dev.x.z"})], 3000);
        r.add_rhizome(vec![serde_json::json!({"package": "dev.x.y", "enabled": true, "root_enabled": true})], 4000);
        assert_eq!(r.rhizome_packages(), vec!["dev.x.z", "dev.x.y"]);
        let back = RescueRecord::parse(r.to_json().as_bytes()).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.to_proto().rhizome_modules, vec!["dev.x.z", "dev.x.y"]);
        assert!(RescueRecord::parse(b"{").is_err());
        // older/partial files load with defaults
        assert_eq!(RescueRecord::parse(b"{}").unwrap(), RescueRecord::default());
    }

    #[test]
    fn wire_module_marks_own_and_recorded() {
        let mut rec = RescueRecord::default();
        rec.add_provider(&["lsposed".into()], 1);
        let w = provider_module(&m("lsposed", true, false), OWN_MODULE_ID, Some(&rec));
        assert!(w.disabled && w.disabled_by_rescue && !w.rhizome);
        let own = provider_module(&m("rhizome", false, false), OWN_MODULE_ID, Some(&rec));
        assert!(own.rhizome && !own.disabled_by_rescue);
    }
}
