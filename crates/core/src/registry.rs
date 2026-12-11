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
    FsPush,
    FsMkdir,
    FsRemove,
    FsRename,
    FsChmod,
    FsChown,
    Diag,
    DiagSourcesSet,
    PerfSnapshot,
    PerfStream,
    PerfTrace,
    ShizukuStatus,
    ShizukuApps,
    ShizukuSet,
    ShizukuDecide,
    /// Internal daemon <-> Shizuku server channel; accepted by no client operation.
    ShizukuServer,
    ShizukuEnable,
    ShizukuCoexist,
    TerminalOpen,
    ManagerAdvancedGet,
    ManagerAdvancedSet,
    BootReport,
    RescueStatus,
    RescueDisable,
    RescueRestore,
    RescueKillswitch,
    BackupCreate,
    BackupRestore,
    BackupInspect,
    /// Internal daemon -> helper body; no client operation accepts it.
    BackupInstall,
    SettingsGet,
    SettingsSet,
    UsersList,
    DaemonRestart,
    SettingsReload,
    ManagerNetworkGet,
    ManagerNetworkAllow,
    /// Internal daemon -> helper body; no client operation accepts it.
    ManagerNetworkHelper,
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
            Body::FsPush(_) => BodyKind::FsPush,
            Body::FsMkdir(_) => BodyKind::FsMkdir,
            Body::FsRemove(_) => BodyKind::FsRemove,
            Body::FsRename(_) => BodyKind::FsRename,
            Body::FsChmod(_) => BodyKind::FsChmod,
            Body::FsChown(_) => BodyKind::FsChown,
            Body::Diag(_) => BodyKind::Diag,
            Body::DiagSourcesSet(_) => BodyKind::DiagSourcesSet,
            Body::PerfSnapshot(_) => BodyKind::PerfSnapshot,
            Body::PerfStream(_) => BodyKind::PerfStream,
            Body::PerfTrace(_) => BodyKind::PerfTrace,
            Body::ShizukuStatus(_) => BodyKind::ShizukuStatus,
            Body::ShizukuApps(_) => BodyKind::ShizukuApps,
            Body::ShizukuSet(_) => BodyKind::ShizukuSet,
            Body::ShizukuDecide(_) => BodyKind::ShizukuDecide,
            Body::ShizukuServer(_) => BodyKind::ShizukuServer,
            Body::ShizukuEnable(_) => BodyKind::ShizukuEnable,
            Body::ShizukuCoexist(_) => BodyKind::ShizukuCoexist,
            Body::TerminalOpen(_) => BodyKind::TerminalOpen,
            Body::ManagerAdvancedGet(_) => BodyKind::ManagerAdvancedGet,
            Body::ManagerAdvancedSet(_) => BodyKind::ManagerAdvancedSet,
            Body::BootReport(_) => BodyKind::BootReport,
            Body::RescueStatus(_) => BodyKind::RescueStatus,
            Body::RescueDisable(_) => BodyKind::RescueDisable,
            Body::RescueRestore(_) => BodyKind::RescueRestore,
            Body::RescueKillswitch(_) => BodyKind::RescueKillswitch,
            Body::BackupCreate(_) => BodyKind::BackupCreate,
            Body::BackupRestore(_) => BodyKind::BackupRestore,
            Body::BackupInspect(_) => BodyKind::BackupInspect,
            Body::BackupInstall(_) => BodyKind::BackupInstall,
            Body::SettingsGet(_) => BodyKind::SettingsGet,
            Body::SettingsSet(_) => BodyKind::SettingsSet,
            Body::UsersList(_) => BodyKind::UsersList,
            Body::DaemonRestart(_) => BodyKind::DaemonRestart,
            Body::SettingsReload(_) => BodyKind::SettingsReload,
            Body::ManagerNetworkGet(_) => BodyKind::ManagerNetworkGet,
            Body::ManagerNetworkAllow(_) => BodyKind::ManagerNetworkAllow,
            Body::ManagerNetworkHelper(_) => BodyKind::ManagerNetworkHelper,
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
    /// `DeviceBackend::files` (filesystem, M4: fs.stat / fs.list and the non-streaming writes)
    Files,
    /// Answered by the session itself from the registry and the backend's detection.
    Describe,
    /// A streaming operation: `DeviceBackend::download`, `DeviceBackend::upload` or (duplex)
    /// `DeviceBackend::terminal`, according to the row's [`StreamKind`].
    Stream,
    /// `DeviceBackend::modules` (modules.list / modules.enable / modules.disable).
    Modules,
    /// `DeviceBackend::diag`: diagnostics `diag.<topic>`, `diag.sources`, `diag.sources.set`
    /// (M5), answered by the daemon's source layer (docs/DIAGNOSTICS.md).
    Diag,
    /// `DeviceBackend::perf`: `perf.snapshot` (M6, docs/PERFORMANCE.md). The streaming perf
    /// operations (`perf.stream`, `perf.trace`) are `Route::Stream` rows served by `download`.
    Perf,
    /// `DeviceBackend::module_call`: a root module operation `mod.<package>.<op>`. Not a table
    /// row: matched by [`lookup_module_op`] after the static rows, with the per-module
    /// capability `mod.<package>` (see [`required_capability_for`]).
    Module,
    /// `DeviceBackend::shizuku`: Shizuku API compatibility management (`shizuku.*`,
    /// docs/SHIZUKU.md).
    Shizuku,
    /// `DeviceBackend::manager_advanced`: `manager.advanced.get` / `manager.advanced.set`
    /// (manager advanced mode, crate::advanced).
    Manager,
    /// `DeviceBackend::boot`: `boot.report` (docs/RESCUE.md).
    Boot,
    /// `DeviceBackend::rescue`: `rescue.status` / `rescue.disable_modules` / `rescue.restore` /
    /// `rescue.killswitch` (docs/RESCUE.md).
    Rescue,
    /// `DeviceBackend::settings`: `settings.get` / `settings.set` (daemon settings,
    /// docs/SETTINGS.md).
    Settings,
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
    /// Both directions at once (the terminal, docs/TERMINAL.md): Request -> Response (metadata)
    /// -> StreamChunk* (daemon to host) interleaved with TerminalInput frames (host to daemon)
    /// -> the `last` chunk -> a final Response; ends when the host has sent `close`.
    Duplex,
    /// Like `None` (Request -> one Response, served by the row's route), unless the body asks
    /// for an upload ([`wants_upload`]): then exactly like `Upload`, served by
    /// `DeviceBackend::upload`. Only `apps.install` (a path on the device, or the APK's bytes).
    CallOrUpload,
}

