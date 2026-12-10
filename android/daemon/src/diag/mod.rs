//! Diagnostics (M5): the source layer (docs/DIAGNOSTICS.md).
//!
//! Commands never talk to Android directly. Each `diag.<topic>` operation is answered by a
//! chain of [`Source`]s tried in order; the first that answers wins, the others are
//! fallbacks. The chain in effect for a topic is, from strongest to weakest:
//!
//! 1. runtime: `diag.sources.set`, persisted in `<state>/sources.json` ([`store`]);
//! 2. config: `source.<topic> = a,b,c` in daemon.conf;
//! 3. the built-in default ([`Topic::default_chain`]), which prefers what Android reports.
//!
//! Unknown names in a runtime or config chain are skipped with a warning, never fatal; a chain
//! left empty by that falls back to the next level. `DiagRequest.source` forces one source
//! (it must be a valid source for the topic). Every answer carries [`v1::DiagMeta`]: the
//! source that answered, every attempt (with its error) and the elapsed time.
//!
//! Sources: `props` ([`props`]), `sysfs` ([`sysfs`]), `dumpsys` ([`dumpsys`]), `android` (the
//! framework helper) and `module:<pkg>` (an enabled root module declaring the topic) in
//! [`adapters`]. Filtering (properties prefix, services substring), sorting and redaction for
//! app peers happen here, after the source answered, so every source is treated alike.

pub mod adapters;
pub mod dumpsys;
pub mod props;
pub mod store;
pub mod sysfs;

use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request, response::Result as R};

use crate::warn;

/// Prefix of module source names: `module:<package>`.
pub const MODULE_SOURCE_PREFIX: &str = "module:";
/// Built-in source names.
pub const ANDROID: &str = "android";
pub const SYSFS: &str = "sysfs";
pub const PROPS: &str = "props";
pub const DUMPSYS: &str = "dumpsys";

/// A diagnostics topic (`diag.<topic>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Topic {
    Security,
    Properties,
    Mounts,
    Services,
    Battery,
    Thermal,
    Display,
    Storage,
    Network,
}

impl Topic {
    pub const ALL: [Topic; 9] = [Topic::Security, Topic::Properties, Topic::Mounts, Topic::Services, Topic::Battery, Topic::Thermal, Topic::Display, Topic::Storage, Topic::Network];

    pub fn name(self) -> &'static str {
        match self {
            Topic::Security => "security",
            Topic::Properties => "properties",
            Topic::Mounts => "mounts",
            Topic::Services => "services",
            Topic::Battery => "battery",
            Topic::Thermal => "thermal",
            Topic::Display => "display",
            Topic::Storage => "storage",
            Topic::Network => "network",
        }
    }

    pub fn parse(s: &str) -> Option<Topic> {
        Topic::ALL.into_iter().find(|t| t.name() == s)
    }

    /// The topic of an operation `diag.<topic>`.
    pub fn of_operation(op: &str) -> Option<Topic> {
        op.strip_prefix("diag.").and_then(Topic::parse)
    }

    pub fn operation(self) -> String {
        format!("diag.{}", self.name())
    }

    /// Built-in chain: prefer what Android itself reports, fall back to the kernel, and use
    /// dumpsys only as the last resort.
    pub fn default_chain(self) -> &'static [&'static str] {
        match self {
            Topic::Security | Topic::Properties => &[PROPS],
            Topic::Mounts => &[SYSFS],
            Topic::Services => &[ANDROID, DUMPSYS],
            // Battery: the kernel's power_supply data is complete (health, temperature, voltage,
            // cycles, capacity); the framework's ACTION_BATTERY_CHANGED sticky intent is not
            // reachable from app_process on Android 16, so android comes second.
            Topic::Battery => &[SYSFS, ANDROID, DUMPSYS],
            Topic::Thermal => &[ANDROID, SYSFS, DUMPSYS],
            Topic::Display => &[ANDROID],
            Topic::Storage | Topic::Network => &[ANDROID, SYSFS],
        }
    }

    /// Whether `r` is this topic's result message.
    pub fn matches(self, r: &R) -> bool {
        matches!(
            (self, r),
            (Topic::Security, R::DiagSecurity(_))
                | (Topic::Properties, R::DiagProperties(_))
                | (Topic::Mounts, R::DiagMounts(_))
                | (Topic::Services, R::DiagServices(_))
                | (Topic::Battery, R::DiagBattery(_))
                | (Topic::Thermal, R::DiagThermal(_))
                | (Topic::Display, R::DiagDisplay(_))
                | (Topic::Storage, R::DiagStorage(_))
                | (Topic::Network, R::DiagNetwork(_))
        )
    }

    /// Decodes this topic's result message from protobuf bytes (module sources).
    pub fn decode(self, bytes: &[u8]) -> Result<R, prost::DecodeError> {
        use prost::Message;
        Ok(match self {
            Topic::Security => R::DiagSecurity(v1::SecurityInfo::decode(bytes)?),
            Topic::Properties => R::DiagProperties(v1::PropertyList::decode(bytes)?),
            Topic::Mounts => R::DiagMounts(v1::MountList::decode(bytes)?),
            Topic::Services => R::DiagServices(v1::ServiceList::decode(bytes)?),
            Topic::Battery => R::DiagBattery(v1::BatteryInfo::decode(bytes)?),
            Topic::Thermal => R::DiagThermal(v1::ThermalInfo::decode(bytes)?),
            Topic::Display => R::DiagDisplay(v1::DisplayInfo::decode(bytes)?),
            Topic::Storage => R::DiagStorage(v1::StorageInfo::decode(bytes)?),
            Topic::Network => R::DiagNetwork(v1::NetworkInfo::decode(bytes)?),
        })
    }
}

