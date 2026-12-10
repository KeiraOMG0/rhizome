//! Reads what the repository builder needs from an APK on this computer: package name,
//! version code / name, `<application>` meta-data (the `rhizome.module*` declaration,
//! docs/MODULES.md) from the binary AndroidManifest.xml, and the signing certificate
//! (the daemon's own APK Signing Block reader). No aapt2, no text parsing.
//!
//! Binary XML ("AXML", frameworks/base/libs/androidfw/include/androidfw/ResourceTypes.h):
//! chunks of `u16 type, u16 header size, u32 size`: a string pool, a resource map (string
//! index -> attribute resource id) and XML tree nodes (start/end element with typed
//! attribute values). Only what is needed here is decoded; anything malformed is an error.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use crate::{apksig, StoreError};

/// Largest decompressed manifest accepted.
const MAX_MANIFEST: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApkInfo {
    pub package: String,
    pub version_code: i64,
    pub version_name: String,
    /// `<meta-data>` directly inside `<application>`: name -> value (typed values as text).
    pub meta: BTreeMap<String, String>,
    pub cert_sha256: String,
    pub sha256: String,
    pub size: u64,
}

impl ApkInfo {
    /// The `rhizome.module` API version, if the APK declares itself a module.
    pub fn module_api(&self) -> Option<&str> {
        self.meta.get("rhizome.module").map(String::as_str)
    }

    /// Root module = declares a worker class.
    pub fn is_root_module(&self) -> bool {
        self.meta.get("rhizome.module.worker").is_some_and(|w| !w.is_empty())
    }
}

fn err(s: impl Into<String>) -> StoreError {
    StoreError::Apk(s.into())
}

/// Reads an APK file.
pub fn read(path: &Path) -> Result<ApkInfo, StoreError> {
    let data = std::fs::read(path).map_err(|e| StoreError::Io(format!("cannot read {}: {e}", path.display())))?;
    read_bytes(&data).map_err(|e| match e {
        StoreError::Apk(s) => StoreError::Apk(format!("{}: {s}", path.display())),
        other => other,
    })
}

pub fn read_bytes(data: &[u8]) -> Result<ApkInfo, StoreError> {
    let manifest = zip_entry(data, "AndroidManifest.xml")?;
    let mut info = parse_manifest(&manifest)?;
    let cert = apksig::first_cert(&mut Cursor::new(data)).map_err(|e| err(format!("signing certificate: {e}")))?;
    info.cert_sha256 = crate::sha256_hex(&cert);
    info.sha256 = crate::sha256_hex(data);
    info.size = data.len() as u64;
    Ok(info)
}

/// The downloaded bytes must be exactly what the signed index describes.
pub fn verify_download(data: &[u8], m: &crate::index::Module, v: &crate::index::Version) -> Result<(), StoreError> {
    if data.len() as u64 != v.size {
        return Err(StoreError::Apk(format!("{} bytes, the index says {}", data.len(), v.size)));
    }
    let sha = crate::sha256_hex(data);
    if sha != v.sha256 {
        return Err(StoreError::Apk(format!("SHA-256 {sha} does not match the index ({})", v.sha256)));
    }
    let info = read_bytes(data)?;
    if info.cert_sha256 != v.cert_sha256 {
        return Err(StoreError::Apk(format!("signed by {}, the index says {}", info.cert_sha256, v.cert_sha256)));
    }
    if info.package != m.package || info.version_code != v.version_code {
        return Err(StoreError::Apk(format!("contains {} {} but the index says {} {}", info.package, info.version_code, m.package, v.version_code)));
    }
    Ok(())
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, StoreError> {
    b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]])).ok_or_else(|| err("truncated"))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, StoreError> {
    b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]])).ok_or_else(|| err("truncated"))
}

/// Extracts one entry (stored or deflated) via the central directory.
pub fn zip_entry(data: &[u8], want: &str) -> Result<Vec<u8>, StoreError> {
    zip_entry_limited(data, want, MAX_MANIFEST)
}

