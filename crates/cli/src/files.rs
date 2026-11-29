//! `rhizome fs ...` (M4): ls / stat / pull (files.read) and push / mkdir / rm / mv / chmod / chown
//! (files.write, requested explicitly) through the daemon's `fs.*` operations.

use std::fs::{self, OpenOptions};
use std::io::{BufWriter, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1;
use serde_json::{json, Value};

use crate::{connect, Cli, FsCmd};

/// Machine-readable form of one `FileStat` (stable field names for `--json`).
pub fn stat_json(s: &v1::FileStat) -> Value {
    let mut v = json!({
        "path": s.path,
        "name": s.name,
        "type": s.r#type,
        "size": s.size,
        "mode": s.mode_octal,
        "permissions": s.permissions,
        "uid": s.uid,
        "gid": s.gid,
        "owner": s.owner,
        "group": s.group,
        "atime_ms": s.atime_ms,
        "mtime_ms": s.mtime_ms,
        "ctime_ms": s.ctime_ms,
        "inode": s.inode,
        "links": s.links,
        "selinux_context": s.selinux_context,
        "mount_point": s.mount_point,
        "fs_type": s.fs_type,
        "mount_source": s.mount_source,
    });
    let m = v.as_object_mut().expect("object");
    if !s.symlink_target.is_empty() || s.r#type == "symlink" {
        m.insert("symlink_target".into(), json!(s.symlink_target));
    }
    if matches!(s.r#type.as_str(), "char" | "block") {
        m.insert("rdev".into(), json!({"major": s.rdev_major, "minor": s.rdev_minor}));
    }
    if !s.error.is_empty() {
        m.insert("error".into(), json!(s.error));
    }
    v
}

/// Owner/group name, or the number when the device could not resolve it.
fn id_name(name: &str, id: u32) -> String {
    if name.is_empty() {
        id.to_string()
    } else {
        name.to_string()
    }
}

/// `YYYY-MM-DD HH:MM` (UTC) for a millisecond timestamp; negative = before 1970, shown as is.
fn short_time(ms: i64) -> String {
    if ms < 0 {
        return ms.to_string();
    }
    let full = crate::output::ms_to_datetime(ms as u64); // "YYYY-MM-DD HH:MM:SS UTC"
    full.get(..16).unwrap_or(&full).to_string()
}

/// Size column: bytes for most entries, "major, minor" for devices.
fn size_col(s: &v1::FileStat) -> String {
    if matches!(s.r#type.as_str(), "char" | "block") {
        format!("{}, {}", s.rdev_major, s.rdev_minor)
    } else {
        s.size.to_string()
    }
}

/// One `ls -l`-style line (times in UTC).
pub fn ls_line(s: &v1::FileStat) -> String {
    if !s.error.is_empty() {
        return format!("?????????? {:>3} {:<8} {:<8} {:>10} {:<16} {} ({})", "?", "?", "?", "?", "?", s.name, s.error);
    }
    let mut name = s.name.clone();
    if s.r#type == "symlink" {
        name.push_str(" -> ");
        name.push_str(&s.symlink_target);
    }
    format!(
        "{} {:>3} {:<8} {:<8} {:>10} {} {}",
        s.permissions,
        s.links,
        id_name(&s.owner, s.uid),
        id_name(&s.group, s.gid),
        size_col(s),
        short_time(s.mtime_ms),
        name
    )
}

fn print_stat(s: &v1::FileStat) {
    let full = |ms: i64| if ms < 0 { ms.to_string() } else { crate::output::ms_to_datetime(ms as u64) };
    println!("Path:      {}", s.path);
    if s.r#type == "symlink" {
        println!("Target:    {}", s.symlink_target);
    }
    println!("Type:      {}", s.r#type);
    if matches!(s.r#type.as_str(), "char" | "block") {
        println!("Device:    {}, {}", s.rdev_major, s.rdev_minor);
    } else {
        println!("Size:      {} bytes", s.size);
    }
    println!("Mode:      {} ({})", s.mode_octal, s.permissions);
    println!("Owner:     {} ({}) / group {} ({})", id_name(&s.owner, s.uid), s.uid, id_name(&s.group, s.gid), s.gid);
    println!("SELinux:   {}", if s.selinux_context.is_empty() { "-" } else { &s.selinux_context });
    println!("Inode:     {} | {} links", s.inode, s.links);
    println!("Modified:  {}", full(s.mtime_ms));
    println!("Accessed:  {}", full(s.atime_ms));
    println!("Changed:   {}", full(s.ctime_ms));
    if s.mount_point.is_empty() {
        println!("Mount:     (unknown)");
    } else {
        println!("Mount:     {} ({} from {})", s.mount_point, s.fs_type, s.mount_source);
    }
}

