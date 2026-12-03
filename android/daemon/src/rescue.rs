//! `rescue.*` (docs/RESCUE.md): recover from a bad module without a computer-side shell.
//!
//! - `rescue.status` (boot.read): kill switch, reboot-loop guard, enabled Rhizome modules, every
//!   provider module with its `disable`/`remove` markers, and the pending undo record.
//! - `rescue.disable_modules` (rescue): scope `rhizome` disables every enabled Rhizome module
//!   (the modules.disable logic, records kept for undo); scope `provider` creates the `disable`
//!   marker in every `/data/adb/modules/<id>/` except Rhizome's own. KernelSU, Magisk and APatch
//!   all document that marker ("If exists, the module will be disabled"), honoured from the
//!   next boot.
//! - `rescue.restore` (rescue): undoes exactly what the record lists, then deletes it.
//! - `rescue.killswitch` (rescue): creates / removes `<state>/disable`.
//!
//! Every change is recorded in `<state>/rescue/last.json` (0600, dir 0700, atomic) before the
//! answer. Markers are created with O_CREAT|O_EXCL|O_NOFOLLOW inside a module directory that is
//! a real directory (not a symlink); restore removes only a regular `disable` file. Rescue never
//! touches Rhizome's own module, modules that were already disabled, or anything outside the
//! modules directory and the state directory.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use rhizome_core::rescue::{self as plan, ModuleDir, RescueRecord, DISABLE_MARKER, REMOVE_MARKER, SCOPE_PROVIDER, SCOPE_RHIZOME};
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request::Body, response};

const BACKEND: &str = "rescue";

/// The Rhizome-module side of rescue (implemented over `Modules` + `Grants`; faked in tests).
pub trait RhizomeModules {
    /// Packages of the enabled Rhizome modules.
    fn enabled(&self) -> Vec<String>;
    /// Disables every enabled module; returns the removed records (verbatim, for undo) and
    /// what happened to each.
    fn disable_all(&self, op: &str) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>);
    /// Puts recorded modules back. Returns the records that could not be restored (kept in the
    /// undo record) and what happened to each.
    fn reenable(&self, op: &str, recs: Vec<serde_json::Value>) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>);
}

pub fn action(target: &str, action: &str, detail: impl Into<String>) -> v1::RescueAction {
    v1::RescueAction { target: target.into(), action: action.into(), detail: detail.into() }
}

pub struct Rescue {
    /// `<state>`; `None` = no state dir: status works, changes are refused (no undo record).
    pub state: Option<PathBuf>,
    pub modules_dir: PathBuf,
    /// Rhizome's own module id (from the daemon's install path, else "rhizome").
    pub own_id: String,
    pub provider: String,
}

/// Rhizome's own module id from the daemon's path `<modules>/<id>/bin/rhizome-daemon`.
pub fn own_module_id(exe: Option<&Path>) -> String {
    exe.and_then(|e| e.parent()?.parent()?.file_name()?.to_str().map(str::to_string)).filter(|id| plan::is_module_id(id)).unwrap_or_else(|| plan::OWN_MODULE_ID.to_string())
}

