//! Host-side repository builder (`rhizome store repo build`, docs/STORE.md#publishing):
//! reads a folder of module APKs, writes a publishable folder
//!
//! ```text
//! <out>/index.json        the index (format 1)
//! <out>/index.json.sig    Ed25519 signature of index.json (hex)
//! <out>/public-key.txt    the key users add the repository with, and its fingerprint
//! <out>/apks/<package>-<versionCode>.apk
//! ```
//!
//! APKs without a `rhizome.module` declaration are skipped (reported), so the whole `dist/`
//! folder can be given. Everything the index states about an APK (package, version, size,
//! SHA-256, signing certificate, normal/root) is read from the APK itself; descriptive fields
//! the APK does not carry (author, license, source URL, changelog, minimum daemon version)
//! come from an optional metadata file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use serde::Deserialize;

use crate::apk::{self, ApkInfo};
use crate::index::{self, Index, Kind, Module, Version};
use crate::{sig, StoreError};

/// The optional metadata file (`--meta`, e.g. `examples/store/store.json`).
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct RepoMeta {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub maintainer: String,
    #[serde(default)]
    pub modules: BTreeMap<String, ModuleMeta>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields)]
pub struct ModuleMeta {
    /// Overrides `rhizome.module.name`.
    #[serde(default)]
    pub name: String,
    /// Overrides `rhizome.module.description`.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub source_url: String,
    /// Applies to every version unless `min_daemon_versions` names that version code.
    #[serde(default)]
    pub min_daemon_version: String,
    #[serde(default)]
    pub min_daemon_versions: BTreeMap<String, String>,
    /// Version code (as a string key) -> changelog text.
    #[serde(default)]
    pub changelog: BTreeMap<String, String>,
}

impl RepoMeta {
    pub fn load(path: &Path) -> Result<RepoMeta, StoreError> {
        let b = std::fs::read(path).map_err(|e| StoreError::Io(format!("cannot read {}: {e}", path.display())))?;
        serde_json::from_slice(&b).map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))
    }
}

#[derive(Debug)]
pub struct BuildReport {
    pub index: Index,
    /// APKs that were not added, with the reason.
    pub skipped: Vec<(PathBuf, String)>,
    pub public_key: String,
    pub fingerprint: String,
}

/// `*.apk` files directly in `dir`, sorted.
pub fn collect_apks(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let rd = std::fs::read_dir(dir).map_err(|e| StoreError::Io(format!("cannot list {}: {e}", dir.display())))?;
    let mut v: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("apk"))).collect();
    v.sort();
    Ok(v)
}

/// Builds the index from `apks` (in memory; see [`write`]).
pub fn build_index(apks: &[(PathBuf, ApkInfo)], meta: &RepoMeta) -> Result<(Index, Vec<(PathBuf, String)>), StoreError> {
    let mut skipped = Vec::new();
    let mut modules: BTreeMap<String, Module> = BTreeMap::new();
    for (path, info) in apks {
        match info.module_api() {
            None => {
                skipped.push((path.clone(), "not a Rhizome module (no rhizome.module meta-data)".into()));
                continue;
            }
            Some("1") => {}
            Some(v) => {
                skipped.push((path.clone(), format!("module API `{v}` is not supported (expected 1)")));
                continue;
            }
        }
        let mm = meta.modules.get(&info.package).cloned().unwrap_or_default();
        let kind = if info.is_root_module() { Kind::Root } else { Kind::Normal };
        let m = modules.entry(info.package.clone()).or_insert_with(|| Module {
            package: info.package.clone(),
            name: first_nonempty(&[&mm.name, info.meta.get("rhizome.module.name").map(String::as_str).unwrap_or(""), &info.package]),
            description: first_nonempty(&[&mm.description, info.meta.get("rhizome.module.description").map(String::as_str).unwrap_or("")]),
            author: mm.author.clone(),
            license: mm.license.clone(),
            source_url: mm.source_url.clone(),
            kind,
            versions: Vec::new(),
        });
        // The newest version decides the kind shown (a module can gain or lose a worker).
        if m.versions.iter().all(|v| v.version_code < info.version_code) {
            m.kind = kind;
        }
        if m.versions.iter().any(|v| v.version_code == info.version_code) {
            return Err(StoreError::Apk(format!("{} version code {} is given twice ({})", info.package, info.version_code, path.display())));
        }
        let code = info.version_code.to_string();
        m.versions.push(Version {
            version_code: info.version_code,
            version_name: info.version_name.clone(),
            min_daemon_version: mm.min_daemon_versions.get(&code).cloned().unwrap_or_else(|| mm.min_daemon_version.clone()),
            apk_url: apk_file_name(&info.package, info.version_code),
            size: info.size,
            sha256: info.sha256.clone(),
            cert_sha256: info.cert_sha256.clone(),
            changelog: mm.changelog.get(&code).cloned().unwrap_or_default(),
        });
    }
    for m in modules.values_mut() {
        m.versions.sort_by(|a, b| b.version_code.cmp(&a.version_code));
    }
    let ix = Index {
        format: index::FORMAT,
        name: first_nonempty(&[&meta.name, "Rhizome modules"]),
        maintainer: meta.maintainer.clone(),
        modules: modules.into_values().collect(),
    };
    index::validate(&ix)?;
    Ok((ix, skipped))
}