/// Where `rhizome fs pull <remote> [<local>]` writes: `local` itself, or the remote file name
/// inside `local` when it is an existing directory (or in the current directory when omitted).
pub fn local_target(remote: &str, local: Option<&Path>) -> Result<PathBuf, ApiError> {
    let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let need_name = || {
        if name.is_empty() || name == "." || name == ".." {
            Err(ApiError::new(ErrorCode::InvalidRequest, "fs.pull", "cannot derive a local file name from the device path; give a local path").target(remote))
        } else {
            Ok(name)
        }
    };
    match local {
        None => Ok(PathBuf::from(need_name()?)),
        Some(p) if p.is_dir() => Ok(p.join(need_name()?)),
        Some(p) => Ok(p.to_path_buf()),
    }
}

/// `<file>.rhizome-part` next to the destination; renamed into place once complete.
fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".rhizome-part");
    PathBuf::from(s)
}

fn host_err(dest: &Path, what: &str, e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, "fs.pull", format!("{what}: {e}")).target(dest.display().to_string()).backend("host")
}

/// The device path `rhizome fs push` writes: `remote`, or `remote` + the local file name when
/// it ends with "/".
pub fn push_target(local: &Path, remote: &str) -> Result<String, ApiError> {
    if !remote.ends_with('/') {
        return Ok(remote.to_string());
    }
    match local.file_name().and_then(|n| n.to_str()) {
        Some(n) if !n.is_empty() => Ok(format!("{remote}{n}")),
        _ => Err(ApiError::new(ErrorCode::InvalidRequest, "fs.push", "cannot derive a device file name from the local path; give the full device path").target(local.display().to_string())),
    }
}

/// Operations that change the device need `--confirm` where the brief says so (fs rm).
fn require_confirm(op: &str, confirm: bool, target: &str) -> Result<(), ApiError> {
    if confirm {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::PermissionDenied, op, "this deletes files on the device; add --confirm to proceed").target(target).capability("files.write"))
    }
}

/// Machine-readable form of an `FsWriteResult`.
fn or_dash(s: &str) -> &str {
    if s.is_empty() {
        "-"
    } else {
        s
    }
}

/// `rhizome fs chown` arguments: the path (the argument starting with `/`; either order) and
/// `user[:group]`. Numbers go into uid/gid, names into user/group for the daemon to resolve.
/// `user:` sets the group to the user too (on Android an AID's or app's group id equals its
/// user id).
pub fn chown_request(a: &str, b: &str) -> Result<v1::FsChownRequest, ApiError> {
    let bad = |why: String| ApiError::new(ErrorCode::InvalidRequest, "fs.chown", why).backend("host");
    let (path, spec) = match (a.starts_with('/'), b.starts_with('/')) {
        (true, false) => (a, b),
        (false, true) => (b, a),
        (true, true) => return Err(bad(format!("both `{a}` and `{b}` look like paths; give one path and an owner like 1000:1000"))),
        (false, false) => return Err(bad(format!("no absolute device path among `{a}` and `{b}`"))),
    };
    let mut req = v1::FsChownRequest { path: path.into(), ..Default::default() };
    let (user, group) = match spec.split_once(':') {
        Some((_, g)) if g.contains(':') => return Err(bad(format!("`{spec}`: at most one `:` (user:group)"))),
        Some((u, "")) => (u, Some(u)),
        Some((u, g)) => (u, Some(g)),
        None => (spec, None),
    };
    let valid = |s: &str| !s.is_empty() && s.len() <= 255 && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'));
    let mut set = |part: &str, group: bool| -> Result<(), ApiError> {
        if !valid(part) {
            return Err(bad(format!("`{part}` is not a user/group id or name")));
        }
        match (part.parse::<u32>(), group) {
            (Ok(u32::MAX), _) => return Err(bad("4294967295 (-1) is not a valid id".into())),
            (Ok(n), false) => (req.uid, req.set_uid) = (n, true),
            (Ok(n), true) => (req.gid, req.set_gid) = (n, true),
            (Err(_), false) => req.user = part.into(),
            (Err(_), true) => req.group = part.into(),
        }
        Ok(())
    };
    if !user.is_empty() {
        set(user, false)?;
    }
    match group {
        Some("") => return Err(bad(format!("`{spec}`: give a user and/or a group"))),
        Some(g) => set(g, true)?,
        None if user.is_empty() => return Err(bad("give a user and/or a group, e.g. 1000:1000".into())),
        None => {}
    }
    Ok(req)
}

