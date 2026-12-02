//! Restoring one data part (unix only): extraction into a staging directory inside the app's
//! own directory, then a swap of the top-level entries.
//!
//! Why the staging directory lives *inside* the target (`<target>/.rhizome-restore-<id>`):
//! the target itself (`/data/user/0/<pkg>`, ...) was created by installd / vold with the right
//! owner, mode, SELinux label (incl. the app's MLS categories), quota project id and inode
//! xattrs; it is never replaced, only its contents. Being on the same filesystem, every move is
//! an atomic `rename`. New objects get the app's current uid (and the cache gid under
//! `cache/` / `code_cache/`), sanitised modes, the kept `user.*` xattrs, and the target's SELinux
//! label (then `restorecon -RF` refines it for CE/DE).

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};

use rhizome_core::backup::archive::ArchiveReader;
use rhizome_core::backup::policy::{keep_xattr, owner_for, sanitize_mode};
use rhizome_core::backup::tar::{EntryMeta, Kind};

use super::sys::{self, c, XATTR_SELINUX};

pub const STAGING_PREFIX: &str = ".rhizome-restore-";
pub const OLD_PREFIX: &str = ".rhizome-old-";

fn ours(name: &[u8]) -> bool {
    name.starts_with(STAGING_PREFIX.as_bytes()) || name.starts_with(OLD_PREFIX.as_bytes())
}

pub struct Extractor {
    pub part: String,
    pub target: PathBuf,
    target_fd: OwnedFd,
    id: u64,
    staging_name: CString,
    staging: OwnedFd,
    label: Option<Vec<u8>>,
    uid: u32,
    dir_gid: u32,
    dir_times: Vec<(String, i64)>,
    pub entries: u64,
    pub bytes: u64,
    pub skipped: Vec<String>,
    done: bool,
}

impl Extractor {
    /// Prepares the staging directory in `target` (which must exist). Leftovers of an earlier
    /// interrupted restore are removed first. `dir_gid`: group for external/OBB entries (the
    /// target's own group when `None`).
    pub fn new(part: &str, target: &Path, uid: u32, dir_gid: Option<u32>, id: u64) -> io::Result<Self> {
        let target_fd = sys::open_dir(target)?;
        let st = sys::fstat(target_fd.as_raw_fd())?;
        let label = sys::get_xattr_fd(target_fd.as_raw_fd(), XATTR_SELINUX);
        for n in sys::read_names(target_fd.as_raw_fd())? {
            if ours(n.to_bytes()) {
                sys::remove_tree(target_fd.as_raw_fd(), &n)?;
            }
        }
        let staging_name = c(&format!("{STAGING_PREFIX}{id:016x}"))?;
        sys::mkdir_at(target_fd.as_raw_fd(), &staging_name, 0o700)?;
        let staging = sys::open_subdir(target_fd.as_raw_fd(), &staging_name)?;
        let mut x = Self {
            part: part.into(),
            target: target.into(),
            target_fd,
            id,
            staging_name,
            staging,
            label,
            uid,
            dir_gid: dir_gid.unwrap_or(st.st_gid),
            dir_times: vec![],
            entries: 0,
            bytes: 0,
            skipped: vec![],
            done: false,
        };
        x.label_fd(x.staging.as_raw_fd());
        Ok(x)
    }

    fn label_fd(&self, fd: RawFd) {
        if let Some(l) = &self.label {
            let _ = sys::set_xattr_fd(fd, XATTR_SELINUX, l);
        }
    }

    /// Owner, mode, xattrs and label of a new file or directory.
    fn apply(&self, fd: RawFd, rel: &str, meta: Option<&EntryMeta>, is_dir: bool) -> io::Result<()> {
        let (uid, gid) = owner_for(&self.part, rel, self.uid, self.dir_gid);
        sys::fchown(fd, uid, gid)?;
        let mode = meta.map_or(0o771, |m| m.mode);
        sys::fchmod(fd, sanitize_mode(is_dir, mode))?;
        if let Some(m) = meta {
            for (k, v) in m.xattrs.iter().filter(|(k, _)| keep_xattr(k)) {
                if let Ok(kc) = c(k) {
                    let _ = sys::set_xattr_fd(fd, &kc, v);
                }
            }
        }
        self.label_fd(fd);
        Ok(())
    }

