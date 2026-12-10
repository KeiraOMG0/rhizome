//! Capabilities: named permissions to use a class of operations.
//!
//! The canonical list is documented in docs/CAPABILITIES.md. Each one is detected at
//! runtime by the daemon; none is assumed from Android version or root provider.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    DeviceRead,
    PackagesRead,
    PackagesManage,
    FilesRead,
    FilesWrite,
    ProcessRead,
    ProcessControl,
    SystemControl,
    Performance,
    Network,
    KernelInterface,
    /// Manage app grants (list, grant, revoke, answer prompts). Held only by the host,
    /// root and the manager app; never grantable to an ordinary app.
    GrantsManage,
    /// Read the daemon's own log files (`logs.read`). Detected when the daemon has a state dir.
    LogsRead,
    /// Shizuku API compatibility (docs/SHIZUKU.md): apps built on the Shizuku API reach root
    /// or shell privileges through Rhizome's Shizuku servers. Dangerous. Never granted through
    /// a Rhizome session or `grants.set`: an app gets it only through the Shizuku approval
    /// (shizuku.json, with a level), so it is not app-grantable here.
    Shizuku,
    /// Interactive terminal as uid 2000 (shell), `terminal.open` (docs/TERMINAL.md). Advanced
    /// tier: detected only when the daemon config enables it (`terminal.enabled`); dangerous;
    /// never grantable to an ordinary app.
    Terminal,
    /// Interactive root terminal, `terminal.open.root`. Advanced tier: detected only when the
    /// config enables it (`terminal.enabled` and `terminal.root`); dangerous; never app-grantable.
    TerminalRoot,
    /// Read boot facts and rescue state (`boot.report`, `rescue.status`): boot timeline and
    /// reasons, archived per-boot Rhizome logs, the last kernel log. Not dangerous.
    BootRead,
    /// Rescue changes (`rescue.disable_modules`, `rescue.restore`, `rescue.killswitch`): disable
    /// every Rhizome or root-provider module, the kill switch. Dangerous, and never grantable to
    /// an app (host, root, and the manager only if it is ever given dangerous capabilities).
    Rescue,
    /// Back up and restore apps (APKs + data) as root (`backup.*`, docs/BACKUP.md). Dangerous:
    /// backups hold every app secret and restore replaces app data.
    Backup,
    /// Change the dangerous daemon settings (`settings.set` turning on `terminal.enabled`,
    /// `terminal.root`, `files.allow_protected`, ...; docs/SETTINGS.md). Dangerous; never
    /// grantable to an app; the manager only through advanced mode, listed by name. Turning a
    /// setting off, and the standard settings, need only `grants.manage`.
    SettingsAdvanced,
    /// Optional provider-specific capability such as `kernelsu.modules`.
    /// Holds the full dotted name. Prefix must be a known provider namespace.
    Provider(String),
    /// Call the root operations of one enabled root module: `mod.<package>` (docs/MODULES.md).
    /// Holds the full name. Dangerous (the module's worker runs as root); never part of an
    /// empty request; offered only while that module is enabled with root.
    Module(String),
}

const CORE: &[(Capability, &str)] = &[
    (Capability::DeviceRead, "device.read"),
    (Capability::PackagesRead, "packages.read"),
    (Capability::PackagesManage, "packages.manage"),
    (Capability::FilesRead, "files.read"),
    (Capability::FilesWrite, "files.write"),
    (Capability::ProcessRead, "process.read"),
    (Capability::ProcessControl, "process.control"),
    (Capability::SystemControl, "system.control"),
    (Capability::Performance, "performance"),
    (Capability::Network, "network"),
    (Capability::KernelInterface, "kernel.interface"),
    (Capability::GrantsManage, "grants.manage"),
    (Capability::LogsRead, "logs.read"),
    (Capability::Shizuku, "shizuku"),
    (Capability::Terminal, "terminal"),
    (Capability::TerminalRoot, "terminal.root"),
    (Capability::BootRead, "boot.read"),
    (Capability::Rescue, "rescue"),
    (Capability::Backup, "backup"),
    (Capability::SettingsAdvanced, "settings.advanced"),
];

