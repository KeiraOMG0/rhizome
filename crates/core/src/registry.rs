//! Operation registry (A1): the single table of every operation the daemon serves.
//!
//! Each entry names the operation, the capability it requires (`None` = any authenticated
//! session), its tier, the request bodies it accepts, and the route (the
//! [`crate::session::DeviceBackend`] method) that serves it. Session dispatch, capability
//! checks and `capabilities.describe` are all driven by this table, so adding an operation
//! means adding one row here (plus its proto messages and backend code).

use rhizome_protocol::v1::request::Body;

use crate::capability::{Capability, Tier};

/// Which request-body variant a request carries. One arm per `Request.body` oneof arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    DeviceInfo,
    GrantsList,
    GrantSet,
    GrantRevoke,
    GrantDecide,
    AppsList,
    AppInfo,
    AppInstall,
    AppUninstall,
    AppSetEnabled,
    AppPermissionSet,
    AppStorage,
    AppStop,
    ProcessList,
    ProcessInfo,
    ProcessSignal,
    CapabilitiesDescribe,
    LogsRead,
    ModulesList,
    ModuleSetEnabled,
    ModuleCall,
    FsStat,
    FsList,
    FsPull,
}

impl BodyKind {
    pub fn of(body: &Body) -> Self {
        match body {
            Body::DeviceInfo(_) => BodyKind::DeviceInfo,
            Body::GrantsList(_) => BodyKind::GrantsList,
            Body::GrantSet(_) => BodyKind::GrantSet,
            Body::GrantRevoke(_) => BodyKind::GrantRevoke,
            Body::GrantDecide(_) => BodyKind::GrantDecide,
            Body::AppsList(_) => BodyKind::AppsList,
            Body::AppInfo(_) => BodyKind::AppInfo,
            Body::AppInstall(_) => BodyKind::AppInstall,
            Body::AppUninstall(_) => BodyKind::AppUninstall,
            Body::AppSetEnabled(_) => BodyKind::AppSetEnabled,
            Body::AppPermissionSet(_) => BodyKind::AppPermissionSet,
            Body::AppStorage(_) => BodyKind::AppStorage,
            Body::AppStop(_) => BodyKind::AppStop,
            Body::ProcessList(_) => BodyKind::ProcessList,
            Body::ProcessInfo(_) => BodyKind::ProcessInfo,
            Body::ProcessSignal(_) => BodyKind::ProcessSignal,
            Body::CapabilitiesDescribe(_) => BodyKind::CapabilitiesDescribe,
            Body::LogsRead(_) => BodyKind::LogsRead,
            Body::ModulesList(_) => BodyKind::ModulesList,
            Body::ModuleSetEnabled(_) => BodyKind::ModuleSetEnabled,
            Body::ModuleCall(_) => BodyKind::ModuleCall,
            Body::FsStat(_) => BodyKind::FsStat,
            Body::FsList(_) => BodyKind::FsList,
            Body::FsPull(_) => BodyKind::FsPull,
        }
    }
}

/// Which backend entry point serves an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// `DeviceBackend::device_info`
    DeviceInfo,
    /// `DeviceBackend::grants`
    Grants,
    /// `DeviceBackend::packages` (framework helper)
    Packages,
    /// `DeviceBackend::processes` (procfs)
    Processes,
    /// `DeviceBackend::files` (read-only filesystem, M4)
    Files,
    /// Answered by the session itself from the registry and the backend's detection.
    Describe,
    /// A streaming operation: `DeviceBackend::download` or `DeviceBackend::upload`,
    /// according to the row's [`StreamKind`].
    Stream,
}

/// Whether (and in which direction) an operation streams bytes (A4, docs/PROTOCOL.md
/// "Streaming"). Fixed per operation: a client knows from the operation name alone whether
/// StreamChunk frames follow, and the daemon never streams for a `None` operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// Request -> one Response.
    None,
    /// Request -> Response (metadata) -> StreamChunk* (daemon to host), the final one `last`.
    Download,
    /// Request -> StreamReady -> StreamChunk* (host to daemon), the final one `last` -> Response.
    Upload,
}

/// One registry row.
#[derive(Debug)]
pub struct OperationSpec {
    pub name: &'static str,
    /// Capability the session must hold; `None` = allowed for any authenticated session.
    pub capability: Option<Capability>,
    pub tier: Tier,
    /// Body variants accepted.
    pub bodies: &'static [BodyKind],
    /// Whether a request without a body is accepted (older clients send none for some reads).
    pub allow_no_body: bool,
    pub route: Route,
    /// Streaming kind. `Route::Stream` exactly when this is not `StreamKind::None`.
    pub stream: StreamKind,
}

impl OperationSpec {
    /// Whether `body` is acceptable for this operation.
    pub fn accepts(&self, body: Option<&Body>) -> bool {
        match body {
            None => self.allow_no_body,
            Some(b) => self.bodies.contains(&BodyKind::of(b)),
        }
    }
}

