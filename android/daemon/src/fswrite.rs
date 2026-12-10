//! Filesystem write operations (M4 part 2): `fs.push` (upload stream), `fs.mkdir`, `fs.remove`,
//! `fs.rename`, `fs.chmod`, `fs.chown`. Capability `files.write` (dangerous: never part of an empty request).
//!
//! These run as root on a real phone, so the rules are strict and refuse when in doubt
//! (docs/SECURITY.md "Filesystem writes"):
//!
//! * **Protected paths** are refused with PERMISSION_DENIED naming the rule: `/` itself and
//!   anything under `/proc`, `/sys`, `/dev`, `/system`, `/system_ext`, `/vendor`, `/product`,
//!   `/odm`, `/apex`, `/metadata`, `/data/adb`, `/data/system`, `/data/misc`. The check runs on
//!   the lexically normalised *requested* path and again on the *real* location
//!   (realpath of the parent directory + the final name), so a symlink in a parent component
//!   (`/sdcard/link -> /data/adb`) cannot be used to escape. The parent is opened once and the
//!   operation then works relative to that directory descriptor (`*at` syscalls), so swapping a
//!   parent symlink after the check does not redirect the write. Config
//!   `files.allow_protected = true` lifts only the three `/data/...` rules.
//! * Paths on a kernel pseudo filesystem and **mount points themselves** are always refused
//!   (from `/proc/self/mountinfo`, plus an `st_dev` comparison with the parent).
//! * **The final component is never followed**: pushing onto or chmod'ing a symlink is
//!   refused; remove/rename act on the link itself.
//! * **No special files**: char/block devices, FIFOs and sockets are never written, created,
//!   chmod'ed, renamed or removed.
//! * setuid/setgid bits (06000) are refused in every requested mode; `fs.chown` refuses a
//!   regular file carrying them (the kernel would clear them silently) and refuses filesystems
//!   without Unix owners.
//! * Nothing shells out; every change is a syscall made by the daemon.
//!
//! Ownership and SELinux labels: a replaced file's uid, gid, mode and `security.selinux`
//! context are copied to the new file before the atomic rename (setuid/setgid bits are not
//! carried over). New files and directories get the parent directory's uid/gid and the parent
//! directory's SELinux context. That is what Android's policy gives most files in app data and
//! /data/local/tmp, but it is NOT a reimplementation of `restorecon`: where file_contexts gives
//! a child a different type than its parent, the copy is wrong and must be fixed with
//! `restorecon` (documented limitation). On filesystems without Unix ownership (FUSE /sdcard,
//! sdcardfs, vfat, exfat) ownership and labels are left to the filesystem.

use rhizome_core::{ApiError, ErrorCode};

use crate::fsops::{invalid, target, BACKEND};

/// Recursive `fs.remove` refuses (up front, nothing removed) a tree with more entries.
pub const MAX_REMOVE_ENTRIES: u64 = 100_000;
/// Free space `fs.push` keeps on top of the file's size.
pub const FREE_SPACE_MARGIN: u64 = 1 << 20;
pub const DEFAULT_FILE_MODE: u32 = 0o644;
pub const DEFAULT_DIR_MODE: u32 = 0o755;
/// Marker in `fs.push` temporary file names: `.<name>.rhizome-tmp-<random>`.
pub const TMP_MARK: &str = ".rhizome-tmp-";
const NAME_MAX: usize = 255;

/// Always refused, whatever the config says.
const ALWAYS_PROTECTED: &[(&str, &str)] = &[
    ("/proc", "kernel process interface"),
    ("/sys", "kernel interface"),
    ("/dev", "device nodes"),
    ("/system", "system partition"),
    ("/system_ext", "system_ext partition"),
    ("/vendor", "vendor partition"),
    ("/product", "product partition"),
    ("/odm", "odm partition"),
    ("/apex", "APEX modules"),
    ("/metadata", "encryption and OTA metadata; boot-critical"),
];

/// Refused unless `files.allow_protected = true`.
const LIFTABLE_PROTECTED: &[(&str, &str)] = &[
    ("/data/adb", "root provider and Rhizome state; corrupting it can break boot"),
    ("/data/system", "Android system state (packages, accounts, settings); boot-critical"),
    ("/data/misc", "system service data (keys, Wi-Fi, VPN, ...); boot-critical"),
];

/// Filesystems without real Unix owners or SELinux labels (emulated by the filesystem).
const OWNERLESS_FS: &[&str] = &["fuse", "fuseblk", "sdcardfs", "esdfs", "vfat", "msdos", "exfat", "ntfs", "ntfs3"];

// ---------------------------------------------------------------- pure helpers (all platforms)

/// Whether normalised `path` is `prefix` or below it (`/systemx` is not under `/system`).
pub fn under(path: &str, prefix: &str) -> bool {
    path == prefix || (path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'/'))
}

/// The protected-path rule that refuses normalised `path`, if any.
pub fn protected_rule(path: &str, allow_protected: bool) -> Option<String> {
    if path == "/" {
        return Some("/ (the root directory) is protected".into());
    }
    if let Some((p, why)) = ALWAYS_PROTECTED.iter().find(|(p, _)| under(path, p)) {
        return Some(format!("{p} is protected ({why})"));
    }
    if !allow_protected {
        if let Some((p, why)) = LIFTABLE_PROTECTED.iter().find(|(p, _)| under(path, p)) {
            return Some(format!("{p} is protected ({why}); files.allow_protected in the daemon config lifts this rule"));
        }
    }
    None
}

pub fn denied(op: &str, path: &str, reason: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::PermissionDenied, op, reason).target(target(path)).backend(BACKEND)
}

/// Refuses when `checked` (the requested path, or where it really is) is protected.
pub fn check_protected(op: &str, requested: &str, checked: &str, allow_protected: bool) -> Result<(), ApiError> {
    match protected_rule(checked, allow_protected) {
        None => Ok(()),
        Some(rule) if checked == requested => Err(denied(op, requested, format!("refused: {rule}"))),
        Some(rule) => Err(denied(op, requested, format!("refused: the path resolves to {checked}; {rule}"))),
    }
}

/// Validates requested permission bits: only 07777, and never setuid/setgid.
pub fn validate_mode(op: &str, path: &str, mode: u32) -> Result<u32, ApiError> {
    if mode & !0o7777 != 0 {
        return Err(invalid(op, path, format!("mode {mode:o} has bits outside 07777; only permission bits can be set")));
    }
    if mode & 0o6000 != 0 {
        return Err(invalid(op, path, format!("mode {mode:04o} sets setuid/setgid (04000/02000); refused")));
    }
    Ok(mode)
}

/// `.<name>.rhizome-tmp-<random>`, shortened so it stays within NAME_MAX.
pub fn temp_name(name: &str, random: u64) -> String {
    let room = NAME_MAX - 1 - TMP_MARK.len() - 16;
    let mut base = name;
    if base.len() > room {
        let mut cut = room;
        while !base.is_char_boundary(cut) {
            cut -= 1;
        }
        base = &base[..cut];
    }
    format!(".{base}{TMP_MARK}{random:016x}")
}

/// Whether `size` bytes plus the margin fit into `available` bytes.
pub fn fits(size: u64, available: u64) -> bool {
    size.checked_add(FREE_SPACE_MARGIN).is_some_and(|n| n <= available)
}

/// Whether files on `fs_type` have real Unix owners and SELinux labels.
pub fn keeps_unix_ownership(fs_type: &str) -> bool {
    !OWNERLESS_FS.contains(&fs_type)
}

/// The audit line's details for a write request: path(s), size, mode and flags.
pub fn audit_details(req: &rhizome_protocol::v1::Request) -> String {
    use rhizome_protocol::v1::request::Body as B;
    let mode = |m: u32| if m == 0 { "default".to_string() } else { format!("{m:04o}") };
    match &req.body {
        Some(B::FsPush(r)) => format!("path={} size={} mode={} overwrite={} make_parents={}", target(&r.path), r.size, mode(r.mode), r.overwrite, r.make_parents),
        Some(B::FsMkdir(r)) => format!("path={} mode={} parents={}", target(&r.path), mode(r.mode), r.parents),
        Some(B::FsRemove(r)) => format!("path={} recursive={}", target(&r.path), r.recursive),
        Some(B::FsRename(r)) => format!("from={} to={} overwrite={}", target(&r.from), target(&r.to), r.overwrite),
        Some(B::FsChmod(r)) => format!("path={} mode={:04o}", target(&r.path), r.mode),
        Some(B::FsChown(r)) => {
            let id = |name: &str, set: bool, n: u32| match (name.is_empty(), set) {
                (false, _) => target(name),
                (true, true) => n.to_string(),
                (true, false) => "-".into(),
            };
            format!("path={} uid={} gid={}", target(&r.path), id(&r.user, r.set_uid, r.uid), id(&r.group, r.set_gid, r.gid))
        }
        Some(B::ManagerAdvancedSet(r)) if r.enabled => format!("enabled=true capabilities={}", if r.capabilities.is_empty() { "all".to_string() } else { target(&r.capabilities.join(",")) }),
        Some(B::ManagerAdvancedSet(_)) => "enabled=false".into(),
        Some(B::SettingsSet(r)) => format!("key={} value={}", target(&r.key), target(&r.value)),
        Some(B::SettingsReload(_)) => "config file".into(),
        _ => "(no body)".into(),
    }
}

/// Request-level checks for `fs.rename` on normalised paths.
pub fn check_rename_paths(op: &str, from: &str, to: &str) -> Result<(), ApiError> {
    if from == to {
        return Err(invalid(op, from, "from and to are the same path"));
    }
    if under(to, from) {
        return Err(invalid(op, to, format!("cannot move {from} into itself")));
    }
    Ok(())
}

// ---------------------------------------------------------------- fs.chown: owner names

