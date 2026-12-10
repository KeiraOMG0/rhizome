//! Peer trust classification for daemon connections.
//!
//! The daemon socket is reachable by every SELinux domain under KernelSU's policy
//! (measured on-device, see docs/ARCHITECTURE.md §1), so the daemon must decide who
//! is talking to it from kernel-provided credentials: `SO_PEERCRED` (uid/pid) and
//! `SO_PEERSEC` (SELinux context). Neither can be forged by an unprivileged peer.
//!
//! Classes:
//! * `Host`  – the connection was opened by adbd (domain `adbd`), i.e. an
//!   authorized ADB host via `adb forward` / transport service. Trust = ADB auth.
//! * `Root`  – uid 0. Already fully privileged; refusing it adds no security.
//! * `Shell` – uid 2000 but NOT adbd (e.g. `adb shell` client, or a Shizuku server
//!   started in adb mode). Restricted: granting it root-backed reads would let any
//!   Shizuku-authorized app escalate to root.
//! * `App`   – any other uid. Denied unless the user granted that app (grant store: M1.5).

use crate::capability::{Capability, CapabilitySet};

pub const AID_ROOT: u32 = 0;
pub const AID_SHELL: u32 = 2000;
/// Android multi-user: uid = user_id * PER_USER_RANGE + app_id.
pub const PER_USER_RANGE: u32 = 100_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerCred {
    pub uid: u32,
    pub pid: i32,
    /// Full SELinux context, e.g. `u:r:adbd:s0`. `None` if SELinux is disabled or unreadable.
    pub selinux_context: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerClass {
    Host,
    Root,
    Shell,
    App { uid: u32 },
}

impl PeerClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            PeerClass::Host => "host",
            PeerClass::Root => "root",
            PeerClass::Shell => "shell",
            PeerClass::App { .. } => "app",
        }
    }
}

/// Extracts the type/domain field from `user:role:type:level[:categories]`.
pub fn selinux_domain(context: &str) -> Option<&str> {
    let mut it = context.split(':');
    let (_user, _role, ty) = (it.next()?, it.next()?, it.next()?);
    it.next()?; // level is mandatory on Android (MLS)
    if ty.is_empty() {
        None
    } else {
        Some(ty)
    }
}

pub fn classify(peer: &PeerCred) -> PeerClass {
    let domain = peer.selinux_context.as_deref().and_then(selinux_domain);
    // adbd runs as shell uid on stock (or root with `adb root` / custom setups).
    if domain == Some("adbd") && (peer.uid == AID_SHELL || peer.uid == AID_ROOT) {
        return PeerClass::Host;
    }
    match peer.uid {
        AID_ROOT => PeerClass::Root,
        AID_SHELL => PeerClass::Shell,
        uid => PeerClass::App { uid },
    }
}

/// Capabilities a peer class may be granted before negotiation. `grants` is the set
/// the user approved for this specific app (empty until the grant store exists).
pub fn allowed_capabilities(class: &PeerClass, all: &CapabilitySet, app_grants: &CapabilitySet) -> CapabilitySet {
    match class {
        PeerClass::Host | PeerClass::Root => all.clone(),
        // device.read exposes only facts shell can already read via getprop.
        PeerClass::Shell => all.iter().filter(|c| **c == Capability::DeviceRead).cloned().collect(),
        PeerClass::App { .. } => all.intersection(app_grants),
    }
}

/// Capabilities a peer class may use on a daemon that itself runs **without root**, as uid 2000
/// (no-root mode, docs/NOROOT.md). That daemon holds no privilege beyond uid 2000, so the host
/// (adbd), root and shell peers may use everything it detected: none of them gains anything
/// (a shell peer already is uid 2000). Apps get nothing: they are not uid 2000, and the stock
/// SELinux policy does not let them connect to a shell-owned socket anyway.
/// Dangerous capabilities still have to be named in Hello ([`crate::capability::negotiate`]).
pub fn allowed_in_shell_mode(class: &PeerClass, all: &CapabilitySet) -> CapabilitySet {
    match class {
        PeerClass::Host | PeerClass::Root | PeerClass::Shell => all.clone(),
        PeerClass::App { .. } => CapabilitySet::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cred(uid: u32, ctx: &str) -> PeerCred {
        PeerCred { uid, pid: 1, selinux_context: Some(ctx.into()) }
    }

    #[test]
    fn domain_parsing() {
        assert_eq!(selinux_domain("u:r:adbd:s0"), Some("adbd"));
        assert_eq!(selinux_domain("u:r:untrusted_app:s0:c512,c768"), Some("untrusted_app"));
        assert_eq!(selinux_domain("u:r:adbd"), None);
        assert_eq!(selinux_domain("garbage"), None);
        assert_eq!(selinux_domain("u:r::s0"), None);
    }

    #[test]
    fn stock_adbd_is_host() {
        assert_eq!(classify(&cred(2000, "u:r:adbd:s0")), PeerClass::Host);
    }

    #[test]
    fn shell_domain_with_shell_uid_is_not_host() {
        // e.g. Shizuku server or `adb shell` client: same uid as adbd, different domain.
        assert_eq!(classify(&cred(2000, "u:r:shell:s0")), PeerClass::Shell);
    }

    #[test]
    fn app_uid_cannot_claim_host_even_with_adbd_context() {
        assert_eq!(classify(&cred(10234, "u:r:adbd:s0")), PeerClass::App { uid: 10234 });
    }

    #[test]
    fn root_in_ksu_domain_is_root() {
        // Also covers this dev phone, where the bridge's adbd runs as u:r:ksu:s0 uid 0.
        assert_eq!(classify(&cred(0, "u:r:ksu:s0")), PeerClass::Root);
    }

    #[test]
    fn missing_context_falls_back_to_uid() {
        let p = PeerCred { uid: 2000, pid: 1, selinux_context: None };
        assert_eq!(classify(&p), PeerClass::Shell);
    }

    #[test]
    fn app_gets_only_its_grants() {
        let all: CapabilitySet = ["device.read", "packages.read"].iter().map(|s| s.parse().unwrap()).collect();
        assert!(allowed_capabilities(&PeerClass::App { uid: 10001 }, &all, &CapabilitySet::new()).is_empty());
        let grants: CapabilitySet = ["packages.read", "network"].iter().map(|s| s.parse().unwrap()).collect();
        let got = allowed_capabilities(&PeerClass::App { uid: 10001 }, &all, &grants);
        assert_eq!(got.to_strings(), vec!["packages.read"]);
    }

    #[test]
    fn shell_mode_daemon_gives_shell_everything_and_apps_nothing() {
        let all: CapabilitySet = ["device.read", "packages.read", "packages.manage"].iter().map(|s| s.parse().unwrap()).collect();
        for c in [PeerClass::Host, PeerClass::Root, PeerClass::Shell] {
            assert_eq!(allowed_in_shell_mode(&c, &all), all, "{c:?}");
        }
        assert!(allowed_in_shell_mode(&PeerClass::App { uid: 10123 }, &all).is_empty());
    }

    #[test]
    fn shell_is_limited_to_device_read() {
        let all: CapabilitySet = ["device.read", "files.read", "packages.read"].iter().map(|s| s.parse().unwrap()).collect();
        assert_eq!(allowed_capabilities(&PeerClass::Shell, &all, &CapabilitySet::new()).to_strings(), vec!["device.read"]);
    }
}
