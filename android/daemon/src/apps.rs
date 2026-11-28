//! Resolves an app uid to its package(s) and signing certificate without a JVM.
//!
//! - uid -> package: `/data/system/packages.list`, the file PackageManager writes for
//!   native consumers (run-as, installd, debuggerd). One line per package:
//!   `<package> <app uid> <debuggable> <data dir> <seinfo> <gids> ...`. Uids are for user 0;
//!   other users share the app id (uid % 100000).
//! - package -> APK: `/data/app/~~<rand>/<package>-<rand>/base.apk` (Android 11+) or
//!   `/data/app/<package>-<n>/base.apk` (older). Only user-installed apps live there;
//!   system apps cannot be granted in M1.5 (reported as unresolvable).
//! - APK -> certificate: see apksig.rs.

use std::fs;
use std::path::{Path, PathBuf};

use adb_ultimate_core::peer::PER_USER_RANGE;

pub const PACKAGES_LIST: &str = "/data/system/packages.list";
pub const DATA_APP: &str = "/data/app";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIdentity {
    pub package: String,
    /// The connecting uid (includes the user id).
    pub uid: u32,
    pub cert_sha256: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ResolveError {
    #[error("cannot read {0}: {1}")]
    PackagesList(String, String),
    #[error("no installed package has uid {0}")]
    UnknownUid(u32),
    #[error("uid {0} is shared by several packages ({1}); shared uids cannot be granted")]
    SharedUid(u32, String),
    #[error("package {0} not found (not installed, or not a user app)")]
    UnknownPackage(String),
    #[error("APK of {0} not found under /data/app (system apps cannot be granted)")]
    NoApk(String),
    #[error("cannot read the signing certificate of {0}: {1}")]
    Cert(String, String),
}

/// Parsed packages.list: (package, app id) pairs.
pub fn parse_packages_list(text: &str) -> Vec<(String, u32)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_ascii_whitespace();
            let pkg = it.next()?;
            let uid: u32 = it.next()?.parse().ok()?;
            Some((pkg.to_string(), uid % PER_USER_RANGE))
        })
        .collect()
}

pub fn packages_for_uid(list: &[(String, u32)], uid: u32) -> Vec<&str> {
    let app_id = uid % PER_USER_RANGE;
    list.iter().filter(|(_, a)| *a == app_id).map(|(p, _)| p.as_str()).collect()
}

pub fn app_id_of(list: &[(String, u32)], package: &str) -> Option<u32> {
    list.iter().find(|(p, _)| p == package).map(|(_, a)| *a)
}

/// Finds `base.apk` of a user-installed package under `data_app`.
pub fn find_apk(data_app: &Path, package: &str) -> Option<PathBuf> {
    let prefix = format!("{package}-");
    let matches = |name: &str| name.starts_with(&prefix);
    for e in fs::read_dir(data_app).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("~~") {
            for inner in fs::read_dir(e.path()).into_iter().flatten().flatten() {
                if matches(&inner.file_name().to_string_lossy()) {
                    let apk = inner.path().join("base.apk");
                    if apk.is_file() {
                        return Some(apk);
                    }
                }
            }
        } else if matches(&name) {
            let apk = e.path().join("base.apk");
            if apk.is_file() {
                return Some(apk);
            }
        }
    }
    None
}

/// Where to look; tests point these at temp dirs.
pub struct Resolver {
    pub packages_list: PathBuf,
    pub data_app: PathBuf,
}

impl Default for Resolver {
    fn default() -> Self {
        Self { packages_list: PACKAGES_LIST.into(), data_app: DATA_APP.into() }
    }
}

impl Resolver {
    fn list(&self) -> Result<Vec<(String, u32)>, ResolveError> {
        let text = fs::read_to_string(&self.packages_list).map_err(|e| ResolveError::PackagesList(self.packages_list.display().to_string(), e.to_string()))?;
        Ok(parse_packages_list(&text))
    }

