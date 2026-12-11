//! Manager advanced mode: whether the manager app may be granted dangerous capabilities.
//!
//! Off by default. While on, the manager peer (recognised by its pinned signing certificate)
//! may be granted the dangerous capabilities in the stored list **that it names in Hello**,
//! exactly like the host CLI asks for one per command; an empty request still gets only
//! non-dangerous capabilities (see [`crate::capability::negotiate`]). Off = the manager gets
//! its non-dangerous capabilities plus `grants.manage`, as before.
//!
//! Who may change it ([`authorize`]): host and root always; the manager only when the daemon
//! config allows self-enable (`manager.allow_self_advanced`, default true), and turning it off
//! is always allowed for the manager. Ordinary apps never (they cannot hold `grants.manage`).
//!
//! The pure logic lives here so the daemon and the test backends share it; the daemon keeps
//! the state in `<state>/manager.json` (android/daemon/src/manager_mode.rs).

use rhizome_protocol::v1;
use serde::{Deserialize, Serialize};

use crate::capability::{Capability, CapabilitySet, Tier};
use crate::error::{ApiError, ErrorCode};

/// Core dangerous capabilities that advanced mode can give the manager. `grants.manage` is not
/// listed: the manager holds it anyway. The advanced-tier terminal (`terminal`,
/// `terminal.root`, docs/TERMINAL.md) can be listed, but only by name: "all" (or an empty
/// list) leaves it out ([`default_list`]), and it is granted only while the daemon config
/// enables it (it is not detected otherwise, and negotiation needs detected capabilities).
pub const ADVANCEABLE: &[Capability] = &[
    Capability::PackagesManage,
    Capability::FilesWrite,
    Capability::ProcessControl,
    Capability::SystemControl,
    Capability::KernelInterface,
    // Rescue changes and app backup / restore (docs/RESCUE.md, docs/BACKUP.md): the manager's
    // Boot & rescue and Backup & restore screens ask for them per action.
    Capability::Rescue,
    Capability::Backup,
    Capability::Terminal,
    Capability::TerminalRoot,
    // Dangerous daemon settings (docs/SETTINGS.md); by name only, like the terminal.
    Capability::SettingsAdvanced,
];

/// Whether `cap` may be listed only by name ("all" leaves it out): the advanced tier (the
/// terminal) and `settings.advanced` (it can switch the terminal on in the daemon config).
pub fn by_name_only(cap: &Capability) -> bool {
    cap.tier() == Tier::Advanced || *cap == Capability::SettingsAdvanced
}

/// Stored list entry meaning "every root module's `mod.<package>`".
pub const ALL_MODULES: &str = "mod.*";

/// The persisted state (`manager.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvancedState {
    #[serde(default)]
    pub enabled: bool,
    /// Normalised allowed list (see [`parse_capabilities`]); applies only while `enabled`.
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub changed_at_ms: u64,
    /// Peer class of the last change ("host", "root", "manager"); empty = never changed.
    #[serde(default)]
    pub changed_by: String,
}

impl AdvancedState {
    /// Whether advanced mode lets the manager hold `cap` (dangerous capabilities only; the
    /// non-dangerous ones are the manager's anyway).
    pub fn permits(&self, cap: &Capability) -> bool {
        if !self.enabled || !cap.is_dangerous() {
            return false;
        }
        match cap {
            Capability::Module(_) => self.capabilities.iter().any(|c| c == ALL_MODULES || c == cap.as_str()),
            Capability::GrantsManage => false,
            _ => self.capabilities.iter().any(|c| c == cap.as_str()),
        }
    }

    /// The manager's allowed set for one session: `base` (its standard set) plus each
    /// requested capability advanced mode permits. Negotiation then intersects it with what
    /// is detected and requested, so nothing is granted that was not named in Hello.
    pub fn manager_allowed(&self, base: &CapabilitySet, requested: &CapabilitySet) -> CapabilitySet {
        let mut allowed = base.clone();
        for c in requested.iter().filter(|c| self.permits(c)) {
            allowed.insert(c.clone());
        }
        allowed
    }

    pub fn to_wire(&self, self_enable_allowed: bool) -> v1::ManagerAdvanced {
        v1::ManagerAdvanced {
            enabled: self.enabled,
            capabilities: self.capabilities.clone(),
            changed_at_ms: self.changed_at_ms,
            changed_by: self.changed_by.clone(),
            self_enable_allowed,
            available: available(),
        }
    }

    /// One-line summary for logs and the operations log target, e.g. `on: files.write,mod.*`.
    pub fn summary(&self) -> String {
        if self.enabled {
            format!("on: {}", self.capabilities.join(","))
        } else {
            "off".into()
        }
    }
}