/// [`zip_entry`] with an explicit size limit for the extracted entry (e.g. a daemon binary in a
/// module zip, docs/NOROOT.md).
pub fn zip_entry_limited(data: &[u8], want: &str, limit: usize) -> Result<Vec<u8>, StoreError> {
    const EOCD: u32 = 0x0605_4b50;
    const CDH: u32 = 0x0201_4b50;
    const LFH: u32 = 0x0403_4b50;
    if data.len() < 22 {
        return Err(err("not a zip file"));
    }
    let lo = data.len().saturating_sub(22 + 65535);
    let eocd = (lo..=data.len() - 22).rev().find(|&i| u32_at(data, i).ok() == Some(EOCD)).ok_or_else(|| err("not a zip file (no end of central directory)"))?;
    let count = u16_at(data, eocd + 10)? as usize;
    let mut p = u32_at(data, eocd + 16)? as usize;
    for _ in 0..count {
        if u32_at(data, p)? != CDH {
            return Err(err("bad central directory"));
        }
        let method = u16_at(data, p + 10)?;
        let csize = u32_at(data, p + 20)? as usize;
        let usize_ = u32_at(data, p + 24)? as usize;
        let nlen = u16_at(data, p + 28)? as usize;
        let xlen = u16_at(data, p + 30)? as usize;
        let clen = u16_at(data, p + 32)? as usize;
        let local = u32_at(data, p + 42)? as usize;
        let name = data.get(p + 46..p + 46 + nlen).ok_or_else(|| err("truncated"))?;
        p += 46 + nlen + xlen + clen;
        if name != want.as_bytes() {
            continue;
        }
        if u32_at(data, local)? != LFH {
            return Err(err("bad local file header"));
        }
        let start = local + 30 + u16_at(data, local + 26)? as usize + u16_at(data, local + 28)? as usize;
        let raw = data.get(start..start.checked_add(csize).ok_or_else(|| err("size"))?).ok_or_else(|| err("entry runs past the end"))?;
        if usize_ > limit {
            return Err(err(format!("{want} is too large")));
        }
        return match method {
            0 => Ok(raw.to_vec()),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, limit).map_err(|e| err(format!("{want}: inflate failed: {e:?}"))),
            m => Err(err(format!("{want}: unsupported compression method {m}"))),
        };
    }
    Err(err(format!("no {want} in the APK")))
}

const RES_STRING_POOL: u16 = 0x0001;
const RES_XML: u16 = 0x0003;
const RES_XML_START_ELEMENT: u16 = 0x0102;
const RES_XML_END_ELEMENT: u16 = 0x0103;
const RES_XML_RESOURCE_MAP: u16 = 0x0180;
const UTF8_FLAG: u32 = 0x100;
const NONE: u32 = 0xffff_ffff;

const ATTR_NAME: u32 = 0x0101_0003;
const ATTR_VALUE: u32 = 0x0101_0024;
const ATTR_VERSION_CODE: u32 = 0x0101_021b;
const ATTR_VERSION_NAME: u32 = 0x0101_021c;

fn string_pool(b: &[u8], chunk: usize) -> Result<Vec<String>, StoreError> {
    let count = u32_at(b, chunk + 8)? as usize;
    let flags = u32_at(b, chunk + 16)?;
    let strings_start = chunk + u32_at(b, chunk + 20)? as usize;
    let header = u16_at(b, chunk + 2)? as usize;
    if count > 1 << 20 {
        return Err(err("string pool too large"));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = strings_start + u32_at(b, chunk + header + i * 4)? as usize;
        let s = if flags & UTF8_FLAG != 0 {
            // u8 lengths (1 or 2 bytes each): chars, then bytes.
            let mut q = off;
            let len8 = |q: &mut usize| -> Result<usize, StoreError> {
                let a = *b.get(*q).ok_or_else(|| err("truncated"))? as usize;
                *q += 1;
                if a & 0x80 != 0 {
                    let c = *b.get(*q).ok_or_else(|| err("truncated"))? as usize;
                    *q += 1;
                    Ok(((a & 0x7f) << 8) | c)
                } else {
                    Ok(a)
                }
            };
            let _chars = len8(&mut q)?;
            let n = len8(&mut q)?;
            let bytes = b.get(q..q + n).ok_or_else(|| err("truncated"))?;
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            let mut q = off;
            let mut n = u16_at(b, q)? as usize;
            q += 2;
            if n & 0x8000 != 0 {
                n = ((n & 0x7fff) << 16) | u16_at(b, q)? as usize;
                q += 2;
            }
            let units: Result<Vec<u16>, _> = (0..n).map(|k| u16_at(b, q + k * 2)).collect();
            String::from_utf16_lossy(&units?)
        };
        out.push(s);
    }
    Ok(out)
}

