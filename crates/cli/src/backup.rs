//! `rhizome backup ...` / `rhizome restore ...`: app backup & restore (capability `backup`,
//! docs/BACKUP.md). Archives (`.rzb`) are written on this computer; `backup inspect` works
//! offline, without a device.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand};
use rhizome_core::adb::AdbServer;
use rhizome_core::backup::archive::inspect;
use rhizome_core::backup::client::inspect_result;
use rhizome_core::backup::policy::excluded_reason;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};
use serde_json::{json, Value};

use crate::{connect, Cli};

/// Per-call timeout: a backup or restore of a large app takes minutes.
const BACKUP_TIMEOUT: Duration = Duration::from_secs(900);

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct BackupArgs {
    #[command(subcommand)]
    pub cmd: Option<BackupCmd>,
    /// Packages to back up (one archive each).
    #[arg(required_unless_present = "all_user")]
    pub packages: Vec<String>,
    /// Back up every user-installed app (Rhizome, root managers and the adb bridge are skipped).
    #[arg(long, conflicts_with = "packages")]
    pub all_user: bool,
    /// Output directory (default: the current directory).
    #[arg(short = 'o', long, default_value = ".")]
    pub output: PathBuf,
    /// Do not force-stop the app first (its data may be inconsistent).
    #[arg(long)]
    pub no_stop: bool,
    /// Also back up Android/data/<pkg> on the shared storage.
    #[arg(long)]
    pub external: bool,
    /// Also back up Android/obb/<pkg>.
    #[arg(long)]
    pub obb: bool,
    /// Include cache/ and code_cache/.
    #[arg(long)]
    pub include_cache: bool,
    /// Allow system apps (their data; APKs only when updated under /data/app).
    #[arg(long)]
    pub allow_system: bool,
    /// gzip level 0-9 (default 3).
    #[arg(long, value_parser = clap::value_parser!(u32).range(0..=9))]
    pub level: Option<u32>,
    /// Android user whose app data is backed up (default 0; see `rhizome users`).
    #[arg(long, default_value_t = 0)]
    pub user: u32,
}

#[derive(Subcommand, Debug)]
pub enum BackupCmd {
    /// Show an archive's manifest and verify every checksum (offline, no device needed).
    Inspect {
        file: PathBuf,
        /// List the entries too (up to this many).
        #[arg(long, default_value_t = 0)]
        entries: usize,
    },
}

#[derive(Args, Debug)]
pub struct RestoreArgs {
    /// .rzb archives to restore, one after another.
    #[arg(required = true)]
    pub files: Vec<PathBuf>,
    /// Install the archive's APKs even when the app is installed.
    #[arg(long)]
    pub reinstall: bool,
    /// Restore even when the installed app is signed by another certificate.
    #[arg(long)]
    pub force: bool,
    /// Restore the data only (the app must be installed).
    #[arg(long, conflicts_with = "apk_only")]
    pub data_only: bool,
    /// Install the APKs only.
    #[arg(long)]
    pub apk_only: bool,
    /// Allow installing an older version than the installed one.
    #[arg(long)]
    pub allow_downgrade: bool,
    /// Allow system apps (data only).
    #[arg(long)]
    pub allow_system: bool,
    /// Android user to restore into (default 0). May differ from the user the backup was
    /// made from (the app's data moves to that user; the daemon warns).
    #[arg(long, default_value_t = 0)]
    pub user: u32,
    /// Replaces the app's data on the device: required.
    #[arg(long)]
    pub confirm: bool,
}

fn host_err(op: &str, path: &Path, what: &str, e: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, op, format!("{what}: {e}")).target(path.display().to_string()).backend("host")
}

/// The daemon's suggested name, if it is a plain `.rzb` file name; else one derived locally.
fn safe_name(suggested: &str, pkg: &str) -> String {
    let ok = suggested.ends_with(".rzb")
        && suggested.len() <= 200
        && !suggested.starts_with('.')
        && suggested.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if ok {
        suggested.to_string()
    } else {
        format!("{pkg}.rzb")
    }
}

