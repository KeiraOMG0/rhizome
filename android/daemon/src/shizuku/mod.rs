//! Shizuku API compatibility (docs/SHIZUKU.md): Rhizome as the Shizuku server.
//!
//! Two Java servers (`bin/shizuku-server.jar`, `dev.rhizome.shizuku.Main`) implement
//! `moe.shizuku.server.IShizukuService`, one per privilege level: **root** (uid 0, the provider's
//! domain) and **shell** (uid 2000, `u:r:shell:s0`, started through `rhizome-daemon
//! --exec-as-shell`, see [`drop`]). Each delivers its own binder to the client apps assigned
//! to its level and asks the daemon, over its stdin/stdout ([`link`]), who may do what. This
//! module owns the approvals ([`store`]), the decision rules ([`policy`]), pending
//! requestPermission calls and the supervision of both servers.
//!
//! Security model:
//! - nothing is allowed until the owner approves an app (package + signing certificate) at a
//!   level, in the manager's prompt or with `rhizome shizuku allow`;
//! - a server never serves an app above its approved level (policy::may_serve);
//! - the daemon re-identifies the app from its uid (packages.list + APK certificate) on every
//!   attach and permission request; shared uids are refused;
//! - privileged calls are audited (package, binder interface + code, or process argv[0]; never
//!   the data) to daemon.log;
//! - the feature is off until enabled (`shizuku.enable`), and needs capability `shizuku`
//!   (detected when root and the server jar is installed);
//! - it steps aside for the real Shizuku app and Sui ([`coexist`]): while either is active,
//!   Rhizome delivers only to the apps the owner chose, never to the Shizuku app itself, and
//!   on disable hands its apps over to the Shizuku app's server.

pub mod coexist;
pub mod link;
pub mod policy;
pub mod store;
#[cfg(unix)]
pub mod drop;
#[cfg(unix)]
pub mod spawn;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

use crate::apps::{AppIdentity, Resolver};
use crate::workers::{ProcessControl, Spawner, WorkerSpec};
use crate::{info, warn};

use link::{Handler, Link, Msg};
use policy::{Added, Decision, Level, PendingTable, Transient};
use store::{Record, Store};

/// Shizuku server API version implemented (rikka.shizuku.ShizukuApiConstants.SERVER_VERSION).
pub const API_VERSION: u32 = 13;
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FAILURES: u32 = 5;
const STABLE_RUN: Duration = Duration::from_secs(600);
/// How long a coexistence probe is reused on the delivery path.
const PROBE_TTL: Duration = Duration::from_secs(2);
/// How often the watcher looks for the Shizuku app's server / Sui while the feature is on.
const WATCH_EVERY: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(5) };
/// How long a server gets to stop its user services and processes before it is killed.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
/// Pause between Rhizome's servers dying and the handover (clients process the binder death).
const HANDOVER_DELAY: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(1) };

/// Launches the owner's prompt for a pending request: `(pending id, package, uid)`. Returns
/// whether a prompt was shown.
pub type Prompter = Box<dyn Fn(&str, &str, u32) -> bool + Send + Sync>;

/// Detects the Shizuku app / Sui ([`coexist::probe`] on a device; tests inject their own).
pub type Prober = Box<dyn Fn() -> coexist::Probe + Send + Sync>;

/// Gives the apps that were attached to Rhizome (`(package, uid)`) the Shizuku app's binder,
/// after Rhizome's servers stopped (`spawn::handover` on a device).
pub type Handover = Box<dyn Fn(Vec<(String, u32)>) + Send + Sync>;

/// How to start the server of one level.
pub struct ServerSetup {
    pub level: Level,
    pub spec: WorkerSpec,
    pub spawner: Arc<dyn Spawner>,
    /// Set by the spawner when the server reported that its level cannot work on this device
    /// (e.g. the switch to u:r:shell:s0 was refused); the level is then not retried.
    pub unavailable: Arc<Mutex<Option<String>>>,
}

pub struct ShizukuConfig {
    pub store_path: Option<PathBuf>,
    pub resolver: Resolver,
    pub prompter: Prompter,
    /// `Err(reason)` when capability `shizuku` is not detected.
    pub available: Result<(), String>,
    pub servers: Vec<ServerSetup>,
    pub probe: Prober,
    pub handover: Option<Handover>,
}