pub fn write_json(op: &str, path: &str, r: &v1::FsWriteResult) -> Value {
    let mut v = json!({"operation": op, "path": path, "removed": r.removed, "detail": r.detail});
    if let Some(s) = &r.stat {
        v.as_object_mut().expect("object").insert("stat".into(), stat_json(s));
    }
    v
}

/// Counts bytes read from a local file and shows progress on a TTY.
struct Progress<R> {
    inner: R,
    sent: u64,
    total: u64,
    show: bool,
    last: Instant,
}

impl<R: Read> Read for Progress<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.sent += n as u64;
        if self.show && self.last.elapsed() >= Duration::from_millis(500) {
            self.last = Instant::now();
            eprint!("\r{} / {} bytes ...", self.sent, self.total);
        }
        Ok(n)
    }
}

fn run_write(cli: &Cli, adb: &AdbServer, cmd: &FsCmd, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    // Local checks first, before touching the device.
    let mut upload = None;
    match cmd {
        FsCmd::Push { local, remote, .. } => {
            let target = push_target(local, remote)?;
            let host = |what: &str, e: std::io::Error| ApiError::new(ErrorCode::InvalidRequest, "fs.push", format!("{what}: {e}")).target(local.display().to_string()).backend("host");
            let meta = fs::metadata(local).map_err(|e| host("cannot read local file", e))?;
            if !meta.is_file() {
                return Err(ApiError::new(ErrorCode::InvalidRequest, "fs.push", "not a regular file").target(local.display().to_string()).backend("host"));
            }
            let file = fs::File::open(local).map_err(|e| host("cannot open local file", e))?;
            upload = Some((target, file, meta.len()));
        }
        FsCmd::Rm { path, confirm, .. } => require_confirm("fs.remove", *confirm, path)?,
        FsCmd::Chown { path, owner } => {
            chown_request(path, owner)?;
        }
        _ => {}
    }
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    // files.write is dangerous: it is only granted when named explicitly.
    let mut c = connect(cli, adb, &dev.serial, &["files.write"], timeout.max(Duration::from_secs(30)))?;
    let (op, shown, r) = match cmd {
        FsCmd::Push { local, force, mode, parents, .. } => {
            let (target, file, size) = upload.expect("checked above");
            let req = v1::FsPushRequest { path: target.clone(), size, mode: mode.unwrap_or(0), overwrite: *force, make_parents: *parents };
            let show = !cli.json && std::io::stderr().is_terminal();
            let mut src = Progress { inner: std::io::BufReader::with_capacity(1 << 20, file), sent: 0, total: size, show, last: Instant::now() };
            let started = Instant::now();
            let r = c.fs_push(req, &mut src, log);
            if show && src.sent > 0 {
                eprint!("\r\x1b[K");
            }
            let r = r?;
            if !cli.json {
                let secs = started.elapsed().as_secs_f64().max(0.001);
                println!("{} -> {}: {} bytes in {:.1} s ({:.1} MB/s)", local.display(), target, size, secs, size as f64 / 1e6 / secs);
            }
            ("fs.push", target, r)
        }
        FsCmd::Mkdir { path, parents, mode } => {
            let r = c.fs_mkdir(v1::FsMkdirRequest { path: path.clone(), mode: mode.unwrap_or(0), parents: *parents }, log)?;
            if !cli.json {
                println!("{}: directory{}", path, if r.detail == "already exists" { " (already existed)" } else { " created" });
            }
            ("fs.mkdir", path.clone(), r)
        }
        FsCmd::Rm { path, recursive, .. } => {
            let r = c.fs_remove(v1::FsRemoveRequest { path: path.clone(), recursive: *recursive }, log)?;
            if !cli.json {
                println!("removed {} ({} entr{})", path, r.removed, if r.removed == 1 { "y" } else { "ies" });
            }
            ("fs.remove", path.clone(), r)
        }
        FsCmd::Mv { from, to, force } => {
            let r = c.fs_rename(v1::FsRenameRequest { from: from.clone(), to: to.clone(), overwrite: *force }, log)?;
            if !cli.json {
                println!("{from} -> {to}");
            }
            ("fs.rename", to.clone(), r)
        }
        FsCmd::Chmod { mode, path } => {
            let r = c.fs_chmod(v1::FsChmodRequest { path: path.clone(), mode: *mode }, log)?;
            if !cli.json {
                match &r.stat {
                    Some(s) => println!("{}: mode {} ({})", path, s.mode_octal, s.permissions),
                    None => println!("{}: mode {:04o}", path, mode),
                }
            }
            ("fs.chmod", path.clone(), r)
        }
        FsCmd::Chown { path, owner } => {
            let req = chown_request(path, owner)?;
            let path = req.path.clone();
            let r = c.fs_chown(req, log)?;
            if !cli.json {
                match &r.stat {
                    Some(s) => println!("{}: owner {}:{} ({}:{})", path, s.uid, s.gid, or_dash(&s.owner), or_dash(&s.group)),
                    None => println!("{path}: owner changed"),
                }
            }
            ("fs.chown", path, r)
        }
        _ => unreachable!("read commands are handled by run"),
    };
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&write_json(op, &shown, &r)).unwrap());
    } else {
        if let Some(s) = r.stat.as_ref().filter(|_| op != "fs.chmod" && op != "fs.chown") {
            println!("{}", ls_line(s));
        }
        if !r.detail.is_empty() && r.detail != "already exists" {
            println!("({})", r.detail);
        }
    }
    Ok(())
}