/// A file name not taken yet in `dir` (`name`, `name-1.rzb`, ...).
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let stem = name.trim_end_matches(".rzb");
    (1..).map(|i| dir.join(format!("{stem}-{i}.rzb"))).find(|p| !p.exists()).expect("unbounded")
}

pub fn backup(cli: &Cli, adb: &AdbServer, a: &BackupArgs, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    if let Some(BackupCmd::Inspect { file, entries }) = &a.cmd {
        return inspect_file(cli, file, *entries);
    }
    for p in &a.packages {
        if let Some(why) = excluded_reason(p) {
            return Err(ApiError::new(ErrorCode::PermissionDenied, "backup.create", why).target(p));
        }
    }
    if !a.output.is_dir() {
        return Err(ApiError::new(ErrorCode::NotFound, "backup.create", "output directory does not exist").target(a.output.display().to_string()).backend("host"));
    }
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let caps: &[&str] = if a.all_user { &["backup", "packages.read"] } else { &["backup"] };
    let mut c = connect(cli, adb, &dev.serial, caps, BACKUP_TIMEOUT.max(timeout))?;
    crate::users::require_multi_user(&mut c, "backup.create", a.user, log)?;
    let packages: Vec<String> = if a.all_user {
        match c.call("apps.list", Some(Body::AppsList(v1::AppsListRequest { include_system: false, user: a.user })), log)? {
            response::Result::AppList(l) => l.apps.into_iter().filter(|s| !s.system && excluded_reason(&s.package).is_none()).map(|s| s.package).collect(),
            _ => return Err(ApiError::new(ErrorCode::Transport, "apps.list", "daemon answered with the wrong result type")),
        }
    } else {
        a.packages.clone()
    };
    let mut results = vec![];
    let mut failed = 0;
    for pkg in &packages {
        match backup_one(cli, &mut c, a, pkg, log) {
            Ok(v) => results.push(v),
            Err(e) => {
                failed += 1;
                if !cli.json {
                    eprintln!("{pkg}: {e}");
                }
                results.push(json!({ "package": pkg, "error": serde_json::from_str::<Value>(&e.to_json()).unwrap_or(Value::Null) }));
                if packages.len() == 1 {
                    return Err(e);
                }
            }
        }
    }
    if cli.json {
        println!("{}", json!({ "backups": results }));
    }
    if failed > 0 {
        return Err(ApiError::new(ErrorCode::Internal, "backup.create", format!("{failed} of {} backups failed", packages.len())));
    }
    Ok(())
}

