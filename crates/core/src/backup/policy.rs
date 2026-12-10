//! Backup / restore rules as pure functions (tested on the host): which packages are never
//! touched, which directories are left out, where each part lives on the device, which uid/gid
//! restored files get, how modes are sanitised, and what a restore will do.

use crate::backup::manifest::Manifest;
use crate::capability::is_package_name;

/// Android multi-user: uid = user * 100000 + appId (libcutils multiuser.cpp).
pub const PER_USER_RANGE: u32 = 100_000;
/// AID_APP_START / AID_APP_END / AID_CACHE_GID_START (system/core libcutils android_filesystem_config.h).
pub const AID_APP_START: u32 = 10_000;
pub const AID_APP_END: u32 = 19_999;
pub const AID_CACHE_GID_START: u32 = 20_000;
/// AID_EXT_DATA_RW / AID_EXT_OBB_RW: group of `Android/data/<pkg>` / `Android/obb/<pkg>` on the
/// lower filesystem when sdcardfs is not used (vold Utils.cpp PrepareAppDirFromRoot).
pub const AID_EXT_DATA_RW: u32 = 1078;
pub const AID_EXT_OBB_RW: u32 = 1079;

/// Packages never backed up or restored, with the reason. Rhizome's own apps (prefix
/// `dev.rhizome.`) are matched separately.
pub const EXCLUDED_PACKAGES: &[(&str, &str)] = &[
    ("me.weishu.kernelsu", "the KernelSU manager"),
    ("com.rifsxd.ksunext", "the KernelSU Next manager"),
    ("com.sukisu.ultra", "the SukiSU Ultra manager"),
    ("com.sukisu.nova", "the SukiSU manager"),
    ("com.topjohnwu.magisk", "the Magisk manager"),
    ("io.github.vvb2060.magisk", "the Magisk (alpha) manager"),
    ("io.github.huskydg.magisk", "the Kitsune Mask manager"),
    ("me.bmax.apatch", "the APatch manager"),
    ("xyz.idlesys.adbbridge", "the adb bridge app"),
];

/// Why `package` may never be backed up or restored; `None` = allowed (subject to the other rules).
pub fn excluded_reason(package: &str) -> Option<String> {
    if package == "dev.rhizome" || package.starts_with("dev.rhizome.") {
        return Some("Rhizome's own packages are never backed up or restored".into());
    }
    EXCLUDED_PACKAGES.iter().find(|(p, _)| *p == package).map(|(_, why)| format!("{package} is {why}; root provider and bridge apps are never backed up or restored"))
}

/// Top-level names of the CE/DE/external dirs left out. `no_backup` (Android's own "do not
/// back up" directory: instance ids, push tokens) is always left out; `cache` and
/// `code_cache` unless `include_cache`.
pub fn excluded_dirs(part: &str, include_cache: bool) -> Vec<String> {
    let mut v: Vec<&str> = match part {
        "ce" | "de" => vec!["no_backup"],
        "external" => vec![],
        _ => vec![],
    };
    if !include_cache {
        match part {
            "ce" | "de" => v.extend(["cache", "code_cache"]),
            "external" => v.push("cache"),
            _ => {}
        }
    }
    v.into_iter().map(String::from).collect()
}

/// Directory of a data part for `package`, `user` on the device. External parts are read and
/// written on the lower filesystem (`/data/media/<user>/Android/...`), not through the FUSE
/// `/sdcard` view, so ownership is real.
pub fn part_dir(part: &str, package: &str, user: u32) -> Option<String> {
    if !is_package_name(package) {
        return None;
    }
    Some(match part {
        "ce" => format!("/data/user/{user}/{package}"),
        "de" => format!("/data/user_de/{user}/{package}"),
        "external" => format!("/data/media/{user}/Android/data/{package}"),
        "obb" => format!("/data/media/{user}/Android/obb/{package}"),
        _ => return None,
    })
}

/// Cache gid of an app uid: `multiuser_get_cache_gid(user, appId)` =
/// `user * 100000 + (appId - 10000) + 20000`. `None` for non-app uids.
pub fn cache_gid(uid: u32) -> Option<u32> {
    let user = uid / PER_USER_RANGE;
    let app_id = uid % PER_USER_RANGE;
    (AID_APP_START..=AID_APP_END).contains(&app_id).then(|| user * PER_USER_RANGE + (app_id - AID_APP_START) + AID_CACHE_GID_START)
}

