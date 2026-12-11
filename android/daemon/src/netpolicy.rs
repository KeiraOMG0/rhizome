//! `manager.network.get` / `manager.network.allow` (docs/MANAGER.md "Blocked network access"):
//! the manager app's own NetworkPolicyManager uid policy.
//!
//! LineageOS-style ROMs implement their per-app "Network access" switch as uid policy bits
//! (`POLICY_REJECT_CELLULAR` 0x10000, `POLICY_REJECT_WIFI` 0x8000, `POLICY_REJECT_VPN` 0x20000,
//! `POLICY_REJECT_ALL` 0x40000 in that ROM's `NetworkPolicyManager`). When one is set for the
//! manager, its HTTPS requests fail ("Unable to resolve host"). The manager cannot change its
//! own policy (MANAGE_NETWORK_POLICY is a signature permission), the root daemon can.
//!
//! Rules: the uid is always the pinned manager's (resolved by the caller, never taken from the
//! request); `allow` removes only bits that are (a) set, (b) one of the network-blocking
//! constants above, and (c) defined by THIS framework under that name with that value (read by
//! the helper through reflection), so on a ROM where a value means something else nothing is
//! touched. Stock Android defines none of them: `allow` answers UNSUPPORTED_OPERATION. The
//! framework calls (`getUidPolicy`, `removeUidPolicy`, `isUidNetworkingBlocked`) are in the
//! framework helper (Java, app_process as root).

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;

/// The network-blocking uid policy constants: (name, value). Only these are ever removed.
pub const BLOCKING: &[(&str, u32)] = &[("POLICY_REJECT_ALL", 0x40000), ("POLICY_REJECT_CELLULAR", 0x10000), ("POLICY_REJECT_WIFI", 0x8000), ("POLICY_REJECT_VPN", 0x20000)];

/// The blocking bits this framework defines (same name and value as in [`BLOCKING`]).
pub fn supported_mask(constants: &[v1::PolicyConstant]) -> u32 {
    BLOCKING.iter().filter(|(n, v)| constants.iter().any(|c| c.name == *n && c.value == *v)).fold(0, |m, (_, v)| m | v)
}

/// Names of the set bits of `policy` that the framework names (single-bit POLICY_* constants;
/// POLICY_NONE = 0 is not a flag). Unknown set bits are shown as hex.
pub fn flag_names(policy: u32, constants: &[v1::PolicyConstant]) -> Vec<String> {
    let mut out = Vec::new();
    let mut named = 0u32;
    for c in constants.iter().filter(|c| c.value != 0 && c.value.is_power_of_two()) {
        if policy & c.value != 0 && named & c.value == 0 {
            out.push(c.name.clone());
            named |= c.value;
        }
    }
    let rest = policy & !named;
    if rest != 0 {
        out.push(format!("0x{rest:x}"));
    }
    out
}

fn names_of(bits: u32) -> Vec<String> {
    BLOCKING.iter().filter(|(_, v)| bits & v != 0).map(|(n, _)| n.to_string()).collect()
}

/// Fills the derived fields of a helper answer.
pub fn finish(mut n: v1::ManagerNetwork, package: &str, uid: u32) -> v1::ManagerNetwork {
    let supported = supported_mask(&n.constants);
    n.package = package.into();
    n.uid = uid;
    n.supported = supported != 0;
    n.blocking_bits = n.policy & supported;
    n.blocked_by_policy = n.blocking_bits != 0;
    n.policy_flags = flag_names(n.policy, &n.constants);
    n.constants.clear();
    n
}

/// The framework calls, so this can be tested without Android: `(uid, remove_bits)` -> the
/// helper's raw answer (`remove_bits` 0 = read only).
pub type HelperCall<'a> = &'a dyn Fn(u32, u32) -> Result<v1::ManagerNetwork, ApiError>;

