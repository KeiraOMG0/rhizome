//! Modules (Phase 3, docs/MODULES.md): LSPosed-style extension APKs.
//!
//! - **Discovery.** The framework helper's internal `modules.scan` operation (never routed for
//!   clients: it is not a registry row) lists every installed package whose manifest
//!   `<application>` has a `rhizome.module` meta-data entry, with its raw `rhizome.module*`
//!   values, version, current signing certificate and base.apk ([`Scanner`]). [`validate`]
//!   turns each candidate into a [`v1::ModuleInfo`]; bad declarations become `invalid` with a
//!   `problem`.
//! - **State.** `<state>/modules.json` (0600, atomic, like grants.json; a corrupt file is moved
//!   aside and every module starts disabled: fail closed) holds, per package: enabled, the
//!   pinned certificate, the chosen capabilities, root_enabled and the root worker's class,
//!   operations and base.apk as of enabling. `modules.list` merges discovery with it.
//! - **Normal modules.** Enabling stores the record and writes the app's grant through the
//!   grant store with exactly the chosen capabilities (a subset of those requested; never
//!   `grants.manage`; dangerous ones only when named). Disabling removes the record and the
//!   grant.
//! - **Root modules.** Enabling needs `allow_root`. The worker (`app_process` with
//!   `CLASSPATH=<base.apk>`) is registered in the generic supervisor (`workers.rs`) as
//!   `module:<package>`; operations `mod.<package>.<op>` reach it through
//!   [`Modules::call`]. Calling needs the per-module capability `mod.<package>` (host/root
//!   when they ask for it; apps only when the user granted it; the module's own app gets it
//!   when enabled with root). Enabled root workers are re-registered at daemon start.
//! - **Signer change.** Current certificate != pinned -> `signer_changed`: the grant store
//!   already ignores grants whose certificate differs, the module's `mod.<package>`
//!   capability disappears and its worker is unregistered, until the user enables it again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rhizome_core::capability::{is_package_name, Capability, CapabilitySet};
use rhizome_core::registry::{is_module_op_name, module_op};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request, response};
use serde::{Deserialize, Serialize};

use crate::apps::{find_apk, AppIdentity, Resolver};
use crate::grants::{write_atomic, Grants};
use crate::workers::{Worker, WorkerSpec, Workers};
use crate::{info, warn};

/// Module API version this daemon understands (`rhizome.module` meta-data value).
pub const API_VERSION: u32 = 1;
pub const KEY_API: &str = "rhizome.module";
pub const KEY_NAME: &str = "rhizome.module.name";
pub const KEY_DESCRIPTION: &str = "rhizome.module.description";
pub const KEY_CAPABILITIES: &str = "rhizome.module.capabilities";
pub const KEY_WORKER: &str = "rhizome.module.worker";
pub const KEY_OPERATIONS: &str = "rhizome.module.operations";
/// Diagnostics topics the module serves as a source (M5, docs/DIAGNOSTICS.md).
pub const KEY_SOURCES: &str = "rhizome.module.sources";
/// Worker operation prefix for module sources: `source.<topic>`.
pub const SOURCE_OP_PREFIX: &str = "source.";
/// Internal helper operation (daemon -> framework helper only).
pub const SCAN_OP: &str = "modules.scan";

const APP_PROCESS: &str = "/system/bin/app_process";
const WORKER_IDLE: Duration = Duration::from_secs(120);
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);
const WORKER_LOG_MAX: u64 = 256 * 1024;
const BACKEND: &str = "modules";

pub const STATE_DISABLED: &str = "disabled";
pub const STATE_ENABLED: &str = "enabled";
pub const STATE_SIGNER_CHANGED: &str = "signer_changed";
pub const STATE_INVALID: &str = "invalid";

/// Lists the installed module candidates (the framework helper's `modules.scan`).
pub type Scanner = Box<dyn Fn() -> Result<Vec<v1::ModuleCandidate>, ApiError> + Send + Sync>;

// ---------------------------------------------------------------- store

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleRecord {
    pub package: String,
    pub enabled: bool,
    /// Signing certificate pinned when the user enabled the module.
    pub cert_sha256: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub root_enabled: bool,
    #[serde(default)]
    pub worker_class: String,
    #[serde(default)]
    pub operations: Vec<String>,
    #[serde(default)]
    pub apk_path: String,
    #[serde(default)]
    pub enabled_at_ms: u64,
    /// Diagnostics topics declared in rhizome.module.sources as of enabling.
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    modules: Vec<ModuleRecord>,
}

/// `<state>/modules.json`. `path: None` keeps the records in memory only.
pub struct Store {
    path: Option<PathBuf>,
    records: Vec<ModuleRecord>,
}