/// Android's fixed AIDs (`system/core/libcutils/include/private/android_filesystem_config.h`),
/// the common ones. User and group ids are the same number. bionic's getpwnam/getgrnam know
/// these too (and vendor/OEM AIDs and `u0_a123` style app names); the table makes the common
/// names independent of the C library and testable on the host.
pub const ANDROID_AIDS: &[(&str, u32)] = &[
    ("root", 0),
    ("system", 1000),
    ("radio", 1001),
    ("bluetooth", 1002),
    ("graphics", 1003),
    ("input", 1004),
    ("audio", 1005),
    ("camera", 1006),
    ("log", 1007),
    ("compass", 1008),
    ("mount", 1009),
    ("wifi", 1010),
    ("adb", 1011),
    ("install", 1012),
    ("media", 1013),
    ("dhcp", 1014),
    ("sdcard_rw", 1015),
    ("vpn", 1016),
    ("keystore", 1017),
    ("usb", 1018),
    ("drm", 1019),
    ("mdnsr", 1020),
    ("gps", 1021),
    ("media_rw", 1023),
    ("mtp", 1024),
    ("drmrpc", 1026),
    ("nfc", 1027),
    ("sdcard_r", 1028),
    ("clat", 1029),
    ("media_drm", 1031),
    ("package_info", 1032),
    ("sdcard_pics", 1033),
    ("sdcard_av", 1034),
    ("sdcard_all", 1035),
    ("logd", 1036),
    ("audioserver", 1041),
    ("media_codec", 1046),
    ("cameraserver", 1047),
    ("media_audio", 1055),
    ("media_video", 1056),
    ("media_image", 1057),
    ("media_obb", 1059),
    ("external_storage", 1077),
    ("ext_data_rw", 1078),
    ("ext_obb_rw", 1079),
    ("shell", 2000),
    ("cache", 2001),
    ("diag", 2002),
    ("net_bt_admin", 3001),
    ("net_bt", 3002),
    ("inet", 3003),
    ("net_raw", 3004),
    ("net_admin", 3005),
    ("readproc", 3009),
    ("wakelock", 3010),
    ("everybody", 9997),
    ("misc", 9998),
    ("nobody", 9999),
];

const PER_USER: u32 = 100_000;
const FIRST_APP_UID: u32 = 10_000;

/// A fixed AID by name, or an app user name `u<user>_a<n>` (= user*100000 + 10000 + n).
pub fn aid_by_name(name: &str) -> Option<u32> {
    if let Some((_, id)) = ANDROID_AIDS.iter().find(|(n, _)| *n == name) {
        return Some(*id);
    }
    let (user_s, app_s) = name.strip_prefix('u')?.split_once("_a")?;
    let (user, app): (u32, u32) = (user_s.parse().ok()?, app_s.parse().ok()?);
    // Canonical digits only (no "u01_a1", no "+1").
    if user.to_string() != user_s || app.to_string() != app_s || app >= PER_USER - FIRST_APP_UID {
        return None;
    }
    user.checked_mul(PER_USER)?.checked_add(FIRST_APP_UID + app)
}

/// Whether `name` can be a user, group or package name (no paths, spaces or control bytes).
pub fn plausible_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Resolves a user (`group = false`) or group name for fs.chown: digits are the id itself, then
/// the fixed AIDs, then `libc_lookup` (bionic getpwnam/getgrnam), then an installed package
/// (its app id from packages.list, user 0). Returns the id and how it was found.
pub fn resolve_owner_name(
    op: &str,
    path: &str,
    name: &str,
    group: bool,
    libc_lookup: &dyn Fn(&str) -> Option<u32>,
    packages: &dyn Fn() -> Vec<(String, u32)>,
) -> Result<(u32, String), ApiError> {
    let what = if group { "group" } else { "user" };
    if !plausible_name(name) {
        return Err(invalid(op, path, format!("{what} name {:?} is not a valid name", target(name))));
    }
    if name.bytes().all(|b| b.is_ascii_digit()) {
        let id: u32 = name.parse().map_err(|_| invalid(op, path, format!("{what} id {name} is too large")))?;
        return Ok((id, id.to_string()));
    }
    if let Some(id) = aid_by_name(name) {
        return Ok((id, format!("{name} (Android AID {id})")));
    }
    if let Some(id) = libc_lookup(name) {
        return Ok((id, format!("{name} ({what} {id})")));
    }
    if let Some((_, id)) = packages().into_iter().find(|(p, _)| p == name) {
        return Ok((id, format!("{name} (package, app uid {id})")));
    }
    Err(invalid(op, path, format!("unknown {what} {name:?}: not an Android AID, a {what} bionic knows, or an installed package")))
}

/// Name lookups for [`chown_ids`]: bionic users, bionic groups, packages.list pairs.
pub struct OwnerLookup<'a> {
    pub libc_user: &'a dyn Fn(&str) -> Option<u32>,
    pub libc_group: &'a dyn Fn(&str) -> Option<u32>,
    pub packages: &'a dyn Fn() -> Vec<(String, u32)>,
}

/// fs.chown's (uid, gid, notes): `None` = unchanged; notes say how names were resolved.
pub type ChownIds = (Option<u32>, Option<u32>, Vec<String>);

/// The ids fs.chown sets and notes on how names were resolved.
pub fn chown_ids(req: &rhizome_protocol::v1::FsChownRequest, look: &OwnerLookup<'_>) -> Result<ChownIds, ApiError> {
    const OP: &str = "fs.chown";
    let mut notes = Vec::new();
    let mut pick = |name: &str, set: bool, n: u32, group: bool| -> Result<Option<u32>, ApiError> {
        let what = if group { "gid" } else { "uid" };
        let id = if !name.is_empty() {
            let libc = if group { look.libc_group } else { look.libc_user };
            let (id, how) = resolve_owner_name(OP, &req.path, name, group, libc, look.packages)?;
            if how != id.to_string() {
                notes.push(format!("{what} {id} = {how}"));
            }
            Some(id)
        } else if set {
            Some(n)
        } else {
            None
        };
        if id == Some(u32::MAX) {
            return Err(invalid(OP, &req.path, format!("{what} 4294967295 (-1) is not a valid id")));
        }
        Ok(id)
    };
    let uid = pick(&req.user, req.set_uid, req.uid, false)?;
    let gid = pick(&req.group, req.set_gid, req.gid, true)?;
    if uid.is_none() && gid.is_none() {
        return Err(invalid(OP, &req.path, "nothing to change: set a uid and/or gid (or a user/group name)"));
    }
    Ok((uid, gid, notes))
}

// ---------------------------------------------------------------- syscalls (Android / unix)

#[cfg(unix)]
pub use sys::FsWrite;

