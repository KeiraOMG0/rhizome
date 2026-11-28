//! `<state>/sources.json`: runtime source chains set with `diag.sources.set`.
//!
//! 0600, written atomically (like grants.json). A corrupt file is moved aside to
//! `sources.json.corrupt` and every topic falls back to its config/default chain: this file
//! only reorders read-only sources, so losing it is harmless.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::grants::write_atomic;

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    version: u32,
    #[serde(default)]
    chains: BTreeMap<String, Vec<String>>,
}

/// Runtime chains by topic name. `path: None` keeps them in memory only.
pub struct Store {
    path: Option<PathBuf>,
    chains: BTreeMap<String, Vec<String>>,
}

impl Store {
    pub fn load(path: Option<PathBuf>) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut chains = BTreeMap::new();
        if let Some(p) = &path {
            match fs::read(p) {
                Ok(bytes) => match serde_json::from_slice::<StoreFile>(&bytes) {
                    Ok(f) => chains = f.chains,
                    Err(e) => {
                        let aside = p.with_extension("json.corrupt");
                        let _ = fs::rename(p, &aside);
                        warnings.push(format!("{} is corrupt ({e}); moved to {}; using config/default source chains", p.display(), aside.display()));
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => warnings.push(format!("cannot read {}: {e}; using config/default source chains", p.display())),
            }
        }
        (Self { path, chains }, warnings)
    }

    /// The runtime chain for `topic`, if one is set.
    pub fn chain(&self, topic: &str) -> Option<&[String]> {
        self.chains.get(topic).map(|c| c.as_slice())
    }

    /// Sets (or, with an empty chain, removes) the runtime chain of `topic` and saves.
    /// On a save error the in-memory state is left unchanged.
    pub fn set(&mut self, topic: &str, chain: Vec<String>) -> std::io::Result<()> {
        let mut next = self.chains.clone();
        if chain.is_empty() {
            next.remove(topic);
        } else {
            next.insert(topic.to_string(), chain);
        }
        if let Some(p) = &self.path {
            let body = serde_json::to_vec_pretty(&StoreFile { version: 1, chains: next.clone() }).map_err(std::io::Error::other)?;
            write_atomic(p, &body)?;
        }
        self.chains = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rhizome-sources-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn save_and_load() {
        let d = tmp("save");
        let p = d.join("sources.json");
        let (mut s, w) = Store::load(Some(p.clone()));
        assert!(w.is_empty() && s.chain("battery").is_none());
        s.set("battery", vec!["sysfs".into(), "android".into()]).unwrap();
        s.set("thermal", vec!["dumpsys".into()]).unwrap();
        let (s2, w) = Store::load(Some(p.clone()));
        assert!(w.is_empty());
        assert_eq!(s2.chain("battery").unwrap(), ["sysfs", "android"]);
        let mut s2 = s2;
        s2.set("battery", vec![]).unwrap();
        let (s3, _) = Store::load(Some(p.clone()));
        assert!(s3.chain("battery").is_none());
        assert_eq!(s3.chain("thermal").unwrap(), ["dumpsys"]);
        assert!(!d.join("sources.json.tmp").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let d = tmp("corrupt");
        let p = d.join("sources.json");
        fs::write(&p, b"{\x00not json").unwrap();
        let (s, w) = Store::load(Some(p.clone()));
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(s.chain("battery").is_none());
        assert!(!p.exists());
        assert!(d.join("sources.json.corrupt").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn memory_only_without_a_path() {
        let (mut s, w) = Store::load(None);
        assert!(w.is_empty());
        s.set("mounts", vec!["sysfs".into()]).unwrap();
        assert_eq!(s.chain("mounts").unwrap(), ["sysfs"]);
    }
}