fn first_nonempty(c: &[&str]) -> String {
    c.iter().find(|s| !s.trim().is_empty()).map(|s| s.to_string()).unwrap_or_default()
}

/// Relative APK path inside the published folder.
pub fn apk_file_name(package: &str, code: i64) -> String {
    format!("apks/{package}-{code}.apk")
}

/// Reads the APKs, builds and signs the index, writes the publishable folder.
pub fn build(apk_paths: &[PathBuf], meta: &RepoMeta, out: &Path, key: &SigningKey) -> Result<BuildReport, StoreError> {
    let mut infos = Vec::new();
    let mut skipped = Vec::new();
    for p in apk_paths {
        match apk::read(p) {
            Ok(i) => infos.push((p.clone(), i)),
            Err(e) => skipped.push((p.clone(), e.to_string())),
        }
    }
    let (ix, more) = build_index(&infos, meta)?;
    skipped.extend(more);
    for name in meta.modules.keys() {
        if !ix.modules.iter().any(|m| &m.package == name) {
            skipped.push((PathBuf::from(name), "listed in the metadata file but no APK of it was found".into()));
        }
    }
    write(out, &ix, &infos, key)?;
    let public = sig::public_hex(key);
    Ok(BuildReport { index: ix, skipped, fingerprint: sig::fingerprint(key.verifying_key().as_bytes()), public_key: public })
}