    /// Opens the parent directory of `rel` inside the staging tree, creating missing
    /// directories (never following a symlink).
    fn parent(&mut self, rel: &str) -> io::Result<(OwnedFd, CString)> {
        let comps: Vec<&str> = rel.split('/').collect();
        let (last, dirs) = comps.split_last().expect("non-empty path");
        let mut cur = sys::open_subdir(self.staging.as_raw_fd(), c".")?;
        let mut sofar = String::new();
        for d in dirs {
            if !sofar.is_empty() {
                sofar.push('/');
            }
            sofar.push_str(d);
            let dc = c(d)?;
            let next = match sys::open_subdir(cur.as_raw_fd(), &dc) {
                Ok(f) => f,
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
                    sys::mkdir_at(cur.as_raw_fd(), &dc, 0o700)?;
                    let f = sys::open_subdir(cur.as_raw_fd(), &dc)?;
                    self.apply(f.as_raw_fd(), &sofar, None, true)?;
                    f
                }
                Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTDIR) | Some(libc::ELOOP)) => {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{sofar} is not a directory in the archive (symlink or file)")));
                }
                Err(e) => return Err(e),
            };
            cur = next;
        }
        Ok((cur, c(last)?))
    }

    /// Extracts one entry; file data comes from `ar`. Hard links and special files are skipped
    /// (listed in `skipped`).
    pub fn extract<R: Read>(&mut self, meta: &EntryMeta, ar: &mut ArchiveReader<R>) -> io::Result<()> {
        let rel = meta.path.as_str();
        if ours(rel.as_bytes()) {
            self.skipped.push(format!("{}/{rel}: reserved name", self.part));
            return Ok(());
        }
        match &meta.kind {
            Kind::File => {
                let (dir, name) = self.parent(rel)?;
                let fd = sys::open_at(dir.as_raw_fd(), &name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW, 0o600)
                    .map_err(|e| io::Error::new(e.kind(), format!("{rel}: {e}")))?;
                let mut f = File::from(fd);
                let n = ar.copy_data(&mut f)?;
                self.apply(f.as_raw_fd(), rel, Some(meta), false)?;
                sys::set_mtime_fd(f.as_raw_fd(), meta.mtime)?;
                self.bytes += n;
            }
            Kind::Dir => {
                let (dir, name) = self.parent(rel)?;
                match sys::mkdir_at(dir.as_raw_fd(), &name, 0o700) {
                    Ok(()) => {}
                    Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {
                        // created implicitly for an earlier child; must really be a directory
                        if !sys::lstat_at(dir.as_raw_fd(), &name)?.is_some_and(|st| sys::is_dir(&st)) {
                            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{rel}: appears twice in the archive")));
                        }
                    }
                    Err(e) => return Err(e),
                }
                let fd = sys::open_subdir(dir.as_raw_fd(), &name)?;
                self.apply(fd.as_raw_fd(), rel, Some(meta), true)?;
                self.dir_times.push((rel.to_string(), meta.mtime));
            }
            Kind::Symlink(target) => {
                let (dir, name) = self.parent(rel)?;
                sys::symlink_at(target, dir.as_raw_fd(), &name).map_err(|e| io::Error::new(e.kind(), format!("{rel}: {e}")))?;
                let (uid, gid) = owner_for(&self.part, rel, self.uid, self.dir_gid);
                sys::chown_nofollow(dir.as_raw_fd(), &name, uid, gid)?;
                if let Some(l) = &self.label {
                    let _ = sys::set_xattr_nofollow(dir.as_raw_fd(), &name, XATTR_SELINUX, l);
                }
                let _ = sys::set_mtime_nofollow(dir.as_raw_fd(), &name, meta.mtime);
            }
            Kind::Hardlink(_) | Kind::Other(_) => {
                self.skipped.push(format!("{}/{rel}: {} entries are not restored", self.part, meta.kind.name()));
                return Ok(());
            }
        }
        self.entries += 1;
        Ok(())
    }

    /// Free bytes on the target's filesystem.
    pub fn free_bytes(&self) -> io::Result<u64> {
        sys::free_bytes(self.target_fd.as_raw_fd())
    }

    fn set_dir_times(&mut self) {
        for (rel, mtime) in std::mem::take(&mut self.dir_times) {
            let mut cur = match sys::open_subdir(self.staging.as_raw_fd(), c".") {
                Ok(f) => f,
                Err(_) => return,
            };
            let mut ok = true;
            for comp in rel.split('/') {
                match c(comp).and_then(|n| sys::open_subdir(cur.as_raw_fd(), &n)) {
                    Ok(f) => cur = f,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                let _ = sys::set_mtime_fd(cur.as_raw_fd(), mtime);
            }
        }
    }

    /// Replaces the target's contents with the staged tree. Top-level names in `keep` stay as
    /// they are on the device (what the backup left out, e.g. `cache`, `no_backup`). On failure
    /// every move is undone. Returns warnings (cleanup problems).
    pub fn swap(&mut self, keep: &[String]) -> io::Result<Vec<String>> {
        self.set_dir_times();
        let t = self.target_fd.as_raw_fd();
        let old_name = c(&format!("{OLD_PREFIX}{:016x}", self.id))?;
        sys::mkdir_at(t, &old_name, 0o700)?;
        let old = sys::open_subdir(t, &old_name)?;
        let kept = |n: &CStr| keep.iter().any(|k| k.as_bytes() == n.to_bytes());
        let mut moved_old: Vec<CString> = vec![];
        let mut moved_new: Vec<CString> = vec![];
        let result = (|| -> io::Result<()> {
            for n in sys::read_names(t)? {
                if ours(n.to_bytes()) || kept(&n) {
                    continue;
                }
                sys::rename_at(t, &n, old.as_raw_fd(), &n)?;
                moved_old.push(n);
            }
            for n in sys::read_names(self.staging.as_raw_fd())? {
                if kept(&n) {
                    continue; // never replace what the device keeps
                }
                sys::rename_at(self.staging.as_raw_fd(), &n, t, &n)?;
                moved_new.push(n);
            }
            Ok(())
        })();
        if let Err(e) = result {
            for n in moved_new.iter().rev() {
                let _ = sys::rename_at(t, n, self.staging.as_raw_fd(), n);
            }
            for n in moved_old.iter().rev() {
                let _ = sys::rename_at(old.as_raw_fd(), n, t, n);
            }
            let _ = sys::remove_tree(t, &old_name);
            return Err(e);
        }
        self.done = true;
        let mut warnings = vec![];
        // installd records the inode of cache/ and code_cache/ in xattrs of the package dir
        // (InstalldNativeService write_path_inode); keep them pointing at the dirs now there.
        for (key, dir) in [(c"user.inode_cache", c"cache"), (c"user.inode_code_cache", c"code_cache")] {
            if sys::get_xattr_fd(t, key).is_some_and(|v| v.len() == 8) {
                if let Ok(Some(st)) = sys::lstat_at(t, dir) {
                    let _ = sys::set_xattr_fd(t, key, &(st.st_ino as u64).to_ne_bytes());
                }
            }
        }
        drop(old);
        if let Err(e) = sys::remove_tree(t, &old_name) {
            warnings.push(format!("{}: could not delete the previous data ({}): {e}", self.part, old_name.to_string_lossy()));
        }
        if let Err(e) = sys::remove_tree(t, &self.staging_name) {
            warnings.push(format!("{}: could not delete the staging directory: {e}", self.part));
        }
        Ok(warnings)
    }
}

