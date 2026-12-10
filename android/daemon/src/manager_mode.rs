//! Manager advanced mode state: `<state>/manager.json` (docs/SECURITY.md "Manager advanced mode").
//!
//! The decision logic (who may change it, which capabilities it may hold) is
//! `rhizome_core::advanced`; this module only keeps the state and its file:
//! - written atomically (tmp + fsync + rename, mode 0600) **before** the new state takes effect,
//!   so a failed save changes nothing;
//! - fail closed when loading: a missing file is "off"; a corrupt one, one with an invalid
//!   capability list, or one that group/others may write is moved aside to
//!   `manager.json.corrupt` (or ignored) and the mode starts **off**, with a warning;
//! - `path: None` keeps the state in memory only (tests, --stdio without a state dir).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rhizome_core::advanced::{self, AdvancedState};
use rhizome_core::capability::CapabilitySet;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{self, request};

use crate::grants::write_atomic;

pub struct ManagerMode {
    path: Option<PathBuf>,
    state: Mutex<AdvancedState>,
    /// Config `manager.allow_self_advanced`; changed live by [`ManagerMode::set_allow_self`].
    allow_self: AtomicBool,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Reads and checks the stored state. `Err` = do not trust it (the reason for the log).
fn read(p: &Path) -> Result<Option<AdvancedState>, String> {
    let bytes = match fs::read(p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read it: {e}")),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(p).map_err(|e| format!("cannot stat it: {e}"))?;
        if m.mode() & 0o022 != 0 || (m.uid() != 0 && m.uid() != euid()) {
            return Err(format!("it is writable by others or not owned by the daemon (mode {:04o}, uid {})", m.mode() & 0o7777, m.uid()));
        }
    }
    let mut st: AdvancedState = serde_json::from_slice(&bytes).map_err(|e| format!("it is corrupt ({e})"))?;
    st.capabilities = advanced::parse_capabilities("manager.json", &st.capabilities).map_err(|e| format!("its capability list is invalid ({})", e.reason))?;
    Ok(Some(st))
}

/// The daemon's own uid (0 on a device; the test user in unit tests).
#[cfg(unix)]
fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

impl ManagerMode {
    /// Loads `<state>/manager.json`. Returns warnings to log; any doubt means "off".
    pub fn load(path: Option<PathBuf>, allow_self: bool) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut state = AdvancedState::default();
        if let Some(p) = &path {
            match read(p) {
                Ok(Some(st)) => state = st,
                Ok(None) => {}
                Err(why) => {
                    let aside = p.with_extension("json.corrupt");
                    let moved = fs::rename(p, &aside).is_ok();
                    warnings.push(format!(
                        "{}: {why}; manager advanced mode starts OFF{}",
                        p.display(),
                        if moved { format!(" (file moved to {})", aside.display()) } else { String::new() }
                    ));
                }
            }
        }
        let m = Self { path, state: Mutex::new(state), allow_self: AtomicBool::new(allow_self) };
        // Same rule as a live change of the setting: a self-enabled mode does not survive
        // manager.allow_self_advanced = false.
        if !allow_self {
            match m.revoke_self_enabled() {
                Ok(Some(done)) => warnings.push(format!("manager.allow_self_advanced = false: {done}")),
                Ok(None) => {}
                Err(e) => warnings.push(e),
            }
        }
        (m, warnings)
    }