/// Names a stored list may contain: [`ADVANCEABLE`] plus [`ALL_MODULES`].
pub fn available() -> Vec<String> {
    ADVANCEABLE.iter().map(|c| c.as_str().to_string()).chain([ALL_MODULES.to_string()]).collect()
}

/// What "all" (or an empty list) means: [`available`] without the advanced-tier capabilities
/// (the terminal), which must be named one by one.
pub fn default_list() -> Vec<String> {
    let mut v: Vec<String> = ADVANCEABLE.iter().filter(|c| !by_name_only(c)).map(|c| c.as_str().to_string()).chain([ALL_MODULES.to_string()]).collect();
    v.sort();
    v
}

/// Validates and normalises a requested list: each entry an [`ADVANCEABLE`] name,
/// [`ALL_MODULES`] or one `mod.<package>`; empty or containing "all" = everything except the
/// advanced tier ([`default_list`]). Sorted, without duplicates; `mod.<package>` entries covered by `mod.*`
/// are dropped.
pub fn parse_capabilities(op: &str, names: &[String]) -> Result<Vec<String>, ApiError> {
    if names.is_empty() || names.iter().any(|n| n.trim() == "all") {
        return Ok(default_list());
    }
    let mut out: Vec<String> = Vec::new();
    for raw in names {
        let n = raw.trim();
        let ok = if n == ALL_MODULES {
            true
        } else {
            match n.parse::<Capability>() {
                Ok(c @ Capability::Module(_)) => c.module_package().is_some(),
                Ok(c) if ADVANCEABLE.contains(&c) => true,
                Ok(c) if !c.is_dangerous() => {
                    return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("`{c}` is not dangerous: the manager has it without advanced mode")).capability(c.as_str()));
                }
                Ok(c) => {
                    return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("`{c}` cannot be given to the manager by advanced mode")).capability(c.as_str()));
                }
                Err(e) => return Err(ApiError::new(ErrorCode::InvalidRequest, op, e.to_string())),
            }
        };
        if ok && !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    if out.iter().any(|o| o == ALL_MODULES) {
        out.retain(|o| o == ALL_MODULES || !o.starts_with(crate::capability::MODULE_PREFIX));
    }
    out.sort();
    Ok(out)
}

/// Who may make a change. `enabling` = the result is on (turning it on, or changing the list
/// while on). Host and root always; the manager only when `allow_self` or when turning it off.
pub fn authorize(op: &str, peer_class: &str, allow_self: bool, enabling: bool) -> Result<(), ApiError> {
    match peer_class {
        "host" | "root" => Ok(()),
        "manager" if !enabling || allow_self => Ok(()),
        "manager" => Err(ApiError::new(
            ErrorCode::PermissionDenied,
            op,
            "the daemon config forbids the manager from turning on advanced mode itself (manager.allow_self_advanced = false); enable it from the PC: rhizome manager advanced on",
        )
        .target("manager")),
        other => Err(ApiError::new(ErrorCode::PermissionDenied, op, "only the host, root or the manager app may change manager advanced mode").target(other)),
    }
}

