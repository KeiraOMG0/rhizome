//! The two JSON documents inside a `.rzb` archive (docs/BACKUP.md):
//!
//! * `rhizome-backup.json`, the first entry: everything known before the data is streamed
//!   (package, versions, signer, uid, APKs with size and SHA-256, the data parts planned, the
//!   options used).
//! * `rhizome-checksums.json`, the last entry: per data part the number of entries, content
//!   bytes and SHA-256 (see [`crate::backup::archive`] for what is hashed), and the SHA-256 of
//!   the manifest entry. A data part is streamed as it is read, so its digest is only known at
//!   the end.

use serde::{Deserialize, Serialize};

use crate::capability::is_package_name;

pub const FORMAT: &str = "rhizome-backup";
/// Archive format version. A reader refuses a newer one (fields may change meaning).
pub const FORMAT_VERSION: u32 = 1;
pub const MANIFEST_NAME: &str = "rhizome-backup.json";
pub const CHECKSUMS_NAME: &str = "rhizome-checksums.json";
/// Largest manifest / checksums document accepted.
pub const MAX_JSON: u64 = 1 << 20;

/// Data parts, in archive order: credential-encrypted data, device-encrypted data, external
/// app data (`Android/data/<pkg>`), OBB files (`Android/obb/<pkg>`).
pub const PART_NAMES: &[&str] = &["ce", "de", "external", "obb"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Options {
    pub include_cache: bool,
    pub external: bool,
    pub obb: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApkInfo {
    /// File name as installed, e.g. `base.apk`, `split_config.arm64_v8a.apk`.
    pub name: String,
    pub size: u64,
    /// SHA-256 of the file content, lowercase hex (same as `sha256sum`).
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartInfo {
    /// One of [`PART_NAMES`].
    pub name: String,
    /// Directory it was read from, e.g. `/data/user/0/<pkg>` (informational).
    pub source: String,
    /// Top-level names left out, e.g. `cache`, `code_cache`, `no_backup`.
    #[serde(default)]
    pub excluded: Vec<String>,
    /// Content bytes and entries found when planning (the trailer has the exact values).
    #[serde(default)]
    pub estimated_bytes: u64,
    #[serde(default)]
    pub estimated_entries: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub package: String,
    #[serde(default)]
    pub label: String,
    pub version_code: i64,
    #[serde(default)]
    pub version_name: String,
    /// Signing certificate SHA-256 (lowercase hex), current first (as apps.info reports it).
    pub signing_cert_sha256: Vec<String>,
    /// App uid at backup time (restore uses the uid the app has then).
    pub uid: u32,
    /// Android user the data came from (only 0 is supported for now).
    #[serde(default)]
    pub user: u32,
    #[serde(default)]
    pub system_app: bool,
    #[serde(default)]
    pub target_sdk: u32,
    #[serde(default)]
    pub min_sdk: u32,
    pub android_sdk: u32,
    #[serde(default)]
    pub android_release: String,
    #[serde(default)]
    pub device_model: String,
    pub created_at_ms: u64,
    #[serde(default)]
    pub created_by: String,
    /// Compression of the whole archive stream: "gzip".
    pub compression: String,
    /// Whether the app was force-stopped before its data was read.
    #[serde(default)]
    pub app_stopped: bool,
    #[serde(default)]
    pub options: Options,
    /// base.apk first, then splits. Empty = data-only backup.
    #[serde(default)]
    pub apks: Vec<ApkInfo>,
    #[serde(default)]
    pub parts: Vec<PartInfo>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartSum {
    pub name: String,
    pub entries: u64,
    /// Content bytes of the part's regular files.
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checksums {
    pub format_version: u32,
    /// SHA-256 of the manifest entry's content (the JSON bytes).
    pub manifest_sha256: String,
    pub parts: Vec<PartSum>,
    /// Problems met while writing (files that shrank, unreadable entries skipped, ...).
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// `[A-Za-z0-9._-]+\.apk`, at most 255 bytes, not starting with a dot.
pub fn is_apk_name(n: &str) -> bool {
    n.len() > 4 && n.len() <= 255 && n.ends_with(".apk") && !n.starts_with('.') && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
}

pub fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Manifest {
    /// Structural checks every reader applies before trusting anything in the manifest.
    pub fn validate(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!("not a Rhizome backup (format {:?})", self.format));
        }
        if self.format_version == 0 || self.format_version > FORMAT_VERSION {
            return Err(format!("backup format version {} is not supported (this build reads up to {FORMAT_VERSION}); update Rhizome", self.format_version));
        }
        if !is_package_name(&self.package) {
            return Err(format!("invalid package name {:?}", self.package));
        }
        if self.compression != "gzip" {
            return Err(format!("unsupported compression {:?}", self.compression));
        }
        if self.signing_cert_sha256.iter().any(|c| !is_sha256_hex(c)) {
            return Err("invalid signing certificate digest".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for a in &self.apks {
            if !is_apk_name(&a.name) {
                return Err(format!("invalid APK name {:?}", a.name));
            }
            if !is_sha256_hex(&a.sha256) {
                return Err(format!("invalid SHA-256 for {}", a.name));
            }
            if !seen.insert(a.name.as_str()) {
                return Err(format!("APK {} listed twice", a.name));
            }
        }
        if !self.apks.is_empty() && self.apks[0].name != "base.apk" {
            return Err("the first APK must be base.apk".into());
        }
        let mut parts = std::collections::BTreeSet::new();
        for p in &self.parts {
            if !PART_NAMES.contains(&p.name.as_str()) {
                return Err(format!("unknown data part {:?}", p.name));
            }
            if !parts.insert(p.name.as_str()) {
                return Err(format!("data part {} listed twice", p.name));
            }
        }
        Ok(())
    }

    pub fn has_part(&self, name: &str) -> bool {
        self.parts.iter().any(|p| p.name == name)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("manifest serializes")
    }

    pub fn from_json(b: &[u8]) -> Result<Self, String> {
        let m: Manifest = serde_json::from_slice(b).map_err(|e| format!("manifest is not valid: {e}"))?;
        m.validate()?;
        Ok(m)
    }
}

impl Checksums {
    pub fn from_json(b: &[u8]) -> Result<Self, String> {
        let c: Checksums = serde_json::from_slice(b).map_err(|e| format!("checksums are not valid: {e}"))?;
        if c.format_version == 0 || c.format_version > FORMAT_VERSION {
            return Err(format!("checksums format version {} is not supported", c.format_version));
        }
        if !is_sha256_hex(&c.manifest_sha256) || c.parts.iter().any(|p| !is_sha256_hex(&p.sha256)) {
            return Err("checksums contain an invalid SHA-256".into());
        }
        Ok(c)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> Manifest {
        Manifest {
            format: FORMAT.into(),
            format_version: FORMAT_VERSION,
            package: "com.example.app".into(),
            label: "Example".into(),
            version_code: 42,
            version_name: "4.2".into(),
            signing_cert_sha256: vec!["ab".repeat(32)],
            uid: 10123,
            user: 0,
            system_app: false,
            target_sdk: 34,
            min_sdk: 29,
            android_sdk: 36,
            android_release: "16".into(),
            device_model: "Pixel".into(),
            created_at_ms: 1_764_000_000_000,
            created_by: "rhizome test".into(),
            compression: "gzip".into(),
            app_stopped: true,
            options: Options::default(),
            apks: vec![],
            parts: vec![],
            warnings: vec![],
        }
    }

    #[test]
    fn validation() {
        let mut m = sample();
        assert!(m.validate().is_ok());
        m.apks = vec![ApkInfo { name: "base.apk".into(), size: 1, sha256: "0".repeat(64) }, ApkInfo { name: "split_config.en.apk".into(), size: 1, sha256: "1".repeat(64) }];
        m.parts = vec![PartInfo { name: "ce".into(), source: "/x".into(), excluded: vec![], estimated_bytes: 0, estimated_entries: 0 }];
        assert!(m.validate().is_ok());
        assert_eq!(Manifest::from_json(m.to_json().as_bytes()).unwrap(), m);

        let bad = |f: &dyn Fn(&mut Manifest)| {
            let mut x = m.clone();
            f(&mut x);
            x.validate().unwrap_err()
        };
        assert!(bad(&|x| x.format = "zip".into()).contains("not a Rhizome backup"));
        assert!(bad(&|x| x.format_version = 2).contains("update Rhizome"));
        bad(&|x| x.package = "../etc".into());
        bad(&|x| x.compression = "zstd".into());
        bad(&|x| x.apks[1].name = "../../evil.apk".into());
        bad(&|x| x.apks[1].name = "base.apk".into());
        bad(&|x| x.apks.swap(0, 1));
        bad(&|x| x.apks[0].sha256 = "XYZ".into());
        bad(&|x| x.parts[0].name = "system".into());
        bad(&|x| x.parts.push(x.parts[0].clone()));
        bad(&|x| x.signing_cert_sha256 = vec!["nothex".into()]);
        assert!(Manifest::from_json(b"{}").is_err());
    }

    #[test]
    fn apk_names() {
        assert!(is_apk_name("base.apk"));
        assert!(is_apk_name("split_config.arm64_v8a.apk"));
        for n in [".apk", "a/b.apk", ".hidden.apk", "x.APK", "x.apk\0", "x y.apk"] {
            assert!(!is_apk_name(n), "{n}");
        }
    }
}