impl Store {
    pub fn load(path: Option<PathBuf>) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut records = Vec::new();
        if let Some(p) = &path {
            match fs::read(p) {
                Ok(bytes) => match serde_json::from_slice::<StoreFile>(&bytes) {
                    Ok(f) => records = f.modules,
                    Err(e) => {
                        let aside = p.with_extension("json.corrupt");
                        let _ = fs::rename(p, &aside);
                        warnings.push(format!("{} is corrupt ({e}); moved to {}; every module starts disabled", p.display(), aside.display()));
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => warnings.push(format!("cannot read {}: {e}; every module starts disabled", p.display())),
            }
        }
        (Self { path, records }, warnings)
    }

    pub fn records(&self) -> &[ModuleRecord] {
        &self.records
    }

    pub fn find(&self, package: &str) -> Option<&ModuleRecord> {
        self.records.iter().find(|r| r.package == package)
    }

    pub fn upsert(&mut self, rec: ModuleRecord) -> std::io::Result<()> {
        self.records.retain(|r| r.package != rec.package);
        self.records.push(rec);
        self.records.sort_by(|a, b| a.package.cmp(&b.package));
        self.save()
    }

    pub fn remove(&mut self, package: &str) -> std::io::Result<bool> {
        let before = self.records.len();
        self.records.retain(|r| r.package != package);
        let removed = self.records.len() != before;
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        let body = serde_json::to_vec_pretty(&StoreFile { version: 1, modules: self.records.clone() }).map_err(std::io::Error::other)?;
        write_atomic(p, &body)
    }
}

// ---------------------------------------------------------------- validation

/// A validated discovery result.
#[derive(Debug, Clone, PartialEq)]
pub struct Declared {
    /// Discovery fields; `state` is `invalid` (with `problem`) or empty (valid).
    pub info: v1::ModuleInfo,
    pub worker_class: String,
    pub apk_path: String,
}

impl Declared {
    pub fn is_valid(&self) -> bool {
        self.info.state != STATE_INVALID
    }
}

fn split_list(v: Option<&String>) -> Vec<String> {
    v.map(|s| s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect()).unwrap_or_default()
}

fn clip(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

/// A Java binary class name: dot-separated identifiers (`$` allowed for nested classes).
fn is_class_name(s: &str) -> bool {
    s.len() <= 255
        && s.split('.').all(|p| {
            let mut b = p.bytes();
            matches!(b.next(), Some(c) if c.is_ascii_alphabetic() || c == b'_' || c == b'$') && b.all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$')
        })
}

/// Checks one helper candidate. Never fails: problems make the module `invalid`.
pub fn validate(c: &v1::ModuleCandidate) -> Declared {
    let meta = &c.meta_data;
    let mut problems: Vec<String> = Vec::new();
    if !c.problem.is_empty() {
        problems.push(c.problem.clone());
    }
    if !is_package_name(&c.package) {
        problems.push(format!("`{}` is not a valid package name", c.package));
    }
    let api_raw = meta.get(KEY_API).map(|s| s.trim().to_string()).unwrap_or_default();
    let api_version = api_raw.parse::<u32>().unwrap_or(0);
    if api_version != API_VERSION {
        problems.push(format!("unsupported module API version `{api_raw}` in {KEY_API} (this daemon supports {API_VERSION})"));
    }

    let mut requested = Vec::new();
    for name in split_list(meta.get(KEY_CAPABILITIES)) {
        match name.parse::<Capability>() {
            Err(_) => problems.push(format!("unknown capability `{name}` in {KEY_CAPABILITIES}")),
            Ok(Capability::GrantsManage) => problems.push("`grants.manage` cannot be requested by a module".into()),
            Ok(Capability::Module(_)) => problems.push(format!("a module cannot request another module's capability (`{name}`)")),
            Ok(cap) => {
                let s = cap.to_string();
                if !requested.contains(&s) {
                    requested.push(s);
                }
            }
        }
    }

    let worker_class = meta.get(KEY_WORKER).map(|s| s.trim().to_string()).unwrap_or_default();
    let ops = split_list(meta.get(KEY_OPERATIONS));
    let mut operations: Vec<String> = Vec::new();
    for op in &ops {
        if !is_module_op_name(op) {
            problems.push(format!("invalid operation name `{op}` (expected [a-z][a-z0-9_]*)"));
        } else if operations.contains(op) {
            problems.push(format!("operation `{op}` is declared twice"));
        } else {
            operations.push(op.clone());
        }
    }
    let mut sources: Vec<String> = Vec::new();
    for t in split_list(meta.get(KEY_SOURCES)) {
        if crate::diag::Topic::parse(&t).is_none() {
            problems.push(format!("unknown diagnostics topic `{t}` in {KEY_SOURCES}"));
        } else if !sources.contains(&t) {
            sources.push(t);
        }
    }
    if worker_class.is_empty() {
        if !ops.is_empty() {
            problems.push(format!("{KEY_OPERATIONS} is set but {KEY_WORKER} is not"));
        }
        if !sources.is_empty() {
            problems.push(format!("{KEY_SOURCES} is set but {KEY_WORKER} is not"));
        }
    } else {
        if !is_class_name(&worker_class) {
            problems.push(format!("`{worker_class}` is not a valid class name"));
        }
        if ops.is_empty() && sources.is_empty() {
            problems.push(format!("{KEY_WORKER} is set but {KEY_OPERATIONS} lists no operation (and {KEY_SOURCES} no topic)"));
        }
        if c.apk_path.is_empty() {
            problems.push("the module's base.apk path is unknown".into());
        }
    }
    if c.cert_sha256.len() != 64 {
        problems.push("signing certificate unknown (or several signers)".into());
    }

    let name = meta.get(KEY_NAME).map(|s| clip(s, 100)).filter(|s| !s.is_empty()).unwrap_or_else(|| c.package.clone());
    let info = v1::ModuleInfo {
        package: c.package.clone(),
        name,
        description: meta.get(KEY_DESCRIPTION).map(|s| clip(s, 300)).unwrap_or_default(),
        version_name: c.version_name.clone(),
        version_code: c.version_code,
        cert_sha256: c.cert_sha256.clone(),
        requested_capabilities: requested,
        has_root_worker: !worker_class.is_empty(),
        operations,
        state: if problems.is_empty() { String::new() } else { STATE_INVALID.into() },
        problem: problems.join("; "),
        granted_capabilities: vec![],
        root_enabled: false,
        api_version,
        sources,
    };
    Declared { info, worker_class, apk_path: c.apk_path.clone() }
}

/// The user-visible state of a declared module given its stored record.
pub fn merge(d: &Declared, rec: Option<&ModuleRecord>) -> v1::ModuleInfo {
    let mut m = d.info.clone();
    if !d.is_valid() {
        return m;
    }
    match rec.filter(|r| r.enabled) {
        None => m.state = STATE_DISABLED.into(),
        Some(r) if r.cert_sha256 != m.cert_sha256 => {
            m.state = STATE_SIGNER_CHANGED.into();
            m.problem = format!(
                "the signing certificate changed since the module was enabled (pinned {}, installed {}); it stays disabled until you enable it again",
                short(&r.cert_sha256),
                short(&m.cert_sha256)
            );
        }
        Some(r) => {
            m.state = STATE_ENABLED.into();
            m.granted_capabilities = r.capabilities.clone();
            m.root_enabled = r.root_enabled && m.has_root_worker;
        }
    }
    m
}

fn short(cert: &str) -> &str {
    cert.get(..16).unwrap_or(cert)
}

/// Capabilities to grant on enable: `chosen` (each one requested by the module) or, when
/// empty, every requested non-dangerous capability.
pub fn choose_capabilities(op: &str, d: &Declared, chosen: &[String]) -> Result<CapabilitySet, ApiError> {
    let (requested, _) = CapabilitySet::parse_lenient(&d.info.requested_capabilities);
    if chosen.is_empty() {
        return Ok(requested.iter().filter(|c| !c.is_dangerous()).cloned().collect());
    }
    let mut out = CapabilitySet::new();
    for n in chosen {
        let c: Capability = n.parse().map_err(|_| ApiError::new(ErrorCode::InvalidRequest, op, format!("unknown capability `{n}`")).target(&d.info.package))?;
        if !requested.contains(&c) {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("`{c}` is not requested by the module")).target(&d.info.package).capability(c.as_str()));
        }
        out.insert(c);
    }
    Ok(out)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Worker registry name of a root module.
pub fn worker_name(package: &str) -> String {
    format!("module:{package}")
}

/// `CLASSPATH=<base.apk> /system/bin/app_process /system/bin <worker class>`.
pub fn worker_spec(package: &str, worker_class: &str, apk: &Path, log_dir: Option<&Path>) -> WorkerSpec {
    let log = format!("module-{package}.log");
    WorkerSpec {
        name: worker_name(package),
        label: format!("module {package}"),
        program: APP_PROCESS.into(),
        args: vec!["/system/bin".into(), worker_class.into()],
        env: vec![("CLASSPATH".into(), apk.as_os_str().to_owned())],
        log_path: log_dir.map(|d| d.join(&log)),
        log_max: WORKER_LOG_MAX,
        log_hint: format!("logs/{log}"),
        backend: format!("module:{package}"),
        idle_timeout: WORKER_IDLE,
        default_call_timeout: WORKER_TIMEOUT,
    }
}

// ---------------------------------------------------------------- service

struct State {
    store: Store,
    /// Registered root workers: package -> base.apk the worker was registered with.
    routes: HashMap<String, PathBuf>,
    /// Enabled modules whose installed certificate no longer matches the pin.
    signer_changed: HashSet<String>,
}

pub struct ModulesConfig {
    pub store_path: Option<PathBuf>,
    pub scanner: Scanner,
    pub resolver: Resolver,
    pub workers: Arc<Workers>,
    pub log_dir: Option<PathBuf>,
}

pub struct Modules {
    state: Mutex<State>,
    scanner: Scanner,
    resolver: Resolver,
    workers: Arc<Workers>,
    log_dir: Option<PathBuf>,
}

fn store_err(op: &str, e: std::io::Error) -> ApiError {
    ApiError::new(ErrorCode::Internal, op, format!("cannot save the module store: {e}")).backend(BACKEND)
}

impl Modules {
    pub fn new(c: ModulesConfig) -> (Self, Vec<String>) {
        let (store, warnings) = Store::load(c.store_path);
        let m = Self {
            state: Mutex::new(State { store, routes: HashMap::new(), signer_changed: HashSet::new() }),
            scanner: c.scanner,
            resolver: c.resolver,
            workers: c.workers,
            log_dir: c.log_dir,
        };
        (m, warnings)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Current identity and base.apk of an installed user app (no JVM: packages.list + APK).
    fn identify(&self, op: &str, package: &str) -> Result<(AppIdentity, PathBuf), ApiError> {
        let id = self.resolver.by_package(package).map_err(|e| ApiError::new(ErrorCode::NotFound, op, e.to_string()).target(package).backend(BACKEND))?;
        let apk = find_apk(&self.resolver.data_app, package).ok_or_else(|| ApiError::new(ErrorCode::NotFound, op, "base.apk not found").target(package).backend(BACKEND))?;
        Ok((id, apk))
    }

    fn unroute(&self, st: &mut State, package: &str) {
        if st.routes.remove(package).is_some() {
            self.workers.unregister(&worker_name(package));
        }
    }

    fn route(&self, st: &mut State, package: &str, worker_class: &str, apk: &Path) -> Result<(), ApiError> {
        self.unroute(st, package);
        self.workers.register(worker_spec(package, worker_class, apk, self.log_dir.as_deref()))?;
        st.routes.insert(package.to_string(), apk.to_path_buf());
        Ok(())
    }

    fn scan(&self) -> Result<BTreeMap<String, Declared>, ApiError> {
        Ok((self.scanner)()?.iter().map(validate).map(|d| (d.info.package.clone(), d)).collect())
    }

    /// Merges `declared` with the store; notes signer changes and stops their workers.
    fn merged(&self, declared: &BTreeMap<String, Declared>) -> v1::ModuleList {
        let mut st = self.lock();
        let mut modules = Vec::new();
        for d in declared.values() {
            let pkg = &d.info.package;
            let m = merge(d, st.store.find(pkg));
            if m.state == STATE_SIGNER_CHANGED {
                if st.signer_changed.insert(pkg.clone()) {
                    warn!("module {pkg}: {}", m.problem);
                }
                self.unroute(&mut st, pkg);
            } else if m.state == STATE_INVALID {
                self.unroute(&mut st, pkg);
            }
            modules.push(m);
        }
        v1::ModuleList { modules }
    }

    /// Re-registers the workers of root modules enabled before the daemon (re)started, if
    /// the installed app still has the pinned certificate and the same base.apk. Others are
    /// refreshed on their first call (or marked signer_changed).
    pub fn restore(&self) -> Vec<String> {
        let mut notes = Vec::new();
        let mut st = self.lock();
        let records: Vec<ModuleRecord> = st.store.records().iter().filter(|r| r.enabled && r.root_enabled).cloned().collect();
        for r in records {
            match self.identify("modules.restore", &r.package) {
                Ok((id, _)) if id.cert_sha256 != r.cert_sha256 => {
                    st.signer_changed.insert(r.package.clone());
                    notes.push(format!("module {}: signing certificate changed; not starting its root worker", r.package));
                }
                Ok((_, apk)) if apk.to_string_lossy() == r.apk_path.as_str() && !r.worker_class.is_empty() => match self.route(&mut st, &r.package, &r.worker_class, &apk) {
                    Ok(()) => notes.push(format!("module {}: root worker registered", r.package)),
                    Err(e) => notes.push(format!("module {}: cannot register its worker: {}", r.package, e.reason)),
                },
                Ok(_) => notes.push(format!("module {}: updated since it was enabled; worker refreshed on first call", r.package)),
                Err(e) => notes.push(format!("module {}: {}", r.package, e.reason)),
            }
        }
        notes
    }

    /// `mod.<package>` for every module enabled with root and not signer_changed.
    pub fn dynamic_capabilities(&self) -> CapabilitySet {
        let st = self.lock();
        st.store
            .records()
            .iter()
            .filter(|r| r.enabled && r.root_enabled && !st.signer_changed.contains(&r.package))
            .map(|r| Capability::module(&r.package))
            .collect()
    }

    /// modules.list / modules.enable / modules.disable.
    pub fn handle(&self, op: &str, body: Option<&request::Body>, grants: &Grants) -> Result<v1::ModuleList, ApiError> {
        match (op, body) {
            ("modules.list", None | Some(request::Body::ModulesList(_))) => Ok(self.merged(&self.scan()?)),
            ("modules.enable", Some(request::Body::ModuleSetEnabled(r))) => self.enable(op, r, grants),
            ("modules.disable", Some(request::Body::ModuleSetEnabled(r))) => self.disable(op, &r.package, grants),
            _ => Err(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation")),
        }
    }

    fn enable(&self, op: &str, r: &v1::ModuleSetEnabledRequest, grants: &Grants) -> Result<v1::ModuleList, ApiError> {
        let pkg = r.package.as_str();
        let declared = self.scan()?;
        let Some(d) = declared.get(pkg) else {
            return Err(ApiError::new(ErrorCode::NotFound, op, "no installed module with this package (it must declare the rhizome.module meta-data)").target(pkg).backend(BACKEND));
        };
        if !d.is_valid() {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("the module's declaration is invalid: {}", d.info.problem)).target(pkg).backend(BACKEND));
        }
        let mut caps = choose_capabilities(op, d, &r.capabilities)?;
        let root = d.info.has_root_worker;
        if root && !r.allow_root {
            return Err(ApiError::new(
                ErrorCode::PermissionDenied,
                op,
                "this module ships a root worker: its code runs as root with full control of the device. Enable it with allow_root (CLI: --allow-root) only if you trust its author",
            )
            .target(pkg)
            .backend(BACKEND));
        }
        let (who, apk) = self.identify(op, pkg)?;
        if who.cert_sha256 != d.info.cert_sha256 {
            return Err(ApiError::new(ErrorCode::Internal, op, "PackageManager and the APK report different signing certificates; refusing to pin either").target(pkg).backend(BACKEND));
        }
        if root {
            // The module's own app may call its own worker.
            caps.insert(Capability::module(pkg));
        }
        grants.set_exact(op, &who, &caps)?;
        let rec = ModuleRecord {
            package: pkg.to_string(),
            enabled: true,
            cert_sha256: who.cert_sha256.clone(),
            capabilities: caps.to_strings(),
            root_enabled: root,
            worker_class: d.worker_class.clone(),
            operations: d.info.operations.clone(),
            apk_path: apk.to_string_lossy().into_owned(),
            enabled_at_ms: now_ms(),
            sources: d.info.sources.clone(),
        };
        {
            let mut st = self.lock();
            st.store.upsert(rec).map_err(|e| store_err(op, e))?;
            st.signer_changed.remove(pkg);
            if root {
                self.route(&mut st, pkg, &d.worker_class, &apk)?;
            } else {
                self.unroute(&mut st, pkg);
            }
        }
        info!("module {pkg} enabled (caps {:?}, root {root})", caps.to_strings());
        Ok(self.merged(&declared))
    }