/// Whether `body` asks its (`CallOrUpload`) operation to receive an upload stream.
pub fn wants_upload(body: Option<&Body>) -> bool {
    matches!(body, Some(Body::AppInstall(r)) if r.upload)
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

    /// The streaming kind of one request: the row's kind, with `CallOrUpload` resolved by the
    /// body to `Upload` or `None`.
    pub fn stream_for(&self, body: Option<&Body>) -> StreamKind {
        match self.stream {
            StreamKind::CallOrUpload if wants_upload(body) => StreamKind::Upload,
            StreamKind::CallOrUpload => StreamKind::None,
            k => k,
        }
    }
}

const fn op(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind], allow_no_body: bool, route: Route) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Standard, bodies, allow_no_body, route, stream: StreamKind::None }
}

const fn download(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind]) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Standard, bodies, allow_no_body: false, route: Route::Stream, stream: StreamKind::Download }
}

/// A download that also accepts a request without a body (all defaults), e.g. `perf.stream`.
const fn download_or_empty(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind]) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Standard, bodies, allow_no_body: true, route: Route::Stream, stream: StreamKind::Download }
}

const fn upload(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind]) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Standard, bodies, allow_no_body: false, route: Route::Stream, stream: StreamKind::Upload }
}

/// An advanced-tier duplex operation (the terminal).
const fn duplex_advanced(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind]) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Advanced, bodies, allow_no_body: false, route: Route::Stream, stream: StreamKind::Duplex }
}