#[derive(Default)]
struct Slot {
    state: &'static str,
    link: Option<Arc<Link>>,
    control: Option<Box<dyn ProcessControl>>,
    pid: u32,
    uid: u32,
    context: String,
    version: u32,
    problem: String,
    started_ms: u64,
    stop: Option<Arc<AtomicBool>>,
}

struct State {
    store: Store,
    pending: PendingTable,
    recent_denies: HashMap<String, Instant>,
    last_used: HashMap<String, u64>,
}

#[derive(Default)]
struct CoexistState {
    last: coexist::Probe,
    at: Option<Instant>,
    watcher: Option<Arc<AtomicBool>>,
}

pub struct Shizuku {
    me: Weak<Shizuku>,
    st: Mutex<State>,
    slots: BTreeMap<Level, Mutex<Slot>>,
    setups: Vec<ServerSetup>,
    resolver: Resolver,
    prompter: Prompter,
    available: Result<(), String>,
    prober: Prober,
    handover: Option<Arc<Handover>>,
    coexist: Mutex<CoexistState>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn err(code: ErrorCode, op: &str, reason: impl Into<String>) -> ApiError {
    ApiError::new(code, op, reason).backend("shizuku")
}

impl Shizuku {
    pub fn new(c: ShizukuConfig) -> (Arc<Self>, Vec<String>) {
        let (store, warnings) = Store::load(c.store_path);
        let slots = c.servers.iter().map(|s| (s.level, Mutex::new(Slot { state: "stopped", ..Default::default() }))).collect();
        let s = Arc::new_cyclic(|me| Shizuku {
            me: me.clone(),
            st: Mutex::new(State { store, pending: PendingTable::default(), recent_denies: HashMap::new(), last_used: HashMap::new() }),
            slots,
            setups: c.servers,
            resolver: c.resolver,
            prompter: c.prompter,
            available: c.available,
            prober: c.probe,
            handover: c.handover.map(Arc::new),
            coexist: Mutex::new(CoexistState::default()),
        });
        (s, warnings)
    }

    /// Starts the servers when the feature is available and enabled (daemon start).
    pub fn start(&self) {
        if self.available.is_ok() && lock(&self.st).store.enabled() {
            self.start_servers();
        }
    }

    // ---- server supervision

    fn start_servers(&self) {
        self.start_watcher();
        for setup in &self.setups {
            let mut slot = lock(&self.slots[&setup.level]);
            if slot.stop.is_some() {
                continue; // already supervised
            }
            let stop = Arc::new(AtomicBool::new(false));
            slot.stop = Some(stop.clone());
            slot.state = "starting";
            slot.problem.clear();
            *lock(&setup.unavailable) = None;
            let me = self.me.clone();
            let level = setup.level;
            std::thread::Builder::new()
                .name(format!("shizuku-sup-{}", level.as_str()))
                .spawn(move || supervise(me, level, stop))
                .ok();
        }
    }

    /// Daemon exit (daemon.restart): stops the servers like `shizuku.disable`, without changing
    /// the stored on/off choice, so the next daemon starts them again.
    pub fn shutdown(&self) {
        self.stop_servers();
    }

    /// Stops both servers: no restart, then a graceful `shutdown` (each server stops its user
    /// services and the processes it started, so nothing privileged outlives it), then kill.
    fn stop_servers(&self) {
        self.stop_watcher();
        let mut links = Vec::new();
        for slot in self.slots.values() {
            let mut s = lock(slot);
            if let Some(stop) = s.stop.take() {
                stop.store(true, Ordering::SeqCst);
            }
            links.extend(s.link.clone());
        }
        for l in links.iter().filter(|l| l.alive()) {
            if let Err(e) = l.call("shizuku.server.shutdown", Msg::default(), SHUTDOWN_TIMEOUT) {
                info!("shizuku {} server: shutdown: {}", l.level().as_str(), e.reason);
            }
        }
        for slot in self.slots.values() {
            let mut s = lock(slot);
            if let Some(mut c) = s.control.take() {
                c.kill();
            }
            s.link = None;
            s.state = "stopped";
        }
    }