/// Tier of a capability or operation (proposal §10). Everything today is `Standard`;
/// `Advanced` capabilities will only be detected when the advanced tier is switched on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Standard,
    Advanced,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Standard => "standard",
            Tier::Advanced => "advanced",
        }
    }
}

/// Prefix of per-module capabilities (`mod.<package>`) and module operations (`mod.<package>.<op>`).
pub const MODULE_PREFIX: &str = "mod.";

/// Whether `s` is a valid Android/Java package name (at least two segments, each a Java
/// identifier of ASCII letters, digits and `_`, not starting with a digit).
pub fn is_package_name(s: &str) -> bool {
    s.len() <= 255
        && s.split('.').count() >= 2
        && s.split('.').all(|p| {
            let mut b = p.bytes();
            matches!(b.next(), Some(c) if c.is_ascii_alphabetic() || c == b'_') && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

const PROVIDER_NAMESPACES: &[&str] = &["kernelsu", "magisk", "apatch", "shizuku"];

impl Capability {
    pub fn as_str(&self) -> &str {
        match self {
            Capability::Provider(s) | Capability::Module(s) => s,
            other => CORE.iter().find(|(c, _)| c == other).map(|(_, s)| *s).expect("all core capabilities are listed"),
        }
    }

    /// Capabilities that can change device state. Sessions must opt in to these explicitly.
    pub fn is_dangerous(&self) -> bool {
        matches!(
            self,
            Capability::PackagesManage
                | Capability::FilesWrite
                | Capability::ProcessControl
                | Capability::SystemControl
                | Capability::KernelInterface
                | Capability::GrantsManage
                | Capability::Shizuku
                | Capability::Terminal
                | Capability::TerminalRoot
                | Capability::Rescue
                | Capability::Backup
                | Capability::SettingsAdvanced
                | Capability::Module(_)
        )
    }

    /// Every core (non-provider) capability, in canonical order.
    pub fn core() -> impl Iterator<Item = &'static Capability> {
        CORE.iter().map(|(c, _)| c)
    }

    /// Tier of this capability: the terminal capabilities are advanced (off by default, enabled
    /// by the owner in the daemon config); every other core capability is standard.
    pub fn tier(&self) -> Tier {
        match self {
            Capability::Terminal | Capability::TerminalRoot => Tier::Advanced,
            _ => Tier::Standard,
        }
    }

    /// `mod.<package>` for a root module's package.
    pub fn module(package: &str) -> Self {
        Capability::Module(format!("{MODULE_PREFIX}{package}"))
    }

    /// The package of a `mod.<package>` capability.
    pub fn module_package(&self) -> Option<&str> {
        match self {
            Capability::Module(s) => s.strip_prefix(MODULE_PREFIX),
            _ => None,
        }
    }

    /// Whether the user may grant this capability to an ordinary app.
    /// The terminal capabilities are not: an app peer can reach them only through the manager's
    /// advanced mode, never through an app grant.
    pub fn is_app_grantable(&self) -> bool {
        !matches!(self, Capability::GrantsManage | Capability::Shizuku | Capability::Rescue | Capability::Terminal | Capability::TerminalRoot | Capability::SettingsAdvanced)
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown capability `{0}`")]
pub struct UnknownCapability(pub String);

impl FromStr for Capability {
    type Err = UnknownCapability;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Some((c, _)) = CORE.iter().find(|(_, name)| *name == s) {
            return Ok(c.clone());
        }
        if let Some(pkg) = s.strip_prefix(MODULE_PREFIX) {
            return if is_package_name(pkg) { Ok(Capability::Module(s.to_string())) } else { Err(UnknownCapability(s.to_string())) };
        }
        match s.split_once('.') {
            Some((ns, rest)) if PROVIDER_NAMESPACES.contains(&ns) && !rest.is_empty() && is_ident(rest) => {
                Ok(Capability::Provider(s.to_string()))
            }
            _ => Err(UnknownCapability(s.to_string())),
        }
    }
}

fn is_ident(s: &str) -> bool {
    s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
}

/// An ordered set of capabilities (ordered so output is stable).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilitySet(BTreeSet<Capability>);

impl CapabilitySet {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn insert(&mut self, c: Capability) {
        self.0.insert(c);
    }
    pub fn contains(&self, c: &Capability) -> bool {
        self.0.contains(c)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Capability> {
        self.0.iter()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn to_strings(&self) -> Vec<String> {
        self.0.iter().map(|c| c.to_string()).collect()
    }
    /// Parses wire strings. Unknown names are returned separately instead of failing,
    /// so a newer peer that knows more capabilities does not break an older one.
    pub fn parse_lenient<I, S>(names: I) -> (Self, Vec<String>)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut set = Self::new();
        let mut unknown = Vec::new();
        for n in names {
            match n.as_ref().parse() {
                Ok(c) => set.insert(c),
                Err(UnknownCapability(u)) => unknown.push(u),
            }
        }
        (set, unknown)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn union(&self, other: &Self) -> Self {
        Self(self.0.union(&other.0).cloned().collect())
    }
    pub fn intersection(&self, other: &Self) -> Self {
        Self(self.0.intersection(&other.0).cloned().collect())
    }
}

impl FromIterator<Capability> for CapabilitySet {
    fn from_iter<T: IntoIterator<Item = Capability>>(iter: T) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// Capability negotiation for one session.
///
/// `detected`: what the daemon found available on the device.
/// `allowed`: what the peer's trust class permits (see [`crate::peer`]).
/// `requested`: what the client asked for; an empty request means "all non-dangerous
/// capabilities I am allowed". Dangerous capabilities are only granted when named.
pub fn negotiate(detected: &CapabilitySet, allowed: &CapabilitySet, requested: &CapabilitySet) -> CapabilitySet {
    let available = detected.intersection(allowed);
    if requested.is_empty() {
        available.iter().filter(|c| !c.is_dangerous()).cloned().collect()
    } else {
        available.intersection(requested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_names_roundtrip() {
        for (c, s) in CORE {
            assert_eq!(c.as_str(), *s);
            assert_eq!(s.parse::<Capability>().unwrap(), *c);
        }
    }

    #[test]
    fn provider_capabilities_need_known_namespace() {
        assert_eq!("kernelsu.modules".parse::<Capability>().unwrap(), Capability::Provider("kernelsu.modules".into()));
        assert_eq!("apatch.modules".parse::<Capability>().unwrap(), Capability::Provider("apatch.modules".into()));
        assert!("evil.modules".parse::<Capability>().is_err());
        assert!("kernelsu.".parse::<Capability>().is_err());
        assert!("kernelsu.Bad Name".parse::<Capability>().is_err());
        assert!("device.write".parse::<Capability>().is_err());
    }

    #[test]
    fn module_capabilities() {
        let c: Capability = "mod.dev.rhizome.example".parse().unwrap();
        assert_eq!(c, Capability::module("dev.rhizome.example"));
        assert_eq!(c.module_package(), Some("dev.rhizome.example"));
        assert_eq!(c.as_str(), "mod.dev.rhizome.example");
        assert!(c.is_dangerous());
        assert!(c.is_app_grantable());
        assert!("mod.".parse::<Capability>().is_err());
        assert!("mod.single".parse::<Capability>().is_err());
        assert!("mod.dev.9bad".parse::<Capability>().is_err());
        assert!("mod.dev..x".parse::<Capability>().is_err());
        assert!(is_package_name("com.Example_1.app"));
        // never granted by an empty request
        let all: CapabilitySet = [c.clone(), Capability::DeviceRead].into_iter().collect();
        assert_eq!(negotiate(&all, &all, &CapabilitySet::new()).to_strings(), vec!["device.read"]);
    }

    #[test]
    fn shizuku_is_dangerous_and_not_app_grantable() {
        let c: Capability = "shizuku".parse().unwrap();
        assert_eq!(c, Capability::Shizuku);
        assert!(c.is_dangerous());
        assert!(!c.is_app_grantable());
        assert_eq!(c.tier(), Tier::Standard);
    }

    #[test]
    fn boot_and_rescue_capabilities() {
        assert_eq!("boot.read".parse::<Capability>().unwrap(), Capability::BootRead);
        assert_eq!("rescue".parse::<Capability>().unwrap(), Capability::Rescue);
        assert!(!Capability::BootRead.is_dangerous());
        assert!(Capability::BootRead.is_app_grantable());
        assert!(Capability::Rescue.is_dangerous());
        assert!(!Capability::Rescue.is_app_grantable());
        // an empty request never gets rescue
        let all: CapabilitySet = [Capability::Rescue, Capability::BootRead].into_iter().collect();
        assert_eq!(negotiate(&all, &all, &CapabilitySet::new()).to_strings(), vec!["boot.read"]);
    }

    #[test]
    fn terminal_capabilities_are_advanced_dangerous_and_not_app_grantable() {
        for name in ["terminal", "terminal.root"] {
            let c: Capability = name.parse().unwrap();
            assert_eq!(c.as_str(), name);
            assert!(c.is_dangerous(), "{name}");
            assert_eq!(c.tier(), Tier::Advanced, "{name}");
            assert!(!c.is_app_grantable(), "{name}");
        }
        // Everything else stays standard.
        assert!(Capability::core().filter(|c| c.tier() == Tier::Advanced).all(|c| matches!(c, Capability::Terminal | Capability::TerminalRoot)));
        // Never part of an empty request.
        let all: CapabilitySet = [Capability::Terminal, Capability::TerminalRoot, Capability::DeviceRead].into_iter().collect();
        assert_eq!(negotiate(&all, &all, &CapabilitySet::new()).to_strings(), vec!["device.read"]);
    }

    #[test]
    fn settings_advanced_is_dangerous_standard_and_not_app_grantable() {
        let c: Capability = "settings.advanced".parse().unwrap();
        assert_eq!(c, Capability::SettingsAdvanced);
        assert!(c.is_dangerous() && !c.is_app_grantable());
        assert_eq!(c.tier(), Tier::Standard);
        let all: CapabilitySet = [Capability::SettingsAdvanced, Capability::DeviceRead].into_iter().collect();
        assert_eq!(negotiate(&all, &all, &CapabilitySet::new()).to_strings(), vec!["device.read"]);
    }

    #[test]
    fn lenient_parse_keeps_unknowns_aside() {
        let (set, unknown) = CapabilitySet::parse_lenient(["device.read", "future.thing", "network"]);
        assert_eq!(set.to_strings(), vec!["device.read", "network"]);
        assert_eq!(unknown, vec!["future.thing"]);
    }

    fn set(names: &[&str]) -> CapabilitySet {
        names.iter().map(|n| n.parse().unwrap()).collect()
    }

    #[test]
    fn negotiation_empty_request_excludes_dangerous() {
        let detected = set(&["device.read", "packages.read", "packages.manage"]);
        let allowed = set(&["device.read", "packages.read", "packages.manage"]);
        let granted = negotiate(&detected, &allowed, &CapabilitySet::new());
        assert_eq!(granted, set(&["device.read", "packages.read"]));
    }

    #[test]
    fn negotiation_explicit_dangerous_request_is_granted_only_if_allowed_and_detected() {
        let detected = set(&["device.read", "packages.manage", "files.write"]);
        let allowed = set(&["device.read", "packages.manage"]);
        let requested = set(&["packages.manage", "files.write", "network"]);
        assert_eq!(negotiate(&detected, &allowed, &requested), set(&["packages.manage"]));
    }

    #[test]
    fn negotiation_never_grants_undetected() {
        let detected = set(&["device.read"]);
        let allowed = set(&["device.read", "network"]);
        assert_eq!(negotiate(&detected, &allowed, &set(&["network"])), CapabilitySet::new());
    }
}