/// A normal call that may instead receive an upload (see [`StreamKind::CallOrUpload`]).
const fn call_or_upload(name: &'static str, capability: Option<Capability>, bodies: &'static [BodyKind], route: Route) -> OperationSpec {
    OperationSpec { name, capability, tier: Tier::Standard, bodies, allow_no_body: false, route, stream: StreamKind::CallOrUpload }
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
    call_or_upload("apps.install", Some(C::PackagesManage), &[B::AppInstall], Route::Packages),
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
    upload("fs.push", Some(C::FilesWrite), &[B::FsPush]),
    op("fs.mkdir", Some(C::FilesWrite), &[B::FsMkdir], false, Route::Files),
    op("fs.remove", Some(C::FilesWrite), &[B::FsRemove], false, Route::Files),
    op("fs.rename", Some(C::FilesWrite), &[B::FsRename], false, Route::Files),
    op("fs.chmod", Some(C::FilesWrite), &[B::FsChmod], false, Route::Files),
    op("fs.chown", Some(C::FilesWrite), &[B::FsChown], false, Route::Files),
    op("modules.list", Some(C::GrantsManage), &[B::ModulesList], true, Route::Modules),
    op("modules.enable", Some(C::GrantsManage), &[B::ModuleSetEnabled], false, Route::Modules),
    op("modules.disable", Some(C::GrantsManage), &[B::ModuleSetEnabled], false, Route::Modules),
    op("diag.security", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.properties", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.mounts", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.services", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.battery", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.thermal", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.display", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.storage", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.network", Some(C::Network), &[B::Diag], true, Route::Diag),
    op("diag.sources", Some(C::DeviceRead), &[B::Diag], true, Route::Diag),
    op("diag.sources.set", Some(C::GrantsManage), &[B::DiagSourcesSet], false, Route::Diag),
    op("perf.snapshot", Some(C::Performance), &[B::PerfSnapshot], true, Route::Perf),
    download_or_empty("perf.stream", Some(C::Performance), &[B::PerfStream]),
    download_or_empty("perf.trace", Some(C::Performance), &[B::PerfTrace]),
    // Shizuku API compatibility (docs/SHIZUKU.md): managing who may use the Shizuku servers is
    // grant management.
    op("shizuku.status", Some(C::GrantsManage), &[B::ShizukuStatus], true, Route::Shizuku),
    op("shizuku.apps", Some(C::GrantsManage), &[B::ShizukuApps], true, Route::Shizuku),
    op("shizuku.allow", Some(C::GrantsManage), &[B::ShizukuSet], false, Route::Shizuku),
    op("shizuku.deny", Some(C::GrantsManage), &[B::ShizukuSet], false, Route::Shizuku),
    op("shizuku.revoke", Some(C::GrantsManage), &[B::ShizukuSet], false, Route::Shizuku),
    op("shizuku.decide", Some(C::GrantsManage), &[B::ShizukuDecide], false, Route::Shizuku),
    op("shizuku.enable", Some(C::GrantsManage), &[B::ShizukuEnable], true, Route::Shizuku),
    op("shizuku.disable", Some(C::GrantsManage), &[B::ShizukuEnable], true, Route::Shizuku),
    op("shizuku.coexist", Some(C::GrantsManage), &[B::ShizukuCoexist], false, Route::Shizuku),
    // Terminal (advanced tier, docs/TERMINAL.md): the only operations that run a command, and
    // only behind a dangerous advanced-tier capability that is off unless the owner enables it.
    duplex_advanced("terminal.open", Some(C::Terminal), &[B::TerminalOpen]),
    duplex_advanced("terminal.open.root", Some(C::TerminalRoot), &[B::TerminalOpen]),
    op("manager.advanced.get", Some(C::DeviceRead), &[B::ManagerAdvancedGet], true, Route::Manager),
    op("manager.advanced.set", Some(C::GrantsManage), &[B::ManagerAdvancedSet], false, Route::Manager),
    // Boot & rescue (docs/RESCUE.md): reads under boot.read, changes under the dangerous rescue.
    op("boot.report", Some(C::BootRead), &[B::BootReport], true, Route::Boot),
    op("rescue.status", Some(C::BootRead), &[B::RescueStatus], true, Route::Rescue),
    op("rescue.disable_modules", Some(C::Rescue), &[B::RescueDisable], false, Route::Rescue),
    op("rescue.restore", Some(C::Rescue), &[B::RescueRestore], false, Route::Rescue),
    op("rescue.killswitch", Some(C::Rescue), &[B::RescueKillswitch], false, Route::Rescue),
    // App backup & restore (docs/BACKUP.md): the .rzb file is the stream.
    download("backup.create", Some(C::Backup), &[B::BackupCreate]),
    upload("backup.restore", Some(C::Backup), &[B::BackupRestore]),
    upload("backup.inspect", Some(C::Backup), &[B::BackupInspect]),
    // Daemon settings (docs/SETTINGS.md): reading is harmless; changing needs grants.manage, and
    // the backend also asks for settings.advanced for a dangerous change (per key and direction).
    op("settings.get", Some(C::DeviceRead), &[B::SettingsGet], true, Route::Settings),
    op("settings.set", Some(C::GrantsManage), &[B::SettingsSet], false, Route::Settings),
    // Android users (multi-user), from UserManager through the framework helper.
    op("users.list", Some(C::PackagesRead), &[B::UsersList], true, Route::Packages),
    // Restart to apply settings: disruptive (ends every session), not a privilege, so grants.manage.
    op("daemon.restart", Some(C::GrantsManage), &[B::DaemonRestart], true, Route::Settings),
    // Re-read the config file and apply it live (settings apply when saved since v0.13).
    op("settings.reload", Some(C::GrantsManage), &[B::SettingsReload], true, Route::Settings),
    // The manager's own network access (ROM per-app network block; docs/MANAGER.md). The uid is
    // always the pinned manager's, resolved by the daemon; allow is audited.
    op("manager.network.get", Some(C::GrantsManage), &[B::ManagerNetworkGet], true, Route::Manager),
    op("manager.network.allow", Some(C::GrantsManage), &[B::ManagerNetworkAllow], true, Route::Manager),
];

