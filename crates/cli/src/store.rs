//! `rhizome store ...`: find, install and update Rhizome modules from signed repositories
//! (docs/STORE.md). The host fetches over HTTPS and verifies (Ed25519 index signature, APK
//! size / SHA-256 / signing certificate, signer pinning against the installed app); the daemon
//! only sees the usual `apps.install` (packages.manage). Installing never enables a module.

use std::path::PathBuf;
use std::time::Duration;

use clap::Subcommand;
use rhizome_core::adb::AdbServer;
use rhizome_core::connect::select_device;
use rhizome_core::oplog::OperationLog;
use rhizome_core::request_id::new_request_id;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};
use rhizome_store::config::{self, Config, Repo};
use rhizome_store::index::{self, Index, Kind, Module, Version};
use rhizome_store::select::{self, Installed, UpdateCheck};
use rhizome_store::{apk, builder, sig, url, StoreError};
use serde_json::json;

use crate::fetch::Fetcher;
use crate::{connect, Cli};

#[derive(clap::Args)]
pub struct StoreArgs {
    #[command(subcommand)]
    pub cmd: StoreCmd,
}

#[derive(Subcommand)]
pub enum StoreCmd {
    /// List the trusted repositories.
    Repos,
    /// Add a repository: its URL (folder or …/index.json) and its Ed25519 public key (hex).
    /// The index is fetched and verified with the key before anything is saved.
    Add {
        url: String,
        #[arg(long)]
        key: String,
    },
    /// Remove a repository (by URL or name).
    Remove { repo: String },
    /// Search all repositories (package, name, description, author); no query lists everything.
    Search { query: Option<String> },
    /// Details of a module: description, author, kind, signer, versions and changelogs.
    Info {
        package: String,
        /// Only this repository (URL or name).
        #[arg(long)]
        repo: Option<String>,
    },
    /// Download, verify and install a module (newest version that works with the daemon).
    /// It is installed disabled: enable it with `rhizome modules enable`. Needs --confirm.
    Install {
        package: String,
        #[arg(long)]
        repo: Option<String>,
        /// Install this version code instead of the newest.
        #[arg(long)]
        version_code: Option<i64>,
        #[arg(long)]
        confirm: bool,
    },
    /// Installed modules that have a newer version in a repository.
    Updates,
    /// Install updates: the named packages, or --all. Needs --confirm.
    Update {
        packages: Vec<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// Publish a repository: key generation and the index builder.
    Repo {
        #[command(subcommand)]
        cmd: RepoCmd,
    },
}

#[derive(Subcommand)]
pub enum RepoCmd {
    /// Create a new Ed25519 signing key file (refuses to overwrite). Keep it secret and backed up.
    Keygen { path: PathBuf },
    /// Build a publishable folder (index.json, index.json.sig, apks/, public-key.txt) from a
    /// folder of APKs; APKs that are not Rhizome modules are skipped.
    Build {
        /// Folder holding the module APKs (e.g. dist).
        apks: PathBuf,
        /// Secret key file (from `store repo keygen`).
        #[arg(long)]
        key: PathBuf,
        /// Output folder (empty, or a previous build).
        #[arg(long)]
        out: PathBuf,
        /// Metadata file: repository name, maintainer, per-module author/license/source/changelog.
        #[arg(long)]
        meta: Option<PathBuf>,
        /// Create the key file first if it does not exist (e.g. the example repository).
        #[arg(long)]
        new_key: bool,
    },
}

fn se(op: &str, e: StoreError) -> ApiError {
    let code = match &e {
        StoreError::Refused(_) => ErrorCode::PermissionDenied,
        StoreError::Io(_) => ErrorCode::Internal,
        _ => ErrorCode::InvalidRequest,
    };
    ApiError::new(code, op, e.to_string()).backend("store")
}

fn config_path(op: &str) -> Result<PathBuf, ApiError> {
    config::default_path().ok_or_else(|| ApiError::new(ErrorCode::Internal, op, "no config directory (APPDATA / HOME not set)"))
}

/// Fetches and verifies one repository's index (signature first, then parse).
fn fetch_index(f: &Fetcher, op: &str, index_url: &str, key: &str) -> Result<Index, ApiError> {
    let pk = sig::parse_public_key(key).map_err(|e| se(op, e))?;
    let bytes = f.get(op, index_url, index::MAX_INDEX_BYTES)?;
    let sig_url = url::sig_url(index_url);
    let sig_bytes = f.get(op, &sig_url, index::MAX_SIG_BYTES)?;
    let sig_text = String::from_utf8(sig_bytes).map_err(|_| se(op, StoreError::Signature("index.json.sig is not text".into())))?;
    sig::verify(&pk, &bytes, &sig_text).map_err(|e| se(op, e).target(index_url))?;
    index::parse(&bytes).map_err(|e| se(op, e).target(index_url))
}

/// All configured repositories that answer (a failing one is reported, not fatal).
fn load_all(f: &Fetcher, op: &str, only: Option<&str>, json: bool) -> Result<Vec<(Repo, Index)>, ApiError> {
    let cfg = Config::load(&config_path(op)?).map_err(|e| se(op, e))?;
    if cfg.repos.is_empty() {
        return Err(ApiError::new(ErrorCode::NotFound, op, "no repositories; add one with `rhizome store add <url> --key <hex>`"));
    }
    let repos: Vec<Repo> = match only {
        Some(r) => {
            let i = cfg.find(r).ok_or_else(|| ApiError::new(ErrorCode::NotFound, op, format!("no repository `{r}`")))?;
            vec![cfg.repos[i].clone()]
        }
        None => cfg.repos.clone(),
    };
    let mut out = Vec::new();
    let mut last_err = None;
    for r in repos {
        match fetch_index(f, op, &r.url, &r.key) {
            Ok(ix) => out.push((r, ix)),
            Err(e) => {
                if !json {
                    eprintln!("warning: repository {} skipped: {e}", r.url);
                }
                last_err = Some(e);
            }
        }
    }
    match (out.is_empty(), last_err) {
        (true, Some(e)) => Err(e),
        _ => Ok(out),
    }
}

fn find_module<'a>(op: &str, all: &'a [(Repo, Index)], pkg: &str) -> Result<(&'a Repo, &'a Module), ApiError> {
    let hits: Vec<(&Repo, &Module)> = all.iter().filter_map(|(r, ix)| ix.modules.iter().find(|m| m.package == pkg).map(|m| (r, m))).collect();
    match hits.len() {
        0 => Err(ApiError::new(ErrorCode::NotFound, op, format!("{pkg} is in no repository")).target(pkg)),
        1 => Ok(hits[0]),
        _ => Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("{pkg} is in several repositories ({}); choose one with --repo", hits.iter().map(|(r, _)| r.url.as_str()).collect::<Vec<_>>().join(", "))).target(pkg)),
    }
}