/// Sets the `meta` field of a topic result (no-op for other results).
pub fn set_meta(r: &mut R, meta: v1::DiagMeta) {
    let m = Some(meta);
    match r {
        R::DiagSecurity(x) => x.meta = m,
        R::DiagProperties(x) => x.meta = m,
        R::DiagMounts(x) => x.meta = m,
        R::DiagServices(x) => x.meta = m,
        R::DiagBattery(x) => x.meta = m,
        R::DiagThermal(x) => x.meta = m,
        R::DiagDisplay(x) => x.meta = m,
        R::DiagStorage(x) => x.meta = m,
        R::DiagNetwork(x) => x.meta = m,
        _ => {}
    }
}

/// What a source gets for one call.
pub struct Ctx<'a> {
    /// The operation, e.g. `diag.battery` (for error reports).
    pub op: &'a str,
    pub topic: Topic,
    pub req: &'a v1::DiagRequest,
    /// Peer class from the handshake ("host", "root", "shell", "app", "manager").
    pub peer_class: &'a str,
}

impl Ctx<'_> {
    /// Whether identifiers must be withheld from this peer (ordinary apps only).
    pub fn redact(&self) -> bool {
        self.peer_class == "app"
    }
}

/// One source of diagnostics. Built-in sources have a fixed name; module sources are
/// provided by [`ModuleSources`].
pub trait Source: Send + Sync {
    fn name(&self) -> &str;
    fn topics(&self) -> &[Topic];
    /// Whether the source can work on this device right now (e.g. the framework helper is
    /// installed). An unavailable source in a chain is recorded as a failed attempt.
    fn available(&self) -> bool {
        true
    }
    /// Answers `ctx.topic` with that topic's result message (its `meta` is filled by the layer).
    fn fetch(&self, ctx: &Ctx<'_>) -> Result<R, ApiError>;
}

/// Root modules acting as sources (`module:<pkg>`): implemented by `modules::Modules`.
pub trait ModuleSources: Send + Sync {
    /// Enabled root modules (pinned signer intact) and the topics each declares.
    fn declared(&self) -> Vec<(String, Vec<Topic>)>;
    /// Calls the module's worker op `source.<topic>` with the serialized DiagRequest; returns
    /// the module's `ModuleResult.payload`.
    fn call_source(&self, package: &str, topic: Topic, payload: Vec<u8>) -> Result<Vec<u8>, ApiError>;
}

// ---------------------------------------------------------------- chain logic (pure)

/// The chain in effect for a topic and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub chain: Vec<String>,
    /// "runtime" | "config" | "default"
    pub configured_by: &'static str,
    /// Names skipped because no such source exists for the topic (logged by the caller).
    pub warnings: Vec<String>,
}

/// Picks the chain for `topic`: runtime > config > default. Names `known` rejects are skipped
/// (with a warning); a level whose chain ends up empty falls back to the next one. Duplicate
/// names keep their first position.
pub fn resolve(topic: Topic, runtime: Option<&[String]>, config: Option<&[String]>, known: &dyn Fn(&str) -> bool) -> Resolved {
    let mut warnings = Vec::new();
    for (level, chain) in [("runtime", runtime), ("config", config)] {
        let Some(chain) = chain else { continue };
        let mut out: Vec<String> = Vec::new();
        for n in chain {
            if !known(n) {
                warnings.push(format!("{level} chain for {}: unknown source `{n}` skipped", topic.name()));
            } else if !out.contains(n) {
                out.push(n.clone());
            }
        }
        if !out.is_empty() {
            return Resolved { chain: out, configured_by: level, warnings };
        }
        if !chain.is_empty() {
            warnings.push(format!("{level} chain for {} has no usable source; using the next level", topic.name()));
        }
    }
    Resolved { chain: topic.default_chain().iter().map(|s| s.to_string()).collect(), configured_by: "default", warnings }
}

