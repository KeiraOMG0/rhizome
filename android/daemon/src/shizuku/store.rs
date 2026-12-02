//! `<state>/shizuku.json`: per-app Shizuku approvals (docs/SHIZUKU.md).
//!
//! Same identity rules as app grants (grants.rs): an app is its package name plus the SHA-256
//! of its signing certificate; a different signer under the same name gets nothing. Kept apart
//! from grants.json on purpose: `grants.set` replaces an app's capability set, and must never
//! add or drop root-level Shizuku access as a side effect. Written atomically (0600); a corrupt
//! file is moved aside and the daemon starts with no approvals and the feature disabled (fails
//! closed).

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::policy::Level;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub package: String,
    pub uid: u32,
    pub cert_sha256: String,
    /// Approved level; ignored when `denied`.
    #[serde(default)]
    pub level: Level,
    #[serde(default)]
    pub denied: bool,
    #[serde(default)]
    pub decided_at_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    /// Whether the Shizuku servers should run. Off until the owner enables the feature.
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    apps: Vec<Record>,
}

pub struct Store {
    path: Option<PathBuf>,
    file: StoreFile,
}

impl Store {
    pub fn load(path: Option<PathBuf>) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut file = StoreFile::default();
        if let Some(p) = &path {
            match fs::read(p) {
                Ok(bytes) => match serde_json::from_slice::<StoreFile>(&bytes) {
                    Ok(f) => file = f,
                    Err(e) => {
                        let aside = p.with_extension("json.corrupt");
                        let _ = fs::rename(p, &aside);
                        warnings.push(format!("{} is corrupt ({e}); moved to {}; Shizuku disabled, no approvals", p.display(), aside.display()));
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => warnings.push(format!("cannot read {}: {e}; Shizuku disabled, no approvals", p.display())),
            }
        }
        (Self { path, file }, warnings)
    }

    pub fn enabled(&self) -> bool {
        self.file.enabled
    }

    pub fn set_enabled(&mut self, on: bool) -> std::io::Result<()> {
        self.file.enabled = on;
        self.save()
    }

    pub fn records(&self) -> &[Record] {
        &self.file.apps
    }

    pub fn find(&self, package: &str) -> Option<&Record> {
        self.file.apps.iter().find(|r| r.package == package)
    }

    pub fn upsert(&mut self, rec: Record) -> std::io::Result<()> {
        self.file.apps.retain(|r| r.package != rec.package);
        self.file.apps.push(rec);
        self.file.apps.sort_by(|a, b| a.package.cmp(&b.package));
        self.save()
    }

    pub fn remove(&mut self, package: &str) -> std::io::Result<bool> {
        let before = self.file.apps.len();
        self.file.apps.retain(|r| r.package != package);
        let removed = before != self.file.apps.len();
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        let f = StoreFile { version: 1, enabled: self.file.enabled, apps: self.file.apps.clone() };
        let body = serde_json::to_vec_pretty(&f).map_err(std::io::Error::other)?;
        crate::grants::write_atomic(p, &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("au-shizuku-store-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.join("shizuku.json")
    }

    fn rec(pkg: &str, level: Level, denied: bool) -> Record {
        Record { package: pkg.into(), uid: 10100, cert_sha256: "ab".repeat(32), level, denied, decided_at_ms: 1 }
    }

    #[test]
    fn persists_enabled_and_records() {
        let p = tmp("persist");
        let (mut s, w) = Store::load(Some(p.clone()));
        assert!(w.is_empty() && !s.enabled(), "disabled by default");
        s.set_enabled(true).unwrap();
        s.upsert(rec("com.b.app", Level::Root, false)).unwrap();
        s.upsert(rec("com.a.app", Level::Shell, false)).unwrap();
        s.upsert(rec("com.b.app", Level::Shell, true)).unwrap(); // replaces
        let (s2, _) = Store::load(Some(p.clone()));
        assert!(s2.enabled());
        assert_eq!(s2.records().iter().map(|r| r.package.as_str()).collect::<Vec<_>>(), vec!["com.a.app", "com.b.app"]);
        assert!(s2.find("com.b.app").unwrap().denied);
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn remove_reports_whether_something_was_stored() {
        let (mut s, _) = Store::load(None);
        s.upsert(rec("com.a.app", Level::Shell, false)).unwrap();
        assert!(s.remove("com.a.app").unwrap());
        assert!(!s.remove("com.a.app").unwrap());
    }

    #[test]
    fn corrupt_file_fails_closed_and_is_kept_aside() {
        let p = tmp("corrupt");
        fs::write(&p, b"{not json").unwrap();
        let (s, w) = Store::load(Some(p.clone()));
        assert!(!s.enabled() && s.records().is_empty());
        assert_eq!(w.len(), 1);
        assert!(p.with_extension("json.corrupt").exists());
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn level_defaults_to_shell_for_old_records() {
        let f: StoreFile = serde_json::from_str(r#"{"version":1,"apps":[{"package":"a.b","uid":1,"cert_sha256":"x"}]}"#).unwrap();
        assert_eq!(f.apps[0].level, Level::Shell);
        assert!(!f.enabled);
    }
}