fn require_confirm(op: &str, confirm: bool, target: &str) -> Result<(), ApiError> {
    if confirm {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::PermissionDenied, op, "this installs software on the device; add --confirm to proceed").target(target).capability("packages.manage"))
    }
}

const ROOT_WARNING: &str = "This module runs code as root. Its worker can read and change anything on this device.";

pub fn run(cli: &Cli, adb: &AdbServer, args: &StoreArgs, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let f = Fetcher::new();
    match &args.cmd {
        StoreCmd::Repos => {
            let op = "store.repos";
            let cfg = Config::load(&config_path(op)?).map_err(|e| se(op, e))?;
            let rows: Vec<_> = cfg.repos.iter().map(|r| json!({"url": r.url, "name": r.name, "key": r.key, "fingerprint": fp(&r.key)})).collect();
            if cli.json {
                println!("{}", json!({ "repos": rows }));
            } else if cfg.repos.is_empty() {
                println!("No repositories. Add one with `rhizome store add <url> --key <hex>`.");
            } else {
                for r in &cfg.repos {
                    println!("{}\n    {}\n    key fingerprint {}", if r.name.is_empty() { "(unnamed)" } else { &r.name }, r.url, fp(&r.key));
                }
            }
            Ok(())
        }
        StoreCmd::Add { url: u, key } => {
            let op = "store.add";
            let path = config_path(op)?;
            let mut cfg = Config::load(&path).map_err(|e| se(op, e))?;
            let iu = url::index_url(u).map_err(|e| se(op, e))?;
            let key = key.trim().to_ascii_lowercase();
            if let Some(i) = cfg.find(&iu) {
                return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("already added (as {}); remove it first to change the key", cfg.repos[i].url)));
            }
            let ix = fetch_index(&f, op, &iu, &key)?;
            cfg.repos.push(Repo { url: iu.clone(), key: key.clone(), name: ix.name.clone() });
            cfg.save(&path).map_err(|e| se(op, e))?;
            if cli.json {
                println!("{}", json!({"url": iu, "name": ix.name, "maintainer": ix.maintainer, "modules": ix.modules.len(), "fingerprint": fp(&key)}));
            } else {
                println!("Added {} ({} module(s)){}", ix.name, ix.modules.len(), if ix.maintainer.is_empty() { String::new() } else { format!(", maintained by {}", ix.maintainer) });
                println!("    {iu}\n    key fingerprint {}", fp(&key));
                println!("The index verified with this key. Compare the fingerprint with the one the maintainer published.");
            }
            Ok(())
        }
        StoreCmd::Remove { repo } => {
            let op = "store.remove";
            let path = config_path(op)?;
            let mut cfg = Config::load(&path).map_err(|e| se(op, e))?;
            let i = cfg.find(repo).ok_or_else(|| ApiError::new(ErrorCode::NotFound, op, format!("no repository `{repo}`")))?;
            let r = cfg.repos.remove(i);
            cfg.save(&path).map_err(|e| se(op, e))?;
            if cli.json {
                println!("{}", json!({"removed": r.url}));
            } else {
                println!("Removed {} (installed modules stay installed)", r.url);
            }
            Ok(())
        }
        StoreCmd::Search { query } => {
            let all = load_all(&f, "store.search", None, cli.json)?;
            let q = query.as_deref().unwrap_or("").to_lowercase();
            let mut rows = Vec::new();
            for (r, ix) in &all {
                for m in &ix.modules {
                    let hay = format!("{} {} {} {}", m.package, m.name, m.description, m.author).to_lowercase();
                    if q.is_empty() || hay.contains(&q) {
                        rows.push((r, m));
                    }
                }
            }
            if cli.json {
                let v: Vec<_> = rows.iter().map(|(r, m)| {
                    let l = select::latest(m, None);
                    json!({"repo": r.url, "package": m.package, "name": m.name, "description": m.description, "kind": m.kind.as_str(),
                           "latest_version_code": l.map(|v| v.version_code), "latest_version_name": l.map(|v| v.version_name.clone())})
                }).collect();
                println!("{}", json!({ "modules": v }));
            } else if rows.is_empty() {
                println!("Nothing found.");
            } else {
                println!("{:<36} {:<12} {:<6} Name", "Package", "Version", "Kind");
                for (r, m) in rows {
                    let ver = select::latest(m, None).map(|v| v.version_name.clone()).unwrap_or_default();
                    println!("{:<36} {:<12} {:<6} {}", m.package, ver, m.kind.as_str(), m.name);
                    if !m.description.is_empty() {
                        println!("    {}", m.description);
                    }
                    if all.len() > 1 {
                        println!("    from {}", if r.name.is_empty() { &r.url } else { &r.name });
                    }
                }
            }
            Ok(())
        }
        StoreCmd::Info { package, repo } => {
            let op = "store.info";
            let all = load_all(&f, op, repo.as_deref(), cli.json)?;
            let (r, m) = find_module(op, &all, package)?;
            if cli.json {
                println!("{}", json!({"repo": r.url, "module": m}));
                return Ok(());
            }
            println!("{} ({})", m.name, m.package);
            if !m.description.is_empty() {
                println!("{}", m.description);
            }
            println!("Kind:       {}", m.kind.as_str());
            if m.kind == Kind::Root {
                println!("            ⚠ {ROOT_WARNING}");
            }
            for (k, v) in [("Author", &m.author), ("License", &m.license), ("Source", &m.source_url)] {
                if !v.is_empty() {
                    println!("{k:<11} {v}");
                }
            }
            println!("Repository: {}", if r.name.is_empty() { &r.url } else { &r.name });
            println!("Versions:");
            for v in m.versions_desc() {
                println!("  {} ({}){}  {}  signer {}", v.version_name, v.version_code, if v.min_daemon_version.is_empty() { String::new() } else { format!("  needs daemon >= {}", v.min_daemon_version) }, human(v.size), v.cert_sha256);
                for line in v.changelog.lines() {
                    println!("      {line}");
                }
            }
            Ok(())
        }
        StoreCmd::Install { package, repo, version_code, confirm } => {
            let op = "store.install";
            require_confirm(op, *confirm, package)?;
            let all = load_all(&f, op, repo.as_deref(), cli.json)?;
            let (r, m) = find_module(op, &all, package)?;
            install(cli, adb, &f, r, m, *version_code, timeout, log)
        }
        StoreCmd::Updates | StoreCmd::Update { .. } => {
            let op = if matches!(args.cmd, StoreCmd::Updates) { "store.updates" } else { "store.update" };
            if let StoreCmd::Update { packages, all, confirm } = &args.cmd {
                if packages.is_empty() && !all {
                    return Err(ApiError::new(ErrorCode::InvalidRequest, op, "name the packages to update, or --all"));
                }
                require_confirm(op, *confirm, &packages.join(","))?;
            }
            let repos = load_all(&f, op, None, cli.json)?;
            let devices = adb.devices()?;
            let dev = select_device(&devices, cli.device.as_deref())?;
            // modules.list (grants.manage) gives the installed modules with version and signer.
            let mut client = connect(cli, adb, &dev.serial, &["grants.manage"], timeout.max(Duration::from_secs(60)))?;
            let daemon = client.hello().daemon_version.clone();
            let list = match client.call("modules.list", Some(Body::ModulesList(v1::ModulesListRequest {})), log)? {
                response::Result::ModuleList(l) => l,
                _ => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
            };
            drop(client);
            let mut rows = Vec::new(); // (repo, module, check, installed)
            for mi in &list.modules {
                let inst = Installed { version_code: mi.version_code, version_name: mi.version_name.clone(), certs: if mi.cert_sha256.is_empty() { vec![] } else { vec![mi.cert_sha256.clone()] } };
                let mut best: Option<(&Repo, &Module, UpdateCheck)> = None;
                for (r, ix) in &repos {
                    let Some(m) = ix.modules.iter().find(|m| m.package == mi.package) else { continue };
                    let c = select::update_for(m, &inst, Some(&daemon));
                    let better = match (&best, &c) {
                        (None, _) => true,
                        (Some((_, _, UpdateCheck::Available(b))), UpdateCheck::Available(v)) => v.version_code > b.version_code,
                        (Some((_, _, UpdateCheck::Available(_))), _) => false,
                        (Some(_), UpdateCheck::Available(_)) => true,
                        (Some((_, _, UpdateCheck::UpToDate)), UpdateCheck::Blocked(..)) => true,
                        _ => false,
                    };
                    if better {
                        best = Some((r, m, c));
                    }
                }
                if let Some((r, m, c)) = best {
                    rows.push((r, m, c, inst));
                }
            }
            if let StoreCmd::Update { packages, all, .. } = &args.cmd {
                for p in packages {
                    if !rows.iter().any(|(_, m, _, _)| &m.package == p) {
                        return Err(ApiError::new(ErrorCode::NotFound, op, format!("{p} is not an installed module found in a repository")).target(p.clone()));
                    }
                }
                let mut done = 0;
                let mut failed = 0;
                for (r, m, c, _) in &rows {
                    if !*all && !packages.contains(&m.package) {
                        continue;
                    }
                    match c {
                        UpdateCheck::Available(v) => match install(cli, adb, &f, r, m, Some(v.version_code), timeout, log) {
                            Ok(()) => done += 1,
                            Err(e) => {
                                crate::output::print_error(&e, cli.json);
                                failed += 1;
                            }
                        },
                        UpdateCheck::Blocked(v, why) => {
                            if !cli.json {
                                eprintln!("{}: {} ({}) not installed: {why}", m.package, v.version_name, v.version_code);
                            }
                            if !*all {
                                failed += 1;
                            }
                        }
                        UpdateCheck::UpToDate => {
                            if !cli.json && !*all {
                                println!("{} is up to date", m.package);
                            }
                        }
                    }
                }
                if !cli.json {
                    println!("{done} updated, {failed} failed");
                }
                if failed > 0 {
                    return Err(ApiError::new(ErrorCode::Internal, op, format!("{failed} update(s) failed")));
                }
                return Ok(());
            }
            if cli.json {
                let v: Vec<_> = rows.iter().map(|(r, m, c, i)| {
                    let (state, ver, why) = match c {
                        UpdateCheck::UpToDate => ("up_to_date", None, String::new()),
                        UpdateCheck::Available(v) => ("available", Some(*v), String::new()),
                        UpdateCheck::Blocked(v, w) => ("blocked", Some(*v), w.clone()),
                    };
                    json!({"package": m.package, "repo": r.url, "installed_version_code": i.version_code, "installed_version_name": i.version_name,
                           "state": state, "version_code": ver.map(|v| v.version_code), "version_name": ver.map(|v| v.version_name.clone()), "reason": why})
                }).collect();
                println!("{}", json!({ "updates": v }));
                return Ok(());
            }
            let mut any = false;
            for (_, m, c, i) in &rows {
                match c {
                    UpdateCheck::Available(v) => {
                        any = true;
                        println!("{:<36} {} ({}) -> {} ({})", m.package, i.version_name, i.version_code, v.version_name, v.version_code);
                        for line in v.changelog.lines() {
                            println!("    {line}");
                        }
                    }
                    UpdateCheck::Blocked(v, why) => println!("{:<36} {} ({}) -> {} ({}) BLOCKED: {why}", m.package, i.version_name, i.version_code, v.version_name, v.version_code),
                    UpdateCheck::UpToDate => {}
                }
            }
            if !any {
                println!("All {} installed module(s) found in repositories are up to date.", rows.len());
            } else {
                println!("\nInstall with `rhizome store update --all --confirm` (or name packages).");
            }
            Ok(())
        }
        StoreCmd::Repo { cmd: RepoCmd::Keygen { path } } => {
            let op = "store.repo.keygen";
            let k = sig::generate().map_err(|e| se(op, e))?;
            sig::write_key_file(path, &k).map_err(|e| se(op, e))?;
            let pk = sig::public_hex(&k);
            if cli.json {
                println!("{}", json!({"key_file": path.display().to_string(), "public_key": pk, "fingerprint": sig::fingerprint(k.verifying_key().as_bytes())}));
            } else {
                println!("Wrote {} (secret: never commit or share it; back it up).", path.display());
                println!("Public key:  {pk}\nFingerprint: {}", sig::fingerprint(k.verifying_key().as_bytes()));
            }
            Ok(())
        }
        StoreCmd::Repo { cmd: RepoCmd::Build { apks, key, out, meta, new_key } } => {
            let op = "store.repo.build";
            if *new_key && !key.exists() {
                sig::write_key_file(key, &sig::generate().map_err(|e| se(op, e))?).map_err(|e| se(op, e))?;
                if !cli.json {
                    println!("Created signing key {}", key.display());
                }
            }
            let sk = sig::read_key_file(key).map_err(|e| se(op, e))?;
            let meta = match meta {
                Some(p) => builder::RepoMeta::load(p).map_err(|e| se(op, e))?,
                None => builder::RepoMeta::default(),
            };
            let files = builder::collect_apks(apks).map_err(|e| se(op, e))?;
            let rep = builder::build(&files, &meta, out, &sk).map_err(|e| se(op, e))?;
            if cli.json {
                let skipped: Vec<_> = rep.skipped.iter().map(|(p, w)| json!({"file": p.display().to_string(), "reason": w})).collect();
                println!("{}", json!({"out": out.display().to_string(), "index": rep.index, "skipped": skipped, "public_key": rep.public_key, "fingerprint": rep.fingerprint}));
            } else {
                for (p, w) in &rep.skipped {
                    println!("skipped {}: {w}", p.display());
                }
                for m in &rep.index.modules {
                    println!("{} ({}): {}", m.package, m.kind.as_str(), m.versions.iter().map(|v| format!("{} ({})", v.version_name, v.version_code)).collect::<Vec<_>>().join(", "));
                }
                println!("Wrote {} — publish its contents on any HTTPS static host.", out.display());
                println!("Users add it with: rhizome store add <URL of that folder> --key {}", rep.public_key);
                println!("Fingerprint: {}", rep.fingerprint);
            }
            Ok(())
        }
    }
}

