//! The repository index (`index.json`, format 1, docs/STORE.md#index-format) and its
//! validation. Unknown fields are ignored (additive changes keep format 1); a higher
//! `format` is refused so an old client never misreads a new index.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{url, StoreError};

pub const FORMAT: u32 = 1;
/// Largest index accepted (bytes).
pub const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
/// Largest `index.json.sig` accepted (bytes).
pub const MAX_SIG_BYTES: u64 = 1024;
/// Largest APK accepted (bytes); a version's `size` must not exceed it.
pub const MAX_APK_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_MODULES: usize = 1000;
pub const MAX_VERSIONS: usize = 100;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Index {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub maintainer: String,
    pub modules: Vec<Module>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// An app that is a Rhizome client.
    Normal,
    /// Ships a worker the daemon runs as root (when the user enables it with root).
    Root,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Normal => "normal",
            Kind::Root => "root",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub package: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub source_url: String,
    pub kind: Kind,
    pub versions: Vec<Version>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub version_code: i64,
    pub version_name: String,
    /// Oldest daemon (`HelloResponse.daemon_version`) this version works with; empty = any.
    #[serde(default)]
    pub min_daemon_version: String,
    /// Absolute https:// URL or a plain path relative to the index's folder.
    pub apk_url: String,
    pub size: u64,
    /// SHA-256 of the APK file, lowercase hex.
    pub sha256: String,
    /// SHA-256 of the APK's signing certificate (DER), lowercase hex.
    pub cert_sha256: String,
    #[serde(default)]
    pub changelog: String,
}

impl Module {
    /// Versions, newest (highest version code) first.
    pub fn versions_desc(&self) -> Vec<&Version> {
        let mut v: Vec<&Version> = self.versions.iter().collect();
        v.sort_by(|a, b| b.version_code.cmp(&a.version_code));
        v
    }
}

/// Parses and validates index bytes (call only after the signature verified).
pub fn parse(bytes: &[u8]) -> Result<Index, StoreError> {
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return Err(StoreError::Index(format!("larger than {MAX_INDEX_BYTES} bytes")));
    }
    // Peek at `format` first so a newer index gets a clear message, not a field error.
    #[derive(Deserialize)]
    struct Head {
        format: Option<u32>,
    }
    let head: Head = serde_json::from_slice(bytes).map_err(|e| StoreError::Index(format!("not JSON: {e}")))?;
    match head.format {
        Some(FORMAT) => {}
        Some(f) => return Err(StoreError::Index(format!("format {f} is newer than this client understands ({FORMAT}); update Rhizome"))),
        None => return Err(StoreError::Index("no `format` field".into())),
    }
    let index: Index = serde_json::from_slice(bytes).map_err(|e| StoreError::Index(e.to_string()))?;
    validate(&index)?;
    Ok(index)
}

fn bad(s: impl Into<String>) -> StoreError {
    StoreError::Index(s.into())
}

fn text(field: &str, s: &str, max: usize, required: bool) -> Result<(), StoreError> {
    if required && s.trim().is_empty() {
        return Err(bad(format!("`{field}` is empty")));
    }
    if s.chars().count() > max {
        return Err(bad(format!("`{field}` is longer than {max} characters")));
    }
    if s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(bad(format!("`{field}` contains control characters")));
    }
    Ok(())
}