/// The spec shared by every root module operation (`mod.<package>.<op>`). Its capability is
/// per request (`mod.<package>`), so the field is `None` here; the session asks
/// [`required_capability_for`].
static MODULE_CALL: OperationSpec = OperationSpec {
    name: "mod.*",
    capability: None,
    tier: Tier::Advanced,
    bodies: &[B::ModuleCall],
    allow_no_body: true,
    route: Route::Module,
    stream: StreamKind::None,
};

/// Splits `mod.<package>.<op>` into (package, op). `op` is `[a-z][a-z0-9_]*`, the package a
/// valid package name. `None` for anything else.
pub fn module_op(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix(crate::capability::MODULE_PREFIX)?;
    let (pkg, op) = rest.rsplit_once('.')?;
    (crate::capability::is_package_name(pkg) && is_module_op_name(op)).then_some((pkg, op))
}

/// Whether `op` is a valid module operation name: `[a-z][a-z0-9_]*`, at most 64 bytes.
pub fn is_module_op_name(op: &str) -> bool {
    let mut b = op.bytes();
    op.len() <= 64 && matches!(b.next(), Some(c) if c.is_ascii_lowercase()) && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// The dynamic spec for a module operation name, if `name` is one. Static rows win: the
/// session consults this only after [`lookup`] (and test `extra` rows) found nothing.
pub fn lookup_module_op(name: &str) -> Option<&'static OperationSpec> {
    module_op(name).map(|_| &MODULE_CALL)
}