impl Drop for Extractor {
    fn drop(&mut self) {
        if !self.done {
            // Restore failed or was abandoned: the app's data was never touched.
            let _ = sys::remove_tree(self.target_fd.as_raw_fd(), &self.staging_name);
        }
    }
}

#[cfg(test)]
mod tests {
    //! Run where unix syscalls exist (the lead runs them on the emulator; also Linux hosts).
    //! chown to our own uid/gid works unprivileged, so ownership is checked with those.
    use super::*;
    use rhizome_core::backup::archive::{ArchiveWriter, Item};
    use rhizome_core::backup::manifest::{Manifest, Options, PartInfo, FORMAT, FORMAT_VERSION};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rz-extract-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn manifest() -> Manifest {
        Manifest {
            format: FORMAT.into(),
            format_version: FORMAT_VERSION,
            package: "com.example.app".into(),
            label: String::new(),
            version_code: 1,
            version_name: String::new(),
            signing_cert_sha256: vec![],
            uid: 0,
            user: 0,
            system_app: false,
            target_sdk: 0,
            min_sdk: 0,
            android_sdk: 0,
            android_release: String::new(),
            device_model: String::new(),
            created_at_ms: 0,
            created_by: String::new(),
            compression: "gzip".into(),
            app_stopped: true,
            options: Options::default(),
            apks: vec![],
            parts: vec![PartInfo { name: "external".into(), source: String::new(), excluded: vec![], estimated_bytes: 0, estimated_entries: 0 }],
            warnings: vec![],
        }
    }

    fn archive(entries: &[(EntryMeta, &[u8])]) -> Vec<u8> {
        let mut w = ArchiveWriter::new(Vec::new(), 1, &manifest()).unwrap();
        w.begin_part("external");
        for (m, d) in entries {
            w.append(m, &mut &d[..]).unwrap();
        }
        w.finish().unwrap().0
    }

