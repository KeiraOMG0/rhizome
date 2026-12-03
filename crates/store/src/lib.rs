//! Rhizome module store (docs/STORE.md): the signed repository index, its validation, the
//! Ed25519 signature, URL rules, update selection with signer pinning, and the host-side
//! repository builder. This crate does no networking: the CLI fetches over HTTPS (ureq +
//! rustls) and hands the bytes in; the manager app has its own Java port of the same rules.

pub mod apk;
pub mod builder;
pub mod config;
pub mod index;
pub mod select;
pub mod sig;
pub mod url;

/// The APK Signing Block reader the daemon uses (one source file, compiled into both crates),
/// so the host and the device compute the same certificate SHA-256.
#[path = "../../../android/daemon/src/apksig.rs"]
#[allow(dead_code)]
pub(crate) mod apksig;

#[cfg(test)]
pub(crate) mod testapk;

use std::fmt;

/// Why a store step failed. Every variant carries a reason meant for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The index is malformed or breaks a rule (format, sizes, names, URLs, hashes).
    Index(String),
    /// The index signature is missing, malformed or does not verify with the repository key.
    Signature(String),
    /// A URL breaks the URL rules (HTTPS only, ...).
    Url(String),
    /// A downloaded or local APK does not match the index, or cannot be read.
    Apk(String),
    /// Refused for safety (signer change, downgrade, ...).
    Refused(String),
    /// Local file / configuration problem.
    Io(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Index(s) => write!(f, "invalid repository index: {s}"),
            StoreError::Signature(s) => write!(f, "index signature: {s}"),
            StoreError::Url(s) => write!(f, "URL refused: {s}"),
            StoreError::Apk(s) => write!(f, "APK: {s}"),
            StoreError::Refused(s) => write!(f, "refused: {s}"),
            StoreError::Io(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// Lowercase hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Decodes hex (either case, surrounding whitespace ignored) into exactly `N` bytes.
pub fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.trim();
    if s.len() != N * 2 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// SHA-256 of `data`, lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(data))
}

#[cfg(test)]
mod tests {
    #[test]
    fn hex_round_trip() {
        assert_eq!(super::hex(&[0, 0xab, 0xff]), "00abff");
        assert_eq!(super::unhex::<3>(" 00ABff\n"), Some([0, 0xab, 0xff]));
        assert_eq!(super::unhex::<3>("00abf"), None);
        assert_eq!(super::unhex::<2>("zz00"), None);
        assert_eq!(super::unhex::<2>("é0"), None);
    }
}
