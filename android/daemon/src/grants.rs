//! App grants (M1.5): the grant store, pending requests and the prompt broker.
//!
//! An app is identified by package name + signing-certificate SHA-256 (apps.rs). Decisions:
//! - stored grant  -> the app gets the granted capabilities;
//! - stored deny   -> refused at once, never prompts again until revoked;
//! - no decision   -> a pending request is recorded and, if the manager app is installed, the
//!   manager's prompt is launched and the connection waits (up to `prompt_timeout`) for the
//!   answer, like a su prompt. Without the manager the app is refused at once, and the host
//!   can approve it with `rhizome grant <package>`.
//!
//! Abuse limits: one waiting connection per uid and `max_waiting` in total, so prompts cannot
//! use up the daemon's connection slots; a "deny once" suppresses new prompts from that app
//! for `DENY_COOLDOWN`; at most `MAX_PENDING` pending entries, each expiring after
//! `PENDING_TTL`.
//!
//! The store is `<state>/grants.json` (0600, written atomically). A corrupt file is moved
//! aside to `grants.json.corrupt` and the daemon starts with no grants (fail closed).

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rhizome_core::capability::{Capability, CapabilitySet};
use rhizome_core::session::AppAccess;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request};
use serde::{Deserialize, Serialize};

use crate::apps::{AppIdentity, Resolver};

pub const MANAGER_PACKAGE: &str = "dev.rhizome.manager";
const DENY_COOLDOWN: Duration = Duration::from_secs(60);
const PENDING_TTL: Duration = Duration::from_secs(600);
const MAX_PENDING: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantRecord {
    pub package: String,
    pub uid: u32,
    pub cert_sha256: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub decided_at_ms: u64,
    #[serde(default)]
    pub denied: bool,
}

