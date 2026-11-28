//! Root provider abstraction and runtime detection.
//!
//! Detection never trusts a single marker. Evidence is gathered at runtime (see
//! `detect::gather_evidence`) and combined here; the result records which signals
//! agreed so the host can see why a decision was made. Per-provider facts and their
//! sources are in docs/PROVIDERS.md.

use rhizome_protocol::v1::RootProvider as WireProvider;

/// What we observed about our own process, its environment and the filesystem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evidence {
    pub euid: u32,
    /// SELinux domain of this daemon process, e.g. "ksu" or "magisk".
    pub own_domain: Option<String>,
    /// `/data/adb/ksud` exists and is a regular file.
    pub ksud_present: bool,
    /// `/data/adb/magisk` exists and is a directory.
    pub magisk_dir_present: bool,
    /// A `magisk` binary in Magisk's runtime tmpfs (`/debug_ramdisk/magisk`, or `/sbin/magisk`
    /// before Android 11). tmpfs, so it is never a leftover from an earlier install.
    pub magisk_tmp_present: bool,
    /// `/data/adb/apd` exists and is a regular file (APatch's daemon).
    pub apd_present: bool,
    /// `/data/adb/ap` exists and is a directory (APatch's working dir).
    pub ap_dir_present: bool,
    /// The module-script environment we inherited from service.sh: `KSU=true` (KernelSU and
    /// forks) or `APATCH=true` (APatch). Magisk sets no such variable. Absent when the daemon
    /// was started by hand (e.g. `su -c ... --stdio`).
    pub env: EnvProvider,
    /// Version facts, used only for `root_provider_variant` (informational).
    pub versions: Versions,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EnvProvider {
    #[default]
    None,
    KernelSu,
    Apatch,
    /// Both `KSU=true` and `APATCH=true`: ignored.
    Conflict,
}

