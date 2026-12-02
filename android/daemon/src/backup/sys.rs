//! Filesystem syscalls for backups (unix only). Every operation works relative to an open
//! directory descriptor with `O_NOFOLLOW`, so a symlink planted in app data (or in an archive)
//! never redirects a read or a write outside the tree being processed.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use rhizome_core::backup::policy::keep_xattr;
use rhizome_core::backup::tar::{EntryMeta, Kind};

pub const XATTR_SELINUX: &CStr = c"security.selinux";

fn last_err() -> io::Error {
    io::Error::last_os_error()
}

fn cstr(s: &str) -> io::Result<CString> {
    CString::new(s).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name contains NUL"))
}

pub fn open_path(path: &Path, flags: libc::c_int) -> io::Result<OwnedFd> {
    let p = CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    // SAFETY: p is NUL-terminated; the returned fd is owned below.
    let fd = unsafe { libc::open(p.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(last_err());
    }
    // SAFETY: fd is a fresh descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Opens a directory without following a final symlink.
pub fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    open_path(path, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW)
}

pub fn open_at(dir: RawFd, name: &CStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<OwnedFd> {
    // SAFETY: name is NUL-terminated; the returned fd is owned below.
    let fd = unsafe { libc::openat(dir, name.as_ptr(), flags | libc::O_CLOEXEC, mode as libc::c_uint) };
    if fd < 0 {
        return Err(last_err());
    }
    // SAFETY: fresh descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub fn open_subdir(dir: RawFd, name: &CStr) -> io::Result<OwnedFd> {
    open_at(dir, name, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW, 0)
}

pub fn fstat(fd: RawFd) -> io::Result<libc::stat> {
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: st is writable.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(last_err());
    }
    Ok(st)
}

/// `fstatat(AT_SYMLINK_NOFOLLOW)`; `None` when it does not exist.
pub fn lstat_at(dir: RawFd, name: &CStr) -> io::Result<Option<libc::stat>> {
    // SAFETY: as in fstat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: name NUL-terminated, st writable.
    if unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let e = last_err();
        return if e.raw_os_error() == Some(libc::ENOENT) { Ok(None) } else { Err(e) };
    }
    Ok(Some(st))
}

pub fn is_dir(st: &libc::stat) -> bool {
    (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFDIR as u32
}
pub fn is_reg(st: &libc::stat) -> bool {
    (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFREG as u32
}
pub fn is_lnk(st: &libc::stat) -> bool {
    (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFLNK as u32
}

/// Names in a directory (without `.` / `..`), sorted bytewise.
pub fn read_names(dir: RawFd) -> io::Result<Vec<CString>> {
    // SAFETY: dup of a valid fd; fdopendir takes ownership of the duplicate.
    let dup = unsafe { libc::dup(dir) };
    if dup < 0 {
        return Err(last_err());
    }
    // SAFETY: dup is a valid directory fd we own.
    let d = unsafe { libc::fdopendir(dup) };
    if d.is_null() {
        let e = last_err();
        // SAFETY: still ours on failure.
        unsafe { libc::close(dup) };
        return Err(e);
    }
    // SAFETY: d is a valid DIR*; rewind so a reused fd starts at the beginning.
    unsafe { libc::rewinddir(d) };
    let mut out = vec![];
    loop {
        // SAFETY: d valid until closedir.
        let ent = unsafe { libc::readdir(d) };
        if ent.is_null() {
            break;
        }
        // SAFETY: d_name is NUL-terminated within the dirent.
        let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        let b = name.to_bytes();
        if b != b"." && b != b".." {
            out.push(name.to_owned());
        }
    }
    // SAFETY: closes dup as well.
    unsafe { libc::closedir(d) };
    out.sort();
    Ok(out)
}

pub fn readlink_at(dir: RawFd, name: &CStr) -> io::Result<String> {
    let mut buf = vec![0u8; 4097];
    // SAFETY: buf writable for its length.
    let n = unsafe { libc::readlinkat(dir, name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        return Err(last_err());
    }
    if n as usize >= buf.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "symlink target too long"));
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "symlink target is not UTF-8"))
}