/// Writes the folder. An existing `out` must be empty or a previous build (has index.json);
/// its `apks/` is replaced.
pub fn write(out: &Path, ix: &Index, infos: &[(PathBuf, ApkInfo)], key: &SigningKey) -> Result<(), StoreError> {
    let io = |what: &Path, e: std::io::Error| StoreError::Io(format!("{}: {e}", what.display()));
    if out.exists() {
        let mut entries = std::fs::read_dir(out).map_err(|e| io(out, e))?;
        if entries.next().is_some() && !out.join("index.json").is_file() {
            return Err(StoreError::Io(format!("{} is not empty and not a previous repository build; choose an empty folder", out.display())));
        }
    }
    let apks = out.join("apks");
    if apks.exists() {
        std::fs::remove_dir_all(&apks).map_err(|e| io(&apks, e))?;
    }
    std::fs::create_dir_all(&apks).map_err(|e| io(&apks, e))?;
    for m in &ix.modules {
        for v in &m.versions {
            let (src, _) = infos.iter().find(|(_, i)| i.package == m.package && i.version_code == v.version_code).expect("built from these infos");
            let dst = out.join(&v.apk_url);
            std::fs::copy(src, &dst).map_err(|e| io(&dst, e))?;
        }
    }
    let mut json = serde_json::to_vec_pretty(ix).map_err(|e| StoreError::Io(e.to_string()))?;
    json.push(b'\n');
    // The signature covers these exact bytes; clients verify before parsing.
    let signature = sig::sign(key, &json);
    std::fs::write(out.join("index.json"), &json).map_err(|e| io(&out.join("index.json"), e))?;
    std::fs::write(out.join("index.json.sig"), signature).map_err(|e| io(&out.join("index.json.sig"), e))?;
    let pk = sig::public_hex(key);
    let fp = sig::fingerprint(key.verifying_key().as_bytes());
    let note = format!("{pk}\n# Ed25519 public key of this repository. Fingerprint: {fp}\n# Add it with: rhizome store add <URL of this folder> --key {pk}\n");
    std::fs::write(out.join("public-key.txt"), note).map_err(|e| io(&out.join("public-key.txt"), e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testapk;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rhizome-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// APKs in a folder -> build -> the published folder verifies, parses and matches the APKs.
    #[test]
    fn round_trip() {
        let src = tmp("build-src");
        let v1 = testapk::apk(&testapk::module_manifest("dev.rhizome.example", 8, "0.8.0", false, false), b"CERT", true);
        let v2 = testapk::apk(&testapk::module_manifest("dev.rhizome.example", 9, "0.9.0", true, true), b"CERT", false);
        let other = testapk::apk(&testapk::axml(&[("manifest", vec![testapk::Attr::str("package", 0, "com.example.plain"), testapk::Attr::int("versionCode", 0x0101_021b, 1)])], false), b"X", false);
        std::fs::write(src.join("a-v8.apk"), &v1).unwrap();
        std::fs::write(src.join("b-v9.APK"), &v2).unwrap();
        std::fs::write(src.join("plain.apk"), &other).unwrap();
        std::fs::write(src.join("broken.apk"), b"garbage").unwrap();
        std::fs::write(src.join("notes.txt"), b"ignored").unwrap();
        let meta: RepoMeta = serde_json::from_str(
            r#"{"name":"Test repo","maintainer":"me","modules":{"dev.rhizome.example":{"author":"A","license":"MIT",
                "source_url":"https://example.org/src","min_daemon_version":"0.9.0","min_daemon_versions":{"8":"0.8.0"},
                "changelog":{"9":"Root worker added."}},"com.missing":{}}}"#,
        )
        .unwrap();
        let out = src.join("out");
        let key = sig::generate().unwrap();
        let apks = collect_apks(&src).unwrap();
        assert_eq!(apks.len(), 4);
        let rep = build(&apks, &meta, &out, &key).unwrap();
        assert_eq!(rep.skipped.len(), 3, "{:?}", rep.skipped); // plain, broken, com.missing

        // A client's view: verify the signature over the bytes, then parse.
        let bytes = std::fs::read(out.join("index.json")).unwrap();
        let sigtext = std::fs::read_to_string(out.join("index.json.sig")).unwrap();
        let pk = sig::parse_public_key(&rep.public_key).unwrap();
        sig::verify(&pk, &bytes, &sigtext).unwrap();
        let ix = index::parse(&bytes).unwrap();
        assert_eq!(ix, rep.index);
        assert_eq!(ix.name, "Test repo");
        let m = &ix.modules[0];
        assert_eq!((m.package.as_str(), m.kind, m.name.as_str(), m.author.as_str()), ("dev.rhizome.example", Kind::Root, "Example module", "A"));
        assert_eq!(m.versions.iter().map(|v| v.version_code).collect::<Vec<_>>(), vec![9, 8]);
        assert_eq!(m.versions[0].min_daemon_version, "0.9.0");
        assert_eq!(m.versions[1].min_daemon_version, "0.8.0");
        assert_eq!(m.versions[0].changelog, "Root worker added.");
        for (v, data) in [(&m.versions[0], &v2), (&m.versions[1], &v1)] {
            let f = std::fs::read(out.join(&v.apk_url)).unwrap();
            assert_eq!(&f, data);
            assert_eq!(v.sha256, crate::sha256_hex(&f));
            assert_eq!(v.size, f.len() as u64);
            assert_eq!(v.cert_sha256, crate::sha256_hex(b"CERT"));
        }
        assert!(std::fs::read_to_string(out.join("public-key.txt")).unwrap().starts_with(&rep.public_key));

        // Tampering with the published index is caught by the signature.
        let mut t = bytes.clone();
        let pos = t.iter().position(|&b| b == b'9').unwrap();
        t[pos] = b'7';
        assert!(sig::verify(&pk, &t, &sigtext).is_err());

        // Rebuild into the same folder works; a foreign non-empty folder is refused.
        build(&apks, &meta, &out, &key).unwrap();
        assert!(build(&apks, &meta, &src, &key).is_err());
        let _ = std::fs::remove_dir_all(&src);
    }

    #[test]
    fn duplicate_versions_and_bad_meta() {
        let a = testapk::module_manifest("a.b", 1, "1", false, false);
        let info = apk::read_bytes(&testapk::apk(&a, b"C", false)).unwrap();
        let two = vec![(PathBuf::from("x.apk"), info.clone()), (PathBuf::from("y.apk"), info)];
        assert!(build_index(&two, &RepoMeta::default()).is_err());
        assert!(serde_json::from_str::<RepoMeta>(r#"{"nmae":"typo"}"#).is_err());
        // metadata that breaks an index rule is refused at build time
        let mut meta = RepoMeta::default();
        meta.modules.insert("a.b".into(), ModuleMeta { source_url: "http://insecure".into(), ..Default::default() });
        assert!(build_index(&two[..1], &meta).is_err());
    }
}