/// Android package name: two or more segments `[A-Za-z][A-Za-z0-9_]*`, at most 255 chars.
pub fn valid_package(p: &str) -> bool {
    p.len() <= 255
        && p.split('.').count() >= 2
        && p.split('.').all(|seg| {
            let mut b = seg.bytes();
            matches!(b.next(), Some(c) if c.is_ascii_alphabetic()) && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Dotted numeric version like `0.9.0` (1-4 parts, each 1-9 digits).
pub fn valid_dotted(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    (1..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Every rule of the format (both clients apply the same ones).
pub fn validate(ix: &Index) -> Result<(), StoreError> {
    if ix.format != FORMAT {
        return Err(bad(format!("format {} (expected {FORMAT})", ix.format)));
    }
    text("name", &ix.name, 100, true)?;
    text("maintainer", &ix.maintainer, 100, false)?;
    if ix.modules.len() > MAX_MODULES {
        return Err(bad(format!("more than {MAX_MODULES} modules")));
    }
    let mut seen = HashSet::new();
    for m in &ix.modules {
        if !valid_package(&m.package) {
            return Err(bad(format!("`{}` is not a valid package name", m.package)));
        }
        if !seen.insert(m.package.as_str()) {
            return Err(bad(format!("{} is listed twice", m.package)));
        }
        let at = |f: &str| format!("{}.{f}", m.package);
        text(&at("name"), &m.name, 100, true)?;
        text(&at("description"), &m.description, 1000, false)?;
        text(&at("author"), &m.author, 100, false)?;
        text(&at("license"), &m.license, 64, false)?;
        if !m.source_url.is_empty() {
            url::check_https(&m.source_url).map_err(|e| bad(format!("{}: {e}", at("source_url"))))?;
        }
        if m.versions.is_empty() || m.versions.len() > MAX_VERSIONS {
            return Err(bad(format!("{}: 1 to {MAX_VERSIONS} versions required", m.package)));
        }
        let mut codes = HashSet::new();
        for v in &m.versions {
            let at = |f: &str| format!("{} {}.{f}", m.package, v.version_code);
            if v.version_code <= 0 {
                return Err(bad(format!("{}: version_code must be positive", m.package)));
            }
            if !codes.insert(v.version_code) {
                return Err(bad(format!("{}: version_code {} is listed twice", m.package, v.version_code)));
            }
            text(&at("version_name"), &v.version_name, 64, false)?;
            if !v.min_daemon_version.is_empty() && !valid_dotted(&v.min_daemon_version) {
                return Err(bad(format!("{}: `{}` is not a version like 0.9.0", at("min_daemon_version"), v.min_daemon_version)));
            }
            if v.apk_url.contains("://") {
                url::check_https(&v.apk_url)
            } else {
                url::check_relative(&v.apk_url)
            }
            .map_err(|e| bad(format!("{}: {e}", at("apk_url"))))?;
            if v.size == 0 || v.size > MAX_APK_BYTES {
                return Err(bad(format!("{}: size must be 1..={MAX_APK_BYTES}", at("size"))));
            }
            if !is_hex64(&v.sha256) {
                return Err(bad(format!("{}: 64 lowercase hex characters expected", at("sha256"))));
            }
            if !is_hex64(&v.cert_sha256) {
                return Err(bad(format!("{}: 64 lowercase hex characters expected", at("cert_sha256"))));
            }
            text(&at("changelog"), &v.changelog, 4000, false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample() -> Index {
        Index {
            format: 1,
            name: "Test repo".into(),
            maintainer: "Someone".into(),
            modules: vec![Module {
                package: "dev.rhizome.example".into(),
                name: "Example module".into(),
                description: "Says hello as root.".into(),
                author: "Rhizome".into(),
                license: "MIT".into(),
                source_url: "https://example.org/src".into(),
                kind: Kind::Root,
                versions: vec![
                    Version {
                        version_code: 9,
                        version_name: "0.9.0".into(),
                        min_daemon_version: "0.9.0".into(),
                        apk_url: "apks/dev.rhizome.example-9.apk".into(),
                        size: 1234,
                        sha256: "a".repeat(64),
                        cert_sha256: "b".repeat(64),
                        changelog: "First.\nSecond line.".into(),
                    },
                    Version {
                        version_code: 8,
                        version_name: "0.8.0".into(),
                        min_daemon_version: String::new(),
                        apk_url: "https://cdn.example.org/x-8.apk".into(),
                        size: 1000,
                        sha256: "c".repeat(64),
                        cert_sha256: "b".repeat(64),
                        changelog: String::new(),
                    },
                ],
            }],
        }
    }

    fn json(ix: &Index) -> Vec<u8> {
        serde_json::to_vec(ix).unwrap()
    }

    #[test]
    fn round_trip_and_unknown_fields() {
        let ix = sample();
        assert_eq!(parse(&json(&ix)).unwrap(), ix);
        let mut v: serde_json::Value = serde_json::from_slice(&json(&ix)).unwrap();
        v["future_field"] = serde_json::json!({"x": 1});
        v["modules"][0]["versions"][0]["future"] = serde_json::json!(true);
        assert_eq!(parse(v.to_string().as_bytes()).unwrap(), ix);
        assert_eq!(ix.modules[0].versions_desc()[0].version_code, 9);
    }

    #[test]
    fn format_is_checked_first() {
        let e = parse(br#"{"format":2,"whatever":true}"#).unwrap_err();
        assert!(e.to_string().contains("newer"), "{e}");
        assert!(parse(br#"{"name":"x","modules":[]}"#).is_err());
        assert!(parse(b"not json").is_err());
        assert!(parse(br#"{"format":1,"name":"ok","modules":[]}"#).is_ok());
    }

    #[test]
    fn rules() {
        type Edit = fn(&mut Index);
        let cases: Vec<(&str, Edit)> = vec![
            ("empty name", |i| i.name = " ".into()),
            ("long name", |i| i.name = "x".repeat(101)),
            ("control char", |i| i.modules[0].description = "a\u{1b}[31m".into()),
            ("package", |i| i.modules[0].package = "nodots".into()),
            ("package digit", |i| i.modules[0].package = "1a.b".into()),
            ("package chars", |i| i.modules[0].package = "a.b-c".into()),
            ("duplicate package", |i| {
                let m = i.modules[0].clone();
                i.modules.push(m)
            }),
            ("http source", |i| i.modules[0].source_url = "http://x.org".into()),
            ("no versions", |i| i.modules[0].versions.clear()),
            ("dup code", |i| i.modules[0].versions[1].version_code = 9),
            ("zero code", |i| i.modules[0].versions[1].version_code = 0),
            ("min daemon", |i| i.modules[0].versions[0].min_daemon_version = "v1".into()),
            ("http apk", |i| i.modules[0].versions[0].apk_url = "http://x.org/a.apk".into()),
            ("dotdot apk", |i| i.modules[0].versions[0].apk_url = "../a.apk".into()),
            ("size 0", |i| i.modules[0].versions[0].size = 0),
            ("size big", |i| i.modules[0].versions[0].size = MAX_APK_BYTES + 1),
            ("sha upper", |i| i.modules[0].versions[0].sha256 = "A".repeat(64)),
            ("sha short", |i| i.modules[0].versions[0].sha256 = "a".repeat(63)),
            ("cert", |i| i.modules[0].versions[0].cert_sha256 = "x".repeat(64)),
            ("changelog", |i| i.modules[0].versions[0].changelog = "x".repeat(4001)),
        ];
        for (what, edit) in cases {
            let mut ix = sample();
            edit(&mut ix);
            assert!(parse(&json(&ix)).is_err(), "{what} should be refused");
        }
        // kind is an enum
        let mut v: serde_json::Value = serde_json::from_slice(&json(&sample())).unwrap();
        v["modules"][0]["kind"] = serde_json::json!("system");
        assert!(parse(v.to_string().as_bytes()).is_err());
        // size cap of the whole index
        let big = vec![b' '; MAX_INDEX_BYTES as usize + 1];
        assert!(parse(&big).is_err());
    }

    #[test]
    fn helpers() {
        assert!(valid_package("a.b") && valid_package("com.Example_1.x2"));
        assert!(!valid_package("a") && !valid_package("a..b") && !valid_package(".a.b") && !valid_package("a.b."));
        assert!(valid_dotted("0.9.0") && valid_dotted("1") && !valid_dotted("1.") && !valid_dotted("1.2.3.4.5") && !valid_dotted(""));
    }
}
