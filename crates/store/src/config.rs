//! The CLI's list of trusted repositories (`<config dir>/rhizome/store.json`): index URL,
//! public key and the name the index had when it was added. Written atomically.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::StoreError;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    /// Index URL (…/index.json).
    pub url: String,
    /// Ed25519 public key, hex.
    pub key: String,
    /// The index `name` when the repository was added (display only).
    #[serde(default)]
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    #[serde(default)]
    pub repos: Vec<Repo>,
}

/// `%APPDATA%\rhizome\store.json` on Windows, `$XDG_CONFIG_HOME/rhizome/store.json` or
/// `~/.config/rhizome/store.json` elsewhere.
pub fn default_path() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(base.join("rhizome").join("store.json"))
}

impl Config {
    /// A missing file is an empty list; a corrupt one is an error (never silently dropped).
    pub fn load(path: &Path) -> Result<Config, StoreError> {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| StoreError::Io(format!("{} is not valid ({e}); fix or delete it", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(StoreError::Io(format!("cannot read {}: {e}", path.display()))),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), StoreError> {
        let io = |e: std::io::Error| StoreError::Io(format!("cannot write {}: {e}", path.display()));
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let tmp = path.with_extension("json.tmp");
        let mut text = serde_json::to_string_pretty(self).map_err(|e| StoreError::Io(e.to_string()))?;
        text.push('\n');
        std::fs::write(&tmp, text).map_err(io)?;
        std::fs::rename(&tmp, path).map_err(io)
    }

    /// Finds a repository by index URL, name (case-insensitive) or the URL the user typed.
    pub fn find(&self, what: &str) -> Option<usize> {
        let as_url = crate::url::index_url(what).ok();
        self.repos.iter().position(|r| r.url == what || as_url.as_deref() == Some(r.url.as_str()) || (!r.name.is_empty() && r.name.eq_ignore_ascii_case(what)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_save_find() {
        let dir = std::env::temp_dir().join(format!("rhizome-store-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("store.json");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
        let mut c = Config::default();
        c.repos.push(Repo { url: "https://h/r/index.json".into(), key: "ab".repeat(32), name: "My Repo".into() });
        c.save(&path).unwrap();
        let c2 = Config::load(&path).unwrap();
        assert_eq!(c2, c);
        assert_eq!(c2.find("https://h/r/index.json"), Some(0));
        assert_eq!(c2.find("https://h/r"), Some(0));
        assert_eq!(c2.find("my repo"), Some(0));
        assert_eq!(c2.find("other"), None);
        std::fs::write(&path, "{broken").unwrap();
        assert!(Config::load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
