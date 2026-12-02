//! Which version to install, which installed modules have updates, and signer pinning
//! (docs/STORE.md#updates). Same rules as the manager's `StoreRules.java`.

use std::cmp::Ordering;

use crate::index::{Module, Version};
use crate::StoreError;

/// Compares dotted numeric versions (`0.10.0` > `0.9.1`); missing parts count as 0 and a
/// non-numeric part compares by its leading digits (`1.2-rc1` = `1.2`).
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    fn parts(s: &str) -> Vec<u64> {
        s.split('.')
            .map(|p| {
                let d: String = p.chars().take_while(|c| c.is_ascii_digit()).take(18).collect();
                d.parse().unwrap_or(0)
            })
            .collect()
    }
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..pa.len().max(pb.len()) {
        match pa.get(i).copied().unwrap_or(0).cmp(&pb.get(i).copied().unwrap_or(0)) {
            Ordering::Equal => {}
            o => return o,
        }
    }
    Ordering::Equal
}

/// Whether `v` runs with the daemon: no minimum, unknown daemon version, or daemon >= minimum.
pub fn compatible(v: &Version, daemon_version: Option<&str>) -> bool {
    match daemon_version {
        _ if v.min_daemon_version.is_empty() => true,
        None => true,
        Some(d) => version_cmp(d, &v.min_daemon_version) != Ordering::Less,
    }
}

/// The newest version that works with this daemon.
pub fn latest<'a>(m: &'a Module, daemon_version: Option<&str>) -> Option<&'a Version> {
    m.versions.iter().filter(|v| compatible(v, daemon_version)).max_by_key(|v| v.version_code)
}

/// What is installed of a package (from `modules.list` / `apps.info`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub version_code: i64,
    pub version_name: String,
    /// Signing certificate SHA-256 values of the installed APK.
    pub certs: Vec<String>,
}

/// Update state of one installed module against one repository module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck<'a> {
    /// The installed version is the newest compatible one (or newer).
    UpToDate,
    /// A newer version, signed by the installed certificate.
    Available(&'a Version),
    /// A newer version exists but cannot be installed through the store.
    Blocked(&'a Version, String),
}

/// Compares an installed module with the repository. A newer version signed by a different
/// certificate is `Blocked`, never offered (the user must decide outside the store).
pub fn update_for<'a>(m: &'a Module, installed: &Installed, daemon_version: Option<&str>) -> UpdateCheck<'a> {
    let Some(v) = latest(m, daemon_version) else {
        return blocked_by_daemon(m, installed);
    };
    if v.version_code <= installed.version_code {
        return UpdateCheck::UpToDate;
    }
    match check_signer(Some(installed), &v.cert_sha256) {
        Ok(()) => UpdateCheck::Available(v),
        Err(e) => UpdateCheck::Blocked(v, e.to_string()),
    }
}

fn blocked_by_daemon<'a>(m: &'a Module, installed: &Installed) -> UpdateCheck<'a> {
    match m.versions.iter().max_by_key(|v| v.version_code) {
        Some(v) if v.version_code > installed.version_code => {
            UpdateCheck::Blocked(v, format!("needs daemon {} or newer: update the Rhizome module first", v.min_daemon_version))
        }
        _ => UpdateCheck::UpToDate,
    }
}

/// Signer pinning: installing over an installed package needs the same certificate.
/// Not installed (`None`) = nothing to pin.
pub fn check_signer(installed: Option<&Installed>, want_cert: &str) -> Result<(), StoreError> {
    let Some(i) = installed else { return Ok(()) };
    if i.certs.iter().any(|c| c.eq_ignore_ascii_case(want_cert)) {
        return Ok(());
    }
    let have = if i.certs.is_empty() { "an unknown certificate".to_string() } else { i.certs.join(", ") };
    Err(StoreError::Refused(format!(
        "the installed app is signed by {have}, the repository's APK by {want_cert}; a different signer can be a different author, so the store does not replace it"
    )))
}