/// Lists the module directories under `dir` (sorted). Entries that are not real directories
/// (symlinks, files) are skipped.
pub fn list_modules(dir: &Path) -> io::Result<Vec<ModuleDir>> {
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let id = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        let (name, version) = plan::parse_module_prop(&read_small(&p.join("module.prop")));
        out.push(ModuleDir { id, name, version, disabled: fs::symlink_metadata(p.join(DISABLE_MARKER)).is_ok(), remove: fs::symlink_metadata(p.join(REMOVE_MARKER)).is_ok() });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

fn read_small(p: &Path) -> String {
    use std::io::Read;
    let mut s = String::new();
    if let Ok(f) = fs::File::open(p) {
        let _ = f.take(16 * 1024).read_to_string(&mut s);
    }
    s
}

/// Creates an empty `disable` marker in `<dir>/<id>/`. `Ok(false)` = it already existed.
pub fn create_marker(dir: &Path, id: &str) -> io::Result<bool> {
    if !plan::is_module_id(id) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a valid module id"));
    }
    let mdir = dir.join(id);
    let meta = fs::symlink_metadata(&mdir)?;
    if !meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "module path is not a directory (symlinks are not followed)"));
    }
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o644).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    match o.open(mdir.join(DISABLE_MARKER)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Removes the `disable` marker of `<dir>/<id>/` if it is a regular file. `Ok(false)` = none.
pub fn remove_marker(dir: &Path, id: &str) -> io::Result<bool> {
    if !plan::is_module_id(id) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a valid module id"));
    }
    let mdir = dir.join(id);
    match fs::symlink_metadata(&mdir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidInput, "module path is not a directory")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    }
    let marker = mdir.join(DISABLE_MARKER);
    match fs::symlink_metadata(&marker) {
        Ok(m) if m.is_file() => fs::remove_file(&marker).map(|_| true),
        Ok(_) => Err(io::Error::new(io::ErrorKind::InvalidInput, "the disable marker is not a regular file; left alone")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

impl Rescue {
    fn record_path(&self) -> Option<PathBuf> {
        self.state.as_ref().map(|s| s.join(plan::RECORD_FILE))
    }

    fn err(op: &str, reason: impl Into<String>) -> ApiError {
        ApiError::new(ErrorCode::Internal, op, reason).backend(BACKEND)
    }

    /// The pending undo record. A corrupt file is an error (never silently dropped: it lists
    /// what the user needs to re-enable).
    pub fn record(&self, op: &str) -> Result<Option<RescueRecord>, ApiError> {
        let Some(p) = self.record_path() else { return Ok(None) };
        match fs::read(&p) {
            Ok(b) => RescueRecord::parse(&b).map(Some).map_err(|e| Self::err(op, format!("{e}; fix or remove {}", p.display())).target(p.display().to_string())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Self::err(op, format!("cannot read {}: {e}", p.display()))),
        }
    }

    fn save_record(&self, op: &str, r: &RescueRecord) -> Result<(), ApiError> {
        let p = self.record_path().ok_or_else(|| ApiError::new(ErrorCode::CapabilityUnavailable, op, "no state directory for the undo record").backend(BACKEND))?;
        let res = if r.is_empty() {
            match fs::remove_file(&p) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            private_dir(p.parent().expect("record has a parent")).and_then(|_| crate::grants::write_atomic(&p, r.to_json().as_bytes()))
        };
        res.map_err(|e| Self::err(op, format!("cannot write the undo record {}: {e}", p.display())))
    }

    fn killswitch_path(&self) -> Option<PathBuf> {
        self.state.as_ref().map(|s| s.join("disable"))
    }

    pub fn status(&self, op: &str, rhz: &dyn RhizomeModules) -> Result<v1::RescueStatus, ApiError> {
        let mut notes = Vec::new();
        let record = match self.record(op) {
            Ok(r) => r,
            Err(e) => {
                notes.push(e.reason.clone());
                None
            }
        };
        let mods = list_modules(&self.modules_dir).unwrap_or_else(|e| {
            notes.push(format!("cannot list {}: {e}", self.modules_dir.display()));
            Vec::new()
        });
        if self.state.is_none() {
            notes.push("the daemon runs without a state directory: kill switch and undo record unavailable".into());
        }
        Ok(v1::RescueStatus {
            killswitch: self.killswitch_path().is_some_and(|p| fs::symlink_metadata(p).is_ok()),
            killswitch_path: self.killswitch_path().map(|p| p.display().to_string()).unwrap_or_default(),
            guard: self.state.as_deref().map(crate::boot::guard),
            rhizome_modules: rhz.enabled(),
            provider_modules: mods.iter().map(|m| plan::provider_module(m, &self.own_id, record.as_ref())).collect(),
            modules_dir: self.modules_dir.display().to_string(),
            provider: self.provider.clone(),
            pending: record.filter(|r| !r.is_empty()).map(|r| r.to_proto()),
            notes,
        })
    }

    /// Serves every `rescue.*` operation.
    pub fn handle(&self, req: &v1::Request, rhz: &dyn RhizomeModules, now_ms: u64) -> Result<response::Result, ApiError> {
        let op = req.operation.as_str();
        let result = |actions, note: &str| -> Result<response::Result, ApiError> {
            Ok(response::Result::RescueResult(v1::RescueResult { operation: op.into(), actions, status: Some(self.status(op, rhz)?), note: note.into() }))
        };
        match (op, &req.body) {
            ("rescue.status", None | Some(Body::RescueStatus(_))) => self.status(op, rhz).map(response::Result::RescueStatus),
            ("rescue.killswitch", Some(Body::RescueKillswitch(k))) => {
                let p = self.killswitch_path().ok_or_else(|| ApiError::new(ErrorCode::CapabilityUnavailable, op, "no state directory").backend(BACKEND))?;
                let target = p.display().to_string();
                let a = if k.on {
                    let mut o = OpenOptions::new();
                    o.write(true).create(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
                    }
                    o.open(&p).map_err(|e| Self::err(op, format!("cannot create {target}: {e}")))?;
                    action(&target, "created", "the supervisor will not start or restart the daemon until it is removed; this session keeps working")
                } else {
                    match fs::remove_file(&p) {
                        Ok(()) => action(&target, "removed", "the daemon starts again at the next boot"),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => action(&target, "skipped", "the kill switch was not set"),
                        Err(e) => return Err(Self::err(op, format!("cannot remove {target}: {e}"))),
                    }
                };
                result(vec![a], "")
            }
            ("rescue.disable_modules", Some(Body::RescueDisable(d))) => {
                let mut rec = self.record(op)?.unwrap_or_default();
                if self.state.is_none() {
                    return Err(ApiError::new(ErrorCode::CapabilityUnavailable, op, "no state directory for the undo record").backend(BACKEND));
                }
                match d.scope.as_str() {
                    SCOPE_RHIZOME => {
                        let (recs, actions) = rhz.disable_all(op);
                        if recs.is_empty() && actions.is_empty() {
                            return result(vec![action("rhizome", "skipped", "no Rhizome module is enabled")], "");
                        }
                        rec.add_rhizome(recs, now_ms);
                        self.save_record(op, &rec)?;
                        result(actions, "Rhizome modules are off now; `rescue.restore` re-enables exactly these")
                    }
                    SCOPE_PROVIDER => {
                        let mods = list_modules(&self.modules_dir).map_err(|e| Self::err(op, format!("cannot list {}: {e}", self.modules_dir.display())))?;
                        let p = plan::plan_provider_disable(&mods, &self.own_id);
                        let mut actions: Vec<v1::RescueAction> = Vec::new();
                        let mut done = Vec::new();
                        for id in &p.disable {
                            match create_marker(&self.modules_dir, id) {
                                Ok(true) => {
                                    done.push(id.clone());
                                    actions.push(action(id, "disabled", format!("created {}/{id}/{DISABLE_MARKER}", self.modules_dir.display())));
                                }
                                Ok(false) => actions.push(action(id, "skipped", "already disabled meanwhile (not recorded)")),
                                Err(e) => actions.push(action(id, "failed", e.to_string())),
                            }
                        }
                        actions.extend(p.skipped.iter().map(|(id, why)| action(id, "skipped", why.clone())));
                        rec.add_provider(&done, now_ms);
                        // Record before answering; if that fails, take the markers back so
                        // nothing is left that restore would not know about.
                        if let Err(e) = self.save_record(op, &rec) {
                            for id in &done {
                                let _ = remove_marker(&self.modules_dir, id);
                            }
                            return Err(e);
                        }
                        result(actions, "provider modules are skipped from the next boot on (nothing changes before a reboot); `rescue.restore` removes exactly these markers")
                    }
                    other => Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("scope must be `{SCOPE_RHIZOME}` or `{SCOPE_PROVIDER}`")).target(other).backend(BACKEND)),
                }
            }
            ("rescue.restore", Some(Body::RescueRestore(_))) => {
                let Some(mut rec) = self.record(op)?.filter(|r| !r.is_empty()) else {
                    return result(vec![action("rescue", "skipped", "nothing to restore: no pending rescue")], "");
                };
                let mut actions = Vec::new();
                let mut left = Vec::new();
                for id in std::mem::take(&mut rec.provider_modules) {
                    match remove_marker(&self.modules_dir, &id) {
                        Ok(true) => actions.push(action(&id, "enabled", format!("removed {}/{id}/{DISABLE_MARKER}", self.modules_dir.display()))),
                        Ok(false) => actions.push(action(&id, "skipped", "no disable marker (already re-enabled, or the module is gone)")),
                        Err(e) => {
                            actions.push(action(&id, "failed", e.to_string()));
                            left.push(id);
                        }
                    }
                }
                rec.provider_modules = left;
                let recs = std::mem::take(&mut rec.rhizome_modules);
                if !recs.is_empty() {
                    let (failed, a) = rhz.reenable(op, recs);
                    actions.extend(a);
                    rec.rhizome_modules = failed;
                }
                self.save_record(op, &rec)?;
                let note = if rec.is_empty() { "provider modules run again from the next boot; Rhizome modules are back now" } else { "some entries could not be restored and stay in the record" };
                result(actions, note)
            }
            _ => Err(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation").backend(BACKEND)),
        }
    }
}

/// For the audit line in daemon.log.
pub fn audit_details(req: &v1::Request) -> String {
    match &req.body {
        Some(Body::RescueDisable(d)) => format!("scope={}", d.scope.escape_debug()),
        Some(Body::RescueKillswitch(k)) => format!("on={}", k.on),
        Some(Body::RescueRestore(_)) => "restore".into(),
        _ => "(no body)".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rz-rescue-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("modules")).unwrap();
        fs::create_dir_all(d.join("state")).unwrap();
        d
    }

    #[derive(Default)]
    struct FakeRhz {
        enabled: RefCell<Vec<String>>,
        /// packages that cannot be re-enabled (e.g. signer changed)
        broken: Vec<String>,
    }
    impl RhizomeModules for FakeRhz {
        fn enabled(&self) -> Vec<String> {
            self.enabled.borrow().clone()
        }
        fn disable_all(&self, _op: &str) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>) {
            let pkgs: Vec<String> = self.enabled.borrow_mut().drain(..).collect();
            (pkgs.iter().map(|p| serde_json::json!({"package": p, "enabled": true})).collect(), pkgs.iter().map(|p| action(p, "disabled", "")).collect())
        }
        fn reenable(&self, _op: &str, recs: Vec<serde_json::Value>) -> (Vec<serde_json::Value>, Vec<v1::RescueAction>) {
            let mut failed = Vec::new();
            let mut acts = Vec::new();
            for r in recs {
                let p = r["package"].as_str().unwrap().to_string();
                if self.broken.contains(&p) {
                    acts.push(action(&p, "failed", "signer changed"));
                    failed.push(r);
                } else {
                    acts.push(action(&p, "enabled", ""));
                    self.enabled.borrow_mut().push(p);
                }
            }
            (failed, acts)
        }
    }

    fn module(d: &Path, id: &str, markers: &[&str]) {
        let m = d.join("modules").join(id);
        fs::create_dir_all(&m).unwrap();
        fs::write(m.join("module.prop"), format!("id={id}\nname=Mod {id}\nversion=v1\n")).unwrap();
        for k in markers {
            fs::write(m.join(k), "").unwrap();
        }
    }

    fn rescue(d: &Path) -> Rescue {
        Rescue { state: Some(d.join("state")), modules_dir: d.join("modules"), own_id: "rhizome".into(), provider: "KernelSU".into() }
    }

    fn req(op: &str, body: Option<Body>) -> v1::Request {
        v1::Request { request_id: "r".into(), operation: op.into(), device: String::new(), body }
    }

    fn run(r: &Rescue, rhz: &FakeRhz, op: &str, body: Option<Body>) -> Result<v1::RescueResult, ApiError> {
        match r.handle(&req(op, body), rhz, 1000)? {
            response::Result::RescueResult(x) => Ok(x),
            other => panic!("{other:?}"),
        }
    }

    fn disable(scope: &str) -> Option<Body> {
        Some(Body::RescueDisable(v1::RescueDisableRequest { scope: scope.into() }))
    }

    #[test]
    fn own_module_id_from_exe_path() {
        assert_eq!(own_module_id(Some(Path::new("/data/adb/modules/rhizome_dev/bin/rhizome-daemon"))), "rhizome_dev");
        assert_eq!(own_module_id(Some(Path::new("/x"))), "rhizome");
        assert_eq!(own_module_id(None), "rhizome");
    }

    #[test]
    fn provider_disable_then_restore_exactly() {
        let d = tmp("provider");
        module(&d, "rhizome", &[]);
        module(&d, "lsposed", &[]);
        module(&d, "shamiko", &["disable"]);
        module(&d, "gone", &["remove"]);
        module(&d, "busybox", &[]);
        fs::write(d.join("modules/stray-file"), "").unwrap();
        let r = rescue(&d);
        let rhz = FakeRhz::default();

        let st = r.status("rescue.status", &rhz).unwrap();
        assert_eq!(st.provider_modules.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["busybox", "gone", "lsposed", "rhizome", "shamiko"]);
        assert!(st.provider_modules[3].rhizome && st.pending.is_none());
        assert_eq!(st.provider_modules[2].name, "Mod lsposed");

        let res = run(&r, &rhz, "rescue.disable_modules", disable("provider")).unwrap();
        let disabled: Vec<&str> = res.actions.iter().filter(|a| a.action == "disabled").map(|a| a.target.as_str()).collect();
        assert_eq!(disabled, vec!["busybox", "lsposed"]);
        assert!(d.join("modules/lsposed/disable").is_file() && d.join("modules/busybox/disable").is_file());
        assert!(!d.join("modules/rhizome/disable").exists(), "own module untouched");
        let st = res.status.unwrap();
        assert_eq!(st.pending.as_ref().unwrap().provider_modules, vec!["busybox", "lsposed"]);
        assert!(st.provider_modules.iter().find(|m| m.id == "lsposed").unwrap().disabled_by_rescue);

        // a second disable adds nothing new and keeps the record
        let res = run(&r, &rhz, "rescue.disable_modules", disable("provider")).unwrap();
        assert!(res.actions.iter().all(|a| a.action == "skipped"));
        assert_eq!(r.record("x").unwrap().unwrap().provider_modules, vec!["busybox", "lsposed"]);

        // the user re-enabled busybox by hand meanwhile: restore skips it
        fs::remove_file(d.join("modules/busybox/disable")).unwrap();
        let res = run(&r, &rhz, "rescue.restore", Some(Body::RescueRestore(Default::default()))).unwrap();
        let acts: Vec<(&str, &str)> = res.actions.iter().map(|a| (a.target.as_str(), a.action.as_str())).collect();
        assert_eq!(acts, vec![("busybox", "skipped"), ("lsposed", "enabled")]);
        assert!(!d.join("modules/lsposed/disable").exists());
        assert!(d.join("modules/shamiko/disable").exists(), "the user's own disable stays");
        assert!(!d.join("state/rescue/last.json").exists(), "record deleted once everything is undone");
        let res = run(&r, &rhz, "rescue.restore", Some(Body::RescueRestore(Default::default()))).unwrap();
        assert_eq!(res.actions[0].detail, "nothing to restore: no pending rescue");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn rhizome_scope_records_and_restores_and_keeps_failures() {
        let d = tmp("rhizome");
        module(&d, "lsposed", &[]);
        let r = rescue(&d);
        let rhz = FakeRhz { enabled: RefCell::new(vec!["dev.a.one".into(), "dev.b.two".into()]), broken: vec!["dev.b.two".into()] };
        let res = run(&r, &rhz, "rescue.disable_modules", disable("rhizome")).unwrap();
        assert_eq!(res.actions.len(), 2);
        assert!(rhz.enabled().is_empty());
        // then the provider scope too: both add up in one record
        run(&r, &rhz, "rescue.disable_modules", disable("provider")).unwrap();
        let rec = r.record("x").unwrap().unwrap();
        assert_eq!((rec.rhizome_packages(), rec.provider_modules.clone()), (vec!["dev.a.one".to_string(), "dev.b.two".to_string()], vec!["lsposed".to_string()]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(d.join("state/rescue/last.json")).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(d.join("state/rescue")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let res = run(&r, &rhz, "rescue.restore", Some(Body::RescueRestore(Default::default()))).unwrap();
        assert!(res.actions.iter().any(|a| a.target == "dev.b.two" && a.action == "failed"));
        assert_eq!(rhz.enabled(), vec!["dev.a.one"]);
        let left = r.record("x").unwrap().unwrap();
        assert_eq!(left.rhizome_packages(), vec!["dev.b.two"]);
        assert!(left.provider_modules.is_empty());
        assert!(res.note.contains("stay in the record"));
        // nothing enabled: rhizome scope is a no-op
        let none = FakeRhz::default();
        let res = run(&r, &none, "rescue.disable_modules", disable("rhizome")).unwrap();
        assert_eq!(res.actions[0].action, "skipped");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn killswitch_and_bad_requests() {
        let d = tmp("ks");
        let r = rescue(&d);
        let rhz = FakeRhz::default();
        let on = |b| Some(Body::RescueKillswitch(v1::RescueKillswitchRequest { on: b }));
        let res = run(&r, &rhz, "rescue.killswitch", on(true)).unwrap();
        assert_eq!(res.actions[0].action, "created");
        assert!(res.status.unwrap().killswitch && d.join("state/disable").exists());
        assert_eq!(run(&r, &rhz, "rescue.killswitch", on(false)).unwrap().actions[0].action, "removed");
        assert_eq!(run(&r, &rhz, "rescue.killswitch", on(false)).unwrap().actions[0].action, "skipped");
        assert_eq!(run(&r, &rhz, "rescue.disable_modules", disable("everything")).unwrap_err().code, ErrorCode::InvalidRequest);
        assert_eq!(r.handle(&req("rescue.restore", None), &rhz, 1).unwrap_err().code, ErrorCode::InvalidRequest);
        // a corrupt record is reported, never overwritten
        fs::create_dir_all(d.join("state/rescue")).unwrap();
        fs::write(d.join("state/rescue/last.json"), "{").unwrap();
        assert_eq!(run(&r, &rhz, "rescue.disable_modules", disable("provider")).unwrap_err().code, ErrorCode::Internal);
        assert!(r.status("rescue.status", &rhz).unwrap().notes[0].contains("not valid JSON"));
        // no state dir: status works, changes are refused
        let ns = Rescue { state: None, ..rescue(&d) };
        assert!(ns.status("rescue.status", &rhz).is_ok());
        assert_eq!(run(&ns, &rhz, "rescue.killswitch", on(true)).unwrap_err().code, ErrorCode::CapabilityUnavailable);
        assert_eq!(audit_details(&req("rescue.disable_modules", disable("provider"))), "scope=provider");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn markers_refuse_bad_ids_and_non_directories() {
        let d = tmp("markers");
        let m = d.join("modules");
        assert!(create_marker(&m, "..").is_err());
        assert!(create_marker(&m, "a/b").is_err());
        assert_eq!(create_marker(&m, "missing").unwrap_err().kind(), io::ErrorKind::NotFound);
        fs::write(m.join("file"), "").unwrap();
        assert!(create_marker(&m, "file").is_err());
        assert!(!remove_marker(&m, "missing").unwrap());
        module(&d, "x1", &[]);
        assert!(create_marker(&m, "x1").unwrap());
        assert!(!create_marker(&m, "x1").unwrap());
        assert!(remove_marker(&m, "x1").unwrap());
        fs::create_dir_all(m.join("x1/disable")).unwrap();
        assert!(remove_marker(&m, "x1").is_err(), "a directory named disable is not removed");
        let _ = fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_never_followed() {
        let d = tmp("symlink");
        let m = d.join("modules");
        let outside = d.join("outside");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, m.join("evil")).unwrap();
        assert!(create_marker(&m, "evil").is_err());
        assert!(!outside.join("disable").exists());
        module(&d, "x2", &[]);
        std::os::unix::fs::symlink(outside.join("target"), m.join("x2/disable")).unwrap();
        assert!(!create_marker(&m, "x2").unwrap(), "an existing (dangling) symlink counts as present, nothing is created through it");
        assert!(!outside.join("target").exists());
        assert!(remove_marker(&m, "x2").is_err(), "a symlinked marker is left alone");
        // list_modules skips the symlinked module dir
        assert_eq!(list_modules(&m).unwrap().iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["x2"]);
        let _ = fs::remove_dir_all(&d);
    }
}