/// Tries `chain` in order. Returns the first answer and every attempt (the last one is the
/// source that answered), or, when every source failed, one error listing each attempt. The
/// error keeps the code of the last failure.
pub fn run_chain<F>(op: &str, chain: &[String], mut fetch: F) -> Result<(R, Vec<v1::DiagAttempt>), ApiError>
where
    F: FnMut(&str) -> Result<R, ApiError>,
{
    let mut attempts = Vec::new();
    let mut last: Option<ApiError> = None;
    for name in chain {
        match fetch(name) {
            Ok(r) => {
                attempts.push(v1::DiagAttempt { source: name.clone(), error: String::new() });
                return Ok((r, attempts));
            }
            Err(e) => {
                attempts.push(v1::DiagAttempt { source: name.clone(), error: attempt_error(&e) });
                last = Some(e);
            }
        }
    }
    let code = last.map(|e| e.code).unwrap_or(ErrorCode::UnsupportedOperation);
    let tried = if attempts.is_empty() { "no source configured".to_string() } else { attempts.iter().map(|a| format!("{}: {}", a.source, a.error)).collect::<Vec<_>>().join("; ") };
    Err(ApiError::new(code, op, format!("no source could answer ({tried})")).backend("diag"))
}

fn attempt_error(e: &ApiError) -> String {
    format!("{} {}", e.code.as_str(), e.reason)
}