/// Full install check for `v` over what is installed: signer pin and no downgrade or
/// reinstall of the same version.
pub fn check_install(installed: Option<&Installed>, v: &Version) -> Result<(), StoreError> {
    check_signer(installed, &v.cert_sha256)?;
    if let Some(i) = installed {
        if v.version_code < i.version_code {
            return Err(StoreError::Refused(format!(
                "version {} ({}) is older than the installed {} ({}); the store never downgrades",
                v.version_name, v.version_code, i.version_name, i.version_code
            )));
        }
        if v.version_code == i.version_code {
            return Err(StoreError::Refused(format!("version {} ({}) is already installed", v.version_name, v.version_code)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::sample;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(version_cmp("0.10.0", "0.9.1"), Ordering::Greater);
        assert_eq!(version_cmp("0.9", "0.9.0"), Ordering::Equal);
        assert_eq!(version_cmp("1.2-rc1", "1.2"), Ordering::Equal);
        assert_eq!(version_cmp("0.9.0", "1"), Ordering::Less);
        assert_eq!(version_cmp("", "0"), Ordering::Equal);
        assert_eq!(version_cmp("99999999999999999999999", "1"), Ordering::Greater);
    }

    #[test]
    fn latest_respects_min_daemon() {
        let mut m = sample().modules.remove(0);
        assert_eq!(latest(&m, None).unwrap().version_code, 9);
        assert_eq!(latest(&m, Some("0.9.0")).unwrap().version_code, 9);
        assert_eq!(latest(&m, Some("0.10.1")).unwrap().version_code, 9);
        assert_eq!(latest(&m, Some("0.8.5")).unwrap().version_code, 8);
        m.versions[1].min_daemon_version = "0.9.0".into();
        assert!(latest(&m, Some("0.8.0")).is_none());
    }

    fn inst(code: i64, cert: &str) -> Installed {
        Installed { version_code: code, version_name: format!("v{code}"), certs: vec![cert.to_string()] }
    }

    #[test]
    fn update_selection() {
        let m = sample().modules.remove(0);
        let b = "b".repeat(64);
        assert!(matches!(update_for(&m, &inst(8, &b), Some("0.9.0")), UpdateCheck::Available(v) if v.version_code == 9));
        assert_eq!(update_for(&m, &inst(9, &b), Some("0.9.0")), UpdateCheck::UpToDate);
        assert_eq!(update_for(&m, &inst(12, &b), Some("0.9.0")), UpdateCheck::UpToDate);
        // newest needs a newer daemon: v8 is the newest compatible, installed already
        assert_eq!(update_for(&m, &inst(8, &b), Some("0.8.0")), UpdateCheck::UpToDate);
        // cert pinning: newer version signed by someone else is blocked, not offered
        let other = "d".repeat(64);
        assert!(matches!(update_for(&m, &inst(8, &other), None), UpdateCheck::Blocked(v, why) if v.version_code == 9 && why.contains("signed by")));
        // uppercase installed cert still matches
        assert!(matches!(update_for(&m, &inst(8, &"B".repeat(64)), None), UpdateCheck::Available(_)));
        // nothing compatible at all
        let mut m2 = m.clone();
        for v in &mut m2.versions {
            v.min_daemon_version = "5.0".into();
        }
        assert!(matches!(update_for(&m2, &inst(1, &b), Some("0.9.0")), UpdateCheck::Blocked(_, why) if why.contains("daemon")));
    }

    #[test]
    fn install_checks() {
        let m = sample().modules.remove(0);
        let v9 = &m.versions[0];
        let b = "b".repeat(64);
        assert!(check_install(None, v9).is_ok());
        assert!(check_install(Some(&inst(8, &b)), v9).is_ok());
        assert!(check_install(Some(&inst(9, &b)), v9).unwrap_err().to_string().contains("already"));
        assert!(check_install(Some(&inst(10, &b)), v9).unwrap_err().to_string().contains("downgrade"));
        assert!(check_install(Some(&inst(8, &"e".repeat(64))), v9).unwrap_err().to_string().contains("signed by"));
        let none = Installed { version_code: 1, version_name: String::new(), certs: vec![] };
        assert!(check_install(Some(&none), v9).is_err());
    }
}