/// Applies a `manager.advanced.set` request to `current`: checks the request and who sends it,
/// and returns the new state (the caller persists it, then logs it).
pub fn apply(op: &str, current: &AdvancedState, req: &v1::ManagerAdvancedSetRequest, peer_class: &str, allow_self: bool, now_ms: u64) -> Result<AdvancedState, ApiError> {
    let capabilities = if req.enabled { parse_capabilities(op, &req.capabilities)? } else { current.capabilities.clone() };
    authorize(op, peer_class, allow_self, req.enabled)?;
    Ok(AdvancedState { enabled: req.enabled, capabilities, changed_at_ms: now_ms, changed_by: peer_class.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(names: &[&str]) -> CapabilitySet {
        names.iter().map(|n| n.parse().unwrap()).collect()
    }

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn on(list: &[&str]) -> AdvancedState {
        AdvancedState { enabled: true, capabilities: parse_capabilities("t", &strings(list)).unwrap(), ..Default::default() }
    }

    #[test]
    fn off_permits_nothing() {
        let st = AdvancedState { enabled: false, capabilities: available(), ..Default::default() };
        let base = caps(&["device.read", "grants.manage"]);
        assert_eq!(st.manager_allowed(&base, &caps(&["files.write", "packages.manage"])), base);
    }

    #[test]
    fn on_permits_only_listed_dangerous_requested_caps() {
        let st = on(&["files.write"]);
        let base = caps(&["device.read", "grants.manage"]);
        let got = st.manager_allowed(&base, &caps(&["files.write", "packages.manage", "network"]));
        assert_eq!(got, caps(&["device.read", "grants.manage", "files.write"]));
        assert!(!st.permits(&Capability::Network));
        assert!(!st.permits(&Capability::module("dev.x.y")));
        let m = on(&["mod.*"]);
        assert!(m.permits(&Capability::module("dev.x.y")));
        assert!(on(&["mod.dev.x.y"]).permits(&Capability::module("dev.x.y")));
        assert!(!on(&["mod.dev.x.y"]).permits(&Capability::module("dev.x.z")));
    }

    #[test]
    fn parse_lists() {
        assert_eq!(parse_capabilities("t", &[]).unwrap(), default_list());
        assert_eq!(parse_capabilities("t", &strings(&["all"])).unwrap(), default_list());
        assert_eq!(parse_capabilities("t", &strings(&["process.control", " files.write", "files.write"])).unwrap(), strings(&["files.write", "process.control"]));
        assert_eq!(parse_capabilities("t", &strings(&["mod.dev.x.y", "mod.*"])).unwrap(), strings(&["mod.*"]));
        for bad in ["grants.manage", "device.read", "nonsense", "mod.x"] {
            assert_eq!(parse_capabilities("t", &strings(&[bad])).unwrap_err().code, ErrorCode::InvalidRequest, "{bad}");
        }
    }

    #[test]
    fn terminal_only_by_name() {
        assert!(available().iter().any(|c| c == "terminal") && available().iter().any(|c| c == "terminal.root"));
        assert!(!default_list().iter().any(|c| c.starts_with("terminal")), "\"all\" leaves the terminal out");
        let st = on(&["terminal", "files.write"]);
        assert_eq!(st.capabilities, strings(&["files.write", "terminal"]));
        assert!(st.permits(&Capability::Terminal));
        assert!(!st.permits(&Capability::TerminalRoot));
        assert!(on(&["terminal.root"]).permits(&Capability::TerminalRoot));
        assert!(!on(&["all"]).permits(&Capability::Terminal));
        // Still advanced tier, dangerous, and never grantable to an ordinary app.
        for c in [Capability::Terminal, Capability::TerminalRoot] {
            assert!(c.tier() == Tier::Advanced && c.is_dangerous() && !c.is_app_grantable());
        }
        // Granted only when requested (and, in negotiation, detected).
        let base = caps(&["device.read"]);
        assert_eq!(st.manager_allowed(&base, &caps(&["device.read"])), base);
        assert_eq!(st.manager_allowed(&base, &caps(&["terminal"])), caps(&["device.read", "terminal"]));
    }

    #[test]
    fn rescue_and_backup_are_listable_and_in_all() {
        for c in ["rescue", "backup"] {
            assert!(available().iter().any(|a| a == c), "{c}");
            assert!(default_list().iter().any(|a| a == c), "\"all\" includes {c}");
        }
        assert!(on(&["all"]).permits(&Capability::Rescue));
        assert!(on(&["backup"]).permits(&Capability::Backup));
        assert!(!on(&["backup"]).permits(&Capability::Rescue));
        assert_eq!(parse_capabilities("t", &strings(&["rescue", "backup"])).unwrap(), strings(&["backup", "rescue"]));
        // Granted only when the session names it.
        let base = caps(&["device.read"]);
        assert_eq!(on(&["all"]).manager_allowed(&base, &base), base);
    }

    #[test]
    fn settings_advanced_only_by_name() {
        assert!(available().iter().any(|c| c == "settings.advanced"));
        assert!(!default_list().iter().any(|c| c == "settings.advanced"));
        assert!(!on(&["all"]).permits(&Capability::SettingsAdvanced));
        assert!(on(&["settings.advanced"]).permits(&Capability::SettingsAdvanced));
    }

    #[test]
    fn who_may_change() {
        for p in ["host", "root"] {
            assert!(authorize("t", p, false, true).is_ok());
        }
        assert!(authorize("t", "manager", true, true).is_ok());
        let e = authorize("t", "manager", false, true).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(e.reason.contains("rhizome manager advanced on"), "{}", e.reason);
        assert!(authorize("t", "manager", false, false).is_ok(), "turning off is always allowed");
        assert!(authorize("t", "app", true, false).is_err());
        assert!(authorize("t", "shell", true, false).is_err());
    }

    #[test]
    fn apply_keeps_the_list_when_turning_off() {
        let cur = on(&["files.write"]);
        let off = apply("t", &cur, &v1::ManagerAdvancedSetRequest { enabled: false, capabilities: strings(&["bogus"]) }, "manager", false, 7).unwrap();
        assert!(!off.enabled);
        assert_eq!(off.capabilities, strings(&["files.write"]));
        assert_eq!((off.changed_at_ms, off.changed_by.as_str()), (7, "manager"));
        assert_eq!(off.summary(), "off");
        let again = apply("t", &off, &v1::ManagerAdvancedSetRequest { enabled: true, capabilities: strings(&["packages.manage"]) }, "host", false, 8).unwrap();
        assert_eq!(again.summary(), "on: packages.manage");
    }
}