    fn disable(&self, op: &str, pkg: &str, grants: &Grants) -> Result<v1::ModuleList, ApiError> {
        let had_record = {
            let mut st = self.lock();
            let had = st.store.remove(pkg).map_err(|e| store_err(op, e))?;
            st.signer_changed.remove(pkg);
            self.unroute(&mut st, pkg);
            had
        };
        // Only a module's own grant: modules.disable is not a back door to grants.revoke.
        if had_record {
            grants.remove(op, pkg)?;
            info!("module {pkg} disabled");
        }
        // The module is off even if listing fails now (e.g. the helper is unavailable).
        Ok(self.scan().map(|d| self.merged(&d)).unwrap_or_default())
    }

    /// Packages of the enabled modules (rescue.status).
    pub fn enabled_packages(&self) -> Vec<String> {
        self.lock().store.records().iter().filter(|r| r.enabled).map(|r| r.package.clone()).collect()
    }

    /// rescue.disable_modules scope `rhizome`: [`Modules::disable`] for every enabled module,
    /// returning the removed records verbatim (for rescue.restore) and what happened to each.
    pub fn rescue_disable_all(&self, op: &str, grants: &Grants) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>) {
        let records: Vec<ModuleRecord> = self.lock().store.records().to_vec();
        let mut saved = Vec::new();
        let mut actions = Vec::new();
        for r in records {
            let removed = {
                let mut st = self.lock();
                let res = st.store.remove(&r.package);
                st.signer_changed.remove(&r.package);
                self.unroute(&mut st, &r.package);
                res
            };
            match removed.map_err(|e| store_err(op, e)).and_then(|_| grants.remove(op, &r.package)) {
                Ok(_) => {
                    info!("rescue: module {} disabled", r.package);
                    actions.push(crate::rescue::action(&r.package, "disabled", if r.root_enabled { "grant revoked, root worker stopped" } else { "grant revoked" }));
                    saved.push(serde_json::to_value(&r).expect("plain record"));
                }
                Err(e) => actions.push(crate::rescue::action(&r.package, "failed", e.reason)),
            }
        }
        (saved, actions)
    }