impl EnvProvider {
    pub fn from_vars(ksu: Option<&str>, apatch: Option<&str>) -> Self {
        match (ksu == Some("true"), apatch == Some("true")) {
            (true, true) => EnvProvider::Conflict,
            (true, false) => EnvProvider::KernelSu,
            (false, true) => EnvProvider::Apatch,
            (false, false) => EnvProvider::None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Versions {
    /// `KSU_VER` / `KSU_VER_CODE` from the module-script environment.
    pub ksu: Option<(String, String)>,
    /// `MAGISK_VER` / `MAGISK_VER_CODE` from `/data/adb/magisk/util_functions.sh`.
    pub magisk: Option<(String, String)>,
    /// `APATCH_VER` / `APATCH_VER_CODE` from the module-script environment.
    pub apatch: Option<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    pub provider: WireProvider,
    pub confidence: Confidence,
    pub signals: Vec<&'static str>,
    /// e.g. "Magisk 31.1 (31100)". Empty when no version is known.
    pub variant: String,
}

pub fn decide(e: &Evidence) -> Detection {
    if e.euid != 0 {
        return Detection { provider: WireProvider::None, confidence: Confidence::High, signals: vec!["euid != 0"], variant: String::new() };
    }
    let dom = e.own_domain.as_deref();
    let mut ksu = Vec::new();
    let mut magisk = Vec::new();
    let mut apatch = Vec::new();
    if e.ksud_present {
        ksu.push("/data/adb/ksud present");
    }
    if e.env == EnvProvider::KernelSu {
        ksu.push("KSU=true in environment");
    }
    if e.magisk_tmp_present {
        magisk.push("magisk binary in runtime tmpfs");
    }
    if e.magisk_dir_present {
        magisk.push("/data/adb/magisk present");
    }
    if e.env == EnvProvider::Apatch {
        apatch.push("APATCH=true in environment");
    }
    if e.apd_present {
        apatch.push("/data/adb/apd present");
    }
    if e.ap_dir_present {
        apatch.push("/data/adb/ap present");
    }

    // The process domain is the strongest signal: it says who actually started us. A leftover
    // file from a previously installed provider must not override it. Magisk and APatch share
    // the `magisk` domain (APatch's apd re-labels itself u:r:magisk:s0 and its scripts inherit
    // it), so within that domain the runtime evidence decides between the two.
    let (provider, mut signals, domain_match) = match dom {
        Some("ksu") => (WireProvider::Kernelsu, ksu, true),
        Some("magisk") => {
            let (p, s) = magisk_family(e, magisk, apatch);
            (p, s, true)
        }
        _ => match (ksu.is_empty(), magisk.is_empty(), apatch.is_empty()) {
            (false, true, true) => (WireProvider::Kernelsu, ksu, false),
            (true, false, true) => (WireProvider::Magisk, magisk, false),
            (true, true, false) => (WireProvider::Apatch, apatch, false),
            _ => (WireProvider::Unknown, vec!["uid 0 but no provider signal agreed"], false),
        },
    };
    // `signals` does not include the domain yet. The ksu domain is KernelSU's alone; the
    // magisk domain needs one more signal to tell Magisk from APatch.
    let confidence = match (dom, domain_match, signals.len()) {
        (_, false, _) => Confidence::Low,
        (Some("ksu"), true, 0) => Confidence::Medium,
        (Some("ksu"), true, _) => Confidence::High,
        (_, true, 0) => Confidence::Low,
        (_, true, 1) => Confidence::Medium,
        (_, true, _) => Confidence::High,
    };
    match dom {
        Some("ksu") => signals.insert(0, "own domain is ksu"),
        Some("magisk") => signals.insert(0, "own domain is magisk (Magisk or APatch)"),
        _ => {}
    }
    let variant = variant(provider, &e.versions);
    Detection { provider, confidence, signals, variant }
}

/// Magisk vs APatch inside the shared `magisk` domain.
fn magisk_family(e: &Evidence, magisk: Vec<&'static str>, apatch: Vec<&'static str>) -> (WireProvider, Vec<&'static str>) {
    if e.env == EnvProvider::Apatch {
        // apd started us (it sets APATCH=true for module scripts).
        return (WireProvider::Apatch, apatch);
    }
    if e.magisk_tmp_present {
        // Magisk is running (tmpfs). With APatch and Magisk both installed, Magisk runs the
        // module scripts (apd skips them when it finds magisk).
        return (WireProvider::Magisk, magisk);
    }
    match (magisk.is_empty(), apatch.is_empty()) {
        (_, false) => (WireProvider::Apatch, apatch),
        (false, true) => (WireProvider::Magisk, magisk),
        (true, true) => (WireProvider::Magisk, vec![]),
    }
}

fn variant(p: WireProvider, v: &Versions) -> String {
    let (name, ver) = match p {
        WireProvider::Kernelsu => ("KernelSU", &v.ksu),
        WireProvider::Magisk => ("Magisk", &v.magisk),
        WireProvider::Apatch => ("APatch", &v.apatch),
        _ => return String::new(),
    };
    match ver {
        Some((name_ver, code)) => format_variant(name, name_ver, code),
        None => String::new(),
    }
}

/// "Magisk 31.1 (31100)". Inputs come from files and the environment, so they are trimmed,
/// stripped of control characters and length-capped; an empty part is left out.
pub fn format_variant(name: &str, ver: &str, code: &str) -> String {
    fn clean(s: &str) -> String {
        s.trim().chars().filter(|c| !c.is_control()).take(48).collect()
    }
    let (ver, code) = (clean(ver), clean(code));
    let mut out = name.to_string();
    if !ver.is_empty() {
        out.push(' ');
        out.push_str(&ver);
    }
    if !code.is_empty() && code != ver {
        out.push_str(&format!(" ({code})"));
    }
    if ver.is_empty() && code.is_empty() {
        String::new()
    } else {
        out
    }
}

/// `MAGISK_VER` and `MAGISK_VER_CODE` from Magisk's `util_functions.sh`, where the Magisk build
/// replaces `#MAGISK_VERSION_STUB` with `MAGISK_VER='31.1'` / `MAGISK_VER_CODE=31100`
/// (Magisk app/build-logic Setup.kt). Both must be present.
pub fn parse_magisk_util_functions(text: &str) -> Option<(String, String)> {
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.trim().strip_prefix(key)?.strip_prefix('=')?;
            Some(v.trim().trim_matches(|c| c == '\'' || c == '"').to_string())
        })
    };
    let ver = get("MAGISK_VER")?;
    let code = get("MAGISK_VER_CODE")?;
    if code.is_empty() || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((ver, code))
}

/// Provider-specific behavior the rest of the daemon needs. Everything else is generic.
pub trait RootProviderImpl: Send + Sync {
    fn name(&self) -> &'static str;
    /// SELinux label for the daemon's socket and its directory, chosen so that adbd and
    /// app domains may connect under this provider's policy. `None` = leave default.
    fn socket_label(&self) -> Option<&'static str>;
    /// The provider's built-in policy does not let every client reach the socket, so the
    /// module ships `sepolicy.rule` (module/sepolicy.rule) and this provider loads it.
    fn needs_module_sepolicy(&self) -> bool;
}