/// `/proc/self/fd/<dir>/<name>`: addresses `name` itself with the l*xattr calls.
fn proc_path(dir: RawFd, name: &CStr) -> io::Result<CString> {
    let mut v = format!("/proc/self/fd/{dir}/").into_bytes();
    v.extend_from_slice(name.to_bytes());
    CString::new(v).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in name"))
}

/// The kept (`user.*`) extended attributes of `name` in `dir`, sorted by name.
pub fn user_xattrs(dir: RawFd, name: &CStr) -> Vec<(String, Vec<u8>)> {
    let Ok(p) = proc_path(dir, name) else { return vec![] };
    let mut list = vec![0u8; 4096];
    // SAFETY: list writable for its length.
    let n = unsafe { libc::llistxattr(p.as_ptr(), list.as_mut_ptr().cast(), list.len()) };
    if n <= 0 {
        return vec![];
    }
    list.truncate(n as usize);
    let mut out = vec![];
    for raw in list.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let Ok(k) = std::str::from_utf8(raw) else { continue };
        if !keep_xattr(k) {
            continue;
        }
        let Ok(kc) = cstr(k) else { continue };
        let mut val = vec![0u8; 65536];
        // SAFETY: val writable for its length.
        let m = unsafe { libc::lgetxattr(p.as_ptr(), kc.as_ptr(), val.as_mut_ptr().cast(), val.len()) };
        if m >= 0 {
            val.truncate(m as usize);
            out.push((k.to_string(), val));
        }
    }
    out.sort();
    out
}

pub fn get_xattr_fd(fd: RawFd, name: &CStr) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 1024];
    // SAFETY: buf writable for its length.
    let n = unsafe { libc::fgetxattr(fd, name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        return None;
    }
    buf.truncate(n as usize);
    Some(buf)
}