    /// rescue.restore: puts recorded modules back exactly as they were (record, grant, root
    /// worker), if the installed app still has the pinned certificate. Failures are returned.
    pub fn rescue_reenable(&self, op: &str, recs: Vec<serde_json::Value>, grants: &Grants) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>) {
        let mut failed = Vec::new();
        let mut actions = Vec::new();
        for v in recs {
            let r: ModuleRecord = match serde_json::from_value(v.clone()) {
                Ok(r) => r,
                Err(e) => {
                    actions.push(crate::rescue::action("?", "failed", format!("unreadable module record: {e}")));
                    failed.push(v);
                    continue;
                }
            };
            let res = (|| -> Result<&'static str, ApiError> {
                let (who, apk) = self.identify(op, &r.package)?;
                if who.cert_sha256 != r.cert_sha256 {
                    return Err(ApiError::new(ErrorCode::PermissionDenied, op, "its signing certificate changed since the rescue; enable it again by hand (`rhizome modules enable`)").target(&r.package).backend(BACKEND));
                }
                let (caps, _unknown) = CapabilitySet::parse_lenient(&r.capabilities);
                grants.set_exact(op, &who, &caps)?;
                let mut st = self.lock();
                st.store.upsert(r.clone()).map_err(|e| store_err(op, e))?;
                st.signer_changed.remove(&r.package);
                if r.root_enabled && !r.worker_class.is_empty() {
                    self.route(&mut st, &r.package, &r.worker_class, &apk)?;
                    Ok("enabled again with its grant and root worker")
                } else {
                    Ok("enabled again with its grant")
                }
            })();
            match res {
                Ok(d) => {
                    info!("rescue: module {} restored", r.package);
                    actions.push(crate::rescue::action(&r.package, "enabled", d));
                }
                Err(e) => {
                    actions.push(crate::rescue::action(&r.package, "failed", e.reason));
                    failed.push(v);
                }
            }
        }
        (failed, actions)
    }

    /// Serves `mod.<package>.<op>` (the session already checked `mod.<package>`): verifies
    /// the module is enabled with root and still signed by the pinned certificate, refreshes
    /// its worker after an app update, then forwards the request with `operation` = `<op>`.
    pub fn call(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        let name = req.operation.as_str();
        let Some((pkg, op)) = module_op(name) else {
            return Err(ApiError::new(ErrorCode::UnsupportedOperation, name, "not a module operation"));
        };
        let worker = self.worker_for(name, pkg, Want::Op(op))?;
        let mut fwd = req.clone();
        fwd.operation = op.to_string();
        match worker.call(&fwd, worker.spec().default_call_timeout) {
            Ok(r @ response::Result::ModuleResult(_)) => Ok(r),
            Ok(_) => Err(ApiError::new(ErrorCode::Internal, name, "the module's worker answered with a result other than ModuleResult").target(pkg).backend(BACKEND)),
            Err(mut e) => {
                e.operation = name.to_string();
                Err(e)
            }
        }
    }

    /// Serves a module source (M5): forwards `source.<topic>` with `payload` (a serialized
    /// DiagRequest) to the module's root worker and returns its ModuleResult payload. Same
    /// checks as [`Modules::call`]; the topic must be declared in rhizome.module.sources.
    pub fn source_call(&self, pkg: &str, topic: &str, payload: Vec<u8>) -> Result<Vec<u8>, ApiError> {
        let op = format!("{SOURCE_OP_PREFIX}{topic}");
        let name = format!("diag.{topic}");
        let worker = self.worker_for(&name, pkg, Want::Source(topic))?;
        let req = v1::Request {
            request_id: rhizome_core::request_id::new_request_id(),
            operation: op,
            device: String::new(),
            body: Some(request::Body::ModuleCall(v1::ModuleCall { payload })),
        };
        match worker.call(&req, worker.spec().default_call_timeout) {
            Ok(response::Result::ModuleResult(r)) => Ok(r.payload),
            Ok(_) => Err(ApiError::new(ErrorCode::Internal, &name, "the module's worker answered with a result other than ModuleResult").target(pkg).backend(BACKEND)),
            Err(mut e) => {
                e.operation = name;
                Err(e)
            }
        }
    }

    /// Enabled root modules (pinned signer intact) with the topics they serve as sources.
    pub fn declared_sources(&self) -> Vec<(String, Vec<String>)> {
        let st = self.lock();
        st.store
            .records()
            .iter()
            .filter(|r| r.enabled && r.root_enabled && !r.sources.is_empty() && !st.signer_changed.contains(&r.package))
            .map(|r| (r.package.clone(), r.sources.clone()))
            .collect()
    }

    fn worker_for(&self, name: &str, pkg: &str, want: Want<'_>) -> Result<Arc<Worker>, ApiError> {
        let mut st = self.lock();
        let Some(rec) = st.store.find(pkg).filter(|r| r.enabled && r.root_enabled).cloned() else {
            return Err(ApiError::new(ErrorCode::PermissionDenied, name, "the module is not enabled with root").target(pkg).backend(BACKEND));
        };
        let (id, apk) = self.identify(name, pkg)?;
        if id.cert_sha256 != rec.cert_sha256 {
            st.signer_changed.insert(pkg.to_string());
            self.unroute(&mut st, pkg);
            warn!("module {pkg}: signing certificate changed; refusing {name}");
            return Err(ApiError::new(ErrorCode::PermissionDenied, name, "the module's signing certificate changed since it was enabled; enable it again to trust the new signer").target(pkg).backend(BACKEND));
        }
        let apk_str = apk.to_string_lossy().into_owned();
        let mut rec = rec;
        if rec.apk_path != apk_str {
            // Updated (same signer): re-read its declaration before running the new code.
            let declared = self.scan()?;
            let d = declared.get(pkg).filter(|d| d.is_valid() && d.info.has_root_worker).ok_or_else(|| {
                ApiError::new(ErrorCode::UnsupportedOperation, name, "after an update the module no longer declares a valid root worker").target(pkg).backend(BACKEND)
            })?;
            rec.worker_class = d.worker_class.clone();
            rec.operations = d.info.operations.clone();
            rec.sources = d.info.sources.clone();
            rec.apk_path = apk_str;
            st.store.upsert(rec.clone()).map_err(|e| store_err(name, e))?;
            self.unroute(&mut st, pkg);
        }
        match want {
            Want::Op(op) if !rec.operations.iter().any(|o| o == op) => {
                return Err(ApiError::new(ErrorCode::UnsupportedOperation, name, format!("the module does not declare the operation `{op}`")).target(pkg).backend(BACKEND));
            }
            Want::Source(t) if !rec.sources.iter().any(|s| s == t) => {
                return Err(ApiError::new(ErrorCode::UnsupportedOperation, name, format!("the module does not declare the diagnostics topic `{t}` ({KEY_SOURCES})")).target(pkg).backend(BACKEND));
            }
            _ => {}
        }
        if st.routes.get(pkg) != Some(&apk) {
            self.route(&mut st, pkg, &rec.worker_class, &apk)?;
        }
        self.workers.get(&worker_name(pkg)).ok_or_else(|| ApiError::new(ErrorCode::Internal, name, "module worker vanished").backend(BACKEND))
    }
}