const fn op(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind], allow_no_body: bool, route: Route) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Standard, bodies, allow_no_body, route, stream: StreamKind::None }
}

const fn download(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind]) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Standard, bodies, allow_no_body: false, route: Route::Stream, stream: StreamKind::Download }
}

use BodyKind as B;
use Capability as C;

static OPERATIONS: &[OperationSpec] = &[
    op("device.info", Some(C::DeviceRead), &[B::DeviceInfo], true, Route::DeviceInfo),
    op("grants.list", Some(C::GrantsManage), &[B::GrantsList], true, Route::Grants),
    op("grants.set", Some(C::GrantsManage), &[B::GrantSet], false, Route::Grants),
    op("grants.revoke", Some(C::GrantsManage), &[B::GrantRevoke], false, Route::Grants),
    op("grants.decide", Some(C::GrantsManage), &[B::GrantDecide], false, Route::Grants),
    op("apps.list", Some(C::PackagesRead), &[B::AppsList], false, Route::Packages),
    op("apps.info", Some(C::PackagesRead), &[B::AppInfo], false, Route::Packages),
    op("apps.storage", Some(C::PackagesRead), &[B::AppStorage], false, Route::Packages),
    op("apps.install", Some(C::PackagesManage), &[B::AppInstall], false, Route::Packages),
    op("apps.uninstall", Some(C::PackagesManage), &[B::AppUninstall], false, Route::Packages),
    op("apps.enable", Some(C::PackagesManage), &[B::AppSetEnabled], false, Route::Packages),
    op("apps.disable", Some(C::PackagesManage), &[B::AppSetEnabled], false, Route::Packages),
    op("apps.permission", Some(C::PackagesManage), &[B::AppPermissionSet], false, Route::Packages),
    op("apps.stop", Some(C::ProcessControl), &[B::AppStop], false, Route::Packages),
    op("process.list", Some(C::ProcessRead), &[B::ProcessList], true, Route::Processes),
    op("process.info", Some(C::ProcessRead), &[B::ProcessInfo], false, Route::Processes),
    op("process.signal", Some(C::ProcessControl), &[B::ProcessSignal], false, Route::Processes),
    op("capabilities.describe", None, &[B::CapabilitiesDescribe], true, Route::Describe),
    download("logs.read", Some(C::LogsRead), &[B::LogsRead]),
    op("fs.stat", Some(C::FilesRead), &[B::FsStat], false, Route::Files),
    op("fs.list", Some(C::FilesRead), &[B::FsList], false, Route::Files),
    download("fs.pull", Some(C::FilesRead), &[B::FsPull]),
];

/// Every registered operation, in table order.
pub fn operations() -> &'static [OperationSpec] {
    OPERATIONS
}

/// Looks an operation up by name. `None` = this daemon does not implement it.
pub fn lookup(name: &str) -> Option<&'static OperationSpec> {
    OPERATIONS.iter().find(|o| o.name == name)
}

/// Streaming kind of a registered operation; `None` when unknown.
pub fn stream_kind(name: &str) -> Option<StreamKind> {
    lookup(name).map(|o| o.stream)
}