#[cfg(unix)]
mod sys {
    use std::collections::HashSet;
    use std::ffi::{CStr, CString};
    use std::fs::{File, OpenOptions};
    use std::io::{self, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::PathBuf;

    use rhizome_core::stream::UploadSink;
    use rhizome_core::{ApiError, ErrorCode};
    use rhizome_protocol::v1;

    use super::*;
    use crate::fsops::{dev_major_minor, file_type, find_mount, io_error, is_pseudo_fs, join, name_of, normalize, parent_of, parse_mountinfo, MountEntry, MOUNTINFO};

    const XATTR_SELINUX: &CStr = c"security.selinux";

    /// The write backend. `mountinfo`, `remove_cap` and `packages_list` are configurable for
    /// tests.
    pub struct FsWrite {
        pub mountinfo: PathBuf,
        /// `files.allow_protected`: lifts the /data/adb, /data/system and /data/misc rules.
        /// Read at every write, so a settings change applies at once.
        pub allow_protected: std::sync::atomic::AtomicBool,
        pub remove_cap: u64,
        /// packages.list, for fs.chown package names.
        pub packages_list: PathBuf,
    }

    impl Default for FsWrite {
        fn default() -> Self {
            Self { mountinfo: MOUNTINFO.into(), allow_protected: std::sync::atomic::AtomicBool::new(false), remove_cap: MAX_REMOVE_ENTRIES, packages_list: crate::apps::PACKAGES_LIST.into() }
        }
    }

    impl FsWrite {
        pub fn allow_protected(&self) -> bool {
            self.allow_protected.load(std::sync::atomic::Ordering::SeqCst)
        }
        pub fn set_allow_protected(&self, on: bool) {
            self.allow_protected.store(on, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// bionic getpwnam_r (`group = false`) / getgrnam_r: knows Android AIDs, vendor AIDs and
    /// `u0_a123` style names.
    fn libc_id(name: &str, group: bool) -> Option<u32> {
        let c = CString::new(name).ok()?;
        let mut buf = vec![0 as libc::c_char; 1024];
        if group {
            // SAFETY: zeroed group is a valid out-parameter; buf is writable for its length.
            let mut gr: libc::group = unsafe { std::mem::zeroed() };
            let mut out: *mut libc::group = std::ptr::null_mut();
            let rc = unsafe { libc::getgrnam_r(c.as_ptr(), &mut gr, buf.as_mut_ptr(), buf.len(), &mut out) };
            (rc == 0 && !out.is_null()).then_some(gr.gr_gid)
        } else {
            // SAFETY: as above, for passwd.
            let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
            let mut out: *mut libc::passwd = std::ptr::null_mut();
            let rc = unsafe { libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
            (rc == 0 && !out.is_null()).then_some(pw.pw_uid)
        }
    }

    /// A checked target: its parent directory is open, the protected/mount rules passed.
    struct Node {
        /// Normalised requested path.
        path: String,
        /// Real location: realpath(parent) + final name.
        real: String,
        dir: OwnedFd,
        dir_st: libc::stat,
        name: CString,
        /// lstat of the target itself; `None` = does not exist.
        st: Option<libc::stat>,
        /// Filesystem of the parent directory (from mountinfo; empty if unknown).
        fs_type: String,
    }

    fn kind(st: &libc::stat) -> &'static str {
        file_type(st.st_mode)
    }

    fn last_err() -> io::Error {
        io::Error::last_os_error()
    }

    fn cstring(op: &str, path: &str, s: &[u8]) -> Result<CString, ApiError> {
        CString::new(s).map_err(|_| invalid(op, path, "path contains a NUL byte"))
    }

    fn fstat(fd: RawFd) -> io::Result<libc::stat> {
        // SAFETY: zeroed stat is a valid out-parameter; fd is open.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut st) } == 0 {
            Ok(st)
        } else {
            Err(last_err())
        }
    }

    /// lstat of `name` inside `dir`; `None` when it does not exist.
    fn lstat_at(dir: RawFd, name: &CStr) -> io::Result<Option<libc::stat>> {
        // SAFETY: valid NUL-terminated name; zeroed stat is a valid out-parameter.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } == 0 {
            return Ok(Some(st));
        }
        let e = last_err();
        if e.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(e)
        }
    }

    fn open_at(dir: RawFd, name: &CStr, flags: libc::c_int) -> io::Result<OwnedFd> {
        // SAFETY: valid NUL-terminated name; the returned fd is owned by us.
        let fd = unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC, 0o600 as libc::c_uint) };
        if fd < 0 {
            Err(last_err())
        } else {
            Ok(unsafe { OwnedFd::from_raw_fd(fd) })
        }
    }

    fn unlink_at(dir: RawFd, name: &CStr, flags: libc::c_int) -> io::Result<()> {
        // SAFETY: valid NUL-terminated name.
        if unsafe { libc::unlinkat(dir, name.as_ptr(), flags) } == 0 {
            Ok(())
        } else {
            Err(last_err())
        }
    }

    fn rename_at(from_dir: RawFd, from: &CStr, to_dir: RawFd, to: &CStr) -> io::Result<()> {
        // SAFETY: valid NUL-terminated names.
        if unsafe { libc::renameat(from_dir, from.as_ptr(), to_dir, to.as_ptr()) } == 0 {
            Ok(())
        } else {
            Err(last_err())
        }
    }

    /// renameat2(RENAME_NOREPLACE) through the raw syscall (bionic only exports it from API 30).
    /// When the kernel or filesystem does not support it, falls back to check-then-rename
    /// (a racing creation of `to` in between would be replaced; documented). Returns whether
    /// the atomic variant was used.
    fn rename_noreplace(from_dir: RawFd, from: &CStr, to_dir: RawFd, to: &CStr) -> io::Result<bool> {
        // SAFETY: valid NUL-terminated names; renameat2 takes (int, char*, int, char*, unsigned).
        let rc = unsafe { libc::syscall(libc::SYS_renameat2, from_dir, from.as_ptr(), to_dir, to.as_ptr(), libc::RENAME_NOREPLACE as libc::c_uint) };
        if rc == 0 {
            return Ok(true);
        }
        let e = last_err();
        match e.raw_os_error() {
            Some(libc::ENOSYS) | Some(libc::EINVAL) | Some(libc::ENOTSUP) => {
                if lstat_at(to_dir, to)?.is_some() {
                    return Err(io::Error::from_raw_os_error(libc::EEXIST));
                }
                rename_at(from_dir, from, to_dir, to).map(|()| false)
            }
            _ => Err(e),
        }
    }

    /// The path a descriptor refers to (`/proc/self/fd/N`).
    fn fd_path(fd: RawFd) -> Option<String> {
        std::fs::read_link(format!("/proc/self/fd/{fd}")).ok().and_then(|p| p.to_str().map(String::from))
    }

    /// `security.selinux` of an open file.
    fn context_fd(fd: RawFd) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 256];
        loop {
            // SAFETY: buf is writable for buf.len() bytes; the name is NUL-terminated.
            let n = unsafe { libc::fgetxattr(fd, XATTR_SELINUX.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
            if n >= 0 {
                buf.truncate(n as usize);
                return (!buf.is_empty()).then_some(buf);
            }
            if last_err().raw_os_error() == Some(libc::ERANGE) && buf.len() < 4096 {
                buf.resize(buf.len() * 4, 0);
                continue;
            }
            return None;
        }
    }

    /// `security.selinux` of `name` in `dir` itself (a final symlink is not followed).
    fn context_at(dir: RawFd, name: &CStr) -> Option<Vec<u8>> {
        // O_PATH|O_NOFOLLOW opens the object itself; its xattrs are read through /proc.
        let fd = open_at(dir, name, libc::O_PATH | libc::O_NOFOLLOW).ok()?;
        let p = CString::new(format!("/proc/self/fd/{}", fd.as_raw_fd())).ok()?;
        let mut buf = vec![0u8; 256];
        loop {
            // SAFETY: as in context_fd.
            let n = unsafe { libc::getxattr(p.as_ptr(), XATTR_SELINUX.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
            if n >= 0 {
                buf.truncate(n as usize);
                return (!buf.is_empty()).then_some(buf);
            }
            if last_err().raw_os_error() == Some(libc::ERANGE) && buf.len() < 4096 {
                buf.resize(buf.len() * 4, 0);
                continue;
            }
            return None;
        }
    }

    fn random_u64() -> u64 {
        let mut b = [0u8; 8];
        // SAFETY: b is writable for 8 bytes.
        let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
        if n == 8 {
            return u64::from_ne_bytes(b);
        }
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        t ^ (u64::from(std::process::id()) << 32)
    }

    /// Owner, mode and label to give a new file or directory.
    struct Owner {
        uid: u32,
        gid: u32,
        mode: u32,
        context: Option<Vec<u8>>,
    }

    /// Applies `owner` to the open file `fd`. On filesystems without Unix ownership only the
    /// mode is attempted (best effort). Notes for the result are appended to `notes`.
    fn apply_owner(op: &str, path: &str, fd: RawFd, owner: &Owner, fs_type: &str, notes: &mut Vec<String>) -> Result<(), ApiError> {
        let fail = |what: &str, e: io::Error| ApiError::new(ErrorCode::Internal, op, format!("{what}: {e}")).target(target(path)).backend(BACKEND);
        if !keeps_unix_ownership(fs_type) {
            // SAFETY: fd is open.
            let _ = unsafe { libc::fchmod(fd, owner.mode as libc::mode_t) };
            notes.push(format!("{fs_type} has no Unix owners or SELinux labels; left to the filesystem"));
            return Ok(());
        }
        // SAFETY: fd is open. chown first: it may clear mode bits, chmod sets them afterwards.
        if unsafe { libc::fchown(fd, owner.uid, owner.gid) } != 0 {
            return Err(fail("cannot set the owner", last_err()));
        }
        if unsafe { libc::fchmod(fd, owner.mode as libc::mode_t) } != 0 {
            return Err(fail("cannot set the mode", last_err()));
        }
        match &owner.context {
            Some(ctx) => {
                // SAFETY: ctx is readable for its length; the name is NUL-terminated.
                if unsafe { libc::fsetxattr(fd, XATTR_SELINUX.as_ptr(), ctx.as_ptr().cast(), ctx.len(), 0) } != 0 {
                    let e = last_err();
                    match e.raw_os_error() {
                        Some(libc::ENOTSUP) => notes.push("the filesystem does not store SELinux labels".into()),
                        _ => return Err(fail("cannot set the SELinux context", e)),
                    }
                }
            }
            None => notes.push("no SELinux context to copy (label left as created)".into()),
        }
        Ok(())
    }

    fn context_text(c: &Option<Vec<u8>>) -> String {
        match c {
            Some(b) => String::from_utf8_lossy(b).trim_end_matches('\0').to_string(),
            None => "-".into(),
        }
    }

    /// Names in an open directory (without "." and "..").
    fn read_names(fd: RawFd) -> io::Result<Vec<CString>> {
        // SAFETY: dup gives fdopendir its own descriptor, which closedir closes.
        let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Err(last_err());
        }
        let dirp = unsafe { libc::fdopendir(dup) };
        if dirp.is_null() {
            let e = last_err();
            unsafe { libc::close(dup) };
            return Err(e);
        }
        // The duplicate shares the file offset: start from the beginning.
        unsafe { libc::rewinddir(dirp) };
        let mut names = Vec::new();
        loop {
            // SAFETY: dirp is a valid DIR*; the entry is valid until the next readdir.
            let ent = unsafe { libc::readdir(dirp) };
            if ent.is_null() {
                break;
            }
            let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            let b = name.to_bytes();
            if b == b"." || b == b".." {
                continue;
            }
            names.push(name.to_owned());
        }
        unsafe { libc::closedir(dirp) };
        Ok(names)
    }

    fn lossy(n: &CStr) -> String {
        String::from_utf8_lossy(n.to_bytes()).into_owned()
    }

    fn ok_result(stat: Option<v1::FileStat>, removed: u64, mut notes: Vec<String>) -> v1::FsWriteResult {
        // One note per kind (e.g. the FUSE ownership note once, not once per created directory).
        let mut seen = std::collections::HashSet::new();
        notes.retain(|n| seen.insert(n.clone()));
        v1::FsWriteResult { stat, removed, detail: notes.join("; ") }
    }

    impl FsWrite {
        fn mounts(&self) -> Vec<MountEntry> {
            std::fs::read_to_string(&self.mountinfo).map(|t| parse_mountinfo(&t)).unwrap_or_default()
        }

        fn stat_of(&self, path: &str) -> Option<v1::FileStat> {
            crate::fsops::Fs { mountinfo: self.mountinfo.clone() }.stat(&v1::FsStatRequest { path: path.into() }).ok()
        }

        /// Normalises `raw`, applies the protected-path rules to the requested and the real
        /// location, refuses mount points and pseudo filesystems, and lstat's the target.
        fn prepare(&self, op: &str, raw: &str) -> Result<Node, ApiError> {
            let path = normalize(raw).map_err(|r| invalid(op, raw, r))?;
            check_protected(op, &path, &path, self.allow_protected())?;
            let parent = parent_of(&path).expect("not the root: refused above");
            let name = name_of(&path);
            let dir: OwnedFd = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
                .open(parent)
                .map_err(|e| io_error(op, parent, &e))?
                .into();
            let dir_st = fstat(dir.as_raw_fd()).map_err(|e| io_error(op, parent, &e))?;
            let real_parent = match fd_path(dir.as_raw_fd()) {
                Some(p) => p,
                None => std::fs::canonicalize(parent).map_err(|e| io_error(op, parent, &e))?.to_string_lossy().into_owned(),
            };
            let real = join(&real_parent, &name);
            check_protected(op, &path, &real, self.allow_protected())?;
            let mounts = self.mounts();
            if mounts.iter().any(|m| m.mount_point == real) {
                return Err(denied(op, &path, format!("refused: {real} is a mount point; mount points are never removed, renamed or replaced")));
            }
            let mut fs_type = String::new();
            if let Some(m) = find_mount(&mounts, &real, Some(dev_major_minor(dir_st.st_dev))) {
                if is_pseudo_fs(&m.fs_type) {
                    return Err(denied(op, &path, format!("refused: on a kernel pseudo filesystem ({} at {})", m.fs_type, m.mount_point)));
                }
                fs_type = m.fs_type.clone();
            }
            let cname = cstring(op, &path, name.as_bytes())?;
            let st = lstat_at(dir.as_raw_fd(), &cname).map_err(|e| io_error(op, &path, &e))?;
            if let Some(s) = &st {
                if kind(s) == "dir" && s.st_dev != dir_st.st_dev {
                    return Err(denied(op, &path, "refused: is a mount point (another filesystem than its parent); mount points are never removed, renamed or replaced"));
                }
            }
            Ok(Node { path, real, dir, dir_st, name: cname, st, fs_type })
        }

        /// Creates the directory `n` (which must not exist) with the parent's owner and label.
        fn create_dir(&self, op: &str, n: &Node, mode: u32, notes: &mut Vec<String>) -> Result<(), ApiError> {
            // SAFETY: valid NUL-terminated name. Created private; opened up after chown/label.
            if unsafe { libc::mkdirat(n.dir.as_raw_fd(), n.name.as_ptr(), 0o700) } != 0 {
                let e = last_err();
                if e.raw_os_error() == Some(libc::EEXIST) {
                    return Err(invalid(op, &n.path, "already exists"));
                }
                return Err(io_error(op, &n.path, &e));
            }
            let done = (|| {
                let fd = open_at(n.dir.as_raw_fd(), &n.name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW).map_err(|e| io_error(op, &n.path, &e))?;
                let owner = Owner { uid: n.dir_st.st_uid, gid: n.dir_st.st_gid, mode, context: context_fd(n.dir.as_raw_fd()) };
                apply_owner(op, &n.path, fd.as_raw_fd(), &owner, &n.fs_type, notes)
            })();
            if done.is_err() {
                let _ = unlink_at(n.dir.as_raw_fd(), &n.name, libc::AT_REMOVEDIR);
            }
            done
        }

        /// mkdir -p: creates `path` and its missing parents (each one checked by `prepare`).
        /// Returns how many directories were created; 0 when `path` already is a directory.
        fn ensure_dirs(&self, op: &str, path: &str, mode: u32, notes: &mut Vec<String>) -> Result<u32, ApiError> {
            let mut missing = Vec::new();
            let mut cur = path.to_string();
            loop {
                match std::fs::symlink_metadata(&cur) {
                    Ok(m) => {
                        if cur == path {
                            // The final component is never followed.
                            if m.file_type().is_symlink() {
                                return Err(invalid(op, path, "is a symbolic link; fs.mkdir never follows it"));
                            }
                            if !m.is_dir() {
                                return Err(invalid(op, path, format!("already exists and is a {}", file_type(std::os::unix::fs::MetadataExt::mode(&m)))));
                            }
                            return Ok(0);
                        }
                        // An existing ancestor may be a symlink to a directory (like /sdcard).
                        let followed = std::fs::metadata(&cur).map_err(|e| io_error(op, &cur, &e))?;
                        if !followed.is_dir() {
                            return Err(invalid(op, &cur, "a parent component exists and is not a directory"));
                        }
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        missing.push(cur.clone());
                        cur = parent_of(&cur).unwrap_or("/").to_string();
                    }
                    Err(e) => return Err(io_error(op, &cur, &e)),
                }
            }
            let mut created = 0;
            for p in missing.iter().rev() {
                let n = self.prepare(op, p)?;
                match n.st.as_ref().map(kind) {
                    None => {
                        self.create_dir(op, &n, mode, notes)?;
                        created += 1;
                    }
                    Some("dir") => {} // created concurrently
                    Some(other) => return Err(invalid(op, p, format!("exists and is a {other}"))),
                }
            }
            Ok(created)
        }

        // ------------------------------------------------------------ fs.push

        pub fn push(&self, req: &v1::FsPushRequest) -> Result<Box<dyn UploadSink + 'static>, ApiError> {
            const OP: &str = "fs.push";
            let mode = if req.mode == 0 { None } else { Some(validate_mode(OP, &req.path, req.mode)?) };
            let path = normalize(&req.path).map_err(|r| invalid(OP, &req.path, r))?;
            check_protected(OP, &path, &path, self.allow_protected())?;
            let mut notes = Vec::new();
            if req.make_parents {
                if let Some(p) = parent_of(&path).filter(|p| *p != "/") {
                    let created = self.ensure_dirs(OP, p, DEFAULT_DIR_MODE, &mut notes)?;
                    if created > 0 {
                        notes.push(format!("created {created} parent director{}", if created == 1 { "y" } else { "ies" }));
                    }
                }
            }
            let n = self.prepare(OP, &path)?;
            let owner = match &n.st {
                None => Owner { uid: n.dir_st.st_uid, gid: n.dir_st.st_gid, mode: mode.unwrap_or(DEFAULT_FILE_MODE), context: context_fd(n.dir.as_raw_fd()) },
                Some(st) => match kind(st) {
                    "file" if req.overwrite => {
                        // Keep the replaced file's owner, mode (minus setuid/setgid) and label.
                        Owner { uid: st.st_uid, gid: st.st_gid, mode: mode.unwrap_or(st.st_mode & 0o1777), context: context_at(n.dir.as_raw_fd(), &n.name) }
                    }
                    "file" => return Err(invalid(OP, &path, "already exists; set overwrite (rhizome fs push --force) to replace it")),
                    "symlink" => {
                        let to = std::fs::read_link(&path).map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
                        return Err(invalid(OP, &path, format!("is a symbolic link (-> {to}); fs.push never writes through a symlink")));
                    }
                    "dir" => return Err(invalid(OP, &path, "is a directory; give the full destination file path")),
                    other => return Err(invalid(OP, &path, format!("is a {other}; special files are never written"))),
                },
            };
            // Free space on the destination filesystem.
            // SAFETY: zeroed statvfs is a valid out-parameter; the fd is open.
            let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstatvfs(n.dir.as_raw_fd(), &mut vfs) } == 0 {
                let avail = (vfs.f_bavail as u64).saturating_mul(vfs.f_frsize as u64);
                if !fits(req.size, avail) {
                    return Err(invalid(OP, &path, format!("not enough free space: {} bytes + 1 MiB margin needed, {avail} available", req.size)));
                }
            }
            // Temporary file next to the target (same filesystem: the rename is atomic).
            let mut tmp = None;
            for _ in 0..8 {
                let t = cstring(OP, &path, temp_name(&name_of(&path), random_u64()).as_bytes())?;
                match open_at(n.dir.as_raw_fd(), &t, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW) {
                    Ok(fd) => {
                        tmp = Some((t, File::from(fd)));
                        break;
                    }
                    Err(e) if e.raw_os_error() == Some(libc::EEXIST) => continue,
                    Err(e) => return Err(io_error(OP, &path, &e)),
                }
            }
            let Some((tmp, file)) = tmp else {
                return Err(ApiError::new(ErrorCode::Internal, OP, "cannot create a unique temporary file").target(target(&path)).backend(BACKEND));
            };
            Ok(Box::new(PushSink {
                path,
                node: n,
                tmp: Some(tmp),
                file: Some(file),
                size: req.size,
                written: 0,
                owner,
                overwrite: req.overwrite,
                notes,
                mountinfo: self.mountinfo.clone(),
            }))
        }

        // ------------------------------------------------------------ fs.mkdir

        pub fn mkdir(&self, req: &v1::FsMkdirRequest) -> Result<v1::FsWriteResult, ApiError> {
            const OP: &str = "fs.mkdir";
            let mode = if req.mode == 0 { DEFAULT_DIR_MODE } else { validate_mode(OP, &req.path, req.mode)? };
            let path = normalize(&req.path).map_err(|r| invalid(OP, &req.path, r))?;
            check_protected(OP, &path, &path, self.allow_protected())?;
            let mut notes = Vec::new();
            if req.parents {
                let created = self.ensure_dirs(OP, &path, mode, &mut notes)?;
                notes.push(if created == 0 { "already exists".to_string() } else { format!("created {created} director{}", if created == 1 { "y" } else { "ies" }) });
            } else {
                let n = self.prepare(OP, &path)?;
                match n.st.as_ref().map(kind) {
                    None => self.create_dir(OP, &n, mode, &mut notes)?,
                    Some("dir") => return Err(invalid(OP, &path, "already exists (set parents / -p to accept an existing directory)")),
                    Some("symlink") => return Err(invalid(OP, &path, "already exists as a symbolic link")),
                    Some(other) => return Err(invalid(OP, &path, format!("already exists and is a {other}"))),
                }
            }
            Ok(ok_result(self.stat_of(&path), 0, notes))
        }

        // ------------------------------------------------------------ fs.remove

        pub fn remove(&self, req: &v1::FsRemoveRequest) -> Result<v1::FsWriteResult, ApiError> {
            const OP: &str = "fs.remove";
            let n = self.prepare(OP, &req.path)?;
            let Some(st) = n.st else {
                return Err(io_error(OP, &n.path, &io::Error::from(io::ErrorKind::NotFound)));
            };
            match kind(&st) {
                "file" | "symlink" => {
                    unlink_at(n.dir.as_raw_fd(), &n.name, 0).map_err(|e| io_error(OP, &n.path, &e))?;
                    Ok(ok_result(None, 1, vec![]))
                }
                "dir" if !req.recursive => match unlink_at(n.dir.as_raw_fd(), &n.name, libc::AT_REMOVEDIR) {
                    Ok(()) => Ok(ok_result(None, 1, vec![])),
                    Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTEMPTY) | Some(libc::EEXIST)) => {
                        Err(invalid(OP, &n.path, "directory is not empty; set recursive (rhizome fs rm -r) to remove it with its contents"))
                    }
                    Err(e) => Err(io_error(OP, &n.path, &e)),
                },
                "dir" => self.remove_tree(OP, &n, &st),
                other => Err(invalid(OP, &n.path, format!("is a {other}; special files are never removed"))),
            }
        }

        fn remove_tree(&self, op: &str, n: &Node, st: &libc::stat) -> Result<v1::FsWriteResult, ApiError> {
            let root = open_at(n.dir.as_raw_fd(), &n.name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW).map_err(|e| io_error(op, &n.path, &e))?;
            let rst = fstat(root.as_raw_fd()).map_err(|e| io_error(op, &n.path, &e))?;
            if rst.st_dev != st.st_dev || rst.st_ino != st.st_ino {
                return Err(ApiError::new(ErrorCode::Internal, op, "directory changed while being opened; try again").target(target(&n.path)).backend(BACKEND));
            }
            let mounts = self.mounts();
            let points: HashSet<&str> = mounts.iter().map(|m| m.mount_point.as_str()).collect();
            // Phase 1: count and check everything; nothing is removed if any rule fails.
            let mut count = 0u64;
            self.scan(op, root.as_raw_fd(), &n.path, &n.real, st.st_dev, &points, &mut count, 0)?;
            // Phase 2: remove depth-first, still never following symlinks or crossing devices.
            let mut removed = 0u64;
            delete_tree(op, root.as_raw_fd(), &n.path, st.st_dev, &mut removed, 0).map_err(|e| stopped(e, removed))?;
            drop(root);
            unlink_at(n.dir.as_raw_fd(), &n.name, libc::AT_REMOVEDIR).map_err(|e| stopped(io_error(op, &n.path, &e), removed))?;
            removed += 1;
            Ok(ok_result(None, removed, vec![format!("removed {removed} entries (the directory included)")]))
        }

        #[allow(clippy::too_many_arguments)]
        fn scan(&self, op: &str, fd: RawFd, shown: &str, real: &str, dev: u64, points: &HashSet<&str>, count: &mut u64, depth: u32) -> Result<(), ApiError> {
            if depth > MAX_DEPTH {
                return Err(invalid(op, shown, format!("deeper than {MAX_DEPTH} levels; refusing (nothing was removed)")));
            }
            for name in read_names(fd).map_err(|e| io_error(op, shown, &e))? {
                let Some(st) = lstat_at(fd, &name).map_err(|e| io_error(op, shown, &e))? else { continue };
                *count += 1;
                if *count > self.remove_cap {
                    return Err(invalid(op, shown, format!("more than {} entries; refusing (nothing was removed)", self.remove_cap)));
                }
                let child = join(shown, &lossy(&name));
                let child_real = join(real, &lossy(&name));
                if st.st_dev != dev {
                    return Err(denied(op, &child, "refused: another filesystem is mounted here; recursive remove never crosses filesystems (nothing was removed)"));
                }
                if points.contains(child_real.as_str()) {
                    return Err(denied(op, &child, "refused: is a mount point; recursive remove never removes mount points (nothing was removed)"));
                }
                match kind(&st) {
                    "dir" => {
                        let c = open_at(fd, &name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW).map_err(|e| io_error(op, &child, &e))?;
                        self.scan(op, c.as_raw_fd(), &child, &child_real, dev, points, count, depth + 1)?;
                    }
                    "file" | "symlink" => {}
                    other => return Err(invalid(op, &child, format!("is a {other}; special files are never removed (nothing was removed)"))),
                }
            }
            Ok(())
        }

        // ------------------------------------------------------------ fs.rename

        pub fn rename(&self, req: &v1::FsRenameRequest) -> Result<v1::FsWriteResult, ApiError> {
            const OP: &str = "fs.rename";
            let from = self.prepare(OP, &req.from)?;
            let to = self.prepare(OP, &req.to)?;
            check_rename_paths(OP, &from.path, &to.path)?;
            check_rename_paths(OP, &from.real, &to.real).map_err(|e| e.target(target(&to.path)))?;
            let Some(fst) = from.st else {
                return Err(io_error(OP, &from.path, &io::Error::from(io::ErrorKind::NotFound)));
            };
            if !matches!(kind(&fst), "file" | "dir" | "symlink") {
                return Err(invalid(OP, &from.path, format!("is a {}; special files are never renamed", kind(&fst))));
            }
            if let Some(tst) = &to.st {
                if !matches!(kind(tst), "file" | "dir" | "symlink") {
                    return Err(invalid(OP, &to.path, format!("is a {}; special files are never replaced", kind(tst))));
                }
                if !req.overwrite {
                    return Err(invalid(OP, &to.path, "already exists; set overwrite (rhizome fs mv --force) to replace it"));
                }
            }
            let mut notes = Vec::new();
            let r = if req.overwrite {
                rename_at(from.dir.as_raw_fd(), &from.name, to.dir.as_raw_fd(), &to.name)
            } else {
                rename_noreplace(from.dir.as_raw_fd(), &from.name, to.dir.as_raw_fd(), &to.name).map(|atomic| {
                    if !atomic {
                        notes.push("no-replace was checked before renaming (the filesystem has no atomic RENAME_NOREPLACE)".into());
                    }
                })
            };
            r.map_err(|e| match e.raw_os_error() {
                Some(libc::EXDEV) => invalid(OP, &to.path, "from and to are on different filesystems; fs.rename never copies (pull and push instead)"),
                Some(libc::EEXIST) => invalid(OP, &to.path, "already exists; set overwrite (rhizome fs mv --force) to replace it"),
                Some(libc::ENOTEMPTY) => invalid(OP, &to.path, "destination is a non-empty directory"),
                Some(libc::EISDIR) => invalid(OP, &to.path, "destination is a directory and the source is not"),
                Some(libc::ENOTDIR) => invalid(OP, &to.path, "source is a directory and the destination is not"),
                Some(libc::EBUSY) => denied(OP, &from.path, "refused: busy (a mount point or in use)"),
                _ => io_error(OP, &from.path, &e),
            })?;
            Ok(ok_result(self.stat_of(&to.path), 0, notes))
        }

        // ------------------------------------------------------------ fs.chmod

        pub fn chmod(&self, req: &v1::FsChmodRequest) -> Result<v1::FsWriteResult, ApiError> {
            const OP: &str = "fs.chmod";
            let mode = validate_mode(OP, &req.path, req.mode)?;
            let n = self.prepare(OP, &req.path)?;
            let Some(st) = n.st else {
                return Err(io_error(OP, &n.path, &io::Error::from(io::ErrorKind::NotFound)));
            };
            match kind(&st) {
                "file" | "dir" => {}
                "symlink" => return Err(invalid(OP, &n.path, "is a symbolic link; fs.chmod never follows it")),
                other => return Err(invalid(OP, &n.path, format!("is a {other}; special files are never chmod'ed"))),
            }
            // O_PATH|O_NOFOLLOW pins the object itself; chmod through /proc acts on exactly it.
            let fd = open_at(n.dir.as_raw_fd(), &n.name, libc::O_PATH | libc::O_NOFOLLOW).map_err(|e| io_error(OP, &n.path, &e))?;
            let now = fstat(fd.as_raw_fd()).map_err(|e| io_error(OP, &n.path, &e))?;
            if now.st_dev != st.st_dev || now.st_ino != st.st_ino || kind(&now) != kind(&st) {
                return Err(ApiError::new(ErrorCode::Internal, OP, "file changed while being opened; try again").target(target(&n.path)).backend(BACKEND));
            }
            let p = cstring(OP, &n.path, format!("/proc/self/fd/{}", fd.as_raw_fd()).as_bytes())?;
            // SAFETY: valid NUL-terminated path.
            if unsafe { libc::chmod(p.as_ptr(), mode as libc::mode_t) } != 0 {
                return Err(io_error(OP, &n.path, &last_err()));
            }
            Ok(ok_result(self.stat_of(&n.path), 0, vec![]))
        }

        // ------------------------------------------------------------ fs.chown

        pub fn chown(&self, req: &v1::FsChownRequest) -> Result<v1::FsWriteResult, ApiError> {
            const OP: &str = "fs.chown";
            let packages = || std::fs::read_to_string(&self.packages_list).map(|t| crate::apps::parse_packages_list(&t)).unwrap_or_default();
            let look = OwnerLookup { libc_user: &|n| libc_id(n, false), libc_group: &|n| libc_id(n, true), packages: &packages };
            let (uid, gid, mut notes) = chown_ids(req, &look)?;
            let n = self.prepare(OP, &req.path)?;
            let Some(st) = n.st else {
                return Err(io_error(OP, &n.path, &io::Error::from(io::ErrorKind::NotFound)));
            };
            match kind(&st) {
                "file" | "dir" => {}
                "symlink" => return Err(invalid(OP, &n.path, "is a symbolic link; fs.chown never follows it")),
                other => return Err(invalid(OP, &n.path, format!("is a {other}; special files are never chown'ed"))),
            }
            if !keeps_unix_ownership(&n.fs_type) {
                return Err(invalid(OP, &n.path, format!("is on {}, which has no Unix owners (ownership is emulated by the filesystem); refused", n.fs_type)));
            }
            if kind(&st) == "file" && st.st_mode & 0o6000 != 0 {
                return Err(invalid(OP, &n.path, format!("has setuid/setgid bits (mode {:04o}); chown would clear them silently; refused (clear them with fs chmod first)", st.st_mode & 0o7777)));
            }
            // O_PATH|O_NOFOLLOW pins the object itself; fchownat(AT_EMPTY_PATH) acts on exactly it.
            let fd = open_at(n.dir.as_raw_fd(), &n.name, libc::O_PATH | libc::O_NOFOLLOW).map_err(|e| io_error(OP, &n.path, &e))?;
            let now = fstat(fd.as_raw_fd()).map_err(|e| io_error(OP, &n.path, &e))?;
            if now.st_dev != st.st_dev || now.st_ino != st.st_ino || kind(&now) != kind(&st) || now.st_mode & 0o6000 != st.st_mode & 0o6000 {
                return Err(ApiError::new(ErrorCode::Internal, OP, "file changed while being opened; try again").target(target(&n.path)).backend(BACKEND));
            }
            // SAFETY: fd is open; the empty path is NUL-terminated. u32::MAX (-1) = unchanged.
            let rc = unsafe { libc::fchownat(fd.as_raw_fd(), c"".as_ptr(), uid.unwrap_or(u32::MAX), gid.unwrap_or(u32::MAX), libc::AT_EMPTY_PATH) };
            if rc != 0 {
                return Err(io_error(OP, &n.path, &last_err()));
            }
            notes.insert(0, format!("owner {}:{} -> {}:{}", st.st_uid, st.st_gid, uid.unwrap_or(st.st_uid), gid.unwrap_or(st.st_gid)));
            Ok(ok_result(self.stat_of(&n.path), 0, notes))
        }
    }

    const MAX_DEPTH: u32 = 200;

    fn stopped(mut e: ApiError, removed: u64) -> ApiError {
        e.reason = format!("{} (stopped after removing {removed} entries)", e.reason);
        e
    }

    fn delete_tree(op: &str, fd: RawFd, shown: &str, dev: u64, removed: &mut u64, depth: u32) -> Result<(), ApiError> {
        if depth > MAX_DEPTH {
            return Err(invalid(op, shown, "tree changed during removal (too deep)"));
        }
        for name in read_names(fd).map_err(|e| io_error(op, shown, &e))? {
            let Some(st) = lstat_at(fd, &name).map_err(|e| io_error(op, shown, &e))? else { continue };
            let child = join(shown, &lossy(&name));
            if st.st_dev != dev {
                return Err(denied(op, &child, "refused: another filesystem appeared here during removal"));
            }
            match kind(&st) {
                "dir" => {
                    let c = open_at(fd, &name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW).map_err(|e| io_error(op, &child, &e))?;
                    delete_tree(op, c.as_raw_fd(), &child, dev, removed, depth + 1)?;
                    drop(c);
                    unlink_at(fd, &name, libc::AT_REMOVEDIR).map_err(|e| io_error(op, &child, &e))?;
                }
                "file" | "symlink" => unlink_at(fd, &name, 0).map_err(|e| io_error(op, &child, &e))?,
                other => return Err(invalid(op, &child, format!("is a {other}; special files are never removed"))),
            }
            *removed += 1;
        }
        Ok(())
    }

    /// An accepted `fs.push`: bytes go to the temporary file; `finish` checks the size, copies
    /// owner/mode/label, fsyncs and renames over the target. Dropped without a successful
    /// `finish` (short stream, error, disconnect), the temporary file is deleted.
    struct PushSink {
        path: String,
        node: Node,
        tmp: Option<CString>,
        file: Option<File>,
        size: u64,
        written: u64,
        owner: Owner,
        overwrite: bool,
        notes: Vec<String>,
        mountinfo: PathBuf,
    }

    impl UploadSink for PushSink {
        fn write(&mut self, data: &[u8]) -> Result<(), ApiError> {
            const OP: &str = "fs.push";
            if self.written + data.len() as u64 > self.size {
                return Err(invalid(OP, &self.path, format!("received more than the announced {} bytes; nothing was written", self.size)));
            }
            let f = self.file.as_mut().ok_or_else(|| ApiError::new(ErrorCode::Internal, OP, "upload already finished"))?;
            f.write_all(data).map_err(|e| io_error(OP, &self.path, &e))?;
            self.written += data.len() as u64;
            Ok(())
        }

        fn finish(mut self: Box<Self>) -> Result<v1::response::Result, ApiError> {
            const OP: &str = "fs.push";
            if self.written != self.size {
                return Err(invalid(OP, &self.path, format!("received {} bytes, expected exactly {}; nothing was written", self.written, self.size)));
            }
            let file = self.file.take().ok_or_else(|| ApiError::new(ErrorCode::Internal, OP, "upload already finished"))?;
            let mut notes = std::mem::take(&mut self.notes);
            apply_owner(OP, &self.path, file.as_raw_fd(), &self.owner, &self.node.fs_type, &mut notes)?;
            file.sync_all().map_err(|e| io_error(OP, &self.path, &e))?;
            drop(file);
            let tmp = self.tmp.clone().expect("temporary file exists until renamed");
            let dir = self.node.dir.as_raw_fd();
            // The target may have changed since the request was checked.
            match lstat_at(dir, &self.node.name).map_err(|e| io_error(OP, &self.path, &e))? {
                Some(st) if kind(&st) != "file" => return Err(invalid(OP, &self.path, format!("became a {} during the upload; nothing was written", kind(&st)))),
                Some(_) if !self.overwrite => return Err(invalid(OP, &self.path, "was created during the upload; nothing was written (set overwrite to replace it)")),
                _ => {}
            }
            let r = if self.overwrite {
                rename_at(dir, &tmp, dir, &self.node.name)
            } else {
                rename_noreplace(dir, &tmp, dir, &self.node.name).map(|_| ())
            };
            r.map_err(|e| match e.raw_os_error() {
                Some(libc::EEXIST) => invalid(OP, &self.path, "already exists; set overwrite (rhizome fs push --force) to replace it"),
                _ => io_error(OP, &self.path, &e),
            })?;
            self.tmp = None; // renamed: nothing to clean up
            // SAFETY: dir is open; persists the rename (best effort).
            let _ = unsafe { libc::fsync(dir) };
            notes.insert(0, format!("owner {}:{} mode {:04o} context {}", self.owner.uid, self.owner.gid, self.owner.mode, context_text(&self.owner.context)));
            let stat = crate::fsops::Fs { mountinfo: self.mountinfo.clone() }.stat(&v1::FsStatRequest { path: self.path.clone() }).ok();
            Ok(v1::response::Result::FsWrite(ok_result(stat, 0, notes)))
        }
    }

    impl Drop for PushSink {
        fn drop(&mut self) {
            self.file = None;
            if let Some(t) = &self.tmp {
                let _ = unlink_at(self.node.dir.as_raw_fd(), t, 0);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::path::Path;

        fn tmp(name: &str) -> PathBuf {
            let d = std::env::temp_dir().join(format!("rz-fswrite-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::canonicalize(&d).unwrap()
        }

        fn fsw(mountinfo: &Path) -> FsWrite {
            FsWrite { mountinfo: mountinfo.into(), allow_protected: std::sync::atomic::AtomicBool::new(false), remove_cap: MAX_REMOVE_ENTRIES, packages_list: "/nonexistent/packages.list".into() }
        }

        fn s(p: &Path) -> String {
            p.to_str().unwrap().to_string()
        }

        fn push_req(path: &str, size: u64, overwrite: bool) -> v1::FsPushRequest {
            v1::FsPushRequest { path: path.into(), size, mode: 0, overwrite, make_parents: false }
        }

        fn leftovers(d: &Path) -> Vec<String> {
            std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains(TMP_MARK)).collect()
        }

        #[test]
        fn push_is_atomic_and_cleans_up() {
            let d = tmp("push");
            let w = fsw(Path::new("/proc/self/mountinfo"));
            let target = s(&d.join("a.bin"));

            let mut sink = w.push(&push_req(&target, 5, false)).unwrap();
            sink.write(b"hel").unwrap();
            assert!(!d.join("a.bin").exists(), "nothing at the target before finish");
            assert_eq!(leftovers(&d).len(), 1, "temporary file in the destination directory");
            sink.write(b"lo").unwrap();
            let r = sink.finish().unwrap();
            let v1::response::Result::FsWrite(res) = r else { panic!() };
            assert_eq!(res.stat.unwrap().size, 5);
            assert_eq!(std::fs::read(d.join("a.bin")).unwrap(), b"hello");
            assert!(leftovers(&d).is_empty());

            // Exists and overwrite not set: refused before any data.
            let e = w.push(&push_req(&target, 1, false)).err().unwrap();
            assert_eq!(e.code, ErrorCode::InvalidRequest);
            assert!(e.reason.contains("already exists"), "{}", e.reason);

            // Short stream: finish fails, original untouched, temp removed.
            let mut sink = w.push(&push_req(&target, 10, true)).unwrap();
            sink.write(b"abc").unwrap();
            assert!(sink.finish().is_err());
            assert_eq!(std::fs::read(d.join("a.bin")).unwrap(), b"hello");
            assert!(leftovers(&d).is_empty());

            // Too many bytes: write fails; dropping the sink removes the temp file.
            let mut sink = w.push(&push_req(&target, 2, true)).unwrap();
            assert!(sink.write(b"abc").is_err());
            drop(sink);
            assert!(leftovers(&d).is_empty());

            // Overwrite replaces the content.
            let mut sink = w.push(&push_req(&target, 3, true)).unwrap();
            sink.write(b"new").unwrap();
            sink.finish().unwrap();
            assert_eq!(std::fs::read(d.join("a.bin")).unwrap(), b"new");

            // Disconnect mid-upload (sink dropped): nothing left behind.
            let other = s(&d.join("b.bin"));
            let mut sink = w.push(&push_req(&other, 4, false)).unwrap();
            sink.write(b"ab").unwrap();
            drop(sink);
            assert!(!d.join("b.bin").exists());
            assert!(leftovers(&d).is_empty());

            // make_parents creates the missing directories.
            let deep = s(&d.join("x/y/z.txt"));
            let mut req = push_req(&deep, 1, false);
            req.make_parents = true;
            let mut sink = w.push(&req).unwrap();
            sink.write(b"!").unwrap();
            sink.finish().unwrap();
            assert_eq!(std::fs::read(d.join("x/y/z.txt")).unwrap(), b"!");
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn final_symlinks_are_never_followed() {
            let d = tmp("symlink");
            let w = fsw(Path::new("/proc/self/mountinfo"));
            std::fs::write(d.join("real"), b"x").unwrap();
            std::os::unix::fs::symlink("real", d.join("link")).unwrap();
            let link = s(&d.join("link"));
            let e = w.push(&push_req(&link, 1, true)).err().unwrap();
            assert_eq!(e.code, ErrorCode::InvalidRequest);
            assert!(e.reason.contains("symbolic link"), "{}", e.reason);
            let e = w.chmod(&v1::FsChmodRequest { path: link.clone(), mode: 0o600 }).unwrap_err();
            assert!(e.reason.contains("symbolic link"), "{}", e.reason);
            let e = w.chown(&v1::FsChownRequest { path: link.clone(), uid: 0, set_uid: true, ..Default::default() }).unwrap_err();
            assert!(e.reason.contains("symbolic link"), "{}", e.reason);
            // remove acts on the link itself.
            assert_eq!(w.remove(&v1::FsRemoveRequest { path: link, recursive: false }).unwrap().removed, 1);
            assert_eq!(std::fs::read(d.join("real")).unwrap(), b"x");
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn mkdir_rename_chmod_remove() {
            let d = tmp("ops");
            let w = fsw(Path::new("/proc/self/mountinfo"));
            let a = s(&d.join("a"));
            w.mkdir(&v1::FsMkdirRequest { path: a.clone(), mode: 0, parents: false }).unwrap();
            assert_eq!(w.mkdir(&v1::FsMkdirRequest { path: a.clone(), mode: 0, parents: false }).unwrap_err().code, ErrorCode::InvalidRequest);
            assert!(w.mkdir(&v1::FsMkdirRequest { path: a.clone(), mode: 0, parents: true }).is_ok());
            assert_eq!(w.mkdir(&v1::FsMkdirRequest { path: s(&d.join("p/q")), mode: 0, parents: false }).unwrap_err().code, ErrorCode::NotFound);
            assert!(w.mkdir(&v1::FsMkdirRequest { path: a.clone(), mode: 0o4755, parents: true }).is_err());

            std::fs::write(d.join("a/f"), b"1").unwrap();
            let c = w.chmod(&v1::FsChmodRequest { path: s(&d.join("a/f")), mode: 0o600 }).unwrap();
            assert_eq!(c.stat.unwrap().mode, 0o600);
            assert!(w.chmod(&v1::FsChmodRequest { path: s(&d.join("a/f")), mode: 0o2755 }).is_err());

            let b = s(&d.join("b"));
            let r = w.rename(&v1::FsRenameRequest { from: a.clone(), to: b.clone(), overwrite: false }).unwrap();
            assert_eq!(r.stat.unwrap().r#type, "dir");
            std::fs::create_dir(d.join("c")).unwrap();
            let e = w.rename(&v1::FsRenameRequest { from: b.clone(), to: s(&d.join("c")), overwrite: false }).unwrap_err();
            assert!(e.reason.contains("already exists"), "{}", e.reason);
            assert!(w.rename(&v1::FsRenameRequest { from: b.clone(), to: s(&d.join("b/inner")), overwrite: false }).is_err());

            let e = w.remove(&v1::FsRemoveRequest { path: b.clone(), recursive: false }).unwrap_err();
            assert!(e.reason.contains("not empty"), "{}", e.reason);
            assert_eq!(w.remove(&v1::FsRemoveRequest { path: b.clone(), recursive: true }).unwrap().removed, 2);
            assert!(!d.join("b").exists());
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn chown_to_own_ids_and_refusals() {
            use std::os::unix::fs::MetadataExt;
            let d = tmp("chown");
            let w = fsw(Path::new("/proc/self/mountinfo"));
            std::fs::write(d.join("f"), b"1").unwrap();
            let f = s(&d.join("f"));
            let me = std::fs::metadata(d.join("f")).unwrap();
            // Changing to the ids it already has works without privileges.
            let r = w.chown(&v1::FsChownRequest { path: f.clone(), uid: me.uid(), gid: me.gid(), set_uid: true, set_gid: true, ..Default::default() }).unwrap();
            let st = r.stat.unwrap();
            assert_eq!((st.uid, st.gid), (me.uid(), me.gid()));
            assert!(r.detail.starts_with("owner "), "{}", r.detail);
            let r = w.chown(&v1::FsChownRequest { path: s(&d), group: me.gid().to_string(), ..Default::default() }).unwrap();
            assert_eq!(r.stat.unwrap().gid, me.gid());
            // Nothing to change, -1, unknown names, missing path.
            assert!(w.chown(&v1::FsChownRequest { path: f.clone(), ..Default::default() }).unwrap_err().reason.contains("nothing to change"));
            assert!(w.chown(&v1::FsChownRequest { path: f.clone(), uid: u32::MAX, set_uid: true, ..Default::default() }).is_err());
            assert!(w.chown(&v1::FsChownRequest { path: f.clone(), user: "no.such.pkg.rz".into(), ..Default::default() }).unwrap_err().reason.contains("unknown user"));
            assert_eq!(w.chown(&v1::FsChownRequest { path: s(&d.join("gone")), uid: 0, set_uid: true, ..Default::default() }).unwrap_err().code, ErrorCode::NotFound);
            // A setuid file is refused before anything changes.
            std::fs::set_permissions(d.join("f"), std::os::unix::fs::PermissionsExt::from_mode(0o4755)).unwrap();
            let e = w.chown(&v1::FsChownRequest { path: f.clone(), uid: me.uid(), set_uid: true, ..Default::default() }).unwrap_err();
            assert!(e.reason.contains("setuid/setgid"), "{}", e.reason);
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn recursive_remove_stops_at_the_cap_before_deleting() {
            let d = tmp("cap");
            let mut w = fsw(Path::new("/proc/self/mountinfo"));
            w.remove_cap = 5;
            std::fs::create_dir(d.join("t")).unwrap();
            for i in 0..6 {
                std::fs::write(d.join(format!("t/{i}")), b"").unwrap();
            }
            let e = w.remove(&v1::FsRemoveRequest { path: s(&d.join("t")), recursive: true }).unwrap_err();
            assert!(e.reason.contains("more than 5 entries"), "{}", e.reason);
            assert_eq!(std::fs::read_dir(d.join("t")).unwrap().count(), 6, "nothing was removed");
            std::fs::remove_file(d.join("t/0")).unwrap();
            assert_eq!(w.remove(&v1::FsRemoveRequest { path: s(&d.join("t")), recursive: true }).unwrap().removed, 6);
            let _ = std::fs::remove_dir_all(&d);
        }

        #[test]
        fn mount_points_from_mountinfo_are_refused() {
            let d = tmp("mnt");
            std::fs::create_dir_all(d.join("m/inner")).unwrap();
            std::fs::create_dir_all(d.join("tree/sub")).unwrap();
            let info = d.join("mountinfo");
            let m = s(&d.join("m"));
            let sub = s(&d.join("tree/sub"));
            std::fs::write(&info, format!("1 0 253:5 / / rw - ext4 /dev/root rw\n90 1 0:90 / {m} rw - tmpfs tmpfs rw\n91 1 0:91 / {sub} rw - tmpfs tmpfs rw\n92 1 0:92 / {}/k rw - sysfs sysfs rw\n", s(&d))).unwrap();
            std::fs::create_dir(d.join("k")).unwrap();
            let w = fsw(&info);
            for e in [
                w.remove(&v1::FsRemoveRequest { path: m.clone(), recursive: true }).unwrap_err(),
                w.rename(&v1::FsRenameRequest { from: m.clone(), to: s(&d.join("m2")), overwrite: false }).unwrap_err(),
                w.chmod(&v1::FsChmodRequest { path: m.clone(), mode: 0o700 }).unwrap_err(),
                w.chown(&v1::FsChownRequest { path: m.clone(), uid: 0, set_uid: true, ..Default::default() }).unwrap_err(),
            ] {
                assert_eq!(e.code, ErrorCode::PermissionDenied, "{}", e.reason);
                assert!(e.reason.contains("mount point"), "{}", e.reason);
            }
            // A mount point inside a recursive remove refuses the whole tree.
            let e = w.remove(&v1::FsRemoveRequest { path: s(&d.join("tree")), recursive: true }).unwrap_err();
            assert_eq!(e.code, ErrorCode::PermissionDenied);
            assert!(d.join("tree/sub").exists());
            // Below a pseudo filesystem: refused.
            let e = w.mkdir(&v1::FsMkdirRequest { path: s(&d.join("k/x")), mode: 0, parents: false }).unwrap_err();
            assert!(e.reason.contains("pseudo filesystem"), "{}", e.reason);
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALWAYS: &[&str] = &["/proc", "/sys", "/dev", "/system", "/system_ext", "/vendor", "/product", "/odm", "/apex", "/metadata"];
    const LIFTABLE: &[&str] = &["/data/adb", "/data/system", "/data/misc"];

    #[test]
    fn protected_prefixes_and_boundaries() {
        assert!(protected_rule("/", false).unwrap().contains("root directory"));
        assert!(protected_rule("/", true).is_some());
        for p in ALWAYS.iter().chain(LIFTABLE) {
            for path in [p.to_string(), format!("{p}/x"), format!("{p}/a/b/c")] {
                let rule = protected_rule(&path, false).unwrap_or_else(|| panic!("{path} must be protected"));
                assert!(rule.starts_with(&format!("{p} is protected")), "{path}: {rule}");
            }
            // Prefix boundary: /systemx, /data/adbx are other names.
            assert_eq!(protected_rule(&format!("{p}x"), false), None, "{p}x");
            assert_eq!(protected_rule(&format!("{p}x/y"), false), None, "{p}x/y");
        }
        for ok in ["/data", "/data/local/tmp/x", "/data/data/com.example/files/a", "/sdcard/Download/x", "/storage/emulated/0/x", "/data/adbx", "/data/systemx", "/data/miscx", "/mnt/x", "/cache/x", "/data/media/0/x"] {
            assert_eq!(protected_rule(ok, false), None, "{ok}");
        }
        // The /data rules name the escape hatch; the always-rules do not.
        assert!(protected_rule("/data/adb/rhizome", false).unwrap().contains("files.allow_protected"));
        assert!(!protected_rule("/system/bin/sh", false).unwrap().contains("allow_protected"));
    }

    #[test]
    fn allow_protected_lifts_only_the_data_rules() {
        for p in LIFTABLE {
            assert_eq!(protected_rule(&format!("{p}/x"), true), None, "{p}");
            assert_eq!(protected_rule(p, true), None, "{p}");
        }
        for p in ALWAYS {
            assert!(protected_rule(&format!("{p}/x"), true).is_some(), "{p}");
        }
        assert!(protected_rule("/", true).is_some());
    }

    #[test]
    fn normalisation_tricks_do_not_escape() {
        use crate::fsops::normalize;
        for raw in ["/data/local/../adb/x", "/sdcard/../data/adb", "/data/./adb/", "//data//adb", "/x/../../system/bin", "/data/local/tmp/../../../proc/1", "/data/adb/.", "/../dev/null"] {
            let n = normalize(raw).unwrap();
            let e = check_protected("fs.remove", &n, &n, false).unwrap_err();
            assert_eq!(e.code, ErrorCode::PermissionDenied, "{raw}");
            assert!(e.reason.starts_with("refused: "), "{raw}: {}", e.reason);
        }
        assert!(check_protected("fs.push", "/data/local/tmp/x", &normalize("/data/local/tmp/./x").unwrap(), false).is_ok());
        // The real location (a symlinked parent) is checked too and named in the reason.
        let e = check_protected("fs.push", "/sdcard/link/x", "/data/adb/x", false).unwrap_err();
        assert_eq!((e.code, e.target.as_str()), (ErrorCode::PermissionDenied, "/sdcard/link/x"));
        assert!(e.reason.contains("resolves to /data/adb/x"), "{}", e.reason);
        assert!(check_protected("fs.push", "/sdcard/link/x", "/data/adb/x", true).is_ok());
    }

    #[test]
    fn mode_validation() {
        for ok in [0o644, 0o755, 0o600, 0o700, 0o1777, 0o000, 0o777] {
            assert_eq!(validate_mode("fs.chmod", "/x", ok).unwrap(), ok);
        }
        for bad in [0o4755, 0o2755, 0o6755, 0o4000, 0o2000] {
            let e = validate_mode("fs.chmod", "/x", bad).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidRequest, "{bad:o}");
            assert!(e.reason.contains("setuid/setgid"), "{}", e.reason);
        }
        for bad in [0o10000, 0o100644, u32::MAX] {
            assert!(validate_mode("fs.mkdir", "/x", bad).unwrap_err().reason.contains("outside 07777"), "{bad:o}");
        }
    }

    #[test]
    fn temp_names_and_space() {
        assert_eq!(temp_name("a.bin", 0xab), ".a.bin.rhizome-tmp-00000000000000ab");
        let long = "é".repeat(200);
        let t = temp_name(&long, 1);
        assert!(t.len() <= 255, "{}", t.len());
        assert!(t.starts_with(".é") && t.contains(TMP_MARK));
        assert!(fits(0, FREE_SPACE_MARGIN));
        assert!(!fits(1, FREE_SPACE_MARGIN));
        assert!(fits(10, 10 + FREE_SPACE_MARGIN));
        assert!(!fits(u64::MAX, u64::MAX));
    }

    #[test]
    fn rename_path_rules_and_ownerless_filesystems() {
        assert!(check_rename_paths("fs.rename", "/a", "/a").is_err());
        assert!(check_rename_paths("fs.rename", "/a", "/a/b").unwrap_err().reason.contains("into itself"));
        assert!(check_rename_paths("fs.rename", "/a", "/ab").is_ok());
        assert!(check_rename_paths("fs.rename", "/a/b", "/a").is_ok());
        assert!(!keeps_unix_ownership("fuse") && !keeps_unix_ownership("vfat") && !keeps_unix_ownership("sdcardfs"));
        assert!(keeps_unix_ownership("f2fs") && keeps_unix_ownership("ext4") && keeps_unix_ownership("tmpfs"));
        assert!(under("/data/adb", "/data/adb") && under("/data/adb/x", "/data/adb") && !under("/data/adbx", "/data/adb"));
    }

    #[test]
    fn audit_lines_name_paths_size_and_mode() {
        use rhizome_protocol::v1::{self, request::Body};
        let req = |body| v1::Request { request_id: "r".into(), operation: "x".into(), device: String::new(), body: Some(body) };
        let push = req(Body::FsPush(v1::FsPushRequest { path: "/data/local/tmp/a".into(), size: 12, mode: 0, overwrite: true, make_parents: false }));
        assert_eq!(audit_details(&push), "path=/data/local/tmp/a size=12 mode=default overwrite=true make_parents=false");
        let mv = req(Body::FsRename(v1::FsRenameRequest { from: "/a".into(), to: "/b".into(), overwrite: false }));
        assert_eq!(audit_details(&mv), "from=/a to=/b overwrite=false");
        assert_eq!(audit_details(&req(Body::FsChmod(v1::FsChmodRequest { path: "/x".into(), mode: 0o600 }))), "path=/x mode=0600");
        let ch = v1::FsChownRequest { path: "/x".into(), uid: 1000, set_uid: true, group: "media_rw".into(), ..Default::default() };
        assert_eq!(audit_details(&req(Body::FsChown(ch))), "path=/x uid=1000 gid=media_rw");
        let ch = v1::FsChownRequest { path: "/x".into(), gid: 7, set_gid: true, ..Default::default() };
        assert_eq!(audit_details(&req(Body::FsChown(ch))), "path=/x uid=- gid=7");
    }

    #[test]
    fn owner_names_resolve_aids_libc_and_packages() {
        use rhizome_protocol::v1::FsChownRequest;
        assert_eq!(aid_by_name("root"), Some(0));
        assert_eq!(aid_by_name("system"), Some(1000));
        assert_eq!(aid_by_name("shell"), Some(2000));
        assert_eq!(aid_by_name("media_rw"), Some(1023));
        assert_eq!(aid_by_name("sdcard_rw"), Some(1015));
        assert_eq!(aid_by_name("everybody"), Some(9997));
        assert_eq!(aid_by_name("u0_a123"), Some(10_123));
        assert_eq!(aid_by_name("u10_a5"), Some(1_010_005));
        for bad in ["u0_a", "u_a1", "u0_a99999", "u01_a1", "ux_a1", "u0_a+1", "roots", ""] {
            assert_eq!(aid_by_name(bad), None, "{bad}");
        }
        let none = |_: &str| None;
        let libc = |n: &str| (n == "vendor_thing").then_some(2903);
        let pkgs = || vec![("com.example.app".to_string(), 10_234), ("com.other".to_string(), 10_050)];
        let r = |name: &str, group: bool| resolve_owner_name("fs.chown", "/x", name, group, &libc, &pkgs);
        assert_eq!(r("shell", false).unwrap().0, 2000);
        assert_eq!(r("1234", true).unwrap(), (1234, "1234".to_string()));
        assert_eq!(r("vendor_thing", true).unwrap().0, 2903);
        let (id, how) = r("com.example.app", false).unwrap();
        assert_eq!(id, 10_234);
        assert!(how.contains("package"), "{how}");
        assert!(r("com.missing", false).unwrap_err().reason.contains("unknown user"));
        for bad in ["a b", "../x", "/x", "x:y", "", "99999999999"] {
            assert!(r(bad, false).is_err(), "{bad}");
        }
        // Names win over numbers; at least one id; -1 refused.
        let look = OwnerLookup { libc_user: &none, libc_group: &none, packages: &pkgs };
        let req = FsChownRequest { path: "/x".into(), uid: 5, set_uid: true, user: "system".into(), group: "com.other".into(), ..Default::default() };
        let (u, g, notes) = chown_ids(&req, &look).unwrap();
        assert_eq!((u, g), (Some(1000), Some(10_050)));
        assert_eq!(notes.len(), 2, "{notes:?}");
        let (u, g, notes) = chown_ids(&FsChownRequest { path: "/x".into(), gid: 3, set_gid: true, ..Default::default() }, &look).unwrap();
        assert_eq!((u, g, notes.is_empty()), (None, Some(3), true));
        assert!(chown_ids(&FsChownRequest { path: "/x".into(), uid: 9, ..Default::default() }, &look).unwrap_err().reason.contains("nothing to change"));
        assert!(chown_ids(&FsChownRequest { path: "/x".into(), gid: u32::MAX, set_gid: true, ..Default::default() }, &look).is_err());
        assert!(chown_ids(&FsChownRequest { path: "/x".into(), user: "4294967295".into(), ..Default::default() }, &look).is_err());
    }
}