/// Typed attribute value as text (strings, decimal/hex ints, booleans).
fn value_text(strings: &[String], raw: u32, typ: u8, data: u32) -> String {
    if raw != NONE {
        if let Some(s) = strings.get(raw as usize) {
            return s.clone();
        }
    }
    match typ {
        0x03 => strings.get(data as usize).cloned().unwrap_or_default(),
        0x10 => (data as i32).to_string(),
        0x11 => format!("0x{data:x}"),
        0x12 => (data != 0).to_string(),
        0x04 => f32::from_bits(data).to_string(),
        _ => String::new(),
    }
}

/// Parses a binary AndroidManifest.xml.
pub fn parse_manifest(b: &[u8]) -> Result<ApkInfo, StoreError> {
    if u16_at(b, 0)? != RES_XML {
        return Err(err("AndroidManifest.xml is not binary XML"));
    }
    let mut p = u16_at(b, 2)? as usize;
    let mut strings: Vec<String> = Vec::new();
    let mut resmap: Vec<u32> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut info = ApkInfo { package: String::new(), version_code: 0, version_name: String::new(), meta: BTreeMap::new(), cert_sha256: String::new(), sha256: String::new(), size: 0 };
    let mut seen_manifest = false;
    while p + 8 <= b.len() {
        let typ = u16_at(b, p)?;
        let size = u32_at(b, p + 4)? as usize;
        if size < 8 || p + size > b.len() {
            return Err(err("bad chunk size in AndroidManifest.xml"));
        }
        match typ {
            RES_STRING_POOL => strings = string_pool(b, p)?,
            RES_XML_RESOURCE_MAP => resmap = (0..(size - 8) / 4).map(|i| u32_at(b, p + 8 + i * 4)).collect::<Result<_, _>>()?,
            RES_XML_START_ELEMENT => {
                let ext = p + u16_at(b, p + 2)? as usize;
                let name = strings.get(u32_at(b, ext + 4)? as usize).cloned().unwrap_or_default();
                let attr_start = u16_at(b, ext + 8)? as usize;
                let attr_size = u16_at(b, ext + 10)? as usize;
                let attr_count = u16_at(b, ext + 12)? as usize;
                let mut attrs: Vec<(u32, String, String)> = Vec::new(); // (res id, name, value)
                for i in 0..attr_count {
                    let a = ext + attr_start + i * attr_size;
                    let n = u32_at(b, a + 4)?;
                    let raw = u32_at(b, a + 8)?;
                    let vtype = *b.get(a + 15).ok_or_else(|| err("truncated"))?;
                    let data = u32_at(b, a + 16)?;
                    let id = resmap.get(n as usize).copied().unwrap_or(0);
                    attrs.push((id, strings.get(n as usize).cloned().unwrap_or_default(), value_text(&strings, raw, vtype, data)));
                }
                let get = |id: u32, nm: &str| attrs.iter().find(|(i, n, _)| (*i == id && id != 0) || n == nm).map(|(_, _, v)| v.clone());
                let path: Vec<&str> = stack.iter().map(String::as_str).collect();
                match (path.as_slice(), name.as_str()) {
                    ([], "manifest") => {
                        seen_manifest = true;
                        info.package = attrs.iter().find(|(i, n, _)| *i == 0 && n == "package").map(|(_, _, v)| v.clone()).unwrap_or_default();
                        let vc = get(ATTR_VERSION_CODE, "versionCode").unwrap_or_default();
                        info.version_code = vc.parse().map_err(|_| err(format!("versionCode `{vc}` is not a number")))?;
                        info.version_name = get(ATTR_VERSION_NAME, "versionName").unwrap_or_default();
                    }
                    (["manifest", "application"], "meta-data") => {
                        if let Some(k) = get(ATTR_NAME, "name") {
                            info.meta.insert(k, get(ATTR_VALUE, "value").unwrap_or_default());
                        }
                    }
                    _ => {}
                }
                stack.push(name);
            }
            RES_XML_END_ELEMENT => {
                stack.pop();
            }
            _ => {}
        }
        p += size;
    }
    if !seen_manifest || info.package.is_empty() {
        return Err(err("no <manifest package=...> in AndroidManifest.xml"));
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testapk::{self, Attr};

    #[test]
    fn reads_package_version_meta_and_cert() {
        for utf8 in [false, true] {
            for deflate in [false, true] {
                let apk = testapk::apk(&testapk::module_manifest("dev.rhizome.example", 9, "0.9.0", true, utf8), b"CERT-1", deflate);
                let i = read_bytes(&apk).unwrap();
                assert_eq!(i.package, "dev.rhizome.example");
                assert_eq!(i.version_code, 9);
                assert_eq!(i.version_name, "0.9.0");
                assert_eq!(i.module_api(), Some("1"));
                assert_eq!(i.meta["rhizome.module.name"], "Example module");
                assert!(i.is_root_module());
                assert_eq!(i.cert_sha256, crate::sha256_hex(b"CERT-1"));
                assert_eq!(i.sha256, crate::sha256_hex(&apk));
                assert_eq!(i.size, apk.len() as u64);
                // meta-data outside <application> is ignored
                assert!(!i.meta.contains_key("outside"));
            }
        }
    }

    #[test]
    fn non_module_and_bad_inputs() {
        let xml = testapk::axml(
            &[
                ("manifest", vec![Attr::str("package", 0, "com.example.app"), Attr::int("versionCode", 0x0101_021b, 3)]),
                ("application", vec![]),
            ],
            false,
        );
        let i = read_bytes(&testapk::apk(&xml, b"C", false)).unwrap();
        assert_eq!((i.package.as_str(), i.version_code, i.module_api()), ("com.example.app", 3, None));
        assert!(!i.is_root_module());
        assert!(read_bytes(b"not a zip at all, definitely not").is_err());
        assert!(parse_manifest(b"<manifest/>").is_err());
        // corruption never panics
        let apk = testapk::apk(&testapk::module_manifest("a.b", 1, "1", false, false), b"C", true);
        for i in 0..apk.len() {
            let mut a = apk.clone();
            a[i] ^= 0x5a;
            let _ = read_bytes(&a);
        }
    }

    /// The real example module from scripts/build_apks.py, when it was built (skipped otherwise).
    #[test]
    fn real_example_module() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let apk = root.join(format!("dist/rhizome-example-module-v{}.apk", env!("CARGO_PKG_VERSION")));
        if !apk.is_file() {
            return;
        }
        let i = read(&apk).unwrap();
        assert_eq!(i.package, "dev.rhizome.example");
        assert_eq!(i.module_api(), Some("1"));
        assert_eq!(i.meta["rhizome.module.worker"], "dev.rhizome.example.RootWorker");
        assert!(i.version_code > 0);
        if let Ok(want) = std::fs::read_to_string(root.join("module/manager.cert")) {
            assert_eq!(i.cert_sha256, want.trim());
        }
    }

    #[test]
    fn download_must_match_the_index() {
        let data = testapk::apk(&testapk::module_manifest("dev.rhizome.example", 9, "0.9.0", true, false), b"CERT", true);
        let mut m = crate::index::tests::sample().modules.remove(0);
        let v = &mut m.versions[0];
        v.size = data.len() as u64;
        v.sha256 = crate::sha256_hex(&data);
        v.cert_sha256 = crate::sha256_hex(b"CERT");
        let good = m.clone();
        verify_download(&data, &good, &good.versions[0]).unwrap();
        let mut bad = data.clone();
        bad[40] ^= 1;
        assert!(verify_download(&bad, &good, &good.versions[0]).is_err());
        assert!(verify_download(&data[..data.len() - 1], &good, &good.versions[0]).is_err());
        let mut wrong_cert = good.clone();
        wrong_cert.versions[0].cert_sha256 = "e".repeat(64);
        assert!(verify_download(&data, &wrong_cert, &wrong_cert.versions[0]).unwrap_err().to_string().contains("signed by"));
        let mut wrong_pkg = good.clone();
        wrong_pkg.package = "com.other.pkg".into();
        assert!(verify_download(&data, &wrong_pkg, &wrong_pkg.versions[0]).is_err());
        let mut wrong_code = good.clone();
        wrong_code.versions[0].version_code = 10;
        assert!(verify_download(&data, &wrong_code, &wrong_code.versions[0]).is_err());
    }
}