pub struct KernelSu;
impl RootProviderImpl for KernelSu {
    fn name(&self) -> &'static str {
        "kernelsu"
    }
    fn socket_label(&self) -> Option<&'static str> {
        // Verified on KernelSU Next 3.4.2 / Android 16 policy: adbd, shell and app
        // domains may search ksu_file dirs, write ksu_file sock_files, and connectto
        // the ksu domain. See docs/ARCHITECTURE.md §1.
        Some("u:object_r:ksu_file:s0")
    }
    fn needs_module_sepolicy(&self) -> bool {
        // customize.sh deletes sepolicy.rule on KernelSU: it would only name types
        // (magisk, magisk_file) that KernelSU's policy does not have.
        false
    }
}

/// Magisk (topjohnwu/Magisk v31.1, native/src/sepolicy/rules.rs): magisk_file is open to every
/// domain (dir, sock_file: all permissions), and connectto on the magisk domain is granted to
/// shell and the app domains but NOT adbd; module/sepolicy.rule adds adbd. Untested on a device.
pub struct Magisk;
impl RootProviderImpl for Magisk {
    fn name(&self) -> &'static str {
        "magisk"
    }
    fn socket_label(&self) -> Option<&'static str> {
        Some(MAGISK_FILE)
    }
    fn needs_module_sepolicy(&self) -> bool {
        true
    }
}

/// APatch (bmax121/APatch, apd + AndroidPatch/ap_policy rules.rs): apd applies a cut-down copy
/// of Magisk's rules that creates the magisk domain and magisk_file but grants other domains
/// nothing on them; module/sepolicy.rule (loaded live by apd at post-fs-data) adds the
/// dir search / sock_file write / connectto rules. Untested on a device.
pub struct Apatch;
impl RootProviderImpl for Apatch {
    fn name(&self) -> &'static str {
        "apatch"
    }
    fn socket_label(&self) -> Option<&'static str> {
        Some(MAGISK_FILE)
    }
    fn needs_module_sepolicy(&self) -> bool {
        true
    }
}

const MAGISK_FILE: &str = "u:object_r:magisk_file:s0";

pub struct UnknownProvider;
impl RootProviderImpl for UnknownProvider {
    fn name(&self) -> &'static str {
        "unknown"
    }
    fn socket_label(&self) -> Option<&'static str> {
        None
    }
    fn needs_module_sepolicy(&self) -> bool {
        false
    }
}