    fn identity(&self, package: &str, uid: u32) -> Result<AppIdentity, ResolveError> {
        let apk = find_apk(&self.data_app, package).ok_or_else(|| ResolveError::NoApk(package.into()))?;
        let cert = crate::apksig::cert_sha256(&apk).map_err(|e| ResolveError::Cert(package.into(), e.to_string()))?;
        Ok(AppIdentity { package: package.into(), uid, cert_sha256: cert })
    }

    /// Identity of the app behind a connecting uid.
    pub fn by_uid(&self, uid: u32) -> Result<AppIdentity, ResolveError> {
        let list = self.list()?;
        let pkgs = packages_for_uid(&list, uid);
        match pkgs.as_slice() {
            [] => Err(ResolveError::UnknownUid(uid)),
            [one] => self.identity(one, uid),
            many => Err(ResolveError::SharedUid(uid, many.join(","))),
        }
    }

    /// Identity of an installed package (user 0 uid), for `grant <package>` from the host.
    pub fn by_package(&self, package: &str) -> Result<AppIdentity, ResolveError> {
        let list = self.list()?;
        let app_id = app_id_of(&list, package).ok_or_else(|| ResolveError::UnknownPackage(package.into()))?;
        if packages_for_uid(&list, app_id).len() > 1 {
            return Err(ResolveError::SharedUid(app_id, package.into()));
        }
        self.identity(package, app_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "\
com.example.app 10234 0 /data/user/0/com.example.app default:targetSdkVersion=34 3003 0 1
com.android.shared1 10050 0 /data/user/0/a platform none 0 1
com.android.shared2 10050 0 /data/user/0/b platform none 0 1
broken-line
dev.adbultimate.manager 10300 0 /data/user/0/dev.adbultimate.manager default 3003 0 1
";

    #[test]
    fn parses_and_maps_users() {
        let l = parse_packages_list(LIST);
        assert_eq!(l.len(), 4);
        assert_eq!(packages_for_uid(&l, 10234), vec!["com.example.app"]);
        // secondary user 10: same app id
        assert_eq!(packages_for_uid(&l, 1_010_234), vec!["com.example.app"]);
        assert_eq!(packages_for_uid(&l, 10050).len(), 2);
        assert!(packages_for_uid(&l, 99999).is_empty());
    }

    fn setup(name: &str) -> (PathBuf, Resolver) {
        let root = std::env::temp_dir().join(format!("au-apps-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app/~~r4nd==/com.example.app-xyz==");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("base.apk"), crate::apksig::tests::fake_apk(0x7109_871a, b"CERT", b"")).unwrap();
        let old = root.join("app/dev.adbultimate.manager-1");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("base.apk"), crate::apksig::tests::fake_apk(0x7109_871a, b"MGR", b"")).unwrap();
        fs::write(root.join("packages.list"), LIST).unwrap();
        let r = Resolver { packages_list: root.join("packages.list"), data_app: root.join("app") };
        (root, r)
    }

    #[test]
    fn resolves_uid_to_identity() {
        let (root, r) = setup("uid");
        let id = r.by_uid(10234).unwrap();
        assert_eq!(id.package, "com.example.app");
        assert_eq!(id.cert_sha256, crate::apksig::hex(&<sha2::Sha256 as sha2::Digest>::digest(b"CERT")));
        assert_eq!(r.by_package("dev.adbultimate.manager").unwrap().uid, 10300);
        assert_eq!(r.by_uid(10050), Err(ResolveError::SharedUid(10050, "com.android.shared1,com.android.shared2".into())));
        assert_eq!(r.by_uid(10999), Err(ResolveError::UnknownUid(10999)));
        assert_eq!(r.by_package("nope"), Err(ResolveError::UnknownPackage("nope".into())));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn prefix_must_be_followed_by_dash() {
        let (root, r) = setup("prefix");
        // "com.example" must not match "com.example.app-xyz"
        assert!(find_apk(&r.data_app, "com.example").is_none());
        let _ = fs::remove_dir_all(root);
    }
}