pub fn run(cli: &Cli, adb: &AdbServer, cmd: &FsCmd, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    if matches!(cmd, FsCmd::Push { .. } | FsCmd::Mkdir { .. } | FsCmd::Rm { .. } | FsCmd::Mv { .. } | FsCmd::Chmod { .. } | FsCmd::Chown { .. }) {
        return run_write(cli, adb, cmd, timeout, log);
    }
    // Check the local side before touching the device.
    let dest = match cmd {
        FsCmd::Pull { remote, local, force, .. } => {
            let dest = local_target(remote, local.as_deref())?;
            if dest.exists() && !force {
                return Err(ApiError::new(ErrorCode::InvalidRequest, "fs.pull", "local file already exists; add --force to overwrite").target(dest.display().to_string()));
            }
            Some(dest)
        }
        _ => None,
    };
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut c = connect(cli, adb, &dev.serial, &["files.read"], timeout.max(Duration::from_secs(30)))?;

    match cmd {
        FsCmd::Ls { path, all } => {
            let l = c.fs_list(path, *all, log)?;
            if cli.json {
                let v = json!({
                    "path": l.path,
                    "resolved_path": l.resolved_path,
                    "total": l.total,
                    "truncated": l.truncated,
                    "entries": l.entries.iter().map(stat_json).collect::<Vec<_>>(),
                });
                println!("{}", serde_json::to_string_pretty(&v).unwrap());
            } else {
                if !l.resolved_path.is_empty() {
                    println!("{} -> {}", l.path, l.resolved_path);
                }
                for e in &l.entries {
                    println!("{}", ls_line(e));
                }
                if l.truncated {
                    println!("(showing the first {} of {} entries by name)", l.entries.len(), l.total);
                } else {
                    println!("{} entries", l.entries.len());
                }
            }
        }
        FsCmd::Stat { path } => {
            let s = c.fs_stat(path, log)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&stat_json(&s)).unwrap());
            } else {
                print_stat(&s);
            }
        }
        FsCmd::Pull { remote, follow, .. } => {
            let dest = dest.expect("pull has a destination");
            let part = part_path(&dest);
            let file = OpenOptions::new().write(true).create(true).truncate(true).open(&part).map_err(|e| host_err(&part, "cannot create local file", e))?;
            let mut w = BufWriter::with_capacity(1 << 20, file);
            let started = Instant::now();
            let progress = !cli.json && std::io::stderr().is_terminal();
            let mut got = 0u64;
            let mut last = Instant::now();
            let r = c.pull_file(
                remote,
                *follow,
                |chunk| {
                    w.write_all(chunk).map_err(|e| host_err(&part, "write failed", e))?;
                    got += chunk.len() as u64;
                    if progress && last.elapsed() >= Duration::from_millis(500) {
                        last = Instant::now();
                        eprint!("\r{got} bytes ...");
                    }
                    Ok(())
                },
                log,
            );
            if progress && got > 0 {
                eprint!("\r\x1b[K");
            }
            let finish = |info: &v1::FilePullInfo| -> Result<(), ApiError> {
                let file = w.into_inner().map_err(|e| host_err(&part, "write failed", e.error()))?;
                if info.mtime_ms >= 0 {
                    // Best effort: keep the device modification time.
                    let _ = file.set_modified(UNIX_EPOCH + Duration::from_millis(info.mtime_ms as u64));
                }
                file.sync_all().map_err(|e| host_err(&part, "flush failed", e))?;
                drop(file);
                if dest.exists() {
                    fs::remove_file(&dest).map_err(|e| host_err(&dest, "cannot replace existing file", e))?;
                }
                fs::rename(&part, &dest).map_err(|e| host_err(&dest, "cannot move the pulled file into place", e))
            };
            let done = r.and_then(|info| finish(&info).map(|()| info));
            let info = match done {
                Ok(i) => i,
                Err(e) => {
                    let _ = fs::remove_file(&part);
                    return Err(e);
                }
            };
            let secs = started.elapsed().as_secs_f64().max(0.001);
            if cli.json {
                println!(
                    "{}",
                    json!({"device_path": info.path, "requested_path": info.requested_path, "local_path": dest.display().to_string(), "size": info.size, "mode": format!("{:04o}", info.mode), "mtime_ms": info.mtime_ms, "seconds": secs})
                );
            } else {
                let via = if info.path != info.requested_path && !info.requested_path.is_empty() { format!(" (via symlink {})", info.requested_path) } else { String::new() };
                println!("{}{} -> {}: {} bytes in {:.1} s ({:.1} MB/s)", info.path, via, dest.display(), info.size, secs, info.size as f64 / 1e6 / secs);
            }
        }
        _ => unreachable!("write commands are handled by run_write"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chown_specs() {
        let r = chown_request("/x", "1000").unwrap();
        assert_eq!((r.path.as_str(), r.uid, r.set_uid, r.set_gid), ("/x", 1000, true, false));
        let r = chown_request("system:media_rw", "/x").unwrap();
        assert_eq!((r.path.as_str(), r.user.as_str(), r.group.as_str(), r.set_uid, r.set_gid), ("/x", "system", "media_rw", false, false));
        let r = chown_request("/x", ":2000").unwrap();
        assert_eq!((r.set_uid, r.gid, r.set_gid, r.user.as_str()), (false, 2000, true, ""));
        let r = chown_request("/x", "1000:").unwrap();
        assert_eq!((r.uid, r.gid, r.set_uid, r.set_gid), (1000, 1000, true, true));
        let r = chown_request("/x", "com.example.app:").unwrap();
        assert_eq!((r.user.as_str(), r.group.as_str()), ("com.example.app", "com.example.app"));
        let r = chown_request("/x", "u0_a12:everybody").unwrap();
        assert_eq!((r.user.as_str(), r.group.as_str()), ("u0_a12", "everybody"));
        for (a, b) in [("/x", ":"), ("/x", ""), ("/x", "a:b:c"), ("/x", "a b"), ("/x", "/y"), ("x", "1000"), ("/x", "4294967295"), ("/x", "1000:-1x/")] {
            assert!(chown_request(a, b).is_err(), "{a} {b}");
        }
    }

    fn st(t: &str, perms: &str) -> v1::FileStat {
        v1::FileStat {
            path: "/data/x".into(),
            name: "x".into(),
            r#type: t.into(),
            permissions: perms.into(),
            mode_octal: "0644".into(),
            size: 1234,
            links: 1,
            uid: 1000,
            gid: 1000,
            owner: "system".into(),
            group: "system".into(),
            mtime_ms: 1_700_000_000_000,
            ..Default::default()
        }
    }

    #[test]
    fn ls_lines() {
        assert_eq!(ls_line(&st("file", "-rw-r--r--")), "-rw-r--r--   1 system   system         1234 2023-11-14 22:13 x");
        let mut l = st("symlink", "lrwxrwxrwx");
        l.symlink_target = "/storage/emulated/0".into();
        assert!(ls_line(&l).ends_with(" x -> /storage/emulated/0"));
        let mut d = st("block", "brw-------");
        d.rdev_major = 253;
        d.rdev_minor = 5;
        assert!(ls_line(&d).contains("    253, 5 "));
        let mut n = st("file", "-rw-------");
        n.owner.clear();
        n.uid = 10123;
        assert!(ls_line(&n).contains(" 10123    system "));
        let e = v1::FileStat { name: "gone".into(), error: "Permission denied".into(), ..Default::default() };
        assert!(ls_line(&e).starts_with("?????????? ") && ls_line(&e).ends_with("gone (Permission denied)"));
    }

    #[test]
    fn json_shape() {
        let v = stat_json(&st("file", "-rw-r--r--"));
        assert_eq!(v["type"], "file");
        assert_eq!(v["mode"], "0644");
        assert!(v.get("symlink_target").is_none() && v.get("rdev").is_none() && v.get("error").is_none());
        let mut d = st("char", "crw-rw-rw-");
        d.rdev_major = 1;
        d.rdev_minor = 3;
        assert_eq!(stat_json(&d)["rdev"], json!({"major": 1, "minor": 3}));
        assert_eq!(stat_json(&st("symlink", "lrwxrwxrwx"))["symlink_target"], "");
    }

    #[test]
    fn local_targets() {
        assert_eq!(local_target("/data/local/tmp/a.bin", None).unwrap(), PathBuf::from("a.bin"));
        assert_eq!(local_target("/sdcard/x.txt", Some(Path::new("out.txt"))).unwrap(), PathBuf::from("out.txt"));
        let dir = std::env::temp_dir();
        assert_eq!(local_target("/sdcard/x.txt", Some(&dir)).unwrap(), dir.join("x.txt"));
        for bad in ["/", "/data/..", "/data/."] {
            assert_eq!(local_target(bad, None).unwrap_err().code, ErrorCode::InvalidRequest, "{bad}");
        }
        assert_eq!(part_path(Path::new("a.bin")), PathBuf::from("a.bin.rhizome-part"));
    }

    #[test]
    fn push_targets_and_confirm() {
        assert_eq!(push_target(Path::new("dir/a.bin"), "/data/local/tmp/").unwrap(), "/data/local/tmp/a.bin");
        assert_eq!(push_target(Path::new("a.bin"), "/data/local/tmp/b.bin").unwrap(), "/data/local/tmp/b.bin");
        assert_eq!(push_target(Path::new(".."), "/sdcard/").unwrap_err().code, ErrorCode::InvalidRequest);
        let e = require_confirm("fs.remove", false, "/x").unwrap_err();
        assert_eq!((e.code, e.required_capability.as_str()), (ErrorCode::PermissionDenied, "files.write"));
        assert!(require_confirm("fs.remove", true, "/x").is_ok());
        let r = v1::FsWriteResult { stat: None, removed: 3, detail: "removed 3 entries".into() };
        let v = write_json("fs.remove", "/x", &r);
        assert_eq!((v["removed"].as_u64(), v.get("stat").is_none()), (Some(3), true));
        let r = v1::FsWriteResult { stat: Some(st("file", "-rw-r--r--")), removed: 0, detail: String::new() };
        assert_eq!(write_json("fs.push", "/data/x", &r)["stat"]["type"], "file");
    }

    #[test]
    fn times() {
        assert_eq!(short_time(0), "1970-01-01 00:00");
        assert_eq!(short_time(-5), "-5");
    }
}