/// What a worker lookup is for: a module operation or a diagnostics source topic.
#[derive(Clone, Copy)]
enum Want<'a> {
    Op(&'a str),
    Source(&'a str),
}

/// Root modules as diagnostics sources (`module:<package>`).
impl crate::diag::ModuleSources for Modules {
    fn declared(&self) -> Vec<(String, Vec<crate::diag::Topic>)> {
        self.declared_sources().into_iter().map(|(p, t)| (p, t.iter().filter_map(|t| crate::diag::Topic::parse(t)).collect())).collect()
    }
    fn call_source(&self, package: &str, topic: crate::diag::Topic, payload: Vec<u8>) -> Result<Vec<u8>, ApiError> {
        self.source_call(package, topic.name(), payload)
    }
}

/// Lets the daemon share one `Modules` between the backend and the source layer.
impl crate::diag::ModuleSources for Arc<Modules> {
    fn declared(&self) -> Vec<(String, Vec<crate::diag::Topic>)> {
        crate::diag::ModuleSources::declared(self.as_ref())
    }
    fn call_source(&self, package: &str, topic: crate::diag::Topic, payload: Vec<u8>) -> Result<Vec<u8>, ApiError> {
        self.as_ref().call_source(package, topic, payload)
    }
}

/// The Rhizome-module side of `rescue.*` (rescue.rs) over the module and grant stores.
pub struct RescueModules<'a> {
    pub modules: &'a Modules,
    pub grants: &'a Grants,
}