    fn restore_into(target: &Path, bytes: &[u8], keep: &[String]) -> io::Result<Vec<String>> {
        // SAFETY: getuid/getgid have no preconditions.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let mut x = Extractor::new("external", target, uid, Some(gid), 7)?;
        let mut ar = ArchiveReader::open(bytes)?;
        loop {
            match ar.next_item()? {
                Item::Entry { meta, .. } => x.extract(&meta, &mut ar)?,
                Item::Apk(_) => {}
                Item::End => break,
            }
        }
        assert!(ar.problems().is_empty());
        x.swap(keep)
    }

    #[test]
    fn extract_and_swap_replaces_contents_and_keeps_excluded() {
        let t = tmp("swap");
        std::fs::write(t.join("old.txt"), b"old").unwrap();
        std::fs::create_dir(t.join("cache")).unwrap();
        std::fs::write(t.join("cache/keep"), b"k").unwrap();
        let mut f = EntryMeta::file("files/a.txt", 0o4755, 3);
        f.mtime = 1_000_000;
        let bytes = archive(&[
            (EntryMeta::dir("files", 0o2771), b""),
            (f, b"new"),
            (EntryMeta::file("deep/implicit/b", 0o600, 1), b"b"),
            (EntryMeta::symlink("files/link", "a.txt"), b""),
        ]);
        let w = restore_into(&t, &bytes, &["cache".into()]).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(!t.join("old.txt").exists());
        assert_eq!(std::fs::read(t.join("cache/keep")).unwrap(), b"k");
        assert_eq!(std::fs::read(t.join("files/a.txt")).unwrap(), b"new");
        let md = std::fs::metadata(t.join("files/a.txt")).unwrap();
        assert_eq!(md.permissions().mode() & 0o7777, 0o755, "setuid stripped");
        assert_eq!(md.mtime(), 1_000_000);
        assert_eq!(std::fs::metadata(t.join("files")).unwrap().permissions().mode() & 0o7777, 0o2771);
        assert_eq!(std::fs::read_link(t.join("files/link")).unwrap(), PathBuf::from("a.txt"));
        assert_eq!(std::fs::read(t.join("deep/implicit/b")).unwrap(), b"b");
        // SAFETY: no preconditions.
        assert_eq!(md.uid(), unsafe { libc::getuid() });
        let names: Vec<_> = std::fs::read_dir(&t).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(names.iter().all(|n| !n.starts_with(".rhizome")), "{names:?}");
        let _ = std::fs::remove_dir_all(t);
    }

    #[test]
    fn symlink_in_archive_cannot_redirect_writes() {
        let t = tmp("evil");
        let outside = tmp("evil-outside");
        let bytes = archive(&[(EntryMeta::symlink("esc", outside.to_str().unwrap()), b""), (EntryMeta::file("esc/pwned", 0o644, 1), b"x")]);
        let err = restore_into(&t, &bytes, &[]).unwrap_err();
        assert!(err.to_string().contains("not a directory"), "{err}");
        assert!(!outside.join("pwned").exists());
        // the failed restore left nothing behind
        assert_eq!(std::fs::read_dir(&t).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(t);
        let _ = std::fs::remove_dir_all(outside);
    }

    #[test]
    fn duplicate_file_entry_is_refused_and_nothing_changes() {
        let t = tmp("dup");
        std::fs::write(t.join("orig"), b"o").unwrap();
        let bytes = archive(&[(EntryMeta::file("f", 0o644, 1), b"1"), (EntryMeta::file("f", 0o644, 1), b"2")]);
        assert!(restore_into(&t, &bytes, &[]).is_err());
        assert_eq!(std::fs::read(t.join("orig")).unwrap(), b"o");
        assert_eq!(std::fs::read_dir(&t).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(t);
    }

    #[test]
    fn walk_skips_excluded_and_reports_entries() {
        let t = tmp("walk");
        std::fs::create_dir_all(t.join("files/sub")).unwrap();
        std::fs::write(t.join("files/sub/x"), b"12345").unwrap();
        std::fs::create_dir(t.join("cache")).unwrap();
        std::fs::write(t.join("cache/c"), b"c").unwrap();
        std::os::unix::fs::symlink("/nowhere", t.join("dangling")).unwrap();
        let mut seen = vec![];
        sys::walk(&t, &["cache".into()], true, &mut |v| {
            if let sys::Visit::Entry(m, f) = v {
                let mut s = String::new();
                if let Some(f) = f {
                    f.read_to_string(&mut s).unwrap();
                }
                seen.push((m.path.clone(), m.kind.name(), s));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            seen,
            vec![
                ("dangling".to_string(), "symlink", String::new()),
                ("files".to_string(), "dir", String::new()),
                ("files/sub".to_string(), "dir", String::new()),
                ("files/sub/x".to_string(), "file", "12345".to_string()),
            ]
        );
        let _ = std::fs::remove_dir_all(t);
    }
}