impl GrantRecord {
    fn to_wire(&self) -> v1::Grant {
        v1::Grant {
            package: self.package.clone(),
            uid: self.uid,
            cert_sha256: self.cert_sha256.clone(),
            capabilities: self.capabilities.clone(),
            decided_at_ms: self.decided_at_ms,
            denied: self.denied,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    grants: Vec<GrantRecord>,
}

/// Persistent decisions. `path: None` keeps them in memory only (tests, --stdio without state).
pub struct Store {
    path: Option<PathBuf>,
    records: Vec<GrantRecord>,
}

impl Store {
    pub fn load(path: Option<PathBuf>) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut records = Vec::new();
        if let Some(p) = &path {
            match fs::read(p) {
                Ok(bytes) => match serde_json::from_slice::<StoreFile>(&bytes) {
                    Ok(f) => records = f.grants,
                    Err(e) => {
                        let aside = p.with_extension("json.corrupt");
                        let _ = fs::rename(p, &aside);
                        warnings.push(format!("{} is corrupt ({e}); moved to {}; starting with no grants", p.display(), aside.display()));
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => warnings.push(format!("cannot read {}: {e}; starting with no grants", p.display())),
            }
        }
        (Self { path, records }, warnings)
    }

    pub fn records(&self) -> &[GrantRecord] {
        &self.records
    }

    pub fn find(&self, package: &str) -> Option<&GrantRecord> {
        self.records.iter().find(|r| r.package == package)
    }

    pub fn upsert(&mut self, rec: GrantRecord) -> std::io::Result<()> {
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
        let body = serde_json::to_vec_pretty(&StoreFile { version: 1, grants: self.records.clone() }).map_err(std::io::Error::other)?;
        write_atomic(p, &body)
    }
}

/// tmp file + fsync + rename, mode 0600 on unix. A crash mid-write leaves the old file intact.
pub(crate) fn write_atomic(path: &Path, body: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    {
        let mut o = fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

#[derive(Debug, Clone)]
struct Decision {
    allow: bool,
    caps: CapabilitySet,
}

struct Pending {
    id: String,
    who: AppIdentity,
    requested: CapabilitySet,
    client_name: String,
    requested_at_ms: u64,
    created: Instant,
    waiting: bool,
    decision: Option<Decision>,
}

impl Pending {
    fn to_wire(&self) -> v1::PendingRequest {
        v1::PendingRequest {
            id: self.id.clone(),
            package: self.who.package.clone(),
            uid: self.who.uid,
            cert_sha256: self.who.cert_sha256.clone(),
            requested_capabilities: self.requested.to_strings(),
            requested_at_ms: self.requested_at_ms,
            client_name: self.client_name.clone(),
        }
    }
}

/// What the prompt launcher gets. Returns true if a prompt was shown (so it is worth waiting).
pub struct PromptInfo<'a> {
    pub id: &'a str,
    pub package: &'a str,
    pub uid: u32,
    pub capabilities: &'a [String],
}
pub type Prompter = Box<dyn Fn(&PromptInfo<'_>) -> bool + Send + Sync>;

struct State {
    store: Store,
    pending: Vec<Pending>,
    recent_denies: HashMap<String, Instant>,
    next_id: u64,
}

pub struct Grants {
    state: Mutex<State>,
    cv: Condvar,
    resolver: Resolver,
    /// SHA-256 of the manager app's signing certificate; `None` = no manager accepted.
    manager_cert: Option<String>,
    prompter: Prompter,
    /// `grants.prompt_timeout` in ms and the waiting limit (from `daemon.max_connections`):
    /// read at use time, changed live by [`Grants::set_limits`].
    prompt_timeout_ms: AtomicU64,
    max_waiting: AtomicUsize,
    /// Non-dangerous detected capabilities: what an empty request / empty grant means.
    default_caps: CapabilitySet,
    backend: String,
}

pub struct GrantsConfig {
    pub store_path: Option<PathBuf>,
    pub resolver: Resolver,
    pub manager_cert: Option<String>,
    pub prompter: Prompter,
    pub prompt_timeout: Duration,
    pub max_waiting: usize,
    pub detected: CapabilitySet,
    pub backend: String,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn denied(reason: impl Into<String>, target: impl Into<String>, backend: &str) -> ApiError {
    ApiError::new(ErrorCode::PermissionDenied, "handshake", reason).target(target).backend(backend)
}

impl Grants {
    pub fn new(c: GrantsConfig) -> (Self, Vec<String>) {
        let (store, warnings) = Store::load(c.store_path);
        let default_caps = c.detected.iter().filter(|x| !x.is_dangerous() && x.is_app_grantable()).cloned().collect();
        let g = Self {
            state: Mutex::new(State { store, pending: Vec::new(), recent_denies: HashMap::new(), next_id: 1 }),
            cv: Condvar::new(),
            resolver: c.resolver,
            manager_cert: c.manager_cert.map(|s| s.trim().to_ascii_lowercase()).filter(|s| s.len() == 64),
            prompter: c.prompter,
            prompt_timeout_ms: AtomicU64::new(c.prompt_timeout.as_millis() as u64),
            max_waiting: AtomicUsize::new(c.max_waiting.max(1)),
            default_caps,
            backend: c.backend,
        };
        (g, warnings)
    }

    /// Applies `grants.prompt_timeout` / the waiting limit to the next prompts (settings).
    pub fn set_limits(&self, prompt_timeout: Duration, max_waiting: usize) {
        self.prompt_timeout_ms.store(prompt_timeout.as_millis() as u64, Ordering::SeqCst);
        self.max_waiting.store(max_waiting.max(1), Ordering::SeqCst);
    }

    pub fn limits(&self) -> (Duration, usize) {
        (Duration::from_millis(self.prompt_timeout_ms.load(Ordering::SeqCst)), self.max_waiting.load(Ordering::SeqCst))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock (caught per connection) must not wedge every later
        // connection: the state is still consistent at each await point, so keep using it.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn is_manager(&self, who: &AppIdentity) -> bool {
        who.package == MANAGER_PACKAGE && self.manager_cert.as_deref() == Some(who.cert_sha256.as_str())
    }

    /// Authorizes an app connection; may block while the user is prompted.
    pub fn app_access(&self, uid: u32, requested: &CapabilitySet, client_name: &str) -> Result<AppAccess, ApiError> {
        let target = format!("uid {uid}");
        let who = self.resolver.by_uid(uid).map_err(|e| denied(format!("cannot identify the app: {e}"), &target, &self.backend))?;
        let target = format!("{} (uid {uid})", who.package);

        if self.is_manager(&who) {
            let mut allowed: CapabilitySet = self.default_caps.clone();
            allowed.insert(Capability::GrantsManage);
            return Ok(AppAccess { allowed, class: "manager" });
        }

        let requested: CapabilitySet = requested.iter().filter(|c| c.is_app_grantable()).cloned().collect();
        let asked = if requested.is_empty() { self.default_caps.clone() } else { requested };

        let mut st = self.lock();
        if let Some(rec) = st.store.find(&who.package) {
            if rec.cert_sha256 == who.cert_sha256 {
                if rec.denied {
                    return Err(denied("denied by the user (remembered); revoke the decision to be asked again", &target, &self.backend));
                }
                let (allowed, _) = CapabilitySet::parse_lenient(&rec.capabilities);
                return Ok(AppAccess { allowed, class: "app" });
            }
            crate::warn!("grant for {} has a different signing certificate than the installed app; ignoring it", who.package);
        }
        if let Some(t) = st.recent_denies.get(&who.package) {
            if t.elapsed() < DENY_COOLDOWN {
                return Err(denied("denied by the user a moment ago", &target, &self.backend));
            }
        }

        expire(&mut st);
        let waiting_total = st.pending.iter().filter(|p| p.waiting).count();
        if st.pending.iter().any(|p| p.who.uid == uid && p.waiting) {
            return Err(denied("a request from this app is already waiting for the user", &target, &self.backend));
        }
        if waiting_total >= self.max_waiting.load(Ordering::SeqCst) {
            return Err(denied("too many apps are waiting for approval; try again later", &target, &self.backend));
        }

        // Reuse an un-answered pending entry for this app, else create one.
        let id = match st.pending.iter().position(|p| p.who.uid == uid && p.decision.is_none()) {
            Some(i) => {
                st.pending[i].requested = st.pending[i].requested.union(&asked);
                st.pending[i].id.clone()
            }
            None => {
                let id = format!("{:08x}{:04x}", now_ms() as u32, st.next_id & 0xffff);
                st.next_id += 1;
                if st.pending.len() >= MAX_PENDING {
                    st.pending.remove(0);
                }
                st.pending.push(Pending {
                    id: id.clone(),
                    who: who.clone(),
                    requested: asked.clone(),
                    client_name: client_name.chars().take(64).collect(),
                    requested_at_ms: now_ms(),
                    created: Instant::now(),
                    waiting: false,
                    decision: None,
                });
                id
            }
        };
        let caps = asked.to_strings();
        drop(st);

        let prompted = (self.prompter)(&PromptInfo { id: &id, package: &who.package, uid, capabilities: &caps });
        if !prompted {
            return Err(denied(
                format!("waiting for approval: approve with `rhizome grant {}` or install the manager app", who.package),
                &target,
                &self.backend,
            ));
        }

        let mut st = self.lock();
        set_waiting(&mut st, &id, true);
        let deadline = Instant::now() + self.limits().0;
        let decision = loop {
            match st.pending.iter().find(|p| p.id == id) {
                None => break None, // expired or evicted
                Some(p) if p.decision.is_some() => break p.decision.clone(),
                Some(_) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break None;
            }
            st = self.cv.wait_timeout(st, left).unwrap_or_else(|p| p.into_inner()).0;
        };
        set_waiting(&mut st, &id, false);
        match decision {
            Some(d) => {
                st.pending.retain(|p| p.id != id);
                if d.allow {
                    Ok(AppAccess { allowed: d.caps, class: "app" })
                } else {
                    Err(denied("denied by the user", &target, &self.backend))
                }
            }
            None => Err(ApiError::new(ErrorCode::Timeout, "handshake", "no answer from the user in time; the request stays pending")
                .target(&target)
                .backend(&self.backend)),
        }
    }

    pub fn list(&self) -> v1::GrantList {
        let mut st = self.lock();
        expire(&mut st);
        v1::GrantList {
            grants: st.store.records().iter().map(GrantRecord::to_wire).collect(),
            pending: st.pending.iter().filter(|p| p.decision.is_none()).map(Pending::to_wire).collect(),
        }
    }

    fn parse_caps(&self, op: &str, names: &[String], fallback: &CapabilitySet) -> Result<CapabilitySet, ApiError> {
        let mut set = CapabilitySet::new();
        for n in names {
            let c: Capability = n.parse().map_err(|e: rhizome_core::capability::UnknownCapability| ApiError::new(ErrorCode::InvalidRequest, op, e.to_string()))?;
            if !c.is_app_grantable() {
                return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("`{c}` cannot be granted to an app")).capability(c.as_str()));
            }
            set.insert(c);
        }
        Ok(if set.is_empty() { fallback.clone() } else { set })
    }

    fn store_err(op: &str, e: std::io::Error) -> ApiError {
        ApiError::new(ErrorCode::Internal, op, format!("cannot save the grant store: {e}"))
    }

    /// Stores exactly `caps` for `who` (modules.enable, modules.rs): no defaults, no prompt.
    /// Like `grants.set`, it also answers a waiting prompt of that app.
    pub fn set_exact(&self, op: &str, who: &AppIdentity, caps: &CapabilitySet) -> Result<(), ApiError> {
        if who.package == MANAGER_PACKAGE {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, "the manager app is trusted by its certificate and is not granted").target(&who.package));
        }
        if let Some(c) = caps.iter().find(|c| !c.is_app_grantable()) {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("`{c}` cannot be granted to an app")).capability(c.as_str()));
        }
        let rec = GrantRecord {
            package: who.package.clone(),
            uid: who.uid,
            cert_sha256: who.cert_sha256.clone(),
            capabilities: caps.to_strings(),
            decided_at_ms: now_ms(),
            denied: false,
        };
        let mut st = self.lock();
        st.store.upsert(rec).map_err(|e| Self::store_err(op, e))?;
        st.recent_denies.remove(&who.package);
        for p in st.pending.iter_mut().filter(|p| p.who.package == who.package && p.decision.is_none()) {
            p.decision = Some(Decision { allow: true, caps: caps.clone() });
        }
        self.cv.notify_all();
        Ok(())
    }