impl crate::rescue::RhizomeModules for RescueModules<'_> {
    fn enabled(&self) -> Vec<String> {
        self.modules.enabled_packages()
    }
    fn disable_all(&self, op: &str) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>) {
        self.modules.rescue_disable_all(op, self.grants)
    }
    fn reenable(&self, op: &str, recs: Vec<serde_json::Value>) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>) {
        self.modules.rescue_reenable(op, recs, self.grants)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grants::{GrantsConfig, Prompter};
    use crate::workers::{ProcessControl, Spawned, Spawner};
    use rhizome_protocol::v1::{frame, Frame};
    use rhizome_protocol::{read_frame, FrameError};
    use std::io::{self, Cursor, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Sender};

    const PKG: &str = "dev.rhizome.example";
    const LIST: &str = "dev.rhizome.example 10500 0 /d default 3003\ncom.plain.mod 10501 0 /d default 3003\n";

    fn cert_hex(c: &[u8]) -> String {
        crate::apksig::hex(&<sha2::Sha256 as sha2::Digest>::digest(c))
    }

    fn meta(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn cand(pkg: &str, cert: &str, pairs: &[(&str, &str)]) -> v1::ModuleCandidate {
        v1::ModuleCandidate {
            package: pkg.into(),
            version_name: "1.0".into(),
            version_code: 1,
            cert_sha256: cert.into(),
            apk_path: format!("/data/app/~~x/{pkg}-y/base.apk"),
            meta_data: meta(pairs),
            problem: String::new(),
        }
    }

    fn root_meta() -> Vec<(&'static str, &'static str)> {
        vec![
            (KEY_API, "1"),
            (KEY_NAME, "Example"),
            (KEY_CAPABILITIES, "device.read, packages.manage"),
            (KEY_WORKER, "dev.rhizome.example.RootWorker"),
            (KEY_OPERATIONS, "hello,echo"),
        ]
    }

    // ---- validation

    #[test]
    fn valid_declarations() {
        let d = validate(&cand(PKG, &cert_hex(b"C"), &root_meta()));
        assert!(d.is_valid(), "{}", d.info.problem);
        assert_eq!(d.info.name, "Example");
        assert_eq!(d.info.api_version, 1);
        assert_eq!(d.info.requested_capabilities, vec!["device.read", "packages.manage"]);
        assert!(d.info.has_root_worker);
        assert_eq!(d.info.operations, vec!["hello", "echo"]);
        assert_eq!(d.worker_class, "dev.rhizome.example.RootWorker");

        let n = validate(&cand("com.plain.mod", &cert_hex(b"C"), &[(KEY_API, "1")]));
        assert!(n.is_valid());
        assert_eq!(n.info.name, "com.plain.mod", "name defaults to the package");
        assert!(!n.info.has_root_worker);
        assert!(n.info.requested_capabilities.is_empty());
    }

    #[test]
    fn invalid_declarations() {
        let c = cert_hex(b"C");
        let bad = |pairs: &[(&str, &str)], want: &str| {
            let d = validate(&cand(PKG, &c, pairs));
            assert_eq!(d.info.state, STATE_INVALID, "{pairs:?}");
            assert!(d.info.problem.contains(want), "{pairs:?}: {}", d.info.problem);
        };
        bad(&[(KEY_API, "2")], "unsupported module API version `2`");
        bad(&[(KEY_API, "one")], "unsupported module API version");
        bad(&[(KEY_API, "1"), (KEY_CAPABILITIES, "device.read,teleport")], "unknown capability `teleport`");
        bad(&[(KEY_API, "1"), (KEY_CAPABILITIES, "grants.manage")], "`grants.manage` cannot be requested");
        bad(&[(KEY_API, "1"), (KEY_CAPABILITIES, "mod.com.other.x")], "another module's capability");
        bad(&[(KEY_API, "1"), (KEY_WORKER, "a.B")], "lists no operation");
        bad(&[(KEY_API, "1"), (KEY_OPERATIONS, "hello")], "but rhizome.module.worker is not");
        bad(&[(KEY_API, "1"), (KEY_WORKER, "a.B"), (KEY_OPERATIONS, "Hello")], "invalid operation name `Hello`");
        bad(&[(KEY_API, "1"), (KEY_WORKER, "a.B"), (KEY_OPERATIONS, "x,x")], "declared twice");
        bad(&[(KEY_API, "1"), (KEY_WORKER, "9a.B c"), (KEY_OPERATIONS, "x")], "not a valid class name");
        let d = validate(&cand(PKG, "", &[(KEY_API, "1")]));
        assert!(d.info.problem.contains("signing certificate unknown"));
        let mut x = cand(PKG, &c, &[(KEY_API, "1")]);
        x.problem = "helper: cannot read signing info".into();
        assert!(validate(&x).info.problem.contains("helper: cannot read"));
        // invalid stays invalid whatever the store says
        let d = validate(&cand(PKG, &c, &[(KEY_API, "7")]));
        let rec = ModuleRecord { package: PKG.into(), enabled: true, cert_sha256: c.clone(), capabilities: vec![], root_enabled: false, worker_class: String::new(), operations: vec![], apk_path: String::new(), enabled_at_ms: 0, sources: vec![] };
        assert_eq!(merge(&d, Some(&rec)).state, STATE_INVALID);
    }

    #[test]
    fn capability_choice() {
        let d = validate(&cand(PKG, &cert_hex(b"C"), &root_meta()));
        assert_eq!(choose_capabilities("m", &d, &[]).unwrap().to_strings(), vec!["device.read"], "default = requested non-dangerous");
        assert_eq!(choose_capabilities("m", &d, &["packages.manage".into()]).unwrap().to_strings(), vec!["packages.manage"]);
        let e = choose_capabilities("m", &d, &["process.read".into()]).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidRequest);
        assert!(e.reason.contains("not requested"));
        assert_eq!(choose_capabilities("m", &d, &["grants.manage".into()]).unwrap_err().code, ErrorCode::InvalidRequest);
    }

    // ---- store

    #[test]
    fn store_roundtrip_and_corrupt_file_fails_closed() {
        let dir = std::env::temp_dir().join(format!("rz-modstore-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("modules.json");
        let (mut s, w) = Store::load(Some(p.clone()));
        assert!(w.is_empty() && s.records().is_empty());
        let rec = ModuleRecord { package: PKG.into(), enabled: true, cert_sha256: "ab".into(), capabilities: vec!["device.read".into()], root_enabled: true, worker_class: "a.B".into(), operations: vec!["hello".into()], apk_path: "/x/base.apk".into(), enabled_at_ms: 5, sources: vec!["battery".into()] };
        s.upsert(rec.clone()).unwrap();
        let (s2, _) = Store::load(Some(p.clone()));
        assert_eq!(s2.find(PKG), Some(&rec));
        assert!(!p.with_extension("json.tmp").exists());
        let (mut s3, _) = Store::load(Some(p.clone()));
        assert!(s3.remove(PKG).unwrap());
        assert!(!s3.remove(PKG).unwrap());
        assert!(Store::load(Some(p.clone())).0.records().is_empty());

        fs::write(&p, b"{ broken").unwrap();
        let (s4, w) = Store::load(Some(p.clone()));
        assert!(s4.records().is_empty());
        assert_eq!(w.len(), 1);
        assert!(p.with_extension("json.corrupt").exists());
        assert!(!p.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    // ---- service with a fake device

    /// A fake worker: answers `hello` with "hi:<payload>", anything else with an error frame.
    struct EchoSpawner {
        spawns: AtomicUsize,
        last_spec: Mutex<Option<WorkerSpec>>,
        seen_ops: Arc<Mutex<Vec<String>>>,
    }
    struct EchoInput {
        buf: Vec<u8>,
        tx: Sender<Result<Frame, FrameError>>,
        seen: Arc<Mutex<Vec<String>>>,
    }
    impl Write for EchoInput {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.buf.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            let mut c = Cursor::new(&self.buf[..]);
            while let Ok(Frame { kind: Some(frame::Kind::Request(r)) }) = read_frame(&mut c) {
                self.seen.lock().unwrap().push(r.operation.clone());
                let result = match (&r.operation[..], &r.body) {
                    ("hello", Some(request::Body::ModuleCall(m))) => response::Result::ModuleResult(v1::ModuleResult { payload: [b"hi:".as_slice(), &m.payload].concat() }),
                    ("echo", _) => response::Result::DeviceInfo(v1::DeviceInfo::default()),
                    ("source.battery", Some(request::Body::ModuleCall(m))) => response::Result::ModuleResult(v1::ModuleResult { payload: m.payload.clone() }),
                    _ => response::Result::Error(ApiError::new(ErrorCode::UnsupportedOperation, &r.operation, "fake").into()),
                };
                let _ = self.tx.send(Ok(Frame { kind: Some(frame::Kind::Response(v1::Response { request_id: r.request_id, result: Some(result) })) }));
            }
            let used = c.position() as usize;
            self.buf.drain(..used);
            Ok(())
        }
    }
    struct NoControl;
    impl ProcessControl for NoControl {
        fn exited(&mut self) -> Option<String> {
            None
        }
        fn kill(&mut self) {}
    }
    impl Spawner for EchoSpawner {
        fn spawn(&self, spec: &WorkerSpec) -> Result<Spawned, ApiError> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            *self.last_spec.lock().unwrap() = Some(spec.clone());
            let (tx, rx) = mpsc::channel();
            Ok(Spawned { pid: 1, input: Box::new(EchoInput { buf: vec![], tx, seen: self.seen_ops.clone() }), frames: rx, control: Box::new(NoControl) })
        }
    }

    struct Dev {
        root: PathBuf,
        candidates: Arc<Mutex<Vec<v1::ModuleCandidate>>>,
        spawner: Arc<EchoSpawner>,
        workers: Arc<Workers>,
    }
    impl Drop for Dev {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    impl Dev {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("rz-modules-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("packages.list"), LIST).unwrap();
            let spawner = Arc::new(EchoSpawner { spawns: AtomicUsize::new(0), last_spec: Mutex::new(None), seen_ops: Arc::default() });
            let workers = Workers::new(spawner.clone());
            let d = Self { root, candidates: Arc::default(), spawner, workers };
            d.install(PKG, "a", b"MODCERT", root_meta());
            d.install("com.plain.mod", "a", b"PLAIN", vec![(KEY_API, "1"), (KEY_CAPABILITIES, "device.read,process.read")]);
            d
        }
        /// Installs (or updates) a package: writes its APK and its helper candidate.
        fn install(&self, pkg: &str, dir: &str, cert: &[u8], pairs: Vec<(&str, &str)>) {
            let _ = fs::remove_dir_all(self.root.join("app"));
            let d = self.root.join(format!("app/~~{dir}/{pkg}-y"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("base.apk"), crate::apksig::tests::fake_apk(0x7109_871a, cert, b"")).unwrap();
            // keep the other package's APK around too
            let mut c = self.candidates.lock().unwrap();
            for other in c.iter().filter(|o| o.package != pkg) {
                let od = self.root.join(format!("app/~~o/{}-y", other.package));
                fs::create_dir_all(&od).unwrap();
                let oc = if other.package == PKG { b"MODCERT".as_slice() } else { b"PLAIN" };
                fs::write(od.join("base.apk"), crate::apksig::tests::fake_apk(0x7109_871a, oc, b"")).unwrap();
            }
            c.retain(|o| o.package != pkg);
            let mut cd = cand(pkg, &cert_hex(cert), &pairs);
            cd.apk_path = d.join("base.apk").to_string_lossy().into_owned();
            c.push(cd);
        }
        fn resolver(&self) -> Resolver {
            Resolver { packages_list: self.root.join("packages.list"), data_app: self.root.join("app") }
        }
        fn modules(&self) -> Modules {
            let cands = self.candidates.clone();
            Modules::new(ModulesConfig {
                store_path: Some(self.root.join("modules.json")),
                scanner: Box::new(move || Ok(cands.lock().unwrap().clone())),
                resolver: self.resolver(),
                workers: self.workers.clone(),
                log_dir: Some(self.root.join("logs")),
            })
            .0
        }
        fn grants(&self) -> Grants {
            let no: Prompter = Box::new(|_| false);
            Grants::new(GrantsConfig {
                store_path: Some(self.root.join("grants.json")),
                resolver: self.resolver(),
                manager_cert: None,
                prompter: no,
                prompt_timeout: Duration::from_millis(10),
                max_waiting: 1,
                detected: ["device.read", "process.read"].iter().map(|s| s.parse().unwrap()).collect(),
                backend: "t".into(),
            })
            .0
        }
    }

    fn set(pkg: &str, caps: &[&str], allow_root: bool) -> request::Body {
        request::Body::ModuleSetEnabled(v1::ModuleSetEnabledRequest { package: pkg.into(), enabled: true, capabilities: caps.iter().map(|s| s.to_string()).collect(), allow_root })
    }

    fn state<'a>(l: &'a v1::ModuleList, pkg: &str) -> &'a v1::ModuleInfo {
        l.modules.iter().find(|m| m.package == pkg).unwrap()
    }

    fn mod_req(op: &str, payload: &[u8]) -> v1::Request {
        v1::Request { request_id: "r1".into(), operation: op.into(), device: String::new(), body: Some(request::Body::ModuleCall(v1::ModuleCall { payload: payload.to_vec() })) }
    }

    #[test]
    fn source_declarations() {
        let c = cert_hex(b"C");
        let mut pairs = root_meta();
        pairs.push((KEY_SOURCES, "battery, thermal,battery"));
        let d = validate(&cand(PKG, &c, &pairs));
        assert!(d.is_valid(), "{}", d.info.problem);
        assert_eq!(d.info.sources, vec!["battery", "thermal"]);
        // A worker serving only sources is fine.
        let d = validate(&cand(PKG, &c, &[(KEY_API, "1"), (KEY_WORKER, "a.B"), (KEY_SOURCES, "network")]));
        assert!(d.is_valid(), "{}", d.info.problem);
        assert!(d.info.operations.is_empty());
        let bad = |pairs: &[(&str, &str)], want: &str| {
            let d = validate(&cand(PKG, &c, pairs));
            assert_eq!(d.info.state, STATE_INVALID, "{pairs:?}");
            assert!(d.info.problem.contains(want), "{pairs:?}: {}", d.info.problem);
        };
        bad(&[(KEY_API, "1"), (KEY_WORKER, "a.B"), (KEY_SOURCES, "battery,weather")], "unknown diagnostics topic `weather`");
        bad(&[(KEY_API, "1"), (KEY_SOURCES, "battery")], "rhizome.module.sources is set but rhizome.module.worker is not");
        bad(&[(KEY_API, "1"), (KEY_WORKER, "a.B"), (KEY_SOURCES, "sources")], "unknown diagnostics topic `sources`");
    }

    #[test]
    fn enabled_root_module_serves_its_declared_topics() {
        use crate::diag::ModuleSources;
        let dev = Dev::new("source");
        let mut pairs = root_meta();
        pairs.push((KEY_SOURCES, "battery"));
        dev.install(PKG, "a", b"MODCERT", pairs);
        let (m, g) = (dev.modules(), dev.grants());
        assert!(m.declared_sources().is_empty(), "disabled modules are no source");
        assert_eq!(m.source_call(PKG, "battery", vec![1]).unwrap_err().code, ErrorCode::PermissionDenied);
        let l = m.handle("modules.enable", Some(&set(PKG, &[], true)), &g).unwrap();
        assert_eq!(state(&l, PKG).sources, vec!["battery"]);
        assert_eq!(m.declared_sources(), vec![(PKG.to_string(), vec!["battery".to_string()])]);
        assert_eq!(ModuleSources::declared(&m), vec![(PKG.to_string(), vec![crate::diag::Topic::Battery])]);
        assert_eq!(m.source_call(PKG, "battery", vec![7, 8, 9]).unwrap(), vec![7, 8, 9]);
        assert!(dev.spawner.seen_ops.lock().unwrap().contains(&"source.battery".to_string()));
        let e = m.source_call(PKG, "thermal", vec![]).unwrap_err();
        assert_eq!((e.code, e.operation.as_str()), (ErrorCode::UnsupportedOperation, "diag.thermal"));
        // persisted with the record
        assert_eq!(dev.modules().declared_sources().len(), 1);
        m.handle("modules.disable", Some(&set(PKG, &[], false)), &g).unwrap();
        assert!(m.declared_sources().is_empty());
    }

    #[test]
    fn discovered_modules_start_disabled() {
        let dev = Dev::new("list");
        let m = dev.modules();
        let l = m.handle("modules.list", None, &dev.grants()).unwrap();
        assert_eq!(l.modules.len(), 2);
        assert!(l.modules.iter().all(|x| x.state == STATE_DISABLED));
        assert!(m.dynamic_capabilities().is_empty());
    }

    #[test]
    fn normal_module_enable_and_disable_drive_the_grant_store() {
        let dev = Dev::new("normal");
        let (m, g) = (dev.modules(), dev.grants());
        let l = m.handle("modules.enable", Some(&set("com.plain.mod", &["process.read"], false)), &g).unwrap();
        let info = state(&l, "com.plain.mod");
        assert_eq!(info.state, STATE_ENABLED);
        assert_eq!(info.granted_capabilities, vec!["process.read"]);
        let grant = g.find("com.plain.mod").unwrap();
        assert_eq!(grant.capabilities, vec!["process.read"]);
        assert_eq!(grant.cert_sha256, cert_hex(b"PLAIN"));
        assert!(g.app_access(10501, &CapabilitySet::new(), "").is_ok());
        // not requested -> refused
        let e = m.handle("modules.enable", Some(&set("com.plain.mod", &["packages.manage"], false)), &g).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidRequest);
        // persisted
        assert_eq!(state(&dev.modules().handle("modules.list", None, &g).unwrap(), "com.plain.mod").state, STATE_ENABLED);
        let l = m.handle("modules.disable", Some(&set("com.plain.mod", &[], false)), &g).unwrap();
        assert_eq!(state(&l, "com.plain.mod").state, STATE_DISABLED);
        assert!(g.find("com.plain.mod").is_none());
        assert!(g.app_access(10501, &CapabilitySet::new(), "").is_err());
        // unknown package
        assert_eq!(m.handle("modules.enable", Some(&set("com.none.x", &[], false)), &g).unwrap_err().code, ErrorCode::NotFound);
        // disabling a package that was never enabled as a module leaves its ordinary grant alone
        let who = AppIdentity { package: "com.plain.mod".into(), uid: 10501, cert_sha256: cert_hex(b"PLAIN") };
        g.set_exact("grants.set", &who, &["device.read".parse::<Capability>().unwrap()].into_iter().collect()).unwrap();
        m.handle("modules.disable", Some(&set("com.plain.mod", &[], false)), &g).unwrap();
        assert!(g.find("com.plain.mod").is_some());
    }

    #[test]
    fn root_module_requires_allow_root_and_routes_ops() {
        let dev = Dev::new("root");
        let (m, g) = (dev.modules(), dev.grants());
        let e = m.handle("modules.enable", Some(&set(PKG, &[], false)), &g).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(e.reason.contains("runs as root"), "{}", e.reason);
        assert!(g.find(PKG).is_none(), "nothing stored on refusal");

        let l = m.handle("modules.enable", Some(&set(PKG, &[], true)), &g).unwrap();
        let info = state(&l, PKG);
        assert_eq!(info.state, STATE_ENABLED);
        assert!(info.root_enabled);
        assert_eq!(info.granted_capabilities, vec!["device.read", "mod.dev.rhizome.example"]);
        assert_eq!(m.dynamic_capabilities().to_strings(), vec!["mod.dev.rhizome.example"]);

        match m.call(&mod_req("mod.dev.rhizome.example.hello", b"x")).unwrap() {
            response::Result::ModuleResult(r) => assert_eq!(r.payload, b"hi:x"),
            other => panic!("{other:?}"),
        }
        assert_eq!(*dev.spawner.seen_ops.lock().unwrap(), vec!["hello"], "forwarded with the bare op name");
        let spec = dev.spawner.last_spec.lock().unwrap().clone().unwrap();
        assert_eq!(spec.program, PathBuf::from("/system/bin/app_process"));
        assert_eq!(spec.args, vec![std::ffi::OsString::from("/system/bin"), "dev.rhizome.example.RootWorker".into()]);
        assert_eq!(spec.env[0].0, "CLASSPATH");
        assert!(spec.env[0].1.to_string_lossy().ends_with("base.apk"));
        assert_eq!(spec.log_path, Some(dev.root.join("logs").join("module-dev.rhizome.example.log")));
        // undeclared op / wrong result type
        assert_eq!(m.call(&mod_req("mod.dev.rhizome.example.nope", b"")).unwrap_err().code, ErrorCode::UnsupportedOperation);
        assert_eq!(m.call(&mod_req("mod.dev.rhizome.example.echo", b"")).unwrap_err().code, ErrorCode::Internal);

        // daemon restart: the worker is registered again from the store, no scan needed
        drop(m);
        dev.workers.unregister(&worker_name(PKG));
        dev.candidates.lock().unwrap().clear();
        let m2 = dev.modules();
        let notes = m2.restore();
        assert!(notes.iter().any(|n| n.contains("root worker registered")), "{notes:?}");
        assert!(dev.workers.get(&worker_name(PKG)).is_some());
        assert!(m2.call(&mod_req("mod.dev.rhizome.example.hello", b"")).is_ok());

        // disable: unrouted, grant revoked, capability gone
        m2.handle("modules.disable", Some(&set(PKG, &[], false)), &g).unwrap();
        assert!(dev.workers.get(&worker_name(PKG)).is_none());
        assert!(m2.dynamic_capabilities().is_empty());
        assert!(g.find(PKG).is_none());
        assert_eq!(m2.call(&mod_req("mod.dev.rhizome.example.hello", b"")).unwrap_err().code, ErrorCode::PermissionDenied);
    }

    #[test]
    fn signer_change_disables_until_re_enabled() {
        let dev = Dev::new("signer");
        let (m, g) = (dev.modules(), dev.grants());
        m.handle("modules.enable", Some(&set(PKG, &[], true)), &g).unwrap();
        assert!(g.app_access(10500, &CapabilitySet::new(), "").is_ok());
        // reinstalled by someone else
        dev.install(PKG, "b", b"EVIL", root_meta());
        let e = m.call(&mod_req("mod.dev.rhizome.example.hello", b"")).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(e.reason.contains("signing certificate changed"));
        assert!(dev.workers.get(&worker_name(PKG)).is_none(), "worker stopped");
        assert!(m.dynamic_capabilities().is_empty());
        assert!(g.app_access(10500, &CapabilitySet::new(), "").is_err(), "grant not honoured");
        let l = m.handle("modules.list", None, &g).unwrap();
        assert_eq!(state(&l, PKG).state, STATE_SIGNER_CHANGED);
        assert!(state(&l, PKG).problem.contains("pinned"));
        // restart also notices it
        let notes = dev.modules().restore();
        assert!(notes.iter().any(|n| n.contains("certificate changed")), "{notes:?}");
        // the user re-enables: the new cert is pinned
        let l = m.handle("modules.enable", Some(&set(PKG, &[], true)), &g).unwrap();
        assert_eq!(state(&l, PKG).state, STATE_ENABLED);
        assert_eq!(g.find(PKG).unwrap().cert_sha256, cert_hex(b"EVIL"));
        assert!(m.call(&mod_req("mod.dev.rhizome.example.hello", b"")).is_ok());
    }

    #[test]
    fn update_with_same_signer_refreshes_the_worker() {
        let dev = Dev::new("update");
        let (m, g) = (dev.modules(), dev.grants());
        m.handle("modules.enable", Some(&set(PKG, &[], true)), &g).unwrap();
        m.call(&mod_req("mod.dev.rhizome.example.hello", b"")).unwrap();
        let mut pairs = root_meta();
        pairs.retain(|(k, _)| *k != KEY_OPERATIONS);
        pairs.push((KEY_OPERATIONS, "hello,status"));
        dev.install(PKG, "new", b"MODCERT", pairs);
        m.call(&mod_req("mod.dev.rhizome.example.hello", b"")).unwrap();
        let spec = dev.spawner.last_spec.lock().unwrap().clone().unwrap();
        assert!(spec.env[0].1.to_string_lossy().contains("~~new"), "re-registered with the new base.apk");
        // the new op is now declared (the fake answers it with an error frame)
        assert_eq!(m.call(&mod_req("mod.dev.rhizome.example.status", b"")).unwrap_err().code, ErrorCode::UnsupportedOperation);
        assert!(dev.spawner.seen_ops.lock().unwrap().contains(&"status".to_string()), "reached the worker");
    }
}