fn backup_one<S: std::io::Read + Write>(cli: &Cli, c: &mut rhizome_core::client::Client<S>, a: &BackupArgs, pkg: &str, log: &dyn OperationLog) -> Result<Value, ApiError> {
    const OP: &str = "backup.create";
    let part = a.output.join(format!(".{pkg}.rzb.rhizome-part"));
    let file = File::create(&part).map_err(|e| host_err(OP, &part, "cannot create", e))?;
    let mut w = BufWriter::new(file);
    let mut got = 0u64;
    let req = v1::BackupCreateRequest {
        package: pkg.into(),
        user: a.user,
        no_stop: a.no_stop,
        include_external: a.external,
        include_obb: a.obb,
        include_cache: a.include_cache,
        allow_system: a.allow_system,
        compression_level: a.level.unwrap_or(3),
    };
    if !cli.json {
        eprint!("{pkg}: backing up ...");
    }
    let r = c.backup_create(
        req,
        |chunk| {
            w.write_all(chunk).map_err(|e| host_err(OP, &part, "write failed", e))?;
            got += chunk.len() as u64;
            Ok(())
        },
        log,
    );
    let finish = |info: &v1::BackupCreateInfo| -> Result<PathBuf, ApiError> {
        let file = w.into_inner().map_err(|e| host_err(OP, &part, "write failed", e.error()))?;
        file.sync_all().map_err(|e| host_err(OP, &part, "flush failed", e))?;
        drop(file);
        let dest = free_path(&a.output, &safe_name(&info.file_name, pkg));
        fs::rename(&part, &dest).map_err(|e| host_err(OP, &dest, "cannot move the archive into place", e))?;
        Ok(dest)
    };
    let (info, dest) = match r.and_then(|i| finish(&i).map(|d| (i, d))) {
        Ok(x) => x,
        Err(e) => {
            if !cli.json {
                eprintln!();
            }
            let _ = fs::remove_file(&part);
            return Err(e);
        }
    };
    if !cli.json {
        eprintln!("\r{pkg}: {} ({} bytes, parts: {}, APKs: {})", dest.display(), got, info.parts.join(","), info.apks.len());
        for w in &info.warnings {
            eprintln!("  warning: {w}");
        }
    }
    Ok(json!({
        "package": pkg,
        "file": dest.display().to_string(),
        "bytes": got,
        "version_code": info.version_code,
        "version_name": info.version_name,
        "parts": info.parts,
        "apks": info.apks,
        "stopped": info.stopped,
        "warnings": info.warnings,
    }))
}