    /// Removes the stored decision of `package`, if any (modules.disable). `Ok(false)` = none.
    pub fn remove(&self, op: &str, package: &str) -> Result<bool, ApiError> {
        let mut st = self.lock();
        st.recent_denies.remove(package);
        st.store.remove(package).map_err(|e| Self::store_err(op, e))
    }

    /// The stored record of `package` (tests).
    #[cfg(test)]
    pub fn find(&self, package: &str) -> Option<GrantRecord> {
        self.lock().store.find(package).cloned()
    }

    pub fn handle(&self, op: &str, body: Option<&request::Body>) -> Result<v1::GrantList, ApiError> {
        match body {
            None | Some(request::Body::GrantsList(_)) if op == "grants.list" => {}
            Some(request::Body::GrantSet(r)) => {
                let who = self.resolver.by_package(&r.package).map_err(|e| ApiError::new(ErrorCode::NotFound, op, e.to_string()).target(&r.package))?;
                if who.package == MANAGER_PACKAGE {
                    return Err(ApiError::new(ErrorCode::InvalidRequest, op, "the manager app is trusted by its certificate and is not granted").target(&r.package));
                }
                let caps = self.parse_caps(op, &r.capabilities, &self.default_caps)?;
                let rec = GrantRecord {
                    package: who.package.clone(),
                    uid: who.uid,
                    cert_sha256: who.cert_sha256.clone(),
                    capabilities: caps.to_strings(),
                    decided_at_ms: now_ms(),
                    denied: false,
                };
                let mut st = self.lock();
                st.store.upsert(rec).map_err(|e| Self::store_err(op, e))?;
                st.recent_denies.remove(&who.package);
                // Answer a waiting prompt for this app too.
                for p in st.pending.iter_mut().filter(|p| p.who.package == who.package && p.decision.is_none()) {
                    p.decision = Some(Decision { allow: true, caps: caps.clone() });
                }
                self.cv.notify_all();
            }
            Some(request::Body::GrantRevoke(r)) => {
                let mut st = self.lock();
                let removed = st.store.remove(&r.package).map_err(|e| Self::store_err(op, e))?;
                st.recent_denies.remove(&r.package);
                if !removed {
                    return Err(ApiError::new(ErrorCode::NotFound, op, "no stored decision for this package").target(&r.package));
                }
            }
            Some(request::Body::GrantDecide(r)) => {
                let mut st = self.lock();
                let Some(p) = st.pending.iter().find(|p| p.id == r.pending_id && p.decision.is_none()) else {
                    return Err(ApiError::new(ErrorCode::NotFound, op, "no such pending request (answered or expired)").target(&r.pending_id));
                };
                let (who, requested) = (p.who.clone(), p.requested.clone());
                // The user can narrow what was asked, never widen it.
                let caps = self.parse_caps(op, &r.capabilities, &requested)?.intersection(&requested);
                if r.remember {
                    let rec = GrantRecord {
                        package: who.package.clone(),
                        uid: who.uid,
                        cert_sha256: who.cert_sha256.clone(),
                        capabilities: if r.allow { caps.to_strings() } else { vec![] },
                        decided_at_ms: now_ms(),
                        denied: !r.allow,
                    };
                    st.store.upsert(rec).map_err(|e| Self::store_err(op, e))?;
                } else if !r.allow {
                    st.recent_denies.insert(who.package.clone(), Instant::now());
                }
                let decision = Decision { allow: r.allow, caps };
                for p in st.pending.iter_mut().filter(|p| p.id == r.pending_id) {
                    p.decision = Some(decision.clone());
                }
                // Nobody waiting (prompt timed out / no manager): the entry is done.
                st.pending.retain(|p| p.waiting || p.decision.is_none());
                self.cv.notify_all();
            }
            _ => return Err(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation")),
        }
        Ok(self.list())
    }
}

fn set_waiting(st: &mut State, id: &str, w: bool) {
    if let Some(p) = st.pending.iter_mut().find(|p| p.id == id) {
        p.waiting = w;
    }
}

fn expire(st: &mut State) {
    st.pending.retain(|p| p.waiting || p.created.elapsed() < PENDING_TTL);
    st.recent_denies.retain(|_, t| t.elapsed() < DENY_COOLDOWN);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const LIST: &str = "com.example.app 10234 0 /d default 3003\ndev.rhizome.manager 10300 0 /d default 3003\ncom.other 10400 0 /d default 3003\n";

    struct Env {
        root: PathBuf,
    }
    impl Drop for Env {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn cert_hex(c: &[u8]) -> String {
        crate::apksig::hex(&<sha2::Sha256 as sha2::Digest>::digest(c))
    }

    fn env(name: &str) -> (Env, Resolver, PathBuf) {
        let root = std::env::temp_dir().join(format!("au-grants-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (pkg, cert) in [("com.example.app", &b"APPCERT"[..]), ("dev.rhizome.manager", b"MGRCERT"), ("com.other", b"OTHER")] {
            let d = root.join(format!("app/~~x/{pkg}-y"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("base.apk"), crate::apksig::tests::fake_apk(0x7109_871a, cert, b"")).unwrap();
        }
        fs::write(root.join("packages.list"), LIST).unwrap();
        let r = Resolver { packages_list: root.join("packages.list"), data_app: root.join("app") };
        let store = root.join("grants.json");
        (Env { root }, r, store)
    }

    fn detected() -> CapabilitySet {
        ["device.read", "packages.manage", "grants.manage"].iter().map(|s| s.parse().unwrap()).collect()
    }

    fn grants(r: Resolver, store: Option<PathBuf>, prompter: Prompter, timeout_ms: u64) -> Grants {
        Grants::new(GrantsConfig {
            store_path: store,
            resolver: r,
            manager_cert: Some(cert_hex(b"MGRCERT")),
            prompter,
            prompt_timeout: Duration::from_millis(timeout_ms),
            max_waiting: 2,
            detected: detected(),
            backend: "test".into(),
        })
        .0
    }

    fn no_prompt() -> Prompter {
        Box::new(|_| false)
    }

    fn set(pkg: &str, caps: &[&str]) -> request::Body {
        request::Body::GrantSet(v1::GrantSetRequest { package: pkg.into(), capabilities: caps.iter().map(|s| s.to_string()).collect() })
    }

    #[test]
    fn manager_is_recognised_only_with_the_pinned_cert() {
        let (_e, r, _) = env("mgr");
        let g = grants(r, None, no_prompt(), 10);
        let a = g.app_access(10300, &CapabilitySet::new(), "").unwrap();
        assert_eq!(a.class, "manager");
        assert!(a.allowed.contains(&Capability::GrantsManage));
        // same package name, different cert -> ordinary unknown app
        let (_e2, r2, _) = env("mgr2");
        let g2 = Grants::new(GrantsConfig {
            store_path: None,
            resolver: r2,
            manager_cert: Some(cert_hex(b"SOMEONE ELSE")),
            prompter: no_prompt(),
            prompt_timeout: Duration::from_millis(10),
            max_waiting: 2,
            detected: detected(),
            backend: "t".into(),
        })
        .0;
        assert_eq!(g2.app_access(10300, &CapabilitySet::new(), "").unwrap_err().code, ErrorCode::PermissionDenied);
    }

    #[test]
    fn unknown_app_without_manager_is_denied_and_pending() {
        let (_e, r, _) = env("pending");
        let g = grants(r, None, no_prompt(), 10);
        let e = g.app_access(10234, &CapabilitySet::new(), "demo").unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(e.reason.contains("rhizome grant com.example.app"), "{}", e.reason);
        let l = g.list();
        assert_eq!(l.pending.len(), 1);
        assert_eq!(l.pending[0].package, "com.example.app");
        assert_eq!(l.pending[0].requested_capabilities, vec!["device.read"]); // default = non-dangerous
        // asking again reuses the entry
        let _ = g.app_access(10234, &CapabilitySet::new(), "demo");
        assert_eq!(g.list().pending.len(), 1);
    }

    #[test]
    fn host_grant_persists_and_cert_is_pinned() {
        let (e, r, store) = env("persist");
        let g = grants(r, Some(store.clone()), no_prompt(), 10);
        g.handle("grants.set", Some(&set("com.example.app", &[]))).unwrap();
        let a = g.app_access(10234, &CapabilitySet::new(), "").unwrap();
        assert_eq!(a.allowed.to_strings(), vec!["device.read"]);
        drop(g);
        // reload from disk
        let r2 = Resolver { packages_list: e.root.join("packages.list"), data_app: e.root.join("app") };
        let g2 = grants(r2, Some(store.clone()), no_prompt(), 10);
        assert!(g2.app_access(10234, &CapabilitySet::new(), "").is_ok());
        // reinstall with another certificate -> the grant no longer applies
        fs::write(e.root.join("app/~~x/com.example.app-y/base.apk"), crate::apksig::tests::fake_apk(0x7109_871a, b"EVIL", b"")).unwrap();
        assert_eq!(g2.app_access(10234, &CapabilitySet::new(), "").unwrap_err().code, ErrorCode::PermissionDenied);
    }

    #[test]
    fn grants_manage_is_never_grantable() {
        let (_e, r, _) = env("nogm");
        let g = grants(r, None, no_prompt(), 10);
        let err = g.handle("grants.set", Some(&set("com.example.app", &["grants.manage"]))).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert_eq!(g.handle("grants.set", Some(&set("dev.rhizome.manager", &[]))).unwrap_err().code, ErrorCode::InvalidRequest);
        assert_eq!(g.handle("grants.set", Some(&set("not.installed", &[]))).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn revoke() {
        let (_e, r, _) = env("revoke");
        let g = grants(r, None, no_prompt(), 10);
        g.handle("grants.set", Some(&set("com.example.app", &[]))).unwrap();
        let rv = request::Body::GrantRevoke(v1::GrantRevokeRequest { package: "com.example.app".into() });
        assert!(g.handle("grants.revoke", Some(&rv)).unwrap().grants.is_empty());
        assert_eq!(g.handle("grants.revoke", Some(&rv)).unwrap_err().code, ErrorCode::NotFound);
        assert!(g.app_access(10234, &CapabilitySet::new(), "").is_err());
    }

    /// Prompt flow: the app's connection blocks until the manager answers.
    fn prompt_and_answer(allow: bool, remember: bool, caps: &[&str]) -> (Env, Arc<Grants>, Result<AppAccess, ApiError>) {
        let (e, r, _) = env(&format!("prompt-{allow}-{remember}-{}", caps.len()));
        let shown = Arc::new(Mutex::new(None::<String>));
        let s2 = shown.clone();
        let g = Arc::new(grants(
            r,
            None,
            Box::new(move |p| {
                *s2.lock().unwrap() = Some(p.id.to_string());
                true
            }),
            5000,
        ));
        let g2 = g.clone();
        let requested: CapabilitySet = ["device.read", "packages.manage"].iter().map(|s| s.parse().unwrap()).collect();
        let t = std::thread::spawn(move || g2.app_access(10234, &requested, "demo"));
        let id = loop {
            if let Some(id) = shown.lock().unwrap().clone() {
                break id;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // wait until the app connection is actually waiting
        while !g.lock().pending.iter().any(|p| p.waiting) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let d = request::Body::GrantDecide(v1::GrantDecideRequest { pending_id: id, allow, capabilities: caps.iter().map(|s| s.to_string()).collect(), remember });
        g.handle("grants.decide", Some(&d)).unwrap();
        let res = t.join().unwrap();
        (e, g, res)
    }

    #[test]
    fn prompt_allow_once_narrowed() {
        let (_e, g, res) = prompt_and_answer(true, false, &["device.read"]);
        assert_eq!(res.unwrap().allowed.to_strings(), vec!["device.read"]);
        assert!(g.list().grants.is_empty(), "allow once must not be stored");
        assert!(g.list().pending.is_empty());
    }

    #[test]
    fn prompt_allow_remember_all_requested() {
        let (_e, g, res) = prompt_and_answer(true, true, &[]);
        assert_eq!(res.unwrap().allowed.to_strings(), vec!["device.read", "packages.manage"]);
        assert_eq!(g.list().grants.len(), 1);
    }

    #[test]
    fn prompt_deny_remember_blocks_future() {
        let (_e, g, res) = prompt_and_answer(false, true, &[]);
        assert_eq!(res.unwrap_err().code, ErrorCode::PermissionDenied);
        let rec = &g.list().grants[0];
        assert!(rec.denied);
    }

    #[test]
    fn prompt_deny_once_has_cooldown_without_prompting() {
        let (_e, g, res) = prompt_and_answer(false, false, &[]);
        assert!(res.is_err());
        assert!(g.list().grants.is_empty());
        let e = g.app_access(10234, &CapabilitySet::new(), "").unwrap_err();
        assert!(e.reason.contains("a moment ago"), "{}", e.reason);
    }

    #[test]
    fn prompt_timeout_keeps_pending_and_host_can_approve_later() {
        let (_e, r, _) = env("timeout");
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = calls.clone();
        let g = grants(
            r,
            None,
            Box::new(move |_| {
                c2.fetch_add(1, Ordering::SeqCst);
                true
            }),
            50,
        );
        let e = g.app_access(10234, &CapabilitySet::new(), "").unwrap_err();
        assert_eq!(e.code, ErrorCode::Timeout);
        assert_eq!(g.list().pending.len(), 1);
        g.handle("grants.set", Some(&set("com.example.app", &[]))).unwrap();
        assert!(g.app_access(10234, &CapabilitySet::new(), "").is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn prompt_limits_change_live() {
        let (_e, r, _) = env("limits");
        // Started with a long timeout: after set_limits the next prompt waits only 50 ms.
        let g = grants(r, None, Box::new(|_| true), 60_000);
        g.set_limits(Duration::from_millis(50), 0);
        assert_eq!(g.limits(), (Duration::from_millis(50), 1), "the waiting limit is at least 1");
        let t = Instant::now();
        assert_eq!(g.app_access(10234, &CapabilitySet::new(), "").unwrap_err().code, ErrorCode::Timeout);
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn corrupt_store_fails_closed_and_is_kept_aside() {
        let (_e, r, store) = env("corrupt");
        fs::write(&store, b"{not json").unwrap();
        let (g, warnings) = Grants::new(GrantsConfig {
            store_path: Some(store.clone()),
            resolver: r,
            manager_cert: None,
            prompter: no_prompt(),
            prompt_timeout: Duration::from_millis(10),
            max_waiting: 2,
            detected: detected(),
            backend: "t".into(),
        });
        assert_eq!(warnings.len(), 1);
        assert!(g.list().grants.is_empty());
        assert!(store.with_extension("json.corrupt").exists());
    }

    #[test]
    fn unidentifiable_uid_is_denied() {
        let (_e, r, _) = env("unknown");
        let g = grants(r, None, no_prompt(), 10);
        let e = g.app_access(10999, &CapabilitySet::new(), "").unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(e.reason.contains("cannot identify"));
    }
}