pub fn set_xattr_fd(fd: RawFd, name: &CStr, val: &[u8]) -> io::Result<()> {
    // SAFETY: name NUL-terminated; val readable for its length.
    if unsafe { libc::fsetxattr(fd, name.as_ptr(), val.as_ptr().cast(), val.len(), 0) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

pub fn set_xattr_nofollow(dir: RawFd, name: &CStr, key: &CStr, val: &[u8]) -> io::Result<()> {
    let p = proc_path(dir, name)?;
    // SAFETY: as above.
    if unsafe { libc::lsetxattr(p.as_ptr(), key.as_ptr(), val.as_ptr().cast(), val.len(), 0) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

/// Metadata of `name` (already `lstat`ed) as an archive entry relative path `rel`.
pub fn entry_meta(rel: &str, st: &libc::stat, kind: Kind, xattrs: Vec<(String, Vec<u8>)>) -> EntryMeta {
    EntryMeta {
        path: rel.into(),
        size: if kind == Kind::File { st.st_size as u64 } else { 0 },
        kind,
        mode: st.st_mode as u32 & 0o7777,
        uid: st.st_uid,
        gid: st.st_gid,
        mtime: st.st_mtime as i64,
        xattrs,
    }
}

/// One visited object of [`walk`].
pub enum Visit<'a> {
    Entry(&'a EntryMeta, Option<&'a mut File>),
    /// Skipped (special file, other filesystem, unreadable), with the reason.
    Skipped(String),
}

/// Walks `root` depth-first in name order (directories before their contents), skipping the
/// top-level `excluded` names. Never follows symlinks, never crosses into another filesystem.
/// `open_files`: open regular files for reading (false = metadata only, for estimates).
pub fn walk(root: &Path, excluded: &[String], open_files: bool, f: &mut dyn FnMut(Visit<'_>) -> io::Result<()>) -> io::Result<()> {
    let fd = open_dir(root)?;
    let dev = fstat(fd.as_raw_fd())?.st_dev;
    walk_dir(&fd, "", dev, excluded, open_files, 0, f)
}

fn walk_dir(dir: &OwnedFd, rel: &str, dev: u64, excluded: &[String], open_files: bool, depth: u32, f: &mut dyn FnMut(Visit<'_>) -> io::Result<()>) -> io::Result<()> {
    if depth > 256 {
        return f(Visit::Skipped(format!("{rel}: nested deeper than 256 levels")));
    }
    for name in read_names(dir.as_raw_fd())? {
        let Ok(n) = name.to_str() else {
            f(Visit::Skipped(format!("{rel}/{}: name is not UTF-8", name.to_string_lossy())))?;
            continue;
        };
        if depth == 0 && excluded.iter().any(|e| e == n) {
            continue;
        }
        let path = if rel.is_empty() { n.to_string() } else { format!("{rel}/{n}") };
        let st = match lstat_at(dir.as_raw_fd(), &name) {
            Ok(Some(st)) => st,
            Ok(None) => continue, // vanished meanwhile
            Err(e) => {
                f(Visit::Skipped(format!("{path}: {e}")))?;
                continue;
            }
        };
        let xattrs = user_xattrs(dir.as_raw_fd(), &name);
        if is_reg(&st) {
            let meta = entry_meta(&path, &st, Kind::File, xattrs);
            if open_files {
                match open_at(dir.as_raw_fd(), &name, libc::O_RDONLY | libc::O_NOFOLLOW, 0) {
                    Ok(fd) => {
                        let mut file = File::from(fd);
                        f(Visit::Entry(&meta, Some(&mut file)))?;
                    }
                    Err(e) => f(Visit::Skipped(format!("{path}: {e}")))?,
                }
            } else {
                f(Visit::Entry(&meta, None))?;
            }
        } else if is_lnk(&st) {
            match readlink_at(dir.as_raw_fd(), &name) {
                Ok(t) if !t.is_empty() => f(Visit::Entry(&entry_meta(&path, &st, Kind::Symlink(t), vec![]), None))?,
                Ok(_) => f(Visit::Skipped(format!("{path}: empty symlink")))?,
                Err(e) => f(Visit::Skipped(format!("{path}: {e}")))?,
            }
        } else if is_dir(&st) {
            if st.st_dev != dev {
                f(Visit::Skipped(format!("{path}: another filesystem is mounted here")))?;
                continue;
            }
            f(Visit::Entry(&entry_meta(&path, &st, Kind::Dir, xattrs), None))?;
            match open_subdir(dir.as_raw_fd(), &name) {
                Ok(sub) => walk_dir(&sub, &path, dev, excluded, open_files, depth + 1, f)?,
                Err(e) => f(Visit::Skipped(format!("{path}: {e}")))?,
            }
        } else {
            f(Visit::Skipped(format!("{path}: special file (device, FIFO or socket) not backed up")))?;
        }
    }
    Ok(())
}

pub fn mkdir_at(dir: RawFd, name: &CStr, mode: u32) -> io::Result<()> {
    // SAFETY: name NUL-terminated.
    if unsafe { libc::mkdirat(dir, name.as_ptr(), mode as libc::mode_t) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

pub fn rename_at(from_dir: RawFd, from: &CStr, to_dir: RawFd, to: &CStr) -> io::Result<()> {
    // SAFETY: names NUL-terminated.
    if unsafe { libc::renameat(from_dir, from.as_ptr(), to_dir, to.as_ptr()) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

pub fn fchown(fd: RawFd, uid: u32, gid: u32) -> io::Result<()> {
    // SAFETY: plain syscall.
    if unsafe { libc::fchown(fd, uid, gid) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

pub fn fchmod(fd: RawFd, mode: u32) -> io::Result<()> {
    // SAFETY: plain syscall.
    if unsafe { libc::fchmod(fd, mode as libc::mode_t) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

fn times(mtime: i64) -> [libc::timespec; 2] {
    // SAFETY: zeroed timespec is valid.
    let mut t: [libc::timespec; 2] = unsafe { std::mem::zeroed() };
    t[0].tv_nsec = libc::UTIME_OMIT;
    t[1].tv_sec = mtime as libc::time_t;
    t
}

pub fn set_mtime_fd(fd: RawFd, mtime: i64) -> io::Result<()> {
    let t = times(mtime);
    // SAFETY: t is two valid timespecs.
    if unsafe { libc::futimens(fd, t.as_ptr()) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

pub fn set_mtime_nofollow(dir: RawFd, name: &CStr, mtime: i64) -> io::Result<()> {
    let t = times(mtime);
    // SAFETY: as above.
    if unsafe { libc::utimensat(dir, name.as_ptr(), t.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

pub fn chown_nofollow(dir: RawFd, name: &CStr, uid: u32, gid: u32) -> io::Result<()> {
    // SAFETY: name NUL-terminated.
    if unsafe { libc::fchownat(dir, name.as_ptr(), uid, gid, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

pub fn symlink_at(target: &str, dir: RawFd, name: &CStr) -> io::Result<()> {
    let t = cstr(target)?;
    // SAFETY: both NUL-terminated.
    if unsafe { libc::symlinkat(t.as_ptr(), dir, name.as_ptr()) } != 0 {
        return Err(last_err());
    }
    Ok(())
}

/// Free bytes for root on the filesystem of `fd`.
pub fn free_bytes(fd: RawFd) -> io::Result<u64> {
    // SAFETY: zeroed statvfs is a valid out-parameter.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: s writable.
    if unsafe { libc::fstatvfs(fd, &mut s) } != 0 {
        return Err(last_err());
    }
    Ok(s.f_bfree as u64 * s.f_frsize as u64)
}

/// Deletes `name` in `dir` and everything below it. Never follows symlinks, never crosses into
/// another filesystem (refuses instead).
pub fn remove_tree(dir: RawFd, name: &CStr) -> io::Result<()> {
    let Some(st) = lstat_at(dir, name)? else { return Ok(()) };
    if is_dir(&st) {
        let sub = open_subdir(dir, name)?;
        let dev = fstat(sub.as_raw_fd())?.st_dev;
        clear_dir(&sub, dev, 0)?;
        // SAFETY: name NUL-terminated.
        if unsafe { libc::unlinkat(dir, name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            return Err(last_err());
        }
    } else {
        // SAFETY: as above.
        if unsafe { libc::unlinkat(dir, name.as_ptr(), 0) } != 0 {
            return Err(last_err());
        }
    }
    Ok(())
}

/// Deletes the contents of an open directory.
pub fn clear_dir(d: &OwnedFd, dev: u64, depth: u32) -> io::Result<()> {
    if depth > 512 {
        return Err(io::Error::other("directory tree too deep"));
    }
    for n in read_names(d.as_raw_fd())? {
        let Some(st) = lstat_at(d.as_raw_fd(), &n)? else { continue };
        if is_dir(&st) {
            if st.st_dev != dev {
                return Err(io::Error::other(format!("{} is a mount point; not removed", n.to_string_lossy())));
            }
            let sub = open_subdir(d.as_raw_fd(), &n)?;
            clear_dir(&sub, dev, depth + 1)?;
            // SAFETY: n NUL-terminated.
            if unsafe { libc::unlinkat(d.as_raw_fd(), n.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
                return Err(last_err());
            }
        } else {
            // SAFETY: as above.
            if unsafe { libc::unlinkat(d.as_raw_fd(), n.as_ptr(), 0) } != 0 {
                return Err(last_err());
            }
        }
    }
    Ok(())
}

pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    // SAFETY: b writable for 8 bytes.
    let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) };
    if n == 8 {
        return u64::from_ne_bytes(b);
    }
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    t ^ (u64::from(std::process::id()) << 32)
}

pub fn c(name: &str) -> io::Result<CString> {
    cstr(name)
}