/// Owner of a restored entry `rel` (relative to the part root) for the app's current `uid`.
/// CE/DE: uid:uid, except anything under top-level `cache` / `code_cache`, whose group is the
/// cache gid (installd creates them 02771 uid:cache_gid). External / OBB: uid and the group of
/// the target directory (`dir_gid`, normally ext_data_rw / ext_obb_rw).
pub fn owner_for(part: &str, rel: &str, uid: u32, dir_gid: u32) -> (u32, u32) {
    match part {
        "ce" | "de" => {
            let top = rel.split('/').next().unwrap_or("");
            if top == "cache" || top == "code_cache" {
                (uid, cache_gid(uid).unwrap_or(uid))
            } else {
                (uid, uid)
            }
        }
        _ => (uid, dir_gid),
    }
}

/// Mode actually applied: never setuid; setgid only on directories (installd's cache dirs are
/// 02771); sticky dropped.
pub fn sanitize_mode(is_dir: bool, mode: u32) -> u32 {
    if is_dir {
        mode & 0o2777
    } else {
        mode & 0o777
    }
}

/// Extended attributes kept: `user.*` only, without installd's inode bookkeeping
/// (`user.inode_cache`, `user.inode_code_cache`: inode numbers change on restore). SELinux
/// labels (`security.selinux`) are recomputed on restore, never copied.
pub fn keep_xattr(name: &str) -> bool {
    name.starts_with("user.") && name != "user.inode_cache" && name != "user.inode_code_cache" && name.len() <= 255
}

/// `<pkg>-<versionCode>-<YYYYMMDD-HHMMSS>.rzb` (UTC).
pub fn file_name(package: &str, version_code: i64, created_at_ms: u64) -> String {
    let secs = (created_at_ms / 1000) as i64;
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    format!("{package}-{version_code}-{y:04}{mo:02}{d:02}-{:02}{:02}{:02}.rzb", t / 3600, t % 3600 / 60, t % 60)
}

/// Days since 1970-01-01 -> (year, month, day), proleptic Gregorian (H. Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The app as installed now (from apps.info), for restore planning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version_code: i64,
    pub uid: u32,
    pub signing_cert_sha256: Vec<String>,
    pub system: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreOptions {
    pub reinstall: bool,
    pub force: bool,
    pub data_only: bool,
    pub apk_only: bool,
    pub allow_downgrade: bool,
    pub allow_system: bool,
    pub expected_package: String,
    /// Android user restored into (the backup's `user` may differ: a warning, not a refusal).
    pub user: u32,
}

/// Highest Android user id (UserHandle.MAX_SECONDARY_USER_ID); uid = user * 100000 + appId
/// must fit in 32 bits.
pub const MAX_USER: u32 = 21474;

/// What a restore will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePlan {
    pub install: bool,
    pub restore_data: bool,
    pub warnings: Vec<String>,
}

/// Same signing lineage: the backup's current cert is among the installed certs (or the other
/// way round; apps.info lists the rotation history).
pub fn same_signer(backup: &[String], installed: &[String]) -> bool {
    match (backup.first(), installed.first()) {
        (Some(b), Some(i)) => installed.contains(b) || backup.contains(i),
        _ => false,
    }
}