pub fn implementation(p: WireProvider) -> Box<dyn RootProviderImpl> {
    match p {
        WireProvider::Kernelsu => Box::new(KernelSu),
        WireProvider::Magisk => Box::new(Magisk),
        WireProvider::Apatch => Box::new(Apatch),
        _ => Box::new(UnknownProvider),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(domain: Option<&str>, ksud: bool, magisk: bool) -> Evidence {
        Evidence { euid: 0, own_domain: domain.map(String::from), ksud_present: ksud, magisk_dir_present: magisk, ..Default::default() }
    }

    fn apatch_files(mut e: Evidence) -> Evidence {
        e.apd_present = true;
        e.ap_dir_present = true;
        e
    }

    #[test]
    fn kernelsu_with_two_signals_is_high() {
        let d = decide(&ev(Some("ksu"), true, false));
        assert_eq!((d.provider, d.confidence), (WireProvider::Kernelsu, Confidence::High));
        assert_eq!(d.signals, vec!["own domain is ksu", "/data/adb/ksud present"]);
    }

    #[test]
    fn domain_beats_leftover_files() {
        // Device moved from Magisk to KernelSU and /data/adb/magisk was left behind.
        let d = decide(&ev(Some("ksu"), true, true));
        assert_eq!(d.provider, WireProvider::Kernelsu);
        let d = decide(&ev(Some("magisk"), true, true));
        assert_eq!(d.provider, WireProvider::Magisk);
        // Leftover APatch files on a KernelSU device.
        assert_eq!(decide(&apatch_files(ev(Some("ksu"), true, false))).provider, WireProvider::Kernelsu);
    }

    #[test]
    fn files_only_is_low_confidence() {
        let d = decide(&ev(Some("su"), true, false));
        assert_eq!((d.provider, d.confidence), (WireProvider::Kernelsu, Confidence::Low));
        let d = decide(&ev(Some("su"), false, true));
        assert_eq!((d.provider, d.confidence), (WireProvider::Magisk, Confidence::Low));
        let d = decide(&apatch_files(ev(None, false, false)));
        assert_eq!((d.provider, d.confidence), (WireProvider::Apatch, Confidence::Low));
    }

    #[test]
    fn conflicting_files_without_domain_is_unknown() {
        assert_eq!(decide(&ev(None, true, true)).provider, WireProvider::Unknown);
        assert_eq!(decide(&apatch_files(ev(None, true, false))).provider, WireProvider::Unknown);
        assert_eq!(decide(&apatch_files(ev(Some("su"), false, true))).provider, WireProvider::Unknown);
    }

    #[test]
    fn non_root_is_none() {
        let mut e = ev(Some("ksu"), true, false);
        e.euid = 2000;
        assert_eq!(decide(&e).provider, WireProvider::None);
    }

    #[test]
    fn magisk_runtime() {
        let mut e = ev(Some("magisk"), false, true);
        e.magisk_tmp_present = true;
        let d = decide(&e);
        assert_eq!((d.provider, d.confidence), (WireProvider::Magisk, Confidence::High));
        assert_eq!(d.signals, vec!["own domain is magisk (Magisk or APatch)", "magisk binary in runtime tmpfs", "/data/adb/magisk present"]);
        // Only the directory: still Magisk, one supporting signal.
        let d = decide(&ev(Some("magisk"), false, true));
        assert_eq!((d.provider, d.confidence), (WireProvider::Magisk, Confidence::Medium));
    }

    #[test]
    fn apatch_shares_the_magisk_domain() {
        let d = decide(&apatch_files(ev(Some("magisk"), false, false)));
        assert_eq!((d.provider, d.confidence), (WireProvider::Apatch, Confidence::High));
        let mut e = ev(Some("magisk"), false, false);
        e.env = EnvProvider::Apatch;
        let d = decide(&e);
        assert_eq!((d.provider, d.confidence), (WireProvider::Apatch, Confidence::Medium));
        // A leftover /data/adb/magisk dir (no running Magisk) does not make it Magisk.
        assert_eq!(decide(&apatch_files(ev(Some("magisk"), false, true))).provider, WireProvider::Apatch);
    }

    #[test]
    fn magisk_and_apatch_both_installed() {
        // Running Magisk owns the module scripts (apd skips them when magisk is present).
        let mut e = apatch_files(ev(Some("magisk"), false, true));
        e.magisk_tmp_present = true;
        assert_eq!(decide(&e).provider, WireProvider::Magisk);
        // Unless apd itself started us.
        e.env = EnvProvider::Apatch;
        assert_eq!(decide(&e).provider, WireProvider::Apatch);
    }

    #[test]
    fn magisk_domain_alone_is_low() {
        let d = decide(&ev(Some("magisk"), false, false));
        assert_eq!((d.provider, d.confidence), (WireProvider::Magisk, Confidence::Low));
        assert_eq!(d.signals, vec!["own domain is magisk (Magisk or APatch)"]);
    }

    #[test]
    fn environment() {
        assert_eq!(EnvProvider::from_vars(Some("true"), None), EnvProvider::KernelSu);
        assert_eq!(EnvProvider::from_vars(None, Some("true")), EnvProvider::Apatch);
        assert_eq!(EnvProvider::from_vars(Some("true"), Some("true")), EnvProvider::Conflict);
        assert_eq!(EnvProvider::from_vars(Some("1"), Some("false")), EnvProvider::None);
        // Env alone (manual start from a KernelSU module shell, unusual domain).
        let mut e = ev(Some("su"), false, false);
        e.env = EnvProvider::KernelSu;
        assert_eq!(decide(&e).provider, WireProvider::Kernelsu);
        // Conflicting env is ignored.
        e.env = EnvProvider::Conflict;
        assert_eq!(decide(&e).provider, WireProvider::Unknown);
        // KSU=true in a magisk-domain process is ignored (the domain wins).
        let mut e = ev(Some("magisk"), false, true);
        e.env = EnvProvider::KernelSu;
        assert_eq!(decide(&e).provider, WireProvider::Magisk);
    }

    #[test]
    fn variants() {
        let mut e = ev(Some("magisk"), false, true);
        e.versions.magisk = Some(("31.1".into(), "31100".into()));
        e.versions.ksu = Some(("v1.0.5".into(), "12100".into()));
        assert_eq!(decide(&e).variant, "Magisk 31.1 (31100)");
        let mut e = ev(Some("ksu"), true, false);
        assert_eq!(decide(&e).variant, "");
        e.versions.ksu = Some(("v3.4.2".into(), "32542".into()));
        assert_eq!(decide(&e).variant, "KernelSU v3.4.2 (32542)");
        let mut e = apatch_files(ev(Some("magisk"), false, false));
        e.versions.apatch = Some(("11282".into(), "11282".into()));
        assert_eq!(decide(&e).variant, "APatch 11282");
        assert_eq!(decide(&ev(None, true, true)).variant, "");
        assert_eq!(format_variant("X", " 1.0\n", ""), "X 1.0");
        assert_eq!(format_variant("X", "", "7"), "X (7)");
        assert_eq!(format_variant("X", "", " "), "");
        assert_eq!(format_variant("X", &"9".repeat(100), "").len(), 2 + 48);
    }

    #[test]
    fn magisk_version_file() {
        let text = "############\n# Magisk General Utility Functions\n############\n\nMAGISK_VER='31.1'\nMAGISK_VER_CODE=31100\n\n# BOOTMODE=\n";
        assert_eq!(parse_magisk_util_functions(text), Some(("31.1".into(), "31100".into())));
        assert_eq!(parse_magisk_util_functions("MAGISK_VER=\"27.0\"\r\nMAGISK_VER_CODE=27000\r\n"), Some(("27.0".into(), "27000".into())));
        // The unbuilt source still has the stub: no version.
        assert_eq!(parse_magisk_util_functions("#MAGISK_VERSION_STUB\n"), None);
        assert_eq!(parse_magisk_util_functions("MAGISK_VER='1'\nMAGISK_VER_CODE=abc\n"), None);
        // MAGISK_VER must not match MAGISK_VER_CODE's line.
        assert_eq!(parse_magisk_util_functions("MAGISK_VER_CODE=26400\nMAGISK_VER='26.4'\n"), Some(("26.4".into(), "26400".into())));
    }

    #[test]
    fn labels_per_provider() {
        let l = |p| implementation(p).socket_label();
        assert_eq!(l(WireProvider::Kernelsu), Some("u:object_r:ksu_file:s0"));
        assert_eq!(l(WireProvider::Magisk), Some("u:object_r:magisk_file:s0"));
        assert_eq!(l(WireProvider::Apatch), Some("u:object_r:magisk_file:s0"));
        assert_eq!(l(WireProvider::Unknown), None);
        assert_eq!(l(WireProvider::None), None);
        let n = |p| implementation(p).name();
        assert_eq!([n(WireProvider::Kernelsu), n(WireProvider::Magisk), n(WireProvider::Apatch), n(WireProvider::Unknown)], ["kernelsu", "magisk", "apatch", "unknown"]);
        let s = |p| implementation(p).needs_module_sepolicy();
        assert!(!s(WireProvider::Kernelsu) && s(WireProvider::Magisk) && s(WireProvider::Apatch) && !s(WireProvider::Unknown));
    }

    /// The shipped rule file must grant what the Magisk/APatch labels rely on.
    #[test]
    fn module_sepolicy_rule_matches_labels() {
        let rules = include_str!("../../../module/sepolicy.rule");
        let stmts: Vec<&str> = rules.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        assert!(!rules.contains('\r'), "sepolicy.rule must use LF line endings");
        for dom in ["adbd", "shell", "untrusted_app_all", "platform_app", "system_app", "priv_app"] {
            for want in [format!("allow {dom} magisk unix_stream_socket connectto"), format!("allow {dom} magisk_file dir search"), format!("allow {dom} magisk_file sock_file write")] {
                assert!(stmts.contains(&want.as_str()), "missing `{want}`");
            }
        }
        // Minimal: allow statements only, one source domain per line (an unknown type then
        // fails only its own line), never a wildcard or a type/permissive change.
        for s in &stmts {
            assert!(s.starts_with("allow ") && s.split_whitespace().count() == 5, "unexpected statement `{s}`");
            assert!(!s.contains('*') && !s.contains('{'), "unexpected statement `{s}`");
        }
        assert_eq!(stmts.len(), 18);
    }
}
