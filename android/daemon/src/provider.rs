//! Root provider abstraction and runtime detection.
//!
//! Detection never trusts a single marker. Evidence is gathered at runtime (see
//! `detect::gather_evidence`) and combined here; the result records which signals
//! agreed so the host can see why a decision was made.

use adb_ultimate_protocol::v1::RootProvider as WireProvider;

/// What we observed about our own process and the filesystem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evidence {
    pub euid: u32,
    /// SELinux domain of this daemon process, e.g. "ksu" or "magisk".
    pub own_domain: Option<String>,
    /// `/data/adb/ksud` exists and is a regular file.
    pub ksud_present: bool,
    /// `/data/adb/magisk` exists and is a directory.
    pub magisk_dir_present: bool,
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
}

pub fn decide(e: &Evidence) -> Detection {
    if e.euid != 0 {
        return Detection { provider: WireProvider::None, confidence: Confidence::High, signals: vec!["euid != 0"] };
    }
    let dom = e.own_domain.as_deref();
    let mut ksu = Vec::new();
    let mut magisk = Vec::new();
    if dom == Some("ksu") {
        ksu.push("own domain is ksu");
    }
    if e.ksud_present {
        ksu.push("/data/adb/ksud present");
    }
    if dom == Some("magisk") {
        magisk.push("own domain is magisk");
    }
    if e.magisk_dir_present {
        magisk.push("/data/adb/magisk present");
    }
    // The process domain is the strongest signal: it says who actually started us.
    // A leftover file from a previously installed provider must not override it.
    let (provider, signals, domain_match) = match (dom, ksu.len(), magisk.len()) {
        (Some("ksu"), _, _) => (WireProvider::Kernelsu, ksu, true),
        (Some("magisk"), _, _) => (WireProvider::Magisk, magisk, true),
        (_, k, 0) if k > 0 => (WireProvider::Kernelsu, ksu, false),
        (_, 0, m) if m > 0 => (WireProvider::Magisk, magisk, false),
        _ => (WireProvider::Unknown, vec!["uid 0 but no provider signal agreed"], false),
    };
    let confidence = match (domain_match, signals.len()) {
        (true, n) if n >= 2 => Confidence::High,
        (true, _) => Confidence::Medium,
        (false, _) if provider != WireProvider::Unknown => Confidence::Low,
        _ => Confidence::Low,
    };
    Detection { provider, confidence, signals }
}

/// Provider-specific behavior the rest of the daemon needs. Everything else is generic.
pub trait RootProviderImpl: Send + Sync {
    fn name(&self) -> &'static str;
    /// SELinux label for the daemon's socket and its directory, chosen so that adbd and
    /// app domains may connect under this provider's policy. `None` = leave default.
    fn socket_label(&self) -> Option<&'static str>;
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
}

/// Placeholder until M7. Label deliberately unset: Magisk's policy has not been verified.
pub struct Magisk;
impl RootProviderImpl for Magisk {
    fn name(&self) -> &'static str {
        "magisk"
    }
    fn socket_label(&self) -> Option<&'static str> {
        None
    }
}

pub struct UnknownProvider;
impl RootProviderImpl for UnknownProvider {
    fn name(&self) -> &'static str {
        "unknown"
    }
    fn socket_label(&self) -> Option<&'static str> {
        None
    }
}

pub fn implementation(p: WireProvider) -> Box<dyn RootProviderImpl> {
    match p {
        WireProvider::Kernelsu => Box::new(KernelSu),
        WireProvider::Magisk => Box::new(Magisk),
        _ => Box::new(UnknownProvider),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(domain: Option<&str>, ksud: bool, magisk: bool) -> Evidence {
        Evidence { euid: 0, own_domain: domain.map(String::from), ksud_present: ksud, magisk_dir_present: magisk }
    }

    #[test]
    fn kernelsu_with_two_signals_is_high() {
        let d = decide(&ev(Some("ksu"), true, false));
        assert_eq!((d.provider, d.confidence), (WireProvider::Kernelsu, Confidence::High));
    }

    #[test]
    fn domain_beats_leftover_files() {
        // Device moved from Magisk to KernelSU and /data/adb/magisk was left behind.
        let d = decide(&ev(Some("ksu"), true, true));
        assert_eq!(d.provider, WireProvider::Kernelsu);
        let d = decide(&ev(Some("magisk"), true, true));
        assert_eq!(d.provider, WireProvider::Magisk);
    }

    #[test]
    fn files_only_is_low_confidence() {
        let d = decide(&ev(Some("su"), true, false));
        assert_eq!((d.provider, d.confidence), (WireProvider::Kernelsu, Confidence::Low));
    }

    #[test]
    fn conflicting_files_without_domain_is_unknown() {
        assert_eq!(decide(&ev(None, true, true)).provider, WireProvider::Unknown);
    }

    #[test]
    fn non_root_is_none() {
        let mut e = ev(Some("ksu"), true, false);
        e.euid = 2000;
        assert_eq!(decide(&e).provider, WireProvider::None);
    }
}