    fn lock(&self) -> MutexGuard<'_, AdvancedState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn state(&self) -> AdvancedState {
        self.lock().clone()
    }

    /// The manager's allowed set for a session (see `AdvancedState::manager_allowed`).
    pub fn manager_allowed(&self, base: &CapabilitySet, requested: &CapabilitySet) -> CapabilitySet {
        self.lock().manager_allowed(base, requested)
    }

    /// `manager.advanced.get` / `manager.advanced.set`. A change is saved before it takes
    /// effect; the caller logs it (daemon.log + audit + operations log).
    pub fn handle(&self, op: &str, body: Option<&request::Body>, peer_class: &str) -> Result<v1::ManagerAdvanced, ApiError> {
        let mut st = self.lock();
        match body {
            None | Some(request::Body::ManagerAdvancedGet(_)) if op == "manager.advanced.get" => {}
            Some(request::Body::ManagerAdvancedSet(r)) if op == "manager.advanced.set" => {
                let next = advanced::apply(op, &st, r, peer_class, self.allow_self(), now_ms())?;
                if let Some(p) = &self.path {
                    let body = serde_json::to_vec_pretty(&next).map_err(|e| ApiError::new(ErrorCode::Internal, op, e.to_string()))?;
                    write_atomic(p, &body).map_err(|e| ApiError::new(ErrorCode::Internal, op, format!("cannot save {}: {e}; nothing changed", p.display())))?;
                }
                *st = next;
            }
            _ => return Err(ApiError::new(ErrorCode::InvalidRequest, op, "request body does not match the operation")),
        }
        Ok(st.to_wire(self.allow_self()))
    }

    pub fn allow_self(&self) -> bool {
        self.allow_self.load(Ordering::SeqCst)
    }

    /// Applies `manager.allow_self_advanced` live (settings.set / reload). Turning it off also
    /// turns advanced mode off when the manager switched it on itself (`changed_by` =
    /// "manager"): that is exactly what the setting forbids. A mode the host or root turned on
    /// stays on (they may always do that). Returns what was done, for the log; `Err` = the
    /// mode was on and could not be saved as off (the setting still changed).
    pub fn set_allow_self(&self, allow: bool) -> Result<Option<String>, String> {
        let was = self.allow_self.swap(allow, Ordering::SeqCst);
        if allow || !was {
            return Ok(None);
        }
        self.revoke_self_enabled()
    }

    fn revoke_self_enabled(&self) -> Result<Option<String>, String> {
        let mut st = self.lock();
        if !st.enabled || st.changed_by != "manager" {
            return Ok(None);
        }
        let next = AdvancedState { enabled: false, capabilities: st.capabilities.clone(), changed_at_ms: now_ms(), changed_by: "settings".into() };
        if let Some(p) = &self.path {
            let body = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
            write_atomic(p, &body).map_err(|e| format!("cannot save {}: {e}; advanced mode is still on", p.display()))?;
        }
        *st = next;
        Ok(Some("manager advanced mode turned off (the manager had turned it on itself)".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhizome_core::capability::Capability;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> (Dir, PathBuf) {
        let d = std::env::temp_dir().join(format!("rz-mgrmode-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = d.join("manager.json");
        (Dir(d), p)
    }

    fn set(enabled: bool, caps: &[&str]) -> request::Body {
        request::Body::ManagerAdvancedSet(v1::ManagerAdvancedSetRequest { enabled, capabilities: caps.iter().map(|s| s.to_string()).collect() })
    }

    fn caps(names: &[&str]) -> CapabilitySet {
        names.iter().map(|n| n.parse().unwrap()).collect()
    }

    #[test]
    fn missing_file_is_off() {
        let (_d, p) = dir("missing");
        let (m, w) = ManagerMode::load(Some(p.clone()), true);
        assert!(w.is_empty());
        assert!(!m.state().enabled);
        assert!(!p.exists(), "loading never creates the file");
        let base = caps(&["device.read", "grants.manage"]);
        assert_eq!(m.manager_allowed(&base, &caps(&["files.write"])), base);
    }

    #[test]
    fn change_is_saved_0600_and_survives_a_restart() {
        let (_d, p) = dir("persist");
        let (m, _) = ManagerMode::load(Some(p.clone()), true);
        let r = m.handle("manager.advanced.set", Some(&set(true, &["files.write", "packages.manage"])), "manager").unwrap();
        assert!(r.enabled && r.self_enable_allowed);
        assert_eq!(r.changed_by, "manager");
        assert!(!p.with_extension("json.tmp").exists(), "no temporary file left");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let (m2, w) = ManagerMode::load(Some(p.clone()), true);
        assert!(w.is_empty(), "{w:?}");
        let st = m2.state();
        assert!(st.enabled);
        assert_eq!(st.capabilities, vec!["files.write", "packages.manage"]);
        assert!(st.changed_at_ms > 0);
        let got = m2.manager_allowed(&caps(&["device.read"]), &caps(&["files.write", "process.control"]));
        assert!(got.contains(&Capability::FilesWrite) && !got.contains(&Capability::ProcessControl));
        // get changes nothing
        assert!(m2.handle("manager.advanced.get", None, "app").unwrap().enabled);
    }

    #[test]
    fn corrupt_or_invalid_file_starts_off_and_is_kept_aside() {
        for (name, body) in [("garbage", &b"{not json"[..]), ("badcaps", br#"{"enabled":true,"capabilities":["grants.manage"]}"#), ("binary", b"\0\0\0")] {
            let (_d, p) = dir(name);
            fs::write(&p, body).unwrap();
            let (m, w) = ManagerMode::load(Some(p.clone()), true);
            assert_eq!(w.len(), 1, "{name}");
            assert!(w[0].contains("starts OFF"), "{}", w[0]);
            assert!(!m.state().enabled, "{name}");
            assert!(p.with_extension("json.corrupt").exists(), "{name}");
            assert!(!p.exists(), "{name}");
        }
    }

    #[test]
    fn allow_self_off_turns_a_self_enabled_mode_off_live_and_at_start() {
        let (_d, p) = dir("allowself");
        let (m, _) = ManagerMode::load(Some(p.clone()), true);
        m.handle("manager.advanced.set", Some(&set(true, &["files.write"])), "manager").unwrap();
        // Turning it on again (or "on" while on) changes nothing.
        assert_eq!(m.set_allow_self(true).unwrap(), None);
        let done = m.set_allow_self(false).unwrap().unwrap();
        assert!(done.contains("turned off"), "{done}");
        let st = m.state();
        assert!(!st.enabled && st.changed_by == "settings");
        assert_eq!(st.capabilities, vec!["files.write"], "the list is kept");
        assert!(!m.handle("manager.advanced.get", None, "manager").unwrap().self_enable_allowed);
        // The manager can no longer turn it on; saved as off.
        assert!(m.handle("manager.advanced.set", Some(&set(true, &["files.write"])), "manager").is_err());
        assert!(!ManagerMode::load(Some(p.clone()), true).0.state().enabled);
        // A mode the host turned on stays on.
        assert!(m.set_allow_self(true).unwrap().is_none());
        m.handle("manager.advanced.set", Some(&set(true, &["files.write"])), "host").unwrap();
        assert_eq!(m.set_allow_self(false).unwrap(), None);
        assert!(m.state().enabled);
        // At start: a self-enabled mode with the setting off starts off.
        m.set_allow_self(true).unwrap();
        m.handle("manager.advanced.set", Some(&set(true, &["files.write"])), "manager").unwrap();
        let (m2, w) = ManagerMode::load(Some(p.clone()), false);
        assert!(!m2.state().enabled && w.len() == 1, "{w:?}");
    }

    #[cfg(unix)]
    #[test]
    fn writable_by_others_is_not_trusted() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, p) = dir("perms");
        fs::write(&p, br#"{"enabled":true,"capabilities":["files.write"]}"#).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o666)).unwrap();
        let (m, w) = ManagerMode::load(Some(p.clone()), true);
        assert!(!m.state().enabled);
        assert!(w[0].contains("writable by others"), "{w:?}");
    }

    #[test]
    fn failed_save_changes_nothing() {
        let (d, p) = dir("failsave");
        let (m, _) = ManagerMode::load(Some(p.clone()), true);
        m.handle("manager.advanced.set", Some(&set(true, &["files.write"])), "host").unwrap();
        let before = fs::read(&p).unwrap();
        // Make the rename target impossible: a directory where the temporary file must go.
        fs::create_dir_all(p.with_extension("json.tmp")).unwrap();
        let e = m.handle("manager.advanced.set", Some(&set(false, &[])), "host").unwrap_err();
        assert_eq!(e.code, ErrorCode::Internal);
        assert!(m.state().enabled, "memory unchanged after a failed save");
        assert_eq!(fs::read(&p).unwrap(), before, "file unchanged");
        drop(d);
    }

    #[test]
    fn self_enable_follows_the_config() {
        let (m, _) = ManagerMode::load(None, false);
        let e = m.handle("manager.advanced.set", Some(&set(true, &[])), "manager").unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        assert!(!m.state().enabled);
        assert!(m.handle("manager.advanced.set", Some(&set(true, &[])), "root").unwrap().enabled);
        let off = m.handle("manager.advanced.set", Some(&set(false, &[])), "manager").unwrap();
        assert!(!off.enabled && !off.self_enable_allowed);
        assert_eq!(m.handle("manager.advanced.set", Some(&set(true, &[])), "app").unwrap_err().code, ErrorCode::PermissionDenied);
        assert_eq!(m.handle("manager.advanced.get", Some(&set(true, &[])), "host").unwrap_err().code, ErrorCode::InvalidRequest);
    }
}