/// Decides what a restore of `m` does given the installed state. `Err` = refuse, with the reason.
pub fn plan_restore(m: &Manifest, installed: Option<&Installed>, o: &RestoreOptions) -> Result<RestorePlan, String> {
    if let Some(why) = excluded_reason(&m.package) {
        return Err(why);
    }
    if !o.expected_package.is_empty() && o.expected_package != m.package {
        return Err(format!("the backup is for {}, not {}", m.package, o.expected_package));
    }
    if o.data_only && o.apk_only {
        return Err("data-only and apk-only exclude each other".into());
    }
    if o.user > MAX_USER {
        return Err(format!("invalid Android user {}", o.user));
    }
    let mut warnings = vec![];
    if m.user != o.user {
        warnings.push(format!("the backup is from Android user {}; restoring into user {}", m.user, o.user));
    }
    if m.system_app || installed.is_some_and(|i| i.system) {
        if !o.allow_system {
            return Err("system app: restoring it can break the OS; pass allow_system to proceed".into());
        }
        warnings.push("system app: restored because allow_system was given".into());
    }
    let has_data = !m.parts.is_empty();
    let has_apks = !m.apks.is_empty();
    let install = !o.data_only && (installed.is_none() || o.reinstall || o.apk_only);
    if install && !has_apks {
        return Err(if installed.is_none() { "the app is not installed and the backup holds no APK".into() } else { "the backup holds no APK to reinstall".into() });
    }
    if o.data_only && installed.is_none() {
        return Err("the app is not installed; restore without data-only to install it first".into());
    }
    let restore_data = !o.apk_only && has_data;
    if !o.apk_only && !has_data {
        warnings.push("the backup holds no app data".into());
    }
    if let Some(i) = installed {
        if !same_signer(&m.signing_cert_sha256, &i.signing_cert_sha256) {
            if install {
                return Err("the installed app is signed by a different certificate than the backup; Android refuses such an update (uninstall it first)".into());
            }
            if !o.force {
                return Err("the installed app is signed by a different certificate than the backup; pass force to restore its data anyway".into());
            }
            warnings.push("signer differs from the backup; restored because force was given".into());
        }
        if m.version_code < i.version_code && install && !o.allow_downgrade {
            return Err(format!("installing version {} over the installed {} is a downgrade; pass allow_downgrade", m.version_code, i.version_code));
        }
        if m.version_code > i.version_code && !install && restore_data && !o.allow_downgrade {
            return Err(format!(
                "the data is from version {}, newer than the installed {}; an older app may not read it. Pass reinstall, or allow_downgrade to restore it anyway",
                m.version_code, i.version_code
            ));
        }
    }
    Ok(RestorePlan { install, restore_data, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::manifest::{tests::sample, ApkInfo, PartInfo};

    #[test]
    fn excluded_packages() {
        for p in ["dev.rhizome.manager", "dev.rhizome.example", "me.weishu.kernelsu", "com.topjohnwu.magisk", "me.bmax.apatch", "xyz.idlesys.adbbridge", "com.rifsxd.ksunext"] {
            assert!(excluded_reason(p).is_some(), "{p}");
        }
        for p in ["com.example.app", "dev.rhizomex.app", "org.telegram.messenger"] {
            assert!(excluded_reason(p).is_none(), "{p}");
        }
    }

    #[test]
    fn excluded_dir_rules() {
        assert_eq!(excluded_dirs("ce", false), vec!["no_backup", "cache", "code_cache"]);
        assert_eq!(excluded_dirs("de", true), vec!["no_backup"]);
        assert_eq!(excluded_dirs("external", false), vec!["cache"]);
        assert!(excluded_dirs("external", true).is_empty());
        assert!(excluded_dirs("obb", false).is_empty());
    }

    #[test]
    fn paths_and_ids() {
        assert_eq!(part_dir("ce", "com.a.b", 0).unwrap(), "/data/user/0/com.a.b");
        assert_eq!(part_dir("de", "com.a.b", 0).unwrap(), "/data/user_de/0/com.a.b");
        assert_eq!(part_dir("external", "com.a.b", 0).unwrap(), "/data/media/0/Android/data/com.a.b");
        assert_eq!(part_dir("obb", "com.a.b", 10).unwrap(), "/data/media/10/Android/obb/com.a.b");
        assert!(part_dir("ce", "../x", 0).is_none());
        assert!(part_dir("system", "com.a.b", 0).is_none());
        // multiuser_get_cache_gid: (appId - AID_APP_START) + AID_CACHE_GID_START, per user.
        assert_eq!(cache_gid(10123), Some(20123));
        assert_eq!(cache_gid(1_010_123), Some(1_020_123));
        assert_eq!(cache_gid(1000), None);
        assert_eq!(owner_for("ce", "cache/x/y", 10123, 0), (10123, 20123));
        assert_eq!(owner_for("de", "code_cache", 10123, 0), (10123, 20123));
        assert_eq!(owner_for("ce", "files/cache", 10123, 0), (10123, 10123));
        assert_eq!(owner_for("ce", "cachefoo", 10123, 0), (10123, 10123));
        assert_eq!(owner_for("external", "files/a", 10123, AID_EXT_DATA_RW), (10123, 1078));
    }

    #[test]
    fn modes_and_xattrs() {
        assert_eq!(sanitize_mode(false, 0o4755), 0o755);
        assert_eq!(sanitize_mode(false, 0o2660), 0o660);
        assert_eq!(sanitize_mode(true, 0o2771), 0o2771);
        assert_eq!(sanitize_mode(true, 0o5777), 0o777);
        assert!(keep_xattr("user.foo"));
        assert!(!keep_xattr("user.inode_cache"));
        assert!(!keep_xattr("security.selinux"));
        assert!(!keep_xattr("trusted.x"));
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name("com.a.b", 42, 0), "com.a.b-42-19700101-000000.rzb");
        // 2026-11-28 13:14:15 UTC
        assert_eq!(file_name("com.a.b", 7, 1_795_871_655_000), "com.a.b-7-20261128-131415.rzb");
        assert_eq!(file_name("com.a.b", 1, 951_782_400_000), "com.a.b-1-20000229-000000.rzb");
    }

    fn with_apk_and_data() -> Manifest {
        let mut m = sample();
        m.apks = vec![ApkInfo { name: "base.apk".into(), size: 1, sha256: "0".repeat(64) }];
        m.parts = vec![PartInfo { name: "ce".into(), source: String::new(), excluded: vec![], estimated_bytes: 0, estimated_entries: 0 }];
        m
    }

    fn inst(vc: i64) -> Installed {
        Installed { version_code: vc, uid: 10200, signing_cert_sha256: vec!["ab".repeat(32)], system: false }
    }

    #[test]
    fn restore_planning() {
        let m = with_apk_and_data();
        let o = RestoreOptions::default();
        // not installed: install + data
        assert_eq!(plan_restore(&m, None, &o).unwrap(), RestorePlan { install: true, restore_data: true, warnings: vec![] });
        // installed, same version: data only
        let p = plan_restore(&m, Some(&inst(42)), &o).unwrap();
        assert!(!p.install && p.restore_data);
        // reinstall
        assert!(plan_restore(&m, Some(&inst(42)), &RestoreOptions { reinstall: true, ..o.clone() }).unwrap().install);
        // apk only
        let p = plan_restore(&m, Some(&inst(42)), &RestoreOptions { apk_only: true, ..o.clone() }).unwrap();
        assert!(p.install && !p.restore_data);
        // data only, not installed
        assert!(plan_restore(&m, None, &RestoreOptions { data_only: true, ..o.clone() }).unwrap_err().contains("not installed"));
        assert!(plan_restore(&m, None, &RestoreOptions { data_only: true, apk_only: true, ..o.clone() }).is_err());
        // downgrade on install
        let e = plan_restore(&m, Some(&inst(50)), &RestoreOptions { reinstall: true, ..o.clone() }).unwrap_err();
        assert!(e.contains("downgrade"));
        assert!(plan_restore(&m, Some(&inst(50)), &RestoreOptions { reinstall: true, allow_downgrade: true, ..o.clone() }).is_ok());
        // newer data over an older installed app
        assert!(plan_restore(&m, Some(&inst(10)), &o).unwrap_err().contains("newer"));
        assert!(plan_restore(&m, Some(&inst(10)), &RestoreOptions { reinstall: true, ..o.clone() }).unwrap().install);
        // older data over a newer installed app is fine (apps migrate forward)
        assert!(plan_restore(&m, Some(&inst(50)), &o).is_ok());
        // signer differs
        let mut other = inst(42);
        other.signing_cert_sha256 = vec!["cd".repeat(32)];
        assert!(plan_restore(&m, Some(&other), &o).unwrap_err().contains("force"));
        let p = plan_restore(&m, Some(&other), &RestoreOptions { force: true, ..o.clone() }).unwrap();
        assert_eq!(p.warnings.len(), 1);
        assert!(plan_restore(&m, Some(&other), &RestoreOptions { force: true, reinstall: true, ..o.clone() }).unwrap_err().contains("uninstall"));
        // rotated signer history counts as the same lineage
        let mut rotated = inst(42);
        rotated.signing_cert_sha256 = vec!["cd".repeat(32), "ab".repeat(32)];
        assert!(plan_restore(&m, Some(&rotated), &o).is_ok());
        // system apps
        let mut sys = inst(42);
        sys.system = true;
        assert!(plan_restore(&m, Some(&sys), &o).unwrap_err().contains("allow_system"));
        assert!(plan_restore(&m, Some(&sys), &RestoreOptions { allow_system: true, ..o.clone() }).is_ok());
        // excluded / expected package
        let mut ex = m.clone();
        ex.package = "me.weishu.kernelsu".into();
        assert!(plan_restore(&ex, None, &o).is_err());
        assert!(plan_restore(&m, None, &RestoreOptions { expected_package: "com.other.app".into(), ..o.clone() }).unwrap_err().contains("not com.other.app"));
        // data-only backup of an app that is not installed
        let mut data_only = m.clone();
        data_only.apks.clear();
        assert!(plan_restore(&data_only, None, &o).unwrap_err().contains("no APK"));
        assert!(plan_restore(&data_only, Some(&inst(42)), &o).is_ok());
        // other users: any user, a different source user is a warning
        let mut u = m.clone();
        u.user = 10;
        let p = plan_restore(&u, None, &o).unwrap();
        assert!(p.warnings.iter().any(|w| w.contains("user 10") && w.contains("into user 0")), "{:?}", p.warnings);
        assert!(plan_restore(&u, None, &RestoreOptions { user: 10, ..o.clone() }).unwrap().warnings.is_empty());
        assert!(plan_restore(&u, None, &RestoreOptions { user: MAX_USER + 1, ..o.clone() }).unwrap_err().contains("invalid"));
    }
}