fn fp(key: &str) -> String {
    rhizome_store::unhex::<32>(key).map(|k| sig::fingerprint(&k)).unwrap_or_else(|| "(invalid key)".into())
}

fn human(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MiB", b as f64 / (1u64 << 20) as f64)
    } else {
        format!("{:.1} KiB", b as f64 / 1024.0)
    }
}

/// Install one module version: pin check against the device, download, verify, push, install.
#[allow(clippy::too_many_arguments)]
fn install(cli: &Cli, adb: &AdbServer, f: &Fetcher, repo: &Repo, m: &Module, code: Option<i64>, timeout: Duration, log: &dyn OperationLog) -> Result<(), ApiError> {
    let op = "store.install";
    let devices = adb.devices()?;
    let dev = select_device(&devices, cli.device.as_deref())?;

    // 1. Read session: daemon version, installed package (signer, version).
    let mut client = connect(cli, adb, &dev.serial, &["packages.read", "packages.manage"], timeout.max(Duration::from_secs(90)))?;
    if !client.hello().granted_capabilities.iter().any(|c| c == "packages.manage") {
        return Err(ApiError::new(ErrorCode::CapabilityUnavailable, op, "the daemon did not grant packages.manage (see `rhizome capabilities`)").capability("packages.manage"));
    }
    let daemon = client.hello().daemon_version.clone();
    let v: &Version = match code {
        Some(c) => m.versions.iter().find(|v| v.version_code == c).ok_or_else(|| ApiError::new(ErrorCode::NotFound, op, format!("{} has no version code {c}", m.package)))?,
        None => select::latest(m, Some(&daemon)).ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, op, format!("every version of {} needs a newer daemon than {daemon}; update the Rhizome module first", m.package)))?,
    };
    if !select::compatible(v, Some(&daemon)) {
        return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("{} {} needs daemon {} or newer (this one is {daemon})", m.package, v.version_name, v.min_daemon_version)));
    }
    let installed = match client.call("apps.info", Some(Body::AppInfo(v1::AppInfoRequest { package: m.package.clone(), ..Default::default() })), log) {
        Ok(response::Result::AppDetail(d)) => {
            let s = d.summary.unwrap_or_default();
            Some(Installed { version_code: s.version_code, version_name: s.version_name, certs: d.signing_cert_sha256 })
        }
        Ok(_) => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
        Err(e) if e.code == ErrorCode::NotFound => None,
        Err(e) => return Err(e),
    };
    drop(client);
    select::check_install(installed.as_ref(), v).map_err(|e| se(op, e).target(m.package.clone()))?;

    // 2. Download and verify against the signed index.
    let apk_url = url::resolve(&repo.url, &v.apk_url).map_err(|e| se(op, e))?;
    if !cli.json {
        println!("Downloading {} {} ({}) from {apk_url}", m.package, v.version_name, human(v.size));
    }
    let data = f.get_exact(op, &apk_url, v.size, &mut |_| {})?;
    apk::verify_download(&data, m, v).map_err(|e| se(op, e).target(apk_url.clone()))?;

    // 3. Push and install (the same path as `rhizome apps install`; never a downgrade).
    let mut client = connect(cli, adb, &dev.serial, &["packages.manage"], Duration::from_secs(360))?;
    let remote = format!("/data/local/tmp/rhizome-{}.apk", new_request_id());
    adb.push(&dev.serial, &mut std::io::Cursor::new(&data), &remote, 0o644)?;
    let body = Body::AppInstall(v1::AppInstallRequest { path: remote, allow_downgrade: false, delete_after: true, ..Default::default() });
    let r = match client.call("apps.install", Some(body), log)? {
        response::Result::AppOp(r) => r,
        _ => return Err(ApiError::new(ErrorCode::Transport, op, "daemon answered with the wrong result type")),
    };
    if cli.json {
        println!("{}", json!({"package": m.package, "version_code": v.version_code, "version_name": v.version_name, "kind": m.kind.as_str(), "message": r.message, "repo": repo.url}));
    } else {
        println!("Installed {} {} ({}){}", m.package, v.version_name, v.version_code, if r.message.is_empty() { String::new() } else { format!(": {}", r.message) });
        if installed.is_none() {
            if m.kind == Kind::Root {
                println!("⚠ {ROOT_WARNING}");
            }
            println!("It is not enabled. Review it with `rhizome modules`, then `rhizome modules enable {} ... --confirm`.", m.package);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{RepoCmd, StoreCmd};
    use crate::{Cli, Cmd};
    use clap::Parser;

    #[test]
    fn store_commands_parse() {
        let c = Cli::try_parse_from(["rhizome", "store", "add", "https://h/r", "--key", "ab"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Store(a) if matches!(&a.cmd, StoreCmd::Add { key, .. } if key == "ab")));
        assert!(Cli::try_parse_from(["rhizome", "store", "add", "https://h/r"]).is_err());
        let c = Cli::try_parse_from(["rhizome", "store", "install", "a.b", "--version-code", "3", "--confirm", "--json"]).unwrap();
        assert!(c.json && matches!(&c.cmd, Cmd::Store(a) if matches!(&a.cmd, StoreCmd::Install { version_code: Some(3), confirm: true, .. })));
        let c = Cli::try_parse_from(["rhizome", "store", "update", "--all", "--confirm"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Store(a) if matches!(&a.cmd, StoreCmd::Update { all: true, .. })));
        let c = Cli::try_parse_from(["rhizome", "store", "repo", "build", "dist", "--key", "keys/k", "--out", "o", "--new-key"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Store(a) if matches!(&a.cmd, StoreCmd::Repo { cmd: RepoCmd::Build { new_key: true, meta: None, .. } })));
        for s in ["repos", "updates", "search"] {
            assert!(Cli::try_parse_from(["rhizome", "store", s]).is_ok(), "{s}");
        }
    }
}