/// Capability required by `spec` for the operation `name`: the row's own capability, or
/// `mod.<package>` for a module operation.
pub fn required_capability_for(spec: &OperationSpec, name: &str) -> Option<Capability> {
    match spec.route {
        Route::Module => module_op(name).map(|(pkg, _)| Capability::module(pkg)),
        _ => spec.capability.clone(),
    }
}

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
        // Added since: capabilities.describe (A1), logs.read (A4), fs.stat/list/pull (M4),
        // modules.* (P3), fs.push/mkdir/remove/rename/chmod (M4 writes), fs.chown, diag.* (M5: nine
        // topics + diag.sources + diag.sources.set), perf.snapshot/stream/trace (M6),
        // manager.advanced.get/set (manager advanced mode); boot.report + rescue.* (boot & rescue); backup.create/restore/inspect;
        // shizuku.status/apps/allow/deny/revoke/decide/enable/disable; terminal.open/terminal.open.root (advanced tier).
        // shizuku.coexist; settings.get/set, users.list; daemon.restart; settings.reload;
        // manager.network.get/allow.
        assert_eq!(OPERATIONS.len(), LEGACY.len() + 56);
        for o in OPERATIONS.iter().filter(|o| LEGACY.iter().any(|(n, _)| *n == o.name)) {
            // apps.install streams only when its body asks for an upload.
            let expected = if o.name == "apps.install" { StreamKind::CallOrUpload } else { StreamKind::None };
            assert_eq!(o.stream, expected, "{} must not start streaming", o.name);
            assert_eq!(o.stream_for(None), StreamKind::None, "{}", o.name);
        }
    }

    const DIAG_TOPIC_OPS: &[&str] = &["diag.security", "diag.properties", "diag.mounts", "diag.services", "diag.battery", "diag.thermal", "diag.display", "diag.storage", "diag.network"];

    #[test]
    fn diag_rows() {
        for name in DIAG_TOPIC_OPS.iter().copied().chain(["diag.sources"]) {
            let o = lookup(name).unwrap_or_else(|| panic!("{name} missing"));
            assert_eq!(o.route, Route::Diag, "{name}");
            assert_eq!(o.stream, StreamKind::None, "{name}");
            assert!(o.accepts(None), "{name} accepts no body");
            assert!(o.accepts(Some(&Body::Diag(Default::default()))), "{name}");
            assert!(!o.accepts(Some(&Body::DiagSourcesSet(Default::default()))), "{name}");
        }
        assert_eq!(lookup("diag.network").unwrap().capability, Some(Capability::Network));
        let set = lookup("diag.sources.set").unwrap();
        assert_eq!(set.capability, Some(Capability::GrantsManage));
        assert!(!set.accepts(None));
        assert!(set.accepts(Some(&Body::DiagSourcesSet(Default::default()))));
        assert!(!set.accepts(Some(&Body::Diag(Default::default()))));
    }

    #[test]
    fn unknown_operation_is_not_registered() {
        assert!(lookup("").is_none());
        assert!(lookup("device.info ").is_none());
    }

    /// There is no general command-execution operation (`shell.exec` or similar). The only rows
    /// that run a command are the terminal ones, and each needs a dangerous, advanced-tier,
    /// non-app-grantable capability (off by default; the owner enables it in the daemon config).
    #[test]
    fn no_general_command_execution() {
        for name in ["shell.exec", "exec", "shell", "process.exec", "process.spawn", "system.exec", "terminal.exec", "terminal"] {
            assert!(lookup(name).is_none(), "{name} must not be an operation");
        }
        let command_rows: Vec<_> = OPERATIONS.iter().filter(|o| o.bodies.contains(&B::TerminalOpen)).map(|o| o.name).collect();
        assert_eq!(command_rows, vec!["terminal.open", "terminal.open.root"]);
        for name in command_rows {
            let o = lookup(name).unwrap();
            let cap = o.capability.clone().expect("a command row always needs a capability");
            assert!(cap.is_dangerous() && !cap.is_app_grantable(), "{name}");
            assert_eq!((cap.tier(), o.tier), (Tier::Advanced, Tier::Advanced), "{name}");
            assert_eq!((o.route, o.stream), (Route::Stream, StreamKind::Duplex), "{name}");
            assert!(!o.accepts(None), "{name} needs a body");
        }
        assert_eq!(lookup("terminal.open").unwrap().capability, Some(Capability::Terminal));
        assert_eq!(lookup("terminal.open.root").unwrap().capability, Some(Capability::TerminalRoot));
        // Only the terminal is duplex, and only advanced rows are the terminal ones.
        assert!(OPERATIONS.iter().filter(|o| o.stream == StreamKind::Duplex || o.tier == Tier::Advanced).all(|o| o.name.starts_with("terminal.")));
        assert_eq!(operations_for(&Capability::Terminal), vec!["terminal.open"]);
        assert_eq!(operations_for(&Capability::TerminalRoot), vec!["terminal.open.root"]);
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
        let mut expected = vec!["device.info", "grants.list", "process.list", "capabilities.describe", "modules.list"];
        expected.extend(DIAG_TOPIC_OPS.iter().copied().chain(["diag.sources"]));
        expected.extend(["perf.snapshot", "perf.stream", "perf.trace", "shizuku.status", "shizuku.apps", "shizuku.enable", "shizuku.disable", "manager.advanced.get", "boot.report", "rescue.status", "settings.get", "users.list", "daemon.restart", "settings.reload", "manager.network.get", "manager.network.allow"]);
        assert_eq!(no_body, expected);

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
            Body::FsPush(Default::default()),
            Body::FsMkdir(Default::default()),
            Body::FsRemove(Default::default()),
            Body::FsRename(Default::default()),
            Body::FsChmod(Default::default()),
            Body::FsChown(Default::default()),
            Body::Diag(Default::default()),
            Body::DiagSourcesSet(Default::default()),
            Body::PerfSnapshot(Default::default()),
            Body::PerfStream(Default::default()),
            Body::PerfTrace(Default::default()),
            Body::ModulesList(Default::default()),
            Body::ModuleSetEnabled(Default::default()),
            Body::ModuleCall(Default::default()),
            Body::ShizukuStatus(Default::default()),
            Body::ShizukuApps(Default::default()),
            Body::ShizukuSet(Default::default()),
            Body::ShizukuDecide(Default::default()),
            Body::ShizukuServer(Default::default()),
            Body::ShizukuEnable(Default::default()),
            Body::ShizukuCoexist(Default::default()),
            Body::TerminalOpen(Default::default()),
            Body::ManagerAdvancedGet(Default::default()),
            Body::ManagerAdvancedSet(Default::default()),
            Body::BootReport(Default::default()),
            Body::RescueStatus(Default::default()),
            Body::RescueDisable(Default::default()),
            Body::RescueRestore(Default::default()),
            Body::RescueKillswitch(Default::default()),
            Body::BackupCreate(Default::default()),
            Body::BackupRestore(Default::default()),
            Body::BackupInspect(Default::default()),
            Body::BackupInstall(Default::default()),
            Body::SettingsGet(Default::default()),
            Body::SettingsSet(Default::default()),
            Body::UsersList(Default::default()),
            Body::DaemonRestart(Default::default()),
            Body::SettingsReload(Default::default()),
            Body::ManagerNetworkGet(Default::default()),
            Body::ManagerNetworkAllow(Default::default()),
            Body::ManagerNetworkHelper(Default::default()),
        ];
        for o in OPERATIONS {
            let accepted = all.iter().filter(|b| o.accepts(Some(b))).count();
            assert_eq!(accepted, o.bodies.len(), "{}", o.name);
        }
    }

    #[test]
    fn operations_for_lists_registry_rows() {
        assert_eq!(operations_for(&Capability::ProcessControl), vec!["apps.stop", "process.signal"]);
        let mut device_read = vec!["device.info"];
        device_read.extend(DIAG_TOPIC_OPS.iter().copied().filter(|o| *o != "diag.network").chain(["diag.sources", "manager.advanced.get", "settings.get"]));
        assert_eq!(operations_for(&Capability::DeviceRead), device_read);
        assert_eq!(operations_for(&Capability::Network), vec!["diag.network"]);
        assert_eq!(operations_for(&Capability::FilesRead), vec!["fs.stat", "fs.list", "fs.pull"]);
        assert_eq!(operations_for(&Capability::FilesWrite), vec!["fs.push", "fs.mkdir", "fs.remove", "fs.rename", "fs.chmod", "fs.chown"]);
        assert_eq!(operations_for(&Capability::LogsRead), vec!["logs.read"]);
        assert_eq!(operations_for(&Capability::Performance), vec!["perf.snapshot", "perf.stream", "perf.trace"]);
    }

    #[test]
    fn perf_rows() {
        assert!(!Capability::Performance.is_dangerous());
        let s = lookup("perf.snapshot").unwrap();
        assert_eq!((s.route, s.stream), (Route::Perf, StreamKind::None));
        assert!(s.accepts(None) && s.accepts(Some(&Body::PerfSnapshot(Default::default()))));
        assert!(!s.accepts(Some(&Body::PerfStream(Default::default()))));
        for (name, body) in [("perf.stream", Body::PerfStream(Default::default())), ("perf.trace", Body::PerfTrace(Default::default()))] {
            let o = lookup(name).unwrap();
            assert_eq!(o.capability, Some(Capability::Performance), "{name}");
            assert_eq!((o.route, o.stream), (Route::Stream, StreamKind::Download), "{name}");
            assert!(o.accepts(None) && o.accepts(Some(&body)), "{name}");
            assert!(!o.accepts(Some(&Body::PerfSnapshot(Default::default()))), "{name}");
            assert_eq!(o.tier, Tier::Standard);
        }
    }

    #[test]
    fn boot_and_rescue_rows() {
        let b = lookup("boot.report").unwrap();
        assert_eq!((b.route, b.stream, b.capability.clone()), (Route::Boot, StreamKind::None, Some(Capability::BootRead)));
        assert!(b.accepts(None) && b.accepts(Some(&Body::BootReport(Default::default()))));
        let s = lookup("rescue.status").unwrap();
        assert_eq!((s.route, s.capability.clone()), (Route::Rescue, Some(Capability::BootRead)));
        assert!(s.accepts(None));
        for (name, body) in [
            ("rescue.disable_modules", Body::RescueDisable(Default::default())),
            ("rescue.restore", Body::RescueRestore(Default::default())),
            ("rescue.killswitch", Body::RescueKillswitch(Default::default())),
        ] {
            let o = lookup(name).unwrap();
            assert_eq!(o.capability, Some(Capability::Rescue), "{name}");
            assert_eq!((o.route, o.stream, o.tier), (Route::Rescue, StreamKind::None, Tier::Standard), "{name}");
            assert!(!o.accepts(None), "{name}: a change needs its body");
            assert!(o.accepts(Some(&body)), "{name}");
            assert!(!o.accepts(Some(&Body::RescueStatus(Default::default()))), "{name}");
        }
        assert_eq!(operations_for(&Capability::BootRead), vec!["boot.report", "rescue.status"]);
        assert_eq!(operations_for(&Capability::Rescue), vec!["rescue.disable_modules", "rescue.restore", "rescue.killswitch"]);
    }

    #[test]
    fn backup_rows() {
        assert!(Capability::Backup.is_dangerous());
        assert_eq!(operations_for(&Capability::Backup), vec!["backup.create", "backup.restore", "backup.inspect"]);
        assert_eq!(stream_kind("backup.create"), Some(StreamKind::Download));
        assert_eq!(stream_kind("backup.restore"), Some(StreamKind::Upload));
        assert_eq!(stream_kind("backup.inspect"), Some(StreamKind::Upload));
        for n in ["backup.create", "backup.restore", "backup.inspect"] {
            let o = lookup(n).unwrap();
            assert!(!o.accepts(None), "{n} needs a body");
            assert!(!o.accepts(Some(&Body::BackupInstall(Default::default()))), "{n}");
            assert_eq!(o.tier, Tier::Standard);
        }
        // the helper-internal install is never a client operation
        assert!(lookup("backup.install").is_none());
        assert!(OPERATIONS.iter().all(|o| !o.bodies.contains(&BodyKind::BackupInstall)));
    }

    #[test]
    fn module_rows_and_dynamic_ops() {
        for n in ["modules.list", "modules.enable", "modules.disable"] {
            let o = lookup(n).unwrap();
            assert_eq!(o.capability, Some(Capability::GrantsManage), "{n}");
            assert_eq!(o.route, Route::Modules);
        }
        assert_eq!(module_op("mod.dev.rhizome.example.hello"), Some(("dev.rhizome.example", "hello")));
        assert_eq!(module_op("mod.dev.rhizome.example.Hello"), None);
        assert_eq!(module_op("mod.example.hello"), None, "package needs two segments");
        assert_eq!(module_op("mod.dev.rhizome.example."), None);
        assert_eq!(module_op("modules.list"), None);
        assert_eq!(module_op("dev.x.hello"), None);
        // module ops are never static rows, and static names never parse as module ops
        assert!(lookup("mod.dev.rhizome.example.hello").is_none());
        assert!(OPERATIONS.iter().all(|o| lookup_module_op(o.name).is_none()));
        let spec = lookup_module_op("mod.dev.rhizome.example.hello").unwrap();
        assert_eq!(spec.route, Route::Module);
        assert_eq!(required_capability_for(spec, "mod.dev.rhizome.example.hello"), Some(Capability::module("dev.rhizome.example")));
        assert!(spec.accepts(Some(&Body::ModuleCall(Default::default()))));
        assert!(!spec.accepts(Some(&Body::DeviceInfo(Default::default()))));
        assert!(spec.accepts(None));
    }

    #[test]
    fn shizuku_rows() {
        let names = ["shizuku.status", "shizuku.apps", "shizuku.allow", "shizuku.deny", "shizuku.revoke", "shizuku.decide", "shizuku.enable", "shizuku.disable", "shizuku.coexist"];
        for n in names {
            let o = lookup(n).unwrap_or_else(|| panic!("{n} missing"));
            assert_eq!(o.capability, Some(Capability::GrantsManage), "{n}");
            assert_eq!((o.route, o.stream, o.tier), (Route::Shizuku, StreamKind::None, Tier::Standard), "{n}");
            // the internal server channel body is never accepted from a client
            assert!(!o.accepts(Some(&Body::ShizukuServer(Default::default()))), "{n}");
        }
        for n in ["shizuku.allow", "shizuku.deny", "shizuku.revoke"] {
            assert!(lookup(n).unwrap().accepts(Some(&Body::ShizukuSet(Default::default()))));
            assert!(!lookup(n).unwrap().accepts(None));
        }
        assert!(lookup("shizuku.decide").unwrap().accepts(Some(&Body::ShizukuDecide(Default::default()))));
        assert!(lookup("shizuku.coexist").unwrap().accepts(Some(&Body::ShizukuCoexist(Default::default()))));
        // the internal channel operations are not client operations
        for n in ["shizuku.server.hello", "shizuku.server.check", "shizuku.server.request", "shizuku.server.decision"] {
            assert!(lookup(n).is_none(), "{n}");
        }
        assert!(operations_for(&Capability::Shizuku).is_empty());
    }

    #[test]
    fn stream_route_matches_stream_kind() {
        for o in OPERATIONS {
            assert_eq!(o.route == Route::Stream, matches!(o.stream, StreamKind::Download | StreamKind::Upload | StreamKind::Duplex), "{}", o.name);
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
    }

    #[test]
    fn files_write_operations_need_the_dangerous_capability() {
        assert!(Capability::FilesWrite.is_dangerous());
        for name in ["fs.push", "fs.mkdir", "fs.remove", "fs.rename", "fs.chmod", "fs.chown"] {
            let o = lookup(name).unwrap();
            assert_eq!(o.capability, Some(Capability::FilesWrite), "{name}");
            assert!(!o.accepts(None), "{name} needs a body");
            assert_eq!(o.tier, Tier::Standard);
        }
        assert_eq!(stream_kind("fs.push"), Some(StreamKind::Upload));
        assert_eq!(lookup("fs.push").unwrap().route, Route::Stream);
        for name in ["fs.mkdir", "fs.remove", "fs.rename", "fs.chmod", "fs.chown"] {
            assert_eq!(stream_kind(name), Some(StreamKind::None), "{name}");
            assert_eq!(lookup(name).unwrap().route, Route::Files, "{name}");
        }
        // files.read alone never reaches a write operation.
        assert_ne!(lookup("fs.mkdir").unwrap().capability, Some(Capability::FilesRead));
    }

    #[test]
    fn apps_install_is_a_call_or_an_upload() {
        let o = lookup("apps.install").unwrap();
        assert_eq!((o.route, o.stream, o.capability.clone()), (Route::Packages, StreamKind::CallOrUpload, Some(Capability::PackagesManage)));
        let path = Body::AppInstall(v1::AppInstallRequest { path: "/data/local/tmp/a.apk".into(), ..Default::default() });
        let upload = Body::AppInstall(v1::AppInstallRequest { upload: true, size: 10, ..Default::default() });
        assert_eq!(o.stream_for(Some(&path)), StreamKind::None);
        assert_eq!(o.stream_for(Some(&upload)), StreamKind::Upload);
        assert!(wants_upload(Some(&upload)) && !wants_upload(Some(&path)) && !wants_upload(None));
        // Only apps.install is resolved by its body.
        for other in OPERATIONS.iter().filter(|x| x.name != "apps.install") {
            assert_ne!(other.stream, StreamKind::CallOrUpload, "{}", other.name);
            assert_eq!(other.stream_for(Some(&upload)), other.stream, "{}", other.name);
        }
    }

    #[test]
    fn settings_and_users_rows() {
        let g = lookup("settings.get").unwrap();
        assert_eq!((g.capability.clone(), g.route, g.stream), (Some(Capability::DeviceRead), Route::Settings, StreamKind::None));
        assert!(g.accepts(None));
        let s = lookup("settings.set").unwrap();
        assert_eq!((s.capability.clone(), s.route), (Some(Capability::GrantsManage), Route::Settings));
        assert!(!s.accepts(None) && s.accepts(Some(&Body::SettingsSet(Default::default()))));
        // settings.advanced guards no row by itself: the backend asks for it per key.
        assert!(operations_for(&Capability::SettingsAdvanced).is_empty());
        let r = lookup("settings.reload").unwrap();
        assert_eq!((r.capability.clone(), r.route), (Some(Capability::GrantsManage), Route::Settings));
        assert!(r.accepts(None) && r.accepts(Some(&Body::SettingsReload(Default::default()))) && !r.accepts(Some(&Body::SettingsSet(Default::default()))));
        let u = lookup("users.list").unwrap();
        assert_eq!((u.capability.clone(), u.route), (Some(Capability::PackagesRead), Route::Packages));
        assert!(u.accepts(None));
    }

    #[test]
    fn manager_network_rows() {
        for (n, b) in [("manager.network.get", Body::ManagerNetworkGet(Default::default())), ("manager.network.allow", Body::ManagerNetworkAllow(Default::default()))] {
            let o = lookup(n).unwrap();
            assert_eq!((o.capability.clone(), o.route, o.tier, o.stream), (Some(Capability::GrantsManage), Route::Manager, Tier::Standard, StreamKind::None), "{n}");
            assert!(o.accepts(None) && o.accepts(Some(&b)), "{n}");
            // The helper-internal body (which carries a uid) is never accepted from a client.
            assert!(!o.accepts(Some(&Body::ManagerNetworkHelper(Default::default()))), "{n}");
        }
        assert!(OPERATIONS.iter().all(|o| !o.bodies.contains(&BodyKind::ManagerNetworkHelper)));
        assert!(lookup("manager.network.query").is_none() && lookup("manager.network.remove").is_none());
    }

    #[test]
    fn manager_advanced_rows() {
        let g = lookup("manager.advanced.get").unwrap();
        assert_eq!((g.capability.clone(), g.route, g.stream), (Some(Capability::DeviceRead), Route::Manager, StreamKind::None));
        assert!(g.accepts(None) && g.accepts(Some(&Body::ManagerAdvancedGet(Default::default()))));
        let s = lookup("manager.advanced.set").unwrap();
        assert_eq!((s.capability.clone(), s.route), (Some(Capability::GrantsManage), Route::Manager));
        assert!(!s.accepts(None) && s.accepts(Some(&Body::ManagerAdvancedSet(Default::default()))));
        assert!(!s.accepts(Some(&Body::ManagerAdvancedGet(Default::default()))));
    }
}