/// Topic-independent post-processing applied to every answer: filter, sort, redaction.
pub fn post_process(r: &mut R, filter: &str, redact: bool) {
    match r {
        R::DiagProperties(p) => {
            if !filter.is_empty() {
                p.properties.retain(|x| x.name.starts_with(filter));
                p.redacted.retain(|n| n.starts_with(filter));
            }
            if redact {
                let (hidden, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut p.properties).into_iter().partition(|x| props::is_identifier(&x.name));
                p.properties = kept;
                p.redacted.extend(hidden.into_iter().map(|x| x.name));
            }
            p.properties.sort_by(|a, b| a.name.cmp(&b.name));
            p.properties.dedup_by(|a, b| a.name == b.name);
            p.redacted.sort();
            p.redacted.dedup();
        }
        R::DiagServices(s) => {
            if !filter.is_empty() {
                let f = filter.to_ascii_lowercase();
                s.services.retain(|x| x.name.to_ascii_lowercase().contains(&f) || x.interface.to_ascii_lowercase().contains(&f));
            }
            s.services.sort_by(|a, b| a.name.cmp(&b.name));
        }
        R::DiagNetwork(n) if redact => {
            for i in &mut n.interfaces {
                i.mac.clear();
            }
            n.wifi_ssid.clear();
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- service

/// Everything the source layer needs; built once by the daemon.
pub struct DiagConfig {
    pub sources: Vec<Box<dyn Source>>,
    pub modules: Option<Box<dyn ModuleSources>>,
    /// `source.<topic>` from daemon.conf (topic name -> chain).
    pub config_chains: BTreeMap<String, Vec<String>>,
    /// `<state>/sources.json`; `None` keeps runtime chains in memory only.
    pub store_path: Option<std::path::PathBuf>,
}

fn topic_chains(chains: BTreeMap<String, Vec<String>>) -> (BTreeMap<Topic, Vec<String>>, Vec<String>) {
    let mut config = BTreeMap::new();
    let mut warnings = Vec::new();
    for (t, chain) in chains {
        match Topic::parse(&t) {
            Some(topic) => {
                config.insert(topic, chain);
            }
            None => warnings.push(format!("config: source.{t}: unknown diagnostics topic ignored")),
        }
    }
    (config, warnings)
}

pub struct Diag {
    sources: Vec<Box<dyn Source>>,
    modules: Option<Box<dyn ModuleSources>>,
    /// `source.<topic>` from the config; replaced by a settings reload ([`Diag::set_config_chains`]).
    config: RwLock<BTreeMap<Topic, Vec<String>>>,
    store: Mutex<store::Store>,
    /// Warnings already logged (unknown names are reported once, not on every call).
    warned: Mutex<HashSet<String>>,
}

impl Diag {
    /// Builds the layer. Returns warnings to log (corrupt store, unknown config topics).
    pub fn new(c: DiagConfig) -> (Self, Vec<String>) {
        let (store, mut warnings) = store::Store::load(c.store_path);
        let (config, w) = topic_chains(c.config_chains);
        warnings.extend(w);
        let d = Self { sources: c.sources, modules: c.modules, config: RwLock::new(config), store: Mutex::new(store), warned: Mutex::new(HashSet::new()) };
        (d, warnings)
    }

    /// Replaces the config chains (`source.<topic>` lines) after a settings reload. Runtime
    /// chains from `diag.sources.set` still win. Returns warnings (unknown topics).
    pub fn set_config_chains(&self, chains: BTreeMap<String, Vec<String>>) -> Vec<String> {
        let (config, warnings) = topic_chains(chains);
        *self.config.write().unwrap_or_else(|p| p.into_inner()) = config;
        warnings
    }

    fn builtin(&self, name: &str, topic: Topic) -> Option<&dyn Source> {
        self.sources.iter().find(|s| s.name() == name && s.topics().contains(&topic)).map(|s| s.as_ref())
    }

    fn module_declared(&self) -> Vec<(String, Vec<Topic>)> {
        self.modules.as_ref().map(|m| m.declared()).unwrap_or_default()
    }

    /// Whether `name` is a source for `topic` (built-in or an enabled module declaring it).
    fn known(&self, name: &str, topic: Topic, declared: &[(String, Vec<Topic>)]) -> bool {
        match name.strip_prefix(MODULE_SOURCE_PREFIX) {
            Some(pkg) => declared.iter().any(|(p, t)| p == pkg && t.contains(&topic)),
            None => self.builtin(name, topic).is_some(),
        }
    }

    fn resolve(&self, topic: Topic, declared: &[(String, Vec<Topic>)]) -> Resolved {
        let runtime = self.store.lock().unwrap_or_else(|p| p.into_inner()).chain(topic.name()).map(|c| c.to_vec());
        let config = self.config.read().unwrap_or_else(|p| p.into_inner()).get(&topic).cloned();
        let r = resolve(topic, runtime.as_deref(), config.as_deref(), &|n| self.known(n, topic, declared));
        let mut warned = self.warned.lock().unwrap_or_else(|p| p.into_inner());
        for w in &r.warnings {
            if warned.insert(w.clone()) {
                warn!("diag: {w}");
            }
        }
        r
    }

    fn available(&self, topic: Topic, declared: &[(String, Vec<Topic>)]) -> Vec<String> {
        let mut out: Vec<String> = self.sources.iter().filter(|s| s.topics().contains(&topic) && s.available()).map(|s| s.name().to_string()).collect();
        out.extend(declared.iter().filter(|(_, t)| t.contains(&topic)).map(|(p, _)| format!("{MODULE_SOURCE_PREFIX}{p}")));
        out
    }

    fn fetch_one(&self, name: &str, ctx: &Ctx<'_>) -> Result<R, ApiError> {
        let r = match name.strip_prefix(MODULE_SOURCE_PREFIX) {
            Some(pkg) => {
                let m = self.modules.as_ref().ok_or_else(|| ApiError::new(ErrorCode::UnsupportedOperation, ctx.op, "module sources are not available"))?;
                adapters::module_fetch(m.as_ref(), pkg, ctx)?
            }
            None => {
                let s = self.builtin(name, ctx.topic).ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, ctx.op, format!("`{name}` is not a source for {}", ctx.topic.name())))?;
                if !s.available() {
                    return Err(ApiError::new(ErrorCode::CapabilityUnavailable, ctx.op, "source not available on this device").backend(name));
                }
                s.fetch(ctx)?
            }
        };
        if !ctx.topic.matches(&r) {
            return Err(ApiError::new(ErrorCode::Internal, ctx.op, "source answered with the wrong result type").backend(name));
        }
        Ok(r)
    }

    /// Serves `diag.<topic>`, `diag.sources` and `diag.sources.set`.
    pub fn handle(&self, req: &v1::Request, peer_class: &str) -> Result<R, ApiError> {
        let op = req.operation.as_str();
        match (op, &req.body) {
            ("diag.sources", _) => return Ok(R::DiagSources(self.list())),
            ("diag.sources.set", Some(request::Body::DiagSourcesSet(s))) => return self.set(op, s).map(R::DiagSources),
            ("diag.sources.set", _) => return Err(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation")),
            _ => {}
        }
        let topic = Topic::of_operation(op).ok_or_else(|| ApiError::new(ErrorCode::UnsupportedOperation, op, "unknown diagnostics topic"))?;
        let diag_req = match &req.body {
            Some(request::Body::Diag(d)) => d.clone(),
            None => v1::DiagRequest::default(),
            Some(_) => return Err(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation")),
        };
        self.query(op, topic, &diag_req, peer_class)
    }

    /// One topic query through its chain (or the forced source).
    pub fn query(&self, op: &str, topic: Topic, req: &v1::DiagRequest, peer_class: &str) -> Result<R, ApiError> {
        let start = Instant::now();
        let declared = self.module_declared();
        let chain = if req.source.is_empty() {
            self.resolve(topic, &declared).chain
        } else if self.known(&req.source, topic, &declared) {
            vec![req.source.clone()]
        } else {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("`{}` is not a source for {} (available: {})", req.source, topic.name(), self.available(topic, &declared).join(", "))).target(&req.source));
        };
        let ctx = Ctx { op, topic, req, peer_class };
        let (mut r, attempts) = run_chain(op, &chain, |name| self.fetch_one(name, &ctx))?;
        post_process(&mut r, &req.filter, ctx.redact());
        let source = attempts.last().map(|a| a.source.clone()).unwrap_or_default();
        set_meta(&mut r, v1::DiagMeta { source, attempts, elapsed_ms: start.elapsed().as_millis() as u64 });
        Ok(r)
    }

    /// `diag.sources`: chain, available sources and origin for every topic.
    pub fn list(&self) -> v1::SourceList {
        let declared = self.module_declared();
        let topics = Topic::ALL
            .into_iter()
            .map(|t| {
                let r = self.resolve(t, &declared);
                v1::TopicSources { topic: t.name().into(), chain: r.chain, available: self.available(t, &declared), configured_by: r.configured_by.into() }
            })
            .collect();
        v1::SourceList { topics }
    }

    /// `diag.sources.set`: validates and stores a runtime chain (empty = remove it).
    pub fn set(&self, op: &str, s: &v1::DiagSourcesSetRequest) -> Result<v1::SourceList, ApiError> {
        let topic = Topic::parse(&s.topic).ok_or_else(|| ApiError::new(ErrorCode::InvalidRequest, op, format!("unknown topic `{}` (topics: {})", s.topic, Topic::ALL.map(|t| t.name()).join(", "))).target(&s.topic))?;
        let declared = self.module_declared();
        validate_chain(op, topic, &s.chain, &|n| self.known(n, topic, &declared))?;
        {
            let mut st = self.store.lock().unwrap_or_else(|p| p.into_inner());
            st.set(topic.name(), s.chain.clone()).map_err(|e| ApiError::new(ErrorCode::Internal, op, format!("cannot save sources.json: {e}")).backend("diag"))?;
        }
        if s.chain.is_empty() {
            crate::info!("diag: runtime chain for {} removed", topic.name());
        } else {
            crate::info!("diag: runtime chain for {} = {}", topic.name(), s.chain.join(","));
        }
        Ok(self.list())
    }
}

/// Checks a chain for `diag.sources.set`: every name must be a source for the topic, no
/// duplicates. (Config/runtime chains are lenient instead; see [`resolve`].)
pub fn validate_chain(op: &str, topic: Topic, chain: &[String], known: &dyn Fn(&str) -> bool) -> Result<(), ApiError> {
    for (i, n) in chain.iter().enumerate() {
        if chain[..i].contains(n) {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("source `{n}` is listed twice")).target(n));
        }
        if !known(n) {
            let why = if n.starts_with(MODULE_SOURCE_PREFIX) {
                format!("`{n}` is not an enabled root module declaring the topic {} (meta-data rhizome.module.sources)", topic.name())
            } else {
                format!("`{n}` is not a source for {}", topic.name())
            };
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, why).target(n));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A fake source: answers a battery level, or fails with `fail`.
    struct Fake {
        name: &'static str,
        topics: Vec<Topic>,
        level: u32,
        fail: Option<ErrorCode>,
        up: bool,
        calls: Arc<AtomicUsize>,
    }

    impl Source for Fake {
        fn name(&self) -> &str {
            self.name
        }
        fn topics(&self) -> &[Topic] {
            &self.topics
        }
        fn available(&self) -> bool {
            self.up
        }
        fn fetch(&self, ctx: &Ctx<'_>) -> Result<R, ApiError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(code) = self.fail {
                return Err(ApiError::new(code, ctx.op, format!("{} failed", self.name)));
            }
            Ok(match ctx.topic {
                Topic::Properties => R::DiagProperties(v1::PropertyList {
                    properties: vec![
                        v1::Property { name: "ro.serialno".into(), value: "ABC".into() },
                        v1::Property { name: "ro.build.type".into(), value: "user".into() },
                        v1::Property { name: "persist.vendor.wifi.address".into(), value: "aa:bb".into() },
                    ],
                    ..Default::default()
                }),
                Topic::Network => R::DiagNetwork(v1::NetworkInfo {
                    wifi_ssid: "home".into(),
                    interfaces: vec![v1::NetInterface { name: "wlan0".into(), mac: "aa:bb:cc:dd:ee:ff".into(), ..Default::default() }],
                    ..Default::default()
                }),
                Topic::Display => R::DiagBattery(v1::BatteryInfo::default()), // wrong type on purpose
                _ => R::DiagBattery(v1::BatteryInfo { level_percent: self.level, ..Default::default() }),
            })
        }
    }

    fn fake(name: &'static str, level: u32, fail: Option<ErrorCode>) -> Fake {
        Fake { name, topics: vec![Topic::Battery, Topic::Properties, Topic::Network, Topic::Display, Topic::Thermal], level, fail, up: true, calls: Arc::default() }
    }

    struct Mods(Vec<(String, Vec<Topic>)>);
    impl ModuleSources for Mods {
        fn declared(&self) -> Vec<(String, Vec<Topic>)> {
            self.0.clone()
        }
        fn call_source(&self, package: &str, topic: Topic, payload: Vec<u8>) -> Result<Vec<u8>, ApiError> {
            use prost::Message;
            let req = v1::DiagRequest::decode(payload.as_slice()).unwrap();
            assert_eq!(topic, Topic::Battery);
            if package == "com.bad.mod" {
                return Ok(vec![0xff, 0xff, 0xff]);
            }
            // echo the filter through `technology` to prove the request arrived
            Ok(v1::BatteryInfo { level_percent: 42, technology: req.filter, ..Default::default() }.encode_to_vec())
        }
    }

    fn diag(sources: Vec<Fake>, config: &[(&str, &str)], store: Option<std::path::PathBuf>) -> Diag {
        let (d, _) = Diag::new(DiagConfig {
            sources: sources.into_iter().map(|s| Box::new(s) as Box<dyn Source>).collect(),
            modules: Some(Box::new(Mods(vec![("dev.rhizome.batt".into(), vec![Topic::Battery]), ("com.bad.mod".into(), vec![Topic::Battery])]))),
            config_chains: config.iter().map(|(t, c)| (t.to_string(), c.split(',').map(String::from).collect())).collect(),
            store_path: store,
        });
        d
    }

    fn req(op: &str, source: &str, filter: &str) -> v1::Request {
        v1::Request { request_id: "1".into(), operation: op.into(), device: String::new(), body: Some(request::Body::Diag(v1::DiagRequest { source: source.into(), filter: filter.into() })) }
    }

    fn battery(r: R) -> v1::BatteryInfo {
        match r {
            R::DiagBattery(b) => b,
            other => panic!("{other:?}"),
        }
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn config_chains_can_be_replaced_live() {
        let d = diag(vec![fake("sysfs", 1, None), fake("android", 2, None)], &[("battery", "android")], None);
        assert_eq!(d.resolve(Topic::Battery, &[]).chain, strings(&["android"]));
        let w = d.set_config_chains([("battery".to_string(), strings(&["sysfs"])), ("weather".to_string(), strings(&["sysfs"]))].into_iter().collect());
        assert_eq!(w.len(), 1, "{w:?}");
        let r = d.resolve(Topic::Battery, &[]);
        assert_eq!((r.chain, r.configured_by), (strings(&["sysfs"]), "config"));
        d.set_config_chains(BTreeMap::new());
        assert_eq!(d.resolve(Topic::Battery, &[]).configured_by, "default");
    }

    #[test]
    fn resolution_order_runtime_config_default() {
        let known = |n: &str| ["android", "sysfs", "dumpsys"].contains(&n);
        let rt = strings(&["sysfs"]);
        let cfg = strings(&["dumpsys", "android"]);
        let r = resolve(Topic::Battery, Some(&rt), Some(&cfg), &known);
        assert_eq!((r.chain, r.configured_by), (rt.clone(), "runtime"));
        let r = resolve(Topic::Battery, None, Some(&cfg), &known);
        assert_eq!((r.chain, r.configured_by), (cfg.clone(), "config"));
        let r = resolve(Topic::Battery, None, None, &known);
        assert_eq!((r.chain, r.configured_by), (strings(&["sysfs", "android", "dumpsys"]), "default"));
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn unknown_names_are_skipped_never_fatal() {
        let known = |n: &str| ["android", "sysfs"].contains(&n);
        let r = resolve(Topic::Battery, None, Some(&strings(&["nope", "sysfs", "sysfs", "module:x.y"])), &known);
        assert_eq!(r.chain, strings(&["sysfs"]));
        assert_eq!(r.configured_by, "config");
        assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
        // A runtime chain with nothing usable falls back to config, then default.
        let r = resolve(Topic::Battery, Some(&strings(&["module:gone.mod"])), None, &known);
        assert_eq!(r.configured_by, "default");
        assert_eq!(r.warnings.len(), 2);
    }

    #[test]
    fn fallback_records_every_attempt() {
        let d = diag(vec![fake("android", 1, Some(ErrorCode::UnsupportedOperation)), fake("sysfs", 77, None), fake("dumpsys", 3, None)], &[("battery", "android,sysfs,dumpsys")], None);
        let b = battery(d.handle(&req("diag.battery", "", ""), "host").unwrap());
        assert_eq!(b.level_percent, 77);
        let m = b.meta.unwrap();
        assert_eq!(m.source, "sysfs");
        assert_eq!(m.attempts.len(), 2);
        assert_eq!(m.attempts[0].source, "android");
        assert!(m.attempts[0].error.contains("UNSUPPORTED_OPERATION") && m.attempts[0].error.contains("android failed"), "{:?}", m.attempts);
        assert_eq!(m.attempts[1], v1::DiagAttempt { source: "sysfs".into(), error: String::new() });
    }

    #[test]
    fn unavailable_and_wrong_type_sources_fall_through() {
        let mut a = fake("android", 1, None);
        a.up = false;
        let d = diag(vec![a, fake("sysfs", 5, None)], &[("battery", "android,sysfs")], None);
        let b = battery(d.handle(&req("diag.battery", "", ""), "host").unwrap());
        assert_eq!(b.meta.unwrap().attempts[0].error, "CAPABILITY_UNAVAILABLE source not available on this device");
        // display: the only source answers with a battery message -> INTERNAL, listed.
        let e = d.handle(&req("diag.display", "", ""), "host").unwrap_err();
        assert!(e.reason.contains("android"), "{}", e.reason);
    }

    #[test]
    fn all_fail_error_lists_every_attempt() {
        let d = diag(vec![fake("android", 0, Some(ErrorCode::Timeout)), fake("sysfs", 0, Some(ErrorCode::NotFound)), fake("dumpsys", 0, Some(ErrorCode::Internal))], &[], None);
        let e = d.handle(&req("diag.battery", "", ""), "host").unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal, "code of the last failure");
        for s in ["android: TIMEOUT", "sysfs: NOT_FOUND", "dumpsys: INTERNAL"] {
            assert!(e.reason.contains(s), "{}", e.reason);
        }
        assert_eq!(e.operation, "diag.battery");
    }

    #[test]
    fn forced_source_is_used_alone_and_must_be_valid() {
        let sysfs = fake("sysfs", 9, None);
        let android = fake("android", 1, None);
        let calls = android.calls.clone();
        let d = diag(vec![android, sysfs, fake("dumpsys", 3, None)], &[], None);
        let b = battery(d.handle(&req("diag.battery", "dumpsys", ""), "host").unwrap());
        assert_eq!(b.level_percent, 3);
        assert_eq!(b.meta.unwrap().attempts.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "chain not consulted");
        for bad in ["nope", "props", "module:not.enabled"] {
            let e = d.handle(&req("diag.battery", bad, ""), "host").unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidRequest, "{bad}");
        }
        // A forced source that fails reports its error (no fallback).
        let d = diag(vec![fake("android", 1, Some(ErrorCode::Timeout)), fake("sysfs", 2, None)], &[], None);
        assert_eq!(d.handle(&req("diag.battery", "android", ""), "host").unwrap_err().code, ErrorCode::Timeout);
    }

    #[test]
    fn config_chain_applies_and_unknown_config_topic_warns() {
        let (d, w) = Diag::new(DiagConfig {
            sources: vec![Box::new(fake("android", 1, None)), Box::new(fake("sysfs", 2, None))],
            modules: None,
            config_chains: [("battery".to_string(), strings(&["sysfs", "bogus"])), ("weather".to_string(), strings(&["sysfs"]))].into_iter().collect(),
            store_path: None,
        });
        assert_eq!(w.len(), 1, "{w:?}");
        let b = battery(d.handle(&req("diag.battery", "", ""), "host").unwrap());
        assert_eq!(b.meta.unwrap().source, "sysfs");
        let l = d.list();
        let t = l.topics.iter().find(|t| t.topic == "battery").unwrap();
        assert_eq!((t.chain.clone(), t.configured_by.as_str()), (strings(&["sysfs"]), "config"));
        assert_eq!(l.topics.len(), 9);
    }

    #[test]
    fn module_sources_are_used_only_in_the_chain_and_decoded() {
        let d = diag(vec![fake("android", 1, None)], &[], None);
        // Not in the default chain: android answers.
        assert_eq!(battery(d.handle(&req("diag.battery", "", ""), "host").unwrap()).level_percent, 1);
        let set = |chain: &[&str]| d.set("diag.sources.set", &v1::DiagSourcesSetRequest { topic: "battery".into(), chain: strings(chain) });
        set(&["module:dev.rhizome.batt", "android"]).unwrap();
        let b = battery(d.handle(&req("diag.battery", "", "flt"), "host").unwrap());
        assert_eq!((b.level_percent, b.technology.as_str()), (42, "flt"));
        assert_eq!(b.meta.unwrap().source, "module:dev.rhizome.batt");
        // A module answering garbage falls through to the next source.
        set(&["module:com.bad.mod", "android"]).unwrap();
        let b = battery(d.handle(&req("diag.battery", "", ""), "host").unwrap());
        let m = b.meta.unwrap();
        assert_eq!(m.source, "android");
        assert!(m.attempts[0].error.contains("cannot decode"), "{:?}", m.attempts);
        // Validation: a module not declaring the topic, unknown names, duplicates.
        for bad in [&["module:dev.rhizome.other"][..], &["sysfs"], &["android", "android"], &["module:dev.rhizome.batt"][..]] {
            let r = d.set("diag.sources.set", &v1::DiagSourcesSetRequest { topic: if bad[0] == "module:dev.rhizome.batt" { "thermal".into() } else { "battery".into() }, chain: strings(bad) });
            assert_eq!(r.unwrap_err().code, ErrorCode::InvalidRequest, "{bad:?}");
        }
        assert_eq!(d.set("diag.sources.set", &v1::DiagSourcesSetRequest { topic: "weather".into(), chain: vec![] }).unwrap_err().code, ErrorCode::InvalidRequest);
        // Reset.
        let l = set(&[]).unwrap();
        assert_eq!(l.topics.iter().find(|t| t.topic == "battery").unwrap().configured_by, "default");
        let avail = &l.topics.iter().find(|t| t.topic == "battery").unwrap().available;
        assert_eq!(*avail, strings(&["android", "module:dev.rhizome.batt", "module:com.bad.mod"]));
    }

    #[test]
    fn runtime_chain_persists() {
        let dir = std::env::temp_dir().join(format!("rhizome-diag-{}-{}", std::process::id(), line!()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("sources.json");
        let _ = std::fs::remove_file(&path);
        let d = diag(vec![fake("android", 1, None), fake("sysfs", 2, None)], &[("battery", "android")], Some(path.clone()));
        d.set("diag.sources.set", &v1::DiagSourcesSetRequest { topic: "battery".into(), chain: strings(&["sysfs"]) }).unwrap();
        drop(d);
        let d = diag(vec![fake("android", 1, None), fake("sysfs", 2, None)], &[("battery", "android")], Some(path.clone()));
        let b = battery(d.handle(&req("diag.battery", "", ""), "host").unwrap());
        assert_eq!(b.meta.unwrap().source, "sysfs", "runtime beats config");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redaction_for_app_peers_only() {
        let d = diag(vec![fake("props", 0, None)], &[("properties", "props"), ("network", "props")], None);
        let props_of = |class: &str, filter: &str| match d.handle(&req("diag.properties", "", filter), class).unwrap() {
            R::DiagProperties(p) => p,
            other => panic!("{other:?}"),
        };
        let app = props_of("app", "");
        assert_eq!(app.properties.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["ro.build.type"]);
        assert_eq!(app.redacted, strings(&["persist.vendor.wifi.address", "ro.serialno"]));
        for class in ["host", "root", "manager", "shell"] {
            let p = props_of(class, "");
            assert_eq!(p.properties.len(), 3, "{class}");
            assert!(p.redacted.is_empty());
            assert_eq!(p.properties[0].name, "persist.vendor.wifi.address", "sorted by name");
        }
        // prefix filter applies to both lists
        let f = props_of("app", "ro.");
        assert_eq!((f.properties.len(), f.redacted.clone()), (1, strings(&["ro.serialno"])));

        let net_of = |class: &str| match d.handle(&req("diag.network", "", ""), class).unwrap() {
            R::DiagNetwork(n) => n,
            other => panic!("{other:?}"),
        };
        let n = net_of("app");
        assert!(n.interfaces[0].mac.is_empty() && n.wifi_ssid.is_empty());
        let n = net_of("manager");
        assert_eq!(n.interfaces[0].mac, "aa:bb:cc:dd:ee:ff");
        assert_eq!(n.wifi_ssid, "home");
    }

    #[test]
    fn services_filter_is_a_case_insensitive_substring() {
        let mut r = R::DiagServices(v1::ServiceList {
            meta: None,
            services: vec![
                v1::Service { name: "window".into(), interface: "android.view.IWindowManager".into(), alive: true },
                v1::Service { name: "battery".into(), interface: String::new(), alive: true },
                v1::Service { name: "SurfaceFlinger".into(), interface: "android.ui.ISurfaceComposer".into(), alive: true },
            ],
        });
        post_process(&mut r, "surface", false);
        let R::DiagServices(s) = r else { unreachable!() };
        assert_eq!(s.services.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["SurfaceFlinger"]);
    }

    #[test]
    fn topics_and_defaults() {
        for t in Topic::ALL {
            assert_eq!(Topic::parse(t.name()), Some(t));
            assert_eq!(Topic::of_operation(&t.operation()), Some(t));
            assert!(rhizome_core::registry::lookup(&t.operation()).is_some(), "{t:?} has a registry row");
            assert!(!t.default_chain().is_empty());
        }
        assert_eq!(Topic::of_operation("diag.sources"), None);
        assert_eq!(Topic::Battery.default_chain(), &["sysfs", "android", "dumpsys"]);
        assert_eq!(Topic::Thermal.default_chain(), &["android", "sysfs", "dumpsys"]);
        assert_eq!(Topic::Security.default_chain(), &["props"]);
        assert_eq!(Topic::Services.default_chain(), &["android", "dumpsys"]);
        assert_eq!(Topic::Display.default_chain(), &["android"]);
    }

    #[test]
    fn no_body_is_a_plain_chain_query() {
        let d = diag(vec![fake("android", 6, None)], &[], None);
        let r = v1::Request { request_id: "1".into(), operation: "diag.battery".into(), device: String::new(), body: None };
        assert_eq!(battery(d.handle(&r, "host").unwrap()).level_percent, 6);
        let mut bad = r.clone();
        bad.body = Some(request::Body::DiagSourcesSet(Default::default()));
        assert_eq!(d.handle(&bad, "host").unwrap_err().code, ErrorCode::InvalidRequest);
    }
}