    // ---- coexistence with the Shizuku app and Sui (coexist.rs)

    /// The last probe if younger than `max_age`, else a new one.
    fn probe(&self, max_age: Duration) -> coexist::Probe {
        {
            let c = lock(&self.coexist);
            if c.at.is_some_and(|t| t.elapsed() < max_age) {
                return c.last.clone();
            }
        }
        let p = (self.prober)();
        let mut c = lock(&self.coexist);
        c.last = p.clone();
        c.at = Some(Instant::now());
        p
    }

    /// Watches for the Shizuku app's server / Sui starting and stopping while the feature is on:
    /// logs changes, and when they stop, asks the servers to deliver to the running clients
    /// that lost their binder.
    fn start_watcher(&self) {
        let mut c = lock(&self.coexist);
        if c.watcher.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        c.watcher = Some(stop.clone());
        drop(c);
        let me = self.me.clone();
        std::thread::Builder::new()
            .name("shizuku-coexist".into())
            .spawn(move || {
                let mut before: Option<coexist::Probe> = None;
                loop {
                    let Some(sz) = me.upgrade() else { return };
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let now = sz.probe(Duration::ZERO);
                    sz.coexist_changed(before.as_ref(), &now);
                    before = Some(now);
                    drop(sz);
                    let until = Instant::now() + WATCH_EVERY;
                    while Instant::now() < until {
                        if stop.load(Ordering::SeqCst) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .ok();
    }

    fn stop_watcher(&self) {
        if let Some(stop) = lock(&self.coexist).watcher.take() {
            stop.store(true, Ordering::SeqCst);
        }
    }

    fn coexist_changed(&self, before: Option<&coexist::Probe>, now: &coexist::Probe) {
        if before == Some(now) {
            return;
        }
        let mode = lock(&self.st).store.coexist_mode();
        let line = coexist::describe(now, mode);
        if !line.is_empty() {
            info!("shizuku coexistence: {line}");
        }
        if before.is_some_and(|b| b.other_server_active()) && !now.other_server_active() {
            info!("shizuku coexistence: the other Shizuku server is gone; delivering to running Shizuku apps");
            self.sweep();
        }
    }

    fn may_deliver(&self, package: &str) -> bool {
        let probe = self.probe(PROBE_TTL);
        let st = lock(&self.st);
        coexist::may_deliver(package, &probe, st.store.coexist_mode(), st.store.rhizome_serves())
    }

    /// `(package, uid)` of every client process attached to a Rhizome server now.
    fn attached_clients(&self) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = Vec::new();
        for l in self.links() {
            if let Ok(m) = l.call("shizuku.server.status", Msg::default(), CALL_TIMEOUT) {
                for c in m.clients {
                    if !out.iter().any(|(p, u)| *p == c.package && *u == c.uid) {
                        out.push((c.package, c.uid));
                    }
                }
            }
        }
        out
    }

    fn coexist(&self, op: &str, r: &v1::ShizukuCoexistRequest) -> Result<v1::ShizukuStatus, ApiError> {
        let save = |e: std::io::Error| err(ErrorCode::Internal, op, format!("cannot save shizuku.json: {e}"));
        if !r.package.is_empty() {
            if coexist::is_shizuku_manager(&r.package) {
                return Err(err(ErrorCode::InvalidRequest, op, "the Shizuku app is never served by Rhizome").target(&r.package));
            }
            if r.rhizome_serves {
                self.resolver.by_package(&r.package).map_err(|e| err(ErrorCode::NotFound, op, e.to_string()).target(&r.package))?;
            }
            let changed = lock(&self.st).store.set_rhizome_serves(&r.package, r.rhizome_serves).map_err(save)?;
            if changed {
                info!("shizuku coexistence: {} {}", r.package, if r.rhizome_serves { "is served by Rhizome even while Shizuku / Sui is active" } else { "is left to Shizuku / Sui while they are active" });
                self.sweep();
            }
        } else if !r.mode.is_empty() {
            let mode = coexist::Mode::parse(&r.mode).ok_or_else(|| err(ErrorCode::InvalidRequest, op, format!("unknown mode `{}` (auto or always)", r.mode)))?;
            lock(&self.st).store.set_coexist_mode(mode).map_err(save)?;
            info!("shizuku coexistence mode {}", mode.as_str());
            self.sweep();
        }
        Ok(self.status())
    }

    fn setup(&self, level: Level) -> &ServerSetup {
        self.setups.iter().find(|s| s.level == level).expect("slot without setup")
    }

    fn link(&self, level: Level) -> Option<Arc<Link>> {
        self.slots.get(&level).and_then(|s| lock(s).link.clone()).filter(|l| l.alive())
    }

    fn links(&self) -> Vec<Arc<Link>> {
        Level::ALL.iter().filter_map(|l| self.link(*l)).collect()
    }

    /// Whether the shell server is (or is about to be) up: then undecided apps go to it.
    fn shell_usable(&self) -> bool {
        self.slots.get(&Level::Shell).is_some_and(|s| matches!(lock(s).state, "running" | "starting"))
    }

    fn default_level(&self) -> Level {
        policy::default_level(self.shell_usable())
    }

    /// Tells every running server to deliver its binder again to the running clients assigned
    /// to it (the default level changed: a server started or died).
    fn sweep(&self) {
        for l in self.links() {
            l.notify("shizuku.server.sweep", Msg::default());
        }
    }

    // ---- decisions

    fn identity(&self, uid: u32, package: &str) -> Result<AppIdentity, String> {
        let who = self.resolver.by_uid(uid).map_err(|e| e.to_string())?;
        if !package.is_empty() && who.package != package {
            return Err(format!("uid {uid} belongs to {}, not {package}", who.package));
        }
        Ok(who)
    }

    fn decision_of(st: &mut State, who: &AppIdentity) -> Decision {
        st.recent_denies.retain(|_, t| t.elapsed() < policy::DENY_COOLDOWN);
        let t = Transient { onetime: None, denied_recently: st.recent_denies.contains_key(&who.package) };
        policy::decide(st.store.find(&who.package), &who.cert_sha256, t)
    }

    fn entry(who: &AppIdentity, d: Decision) -> v1::ShizukuPolicyEntry {
        v1::ShizukuPolicyEntry {
            uid: who.uid,
            package: who.package.clone(),
            decision: d.as_str().into(),
            level: match d {
                Decision::Allowed(l) => l.as_str().into(),
                _ => String::new(),
            },
        }
    }

    /// Sends a changed decision to both servers (they update attached processes and answer
    /// waiting requestPermission calls).
    fn push(&self, who: &AppIdentity, d: Decision, onetime: bool) {
        let msg = Msg { policy: vec![Self::entry(who, d)], onetime, level: self.default_level().as_str().into(), ..Default::default() };
        for l in self.links() {
            l.notify("shizuku.server.decision", msg.clone());
        }
    }

    // ---- server -> daemon

    fn on_server(&self, level: Level, op: &str, m: Msg) -> Result<Msg, ApiError> {
        match op {
            "shizuku.server.hello" => {
                let mut s = lock(&self.slots[&level]);
                s.uid = m.server_uid;
                s.context = m.detail.clone();
                s.version = m.version;
                s.state = "running";
                drop(s);
                info!("shizuku {} server up: uid={} context={} api={}", level.as_str(), m.server_uid, m.detail, m.version);
                if m.version != API_VERSION {
                    warn!("shizuku {} server implements API {} (daemon expects {API_VERSION}); reinstall the module", level.as_str(), m.version);
                }
                if m.server_uid != level.uid() {
                    warn!("shizuku {} server reports uid {} (expected {})", level.as_str(), m.server_uid, level.uid());
                }
                // the other server may have been answering undecided apps meanwhile
                if level == Level::Shell {
                    self.sweep();
                }
                Ok(Msg { level: self.default_level().as_str().into(), ..Default::default() })
            }
            "shizuku.server.check" | "shizuku.server.request" => {
                let default = self.default_level();
                let who = match self.identity(m.uid, &m.package) {
                    Ok(w) => w,
                    Err(why) => {
                        info!("shizuku {op}: uid {} ({}) refused: {why}", m.uid, m.package);
                        // unidentifiable: nobody delivers, every call is refused
                        return Ok(Msg { decision: "denied".into(), deliver: false, detail: why, ..Default::default() });
                    }
                };
                // the Shizuku app / Sui may own this app (coexist.rs); decided before taking the lock
                let coexists = self.may_deliver(&who.package);
                let mut st = lock(&self.st);
                let d = Self::decision_of(&mut st, &who);
                let deliver_level = d.delivering_level(default);
                let mut reply = Msg {
                    uid: who.uid,
                    package: who.package.clone(),
                    decision: d.as_str().into(),
                    level: deliver_level.as_str().into(),
                    deliver: deliver_level == level && coexists,
                    ..Default::default()
                };
                if op == "shizuku.server.request" && d == Decision::Ask {
                    let added = st.pending.add(&who.package, who.uid, &who.cert_sha256, m.pid, now_ms());
                    drop(st);
                    if let Added::New(id) = added {
                        let shown = (self.prompter)(&id, &who.package, who.uid);
                        info!("shizuku: {} (uid {}) asks for access; {}", who.package, who.uid, if shown { "prompt shown" } else { "no manager: approve with `rhizome shizuku allow`" });
                        reply.detail = id;
                    }
                }
                Ok(reply)
            }
            "shizuku.server.usage" => {
                info!("shizuku audit level={} pkg={} uid={} {}", level.as_str(), m.package, m.uid, m.detail);
                lock(&self.st).last_used.insert(m.package, now_ms());
                Ok(Msg::default())
            }
            _ => Err(err(ErrorCode::UnsupportedOperation, op, "unknown Shizuku server channel operation")),
        }
    }

    // ---- client operations

    pub fn handle(&self, req: &v1::Request) -> Result<response::Result, ApiError> {
        let op = req.operation.as_str();
        match (op, &req.body) {
            ("shizuku.status", _) => Ok(response::Result::ShizukuStatus(self.status())),
            ("shizuku.enable" | "shizuku.disable", _) => {
                let on = op == "shizuku.enable";
                if on {
                    if let Err(why) = &self.available {
                        return Err(err(ErrorCode::CapabilityUnavailable, op, why.clone()).capability("shizuku"));
                    }
                }
                lock(&self.st).store.set_enabled(on).map_err(|e| err(ErrorCode::Internal, op, format!("cannot save shizuku.json: {e}")))?;
                if on {
                    self.start_servers();
                } else {
                    self.disable_with_handover();
                }
                info!("shizuku {}", if on { "enabled" } else { "disabled" });
                Ok(response::Result::ShizukuStatus(self.status()))
            }
            ("shizuku.apps", _) => Ok(response::Result::ShizukuApps(self.apps(String::new()))),
            ("shizuku.allow" | "shizuku.deny" | "shizuku.revoke", Some(Body::ShizukuSet(r))) => self.set(op, r).map(response::Result::ShizukuApps),
            ("shizuku.decide", Some(Body::ShizukuDecide(r))) => self.decide(op, r).map(response::Result::ShizukuApps),
            ("shizuku.coexist", Some(Body::ShizukuCoexist(r))) => self.coexist(op, r).map(response::Result::ShizukuStatus),
            _ => Err(err(ErrorCode::InvalidRequest, op, "request body does not match the operation")),
        }
    }

    /// Stops the servers; if the Shizuku app's server runs, its binder is then handed to the
    /// apps that were attached to Rhizome, so they keep working without a restart (a Shizuku
    /// client accepts a new binder once the one it holds is dead).
    fn disable_with_handover(&self) {
        let running = self.probe(Duration::ZERO).shizuku_pid.is_some();
        let attached = match (&self.handover, running) {
            (Some(_), true) => self.attached_clients(),
            _ => Vec::new(),
        };
        self.stop_servers();
        if let (Some(h), false) = (self.handover.clone(), attached.is_empty()) {
            info!("shizuku: handing {} app(s) over to the Shizuku app's server", attached.len());
            std::thread::Builder::new()
                .name("shizuku-handover".into())
                .spawn(move || {
                    std::thread::sleep(HANDOVER_DELAY);
                    h(attached);
                })
                .ok();
        }
    }

    fn parse_level(op: &str, s: &str) -> Result<Level, ApiError> {
        Level::parse(s).ok_or_else(|| err(ErrorCode::InvalidRequest, op, format!("unknown level `{s}` (shell or root)")))
    }

    /// An approval at a level whose server is known to be impossible here would never work.
    fn usable_level(&self, op: &str, level: Level) -> Result<Level, ApiError> {
        if let Some(slot) = self.slots.get(&level) {
            let s = lock(slot);
            if s.state == "unavailable" {
                return Err(err(ErrorCode::CapabilityUnavailable, op, format!("the {} level is not available on this device: {}", level.as_str(), s.problem)));
            }
        }
        Ok(level)
    }

    fn note_for(&self, level: Level, package: &str) -> String {
        let attached_elsewhere = self.attached().get(package).is_some_and(|ls| ls.iter().any(|l| *l != level));
        if attached_elsewhere {
            format!("{package} is running on the other server: the new level applies after it restarts (force-stop it to apply now)")
        } else {
            String::new()
        }
    }

    fn set(&self, op: &str, r: &v1::ShizukuSetRequest) -> Result<v1::ShizukuAppList, ApiError> {
        let who = self.resolver.by_package(&r.package).map_err(|e| err(ErrorCode::NotFound, op, e.to_string()).target(&r.package))?;
        if who.package == crate::grants::MANAGER_PACKAGE {
            return Err(err(ErrorCode::InvalidRequest, op, "the manager app does not use Shizuku").target(&r.package));
        }
        if coexist::is_shizuku_manager(&who.package) {
            return Err(err(ErrorCode::InvalidRequest, op, "the Shizuku app is a Shizuku server's manager, not a client: Rhizome never serves it").target(&r.package));
        }
        let mut level = Self::parse_level(op, &r.level)?;
        if op == "shizuku.allow" {
            level = self.usable_level(op, level)?;
        }
        let save = |e: std::io::Error| err(ErrorCode::Internal, op, format!("cannot save shizuku.json: {e}"));
        let mut st = lock(&self.st);
        let d = match op {
            "shizuku.allow" | "shizuku.deny" => {
                let denied = op == "shizuku.deny";
                st.store.upsert(Record { package: who.package.clone(), uid: who.uid, cert_sha256: who.cert_sha256.clone(), level, denied, decided_at_ms: now_ms() }).map_err(save)?;
                if denied {
                    Decision::Denied
                } else {
                    Decision::Allowed(level)
                }
            }
            _ => {
                if !st.store.remove(&who.package).map_err(save)? {
                    return Err(err(ErrorCode::NotFound, op, "no stored Shizuku decision for this package").target(&r.package));
                }
                Decision::Ask
            }
        };
        st.recent_denies.remove(&who.package);
        st.pending.remove_package(&who.package);
        drop(st);
        info!("{op} {} {}", who.package, if op == "shizuku.allow" { level.as_str() } else { "" });
        self.push(&who, d, false);
        let note = if op == "shizuku.allow" { self.note_for(level, &who.package) } else { String::new() };
        Ok(self.apps(note))
    }

    fn decide(&self, op: &str, r: &v1::ShizukuDecideRequest) -> Result<v1::ShizukuAppList, ApiError> {
        let level = Self::parse_level(op, &r.level)?;
        let level = if r.allow { self.usable_level(op, level)? } else { level };
        let mut st = lock(&self.st);
        let Some(p) = st.pending.take(&r.pending_id) else {
            return Err(err(ErrorCode::NotFound, op, "no such pending request (answered or expired)").target(&r.pending_id));
        };
        let who = AppIdentity { package: p.package.clone(), uid: p.uid, cert_sha256: p.cert_sha256.clone() };
        let d = if r.allow { Decision::Allowed(level) } else { Decision::Denied };
        if r.remember {
            let rec = Record { package: who.package.clone(), uid: who.uid, cert_sha256: who.cert_sha256.clone(), level, denied: !r.allow, decided_at_ms: now_ms() };
            st.store.upsert(rec).map_err(|e| err(ErrorCode::Internal, op, format!("cannot save shizuku.json: {e}")))?;
        } else if !r.allow {
            st.recent_denies.insert(who.package.clone(), Instant::now());
        }
        drop(st);
        info!("shizuku.decide {} allow={} level={} remember={}", who.package, r.allow, level.as_str(), r.remember);
        self.push(&who, d, !r.remember);
        let note = if r.allow { self.note_for(level, &who.package) } else { String::new() };
        Ok(self.apps(note))
    }

    pub fn status(&self) -> v1::ShizukuStatus {
        let mut sui_active = false;
        let servers = Level::ALL
            .iter()
            .filter_map(|l| self.slots.get(l).map(|s| (*l, s)))
            .map(|(level, s)| {
                let link = self.link(level);
                let reply = link.and_then(|l| l.call("shizuku.server.status", Msg::default(), CALL_TIMEOUT).ok());
                let clients = reply.as_ref().map(|m| m.clients.len() as u32).unwrap_or(0);
                let user_services = reply.as_ref().map(|m| m.user_services).unwrap_or(0);
                sui_active |= reply.as_ref().is_some_and(|m| m.sui_active);
                let s = lock(s);
                v1::ShizukuServerInfo {
                    level: level.as_str().into(),
                    state: s.state.into(),
                    pid: s.pid,
                    uid: s.uid,
                    selinux_context: s.context.clone(),
                    api_version: s.version,
                    problem: s.problem.clone(),
                    started_at_ms: s.started_ms,
                    clients,
                    user_services,
                }
            })
            .collect();
        let probe = self.probe(PROBE_TTL);
        let st = lock(&self.st);
        let (enabled, mode) = (st.store.enabled(), st.store.coexist_mode());
        let coexistence = v1::ShizukuCoexistence {
            shizuku_installed: probe.shizuku_installed,
            shizuku_running: probe.shizuku_pid.is_some(),
            shizuku_pid: probe.shizuku_pid.unwrap_or(0),
            sui_installed: probe.sui_installed,
            sui_active,
            mode: mode.as_str().into(),
            yielding: enabled && mode == coexist::Mode::Auto && probe.other_server_active(),
            rhizome_serves: st.store.rhizome_serves().to_vec(),
            note: coexist::describe(&probe, mode),
        };
        v1::ShizukuStatus {
            available: self.available.is_ok(),
            reason: self.available.clone().err().unwrap_or_default(),
            enabled,
            servers,
            default_level: self.default_level().as_str().into(),
            coexistence: Some(coexistence),
        }
    }

    /// package -> levels of the servers its processes are attached to.
    fn attached(&self) -> BTreeMap<String, Vec<Level>> {
        let mut out: BTreeMap<String, Vec<Level>> = BTreeMap::new();
        for l in self.links() {
            if let Ok(m) = l.call("shizuku.server.status", Msg::default(), CALL_TIMEOUT) {
                for c in m.clients {
                    out.entry(c.package).or_default().push(l.level());
                }
            }
        }
        out
    }

    fn apps(&self, note: String) -> v1::ShizukuAppList {
        // Discovery needs PackageManager: ask a running server (root first).
        let discovered: Vec<v1::ShizukuClientInfo> = self.links().first().and_then(|l| l.call("shizuku.server.scan", Msg::default(), CALL_TIMEOUT).ok()).map(|m| m.clients).unwrap_or_default();
        let attached = self.attached();
        let mut st = lock(&self.st);
        let mut apps: BTreeMap<String, v1::ShizukuApp> = BTreeMap::new();
        // Rhizome's own manager declares the client provider only for no-root mode (the real
        // Shizuku app's binder); it is never a client of Rhizome's servers.
        for c in discovered.iter().filter(|c| !coexist::is_shizuku_manager(&c.package) && c.package != crate::grants::MANAGER_PACKAGE) {
            apps.insert(c.package.clone(), v1::ShizukuApp { package: c.package.clone(), uid: c.uid, state: "undecided".into(), discovered: true, ..Default::default() });
        }
        for r in st.store.records() {
            let a = apps.entry(r.package.clone()).or_insert_with(|| v1::ShizukuApp { package: r.package.clone(), uid: r.uid, ..Default::default() });
            a.cert_sha256 = r.cert_sha256.clone();
            a.decided_at_ms = r.decided_at_ms;
            a.state = if r.denied { "denied".into() } else { "allowed".into() };
            if !r.denied {
                a.level = r.level.as_str().into();
            }
            // a stored decision only counts for the pinned signer
            if let Ok(who) = self.resolver.by_package(&r.package) {
                if who.cert_sha256 != r.cert_sha256 {
                    a.state = "signer_changed".into();
                    a.level.clear();
                }
            }
        }
        let pending: Vec<_> = st.pending.all().to_vec();
        for p in pending {
            let a = apps.entry(p.package.clone()).or_insert_with(|| v1::ShizukuApp { package: p.package.clone(), uid: p.uid, ..Default::default() });
            a.state = "pending".into();
            a.pending_id = p.id.clone();
            a.pending_pid = p.pid;
            a.cert_sha256 = p.cert_sha256.clone();
        }
        for (pkg, a) in apps.iter_mut() {
            a.last_used_ms = st.last_used.get(pkg).copied().unwrap_or(0);
            a.rhizome_serves = st.store.rhizome_serves().contains(pkg);
            a.attached = attached.get(pkg).map(|ls| ls.iter().map(|l| l.as_str().to_string()).collect()).unwrap_or_default();
        }
        v1::ShizukuAppList { apps: apps.into_values().collect(), note }
    }
}

/// Runs and restarts the server of `level` until it is stopped, gives up (5 failures without
/// a 10-minute stable run) or reports its level unavailable.
fn supervise(me: Weak<Shizuku>, level: Level, stop: Arc<AtomicBool>) {
    let mut failures = 0u32;
    loop {
        let Some(sz) = me.upgrade() else { return };
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let setup = sz.setup(level);
        let started = Instant::now();
        let problem = match setup.spawner.spawn(&setup.spec) {
            Err(e) => e.reason,
            Ok(sp) => {
                let weak = me.clone();
                let handler: Handler = Arc::new(move |lvl, op, m| match weak.upgrade() {
                    Some(s) => s.on_server(lvl, op, m),
                    None => Err(err(ErrorCode::DaemonUnavailable, op, "daemon shutting down")),
                });
                let (link, thread) = Link::start(level, sp.input, sp.frames, handler);
                {
                    let mut s = lock(&sz.slots[&level]);
                    if stop.load(Ordering::SeqCst) {
                        let mut c = sp.control;
                        c.kill();
                        return;
                    }
                    s.link = Some(link);
                    s.control = Some(sp.control);
                    s.pid = sp.pid;
                    s.started_ms = now_ms();
                }
                info!("shizuku {} server started (pid {})", level.as_str(), sp.pid);
                drop(sz);
                let _ = thread.join();
                let Some(s2) = me.upgrade() else { return };
                let mut s = lock(&s2.slots[&level]);
                s.link = None;
                let status = s.control.as_mut().and_then(|c| c.exited()).unwrap_or_else(|| "killed".into());
                if let Some(mut c) = s.control.take() {
                    c.kill();
                }
                drop(s);
                s2.sweep();
                format!("server exited ({status}); see logs/shizuku-{}.log", level.as_str())
            }
        };
        let Some(sz) = me.upgrade() else { return };
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let unavailable = lock(&sz.setup(level).unavailable).clone();
        let mut s = lock(&sz.slots[&level]);
        if let Some(why) = unavailable {
            warn!("shizuku {} level unavailable: {why}", level.as_str());
            s.state = "unavailable";
            s.problem = why;
            s.stop = None;
            drop(s);
            sz.sweep();
            return;
        }
        if started.elapsed() > STABLE_RUN {
            failures = 0;
        }
        failures += 1;
        warn!("shizuku {} server: {problem} (failure {failures}/{MAX_FAILURES})", level.as_str());
        if failures >= MAX_FAILURES {
            s.state = "failed";
            s.problem = problem;
            s.stop = None;
            return;
        }
        s.state = "starting";
        s.problem = problem;
        drop(s);
        drop(sz);
        let backoff = Duration::from_secs(1 << failures.min(5));
        let until = Instant::now() + backoff;
        while Instant::now() < until {
            if stop.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests;