/// Names of the operations that require `cap`, in table order.
pub fn operations_for(cap: &Capability) -> Vec<&'static str> {
    OPERATIONS.iter().filter(|o| o.capability.as_ref() == Some(cap)).map(|o| o.name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhizome_protocol::v1;

    /// The pre-A1 hard-coded match in session.rs, kept verbatim as the reference.
    const LEGACY: &[(&str, &str)] = &[
        ("device.info", "device.read"),
        ("grants.list", "grants.manage"),
        ("grants.set", "grants.manage"),
        ("grants.revoke", "grants.manage"),
        ("grants.decide", "grants.manage"),
        ("apps.list", "packages.read"),
        ("apps.info", "packages.read"),
        ("apps.storage", "packages.read"),
        ("apps.install", "packages.manage"),
        ("apps.uninstall", "packages.manage"),
        ("apps.enable", "packages.manage"),
        ("apps.disable", "packages.manage"),
        ("apps.permission", "packages.manage"),
        ("apps.stop", "process.control"),
        ("process.list", "process.read"),
        ("process.info", "process.read"),
        ("process.signal", "process.control"),
    ];

    #[test]
    fn every_legacy_operation_keeps_its_capability() {
        for (name, cap) in LEGACY {
            let spec = lookup(name).unwrap_or_else(|| panic!("{name} missing from the registry"));
            assert_eq!(spec.capability.as_ref().map(|c| c.as_str()), Some(*cap), "{name}");
            assert_eq!(spec.tier, Tier::Standard, "{name}");
        }
        // Added since: capabilities.describe (A1), logs.read (A4), fs.stat/list/pull (M4).
        assert_eq!(OPERATIONS.len(), LEGACY.len() + 5);
        for o in OPERATIONS.iter().filter(|o| LEGACY.iter().any(|(n, _)| *n == o.name)) {
            assert_eq!(o.stream, StreamKind::None, "{} must not start streaming", o.name);
        }
    }

    #[test]
    fn unknown_operation_is_not_registered() {
        assert!(lookup("shell.exec").is_none());
        assert!(lookup("").is_none());
        assert!(lookup("device.info ").is_none());
    }

    #[test]
    fn names_are_unique() {
        for (i, a) in OPERATIONS.iter().enumerate() {
            assert!(OPERATIONS[i + 1..].iter().all(|b| b.name != a.name), "duplicate {}", a.name);
        }
    }

    #[test]
    fn describe_needs_no_capability() {
        let d = lookup("capabilities.describe").unwrap();
        assert_eq!(d.capability, None);
        assert_eq!(d.route, Route::Describe);
    }

    #[test]
    fn body_rules_match_the_legacy_dispatch() {
        // No body: allowed only for these reads (as before), plus describe.
        let no_body: Vec<_> = OPERATIONS.iter().filter(|o| o.accepts(None)).map(|o| o.name).collect();
        assert_eq!(no_body, vec!["device.info", "grants.list", "process.list", "capabilities.describe"]);

        let enable = Body::AppSetEnabled(v1::AppSetEnabledRequest::default());
        assert!(lookup("apps.enable").unwrap().accepts(Some(&enable)));
        assert!(lookup("apps.disable").unwrap().accepts(Some(&enable)));
        assert!(!lookup("apps.install").unwrap().accepts(Some(&enable)));

        let dev = Body::DeviceInfo(v1::DeviceInfoRequest {});
        assert!(lookup("device.info").unwrap().accepts(Some(&dev)));
        assert!(!lookup("process.list").unwrap().accepts(Some(&dev)));
        assert!(!lookup("grants.set").unwrap().accepts(None));

        // Each operation accepts exactly its own body kinds and nothing else.
        let all = [
            Body::DeviceInfo(Default::default()),
            Body::GrantsList(Default::default()),
            Body::GrantSet(Default::default()),
            Body::GrantRevoke(Default::default()),
            Body::GrantDecide(Default::default()),
            Body::AppsList(Default::default()),
            Body::AppInfo(Default::default()),
            Body::AppInstall(Default::default()),
            Body::AppUninstall(Default::default()),
            Body::AppSetEnabled(Default::default()),
            Body::AppPermissionSet(Default::default()),
            Body::AppStorage(Default::default()),
            Body::AppStop(Default::default()),
            Body::ProcessList(Default::default()),
            Body::ProcessInfo(Default::default()),
            Body::ProcessSignal(Default::default()),
            Body::CapabilitiesDescribe(Default::default()),
            Body::LogsRead(Default::default()),
            Body::FsStat(Default::default()),
            Body::FsList(Default::default()),
            Body::FsPull(Default::default()),
        ];
        for o in OPERATIONS {
            let accepted = all.iter().filter(|b| o.accepts(Some(b))).count();
            assert_eq!(accepted, o.bodies.len(), "{}", o.name);
        }
    }

    #[test]
    fn operations_for_lists_registry_rows() {
        assert_eq!(operations_for(&Capability::ProcessControl), vec!["apps.stop", "process.signal"]);
        assert_eq!(operations_for(&Capability::DeviceRead), vec!["device.info"]);
        assert_eq!(operations_for(&Capability::FilesRead), vec!["fs.stat", "fs.list", "fs.pull"]);
        assert!(operations_for(&Capability::FilesWrite).is_empty());
        assert_eq!(operations_for(&Capability::LogsRead), vec!["logs.read"]);
    }

    #[test]
    fn stream_route_matches_stream_kind() {
        for o in OPERATIONS {
            assert_eq!(o.route == Route::Stream, o.stream != StreamKind::None, "{}", o.name);
        }
        let l = lookup("logs.read").unwrap();
        assert_eq!(l.stream, StreamKind::Download);
        assert_eq!(l.capability, Some(Capability::LogsRead));
        assert!(!l.accepts(None));
        assert_eq!(stream_kind("logs.read"), Some(StreamKind::Download));
        assert_eq!(stream_kind("device.info"), Some(StreamKind::None));
        assert_eq!(stream_kind("nope"), None);
    }

    #[test]
    fn files_operations_are_read_only_and_only_pull_streams() {
        for name in ["fs.stat", "fs.list", "fs.pull"] {
            let o = lookup(name).unwrap();
            assert_eq!(o.capability, Some(Capability::FilesRead), "{name}");
            assert!(!Capability::FilesRead.is_dangerous());
            assert!(!o.accepts(None), "{name} needs a path");
        }
        assert_eq!(lookup("fs.stat").unwrap().route, Route::Files);
        assert_eq!(stream_kind("fs.list"), Some(StreamKind::None));
        assert_eq!(stream_kind("fs.pull"), Some(StreamKind::Download));
        assert!(lookup("fs.push").is_none(), "no write operations in M4 read-only");
    }
}