pub fn handle(op: &str, package: &str, uid: u32, helper: HelperCall<'_>) -> Result<v1::ManagerNetwork, ApiError> {
    let now = finish(helper(uid, 0)?, package, uid);
    match op {
        "manager.network.get" => Ok(now),
        "manager.network.allow" => {
            if !now.supported {
                return Err(ApiError::new(
                    ErrorCode::UnsupportedOperation,
                    op,
                    "this Android has no per-app network block in NetworkPolicyManager (no POLICY_REJECT_* constants); if the manager has no network, check App info › Mobile data & Wi-Fi, Data Saver, or a firewall app",
                )
                .backend("netpolicy"));
            }
            if now.blocking_bits == 0 {
                let mut n = now;
                n.note = "no network block is set for the manager; nothing changed".into();
                return Ok(n);
            }
            let remove = now.blocking_bits;
            let mut after = finish(helper(uid, remove)?, package, uid);
            after.removed = names_of(remove & !after.blocking_bits);
            if after.blocking_bits != 0 {
                after.note = format!("still set after removing: {}", names_of(after.blocking_bits).join(", "));
            }
            Ok(after)
        }
        _ => Err(ApiError::new(ErrorCode::InvalidRequest, op, "not a manager.network operation")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn lineage() -> Vec<v1::PolicyConstant> {
        [("POLICY_NONE", 0), ("POLICY_REJECT_METERED_BACKGROUND", 1), ("POLICY_ALLOW_METERED_BACKGROUND", 4), ("POLICY_REJECT_WIFI", 0x8000), ("POLICY_REJECT_CELLULAR", 0x10000), ("POLICY_REJECT_VPN", 0x20000), ("POLICY_REJECT_ALL", 0x40000)]
            .iter()
            .map(|(n, v)| v1::PolicyConstant { name: n.to_string(), value: *v })
            .collect()
    }

    fn aosp() -> Vec<v1::PolicyConstant> {
        lineage().into_iter().filter(|c| c.value < 0x8000).collect()
    }

    /// A fake helper keeping a policy and recording removals.
    struct Fake {
        policy: Cell<u32>,
        constants: Vec<v1::PolicyConstant>,
        removed: RefCell<Vec<u32>>,
    }

    impl Fake {
        fn call(&self, uid: u32, remove: u32) -> Result<v1::ManagerNetwork, ApiError> {
            assert_eq!(uid, 10300);
            if remove != 0 {
                self.removed.borrow_mut().push(remove);
                self.policy.set(self.policy.get() & !remove);
            }
            Ok(v1::ManagerNetwork { policy: self.policy.get(), constants: self.constants.clone(), networking_blocked: -1, ..Default::default() })
        }
    }

    #[test]
    fn masks_and_names() {
        assert_eq!(supported_mask(&lineage()), 0x78000);
        assert_eq!(supported_mask(&aosp()), 0);
        // A constant with the right name but another value is not trusted.
        let odd = vec![v1::PolicyConstant { name: "POLICY_REJECT_ALL".into(), value: 0x2 }];
        assert_eq!(supported_mask(&odd), 0);
        assert_eq!(flag_names(0x40001, &lineage()), vec!["POLICY_REJECT_METERED_BACKGROUND", "POLICY_REJECT_ALL"]);
        assert_eq!(flag_names(0x100000, &lineage()), vec!["0x100000"]);
        assert!(flag_names(0, &lineage()).is_empty());
    }

    #[test]
    fn allow_removes_only_blocking_bits() {
        // REJECT_ALL + REJECT_WIFI + data saver background bit + an unknown high bit.
        let f = Fake { policy: Cell::new(0x40000 | 0x8000 | 0x1 | 0x100000), constants: lineage(), removed: RefCell::default() };
        let call = |u, r| f.call(u, r);
        let before = handle("manager.network.get", "dev.rhizome.manager", 10300, &call).unwrap();
        assert!(before.blocked_by_policy && before.supported);
        assert_eq!(before.blocking_bits, 0x48000);
        assert!(f.removed.borrow().is_empty(), "get changes nothing");
        let after = handle("manager.network.allow", "dev.rhizome.manager", 10300, &call).unwrap();
        assert_eq!(*f.removed.borrow(), vec![0x48000]);
        assert_eq!(after.policy, 0x1 | 0x100000, "other bits untouched");
        assert!(!after.blocked_by_policy);
        assert_eq!(after.removed, vec!["POLICY_REJECT_ALL", "POLICY_REJECT_WIFI"]);
        assert!(after.constants.is_empty() && after.package == "dev.rhizome.manager" && after.uid == 10300);
        // Again: nothing to do, nothing removed.
        let again = handle("manager.network.allow", "dev.rhizome.manager", 10300, &call).unwrap();
        assert!(again.removed.is_empty() && again.note.contains("nothing changed"));
        assert_eq!(f.removed.borrow().len(), 1);
    }

    #[test]
    fn stock_android_is_unsupported() {
        // Even if a high bit happens to be set, without the constants nothing is removed.
        let f = Fake { policy: Cell::new(0x40000), constants: aosp(), removed: RefCell::default() };
        let call = |u, r| f.call(u, r);
        let g = handle("manager.network.get", "dev.rhizome.manager", 10300, &call).unwrap();
        assert!(!g.supported && !g.blocked_by_policy && g.blocking_bits == 0);
        let e = handle("manager.network.allow", "dev.rhizome.manager", 10300, &call).unwrap_err();
        assert_eq!(e.code, ErrorCode::UnsupportedOperation);
        assert!(f.removed.borrow().is_empty());
    }

    #[test]
    fn only_defined_constants_are_removed() {
        // A ROM that defines only REJECT_ALL: REJECT_WIFI's value is someone else's bit there.
        let only_all = vec![v1::PolicyConstant { name: "POLICY_REJECT_ALL".into(), value: 0x40000 }];
        let f = Fake { policy: Cell::new(0x40000 | 0x8000), constants: only_all, removed: RefCell::default() };
        let call = |u, r| f.call(u, r);
        let a = handle("manager.network.allow", "dev.rhizome.manager", 10300, &call).unwrap();
        assert_eq!(*f.removed.borrow(), vec![0x40000]);
        assert_eq!(a.policy, 0x8000);
    }
}