fn inspect_file(cli: &Cli, file: &Path, entries: usize) -> Result<(), ApiError> {
    const OP: &str = "backup.inspect";
    let f = File::open(file).map_err(|e| host_err(OP, file, "cannot open", e))?;
    let rep = inspect(BufReader::new(f), false, entries.min(100_000));
    let r = inspect_result(&rep);
    let manifest: Value = serde_json::from_str(&r.manifest_json).unwrap_or(Value::Null);
    if cli.json {
        let parts: Vec<Value> = r.parts.iter().map(|p| json!({"name": p.name, "entries": p.entries, "bytes": p.bytes, "sha256": p.sha256, "verified": p.verified, "problem": p.problem})).collect();
        let ents: Vec<Value> = r.entries.iter().map(|e| json!({"path": e.path, "type": e.r#type, "size": e.size, "mode": format!("{:o}", e.mode)})).collect();
        println!(
            "{}",
            json!({ "file": file.display().to_string(), "manifest": manifest, "parts": parts, "complete": r.complete, "verified": r.verified, "problems": r.problems, "entries": ents, "entries_truncated": r.entries_truncated })
        );
    } else {
        println!("file:     {}", file.display());
        if rep.manifest.is_some() {
            println!("package:  {} {} ({})", r.package, r.version_name, r.version_code);
            println!("created:  {}", crate::output::ms_to_datetime(r.created_at_ms));
            if let Some(m) = &rep.manifest {
                println!("apks:     {}", m.apks.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "));
                println!("from:     {} (Android {}, SDK {}), {}", m.device_model, m.android_release, m.android_sdk, m.created_by);
                println!("stopped:  {}", m.app_stopped);
            }
        }
        for p in &r.parts {
            println!("part {:<9} {:>8} entries {:>12} bytes  {}", p.name, p.entries, p.bytes, if p.verified { "ok".to_string() } else { format!("FAILED {}", p.problem) });
        }
        for e in &r.entries {
            println!("  {:>7} {:>4o} {:>12} {}", e.r#type, e.mode, e.size, e.path);
        }
        if r.entries_truncated {
            println!("  ...");
        }
        for p in &r.problems {
            println!("problem: {p}");
        }
        println!("verified: {}", if r.verified { "yes, every checksum matches" } else { "NO" });
    }
    if r.verified {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::InvalidRequest, OP, "the archive is incomplete or damaged").target(file.display().to_string()).backend("host"))
    }
}

pub fn restore(cli: &Cli, adb: &AdbServer, a: &RestoreArgs, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    const OP: &str = "backup.restore";
    if !a.confirm {
        return Err(ApiError::new(ErrorCode::PermissionDenied, OP, "this replaces app data on the device; add --confirm to proceed").capability("backup"));
    }
    // Check every archive locally first: a damaged file is refused before anything changes.
    let mut packages = vec![];
    for f in &a.files {
        let file = File::open(f).map_err(|e| host_err(OP, f, "cannot open", e))?;
        let rep = inspect(BufReader::new(file), false, 0);
        if !rep.verified {
            return Err(ApiError::new(ErrorCode::InvalidRequest, OP, format!("archive failed verification: {}", rep.problems.join("; "))).target(f.display().to_string()).backend("host"));
        }
        let pkg = rep.manifest.map(|m| m.package).unwrap_or_default();
        if let Some(why) = excluded_reason(&pkg) {
            return Err(ApiError::new(ErrorCode::PermissionDenied, OP, why).target(&pkg));
        }
        packages.push(pkg);
    }
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;
    let mut c = connect(cli, adb, &dev.serial, &["backup"], BACKUP_TIMEOUT.max(timeout))?;
    crate::users::require_multi_user(&mut c, OP, a.user, log)?;
    let mut results = vec![];
    let mut failed = 0;
    for (f, pkg) in a.files.iter().zip(&packages) {
        let req = v1::BackupRestoreRequest {
            user: a.user,
            reinstall: a.reinstall,
            force: a.force,
            data_only: a.data_only,
            apk_only: a.apk_only,
            allow_downgrade: a.allow_downgrade,
            allow_system: a.allow_system,
            expected_package: pkg.clone(),
        };
        if !cli.json {
            eprint!("{pkg}: restoring {} ...", f.display());
        }
        let res = File::open(f).map_err(|e| host_err(OP, f, "cannot open", e)).and_then(|file| c.backup_restore(req, &mut BufReader::new(file), log));
        match res {
            Ok(r) => {
                if !cli.json {
                    eprintln!(
                        "\r{pkg}: restored{}{} ({} entries, {} bytes; uid {})",
                        if r.installed { " + installed" } else { "" },
                        if r.restored_parts.is_empty() { String::new() } else { format!(" {}", r.restored_parts.join(",")) },
                        r.entries,
                        r.bytes,
                        r.uid
                    );
                    if !r.selinux.is_empty() {
                        eprintln!("  selinux: {}", r.selinux);
                    }
                    for w in &r.warnings {
                        eprintln!("  warning: {w}");
                    }
                }
                results.push(json!({"file": f.display().to_string(), "package": r.package, "installed": r.installed, "install_message": r.install_message, "restored_parts": r.restored_parts, "entries": r.entries, "bytes": r.bytes, "uid": r.uid, "selinux": r.selinux, "warnings": r.warnings}));
            }
            Err(e) => {
                failed += 1;
                if !cli.json {
                    eprintln!("\r{pkg}: {e}");
                }
                results.push(json!({"file": f.display().to_string(), "package": pkg, "error": serde_json::from_str::<Value>(&e.to_json()).unwrap_or(Value::Null)}));
                if a.files.len() == 1 {
                    return Err(e);
                }
            }
        }
    }
    if cli.json {
        println!("{}", json!({ "restores": results }));
    }
    if failed > 0 {
        return Err(ApiError::new(ErrorCode::Internal, OP, format!("{failed} of {} restores failed", a.files.len())));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sanitised() {
        assert_eq!(safe_name("com.a-12-20261202-101010.rzb", "com.a"), "com.a-12-20261202-101010.rzb");
        assert_eq!(safe_name("../evil.rzb", "com.a"), "com.a.rzb");
        assert_eq!(safe_name("a/b.rzb", "com.a"), "com.a.rzb");
        assert_eq!(safe_name("x.exe", "com.a"), "com.a.rzb");
        assert_eq!(safe_name(".hidden.rzb", "com.a"), "com.a.rzb");
    }
}
