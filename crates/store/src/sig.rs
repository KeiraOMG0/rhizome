//! Repository keys and the detached index signature (docs/STORE.md#signing).
//!
//! - Public key: 32 bytes Ed25519 (RFC 8032), written as 64 hex characters.
//! - Fingerprint (what the user compares when adding a repository): the first 16 bytes of
//!   SHA-256(public key), hex, in groups of 4: `3f2a 9c01 ...` (8 groups).
//! - `index.json.sig`: the Ed25519 signature of the exact bytes of `index.json`, as 128 hex
//!   characters (a trailing newline is allowed).
//! - Secret key file (`keys/…`, never committed): the 32-byte seed as 64 hex characters.
//!
//! Verification is strict (`verify_strict`: canonical S, no small-order key or R), matching
//! the manager's `Ed25519.java`.

use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::{hex, unhex, StoreError};

/// Parses a repository public key (64 hex characters).
pub fn parse_public_key(s: &str) -> Result<VerifyingKey, StoreError> {
    let b = unhex::<32>(s).ok_or_else(|| StoreError::Signature("a public key is 64 hex characters (32 bytes, Ed25519)".into()))?;
    let k = VerifyingKey::from_bytes(&b).map_err(|_| StoreError::Signature("not a valid Ed25519 public key".into()))?;
    if k.is_weak() {
        return Err(StoreError::Signature("weak (small-order) Ed25519 public key refused".into()));
    }
    Ok(k)
}

/// Fingerprint shown when a repository is added: first 16 bytes of SHA-256(key), grouped.
pub fn fingerprint(key: &[u8; 32]) -> String {
    let h = crate::sha256_hex(key);
    h.as_bytes()[..32].chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(" ")
}

/// Verifies the detached signature text (`index.json.sig`) over `message`.
pub fn verify(key: &VerifyingKey, message: &[u8], sig_text: &str) -> Result<(), StoreError> {
    let b = unhex::<64>(sig_text).ok_or_else(|| StoreError::Signature("index.json.sig must hold 128 hex characters".into()))?;
    let sig = Signature::from_bytes(&b);
    key.verify_strict(message, &sig)
        .map_err(|_| StoreError::Signature("does not verify with the repository key (tampered index, or the key changed)".into()))
}

/// Signs `message`; returns the `index.json.sig` text (hex + newline).
pub fn sign(key: &SigningKey, message: &[u8]) -> String {
    format!("{}\n", hex(&key.sign(message).to_bytes()))
}

/// A new random signing key (OS randomness).
pub fn generate() -> Result<SigningKey, StoreError> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| StoreError::Io(format!("no OS randomness: {e}")))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Reads a secret key file (64 hex characters of seed).
pub fn read_key_file(path: &Path) -> Result<SigningKey, StoreError> {
    let text = std::fs::read_to_string(path).map_err(|e| StoreError::Io(format!("cannot read key file {}: {e}", path.display())))?;
    let seed = unhex::<32>(&text).ok_or_else(|| StoreError::Io(format!("{}: expected 64 hex characters (an Ed25519 seed)", path.display())))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Writes a new secret key file; refuses to overwrite one (losing a key locks every user of
/// the repository out of updates signed with it).
pub fn write_key_file(path: &Path, key: &SigningKey) -> Result<(), StoreError> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| StoreError::Io(format!("cannot create {}: {e}", dir.display())))?;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).map_err(|e| StoreError::Io(format!("cannot create {} (it must not exist yet): {e}", path.display())))?;
    f.write_all(format!("{}\n", hex(&key.to_bytes())).as_bytes())
        .map_err(|e| StoreError::Io(format!("cannot write {}: {e}", path.display())))
}

/// The public key of a signing key, as hex.
pub fn public_hex(key: &SigningKey) -> String {
    hex(key.verifying_key().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 8032 section 7.1, tests 1-3: (secret seed, public key, message, signature).
    pub(crate) const RFC8032: [(&str, &str, &str, &str); 3] = [
        (
            "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ),
        (
            "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb",
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            "72",
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        ),
        (
            "c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7",
            "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
            "af82",
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        ),
    ];

    fn bytes(h: &str) -> Vec<u8> {
        (0..h.len() / 2).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap()).collect()
    }

    #[test]
    fn rfc8032_vectors() {
        for (seed, public, msg, sig) in RFC8032 {
            let sk = SigningKey::from_bytes(&unhex::<32>(seed).unwrap());
            assert_eq!(public_hex(&sk), public);
            assert_eq!(sign(&sk, &bytes(msg)).trim(), sig);
            let pk = parse_public_key(public).unwrap();
            verify(&pk, &bytes(msg), sig).unwrap();
            verify(&pk, &bytes(msg), &format!("{}\n", sig.to_uppercase())).unwrap();
        }
    }

    #[test]
    fn tampering_is_detected() {
        let (seed, public, _, _) = RFC8032[0];
        let sk = SigningKey::from_bytes(&unhex::<32>(seed).unwrap());
        let pk = parse_public_key(public).unwrap();
        let msg = br#"{"format":1,"name":"r","modules":[]}"#;
        let sig = sign(&sk, msg);
        verify(&pk, msg, &sig).unwrap();
        // one changed message byte
        let mut m2 = msg.to_vec();
        m2[3] ^= 1;
        assert!(verify(&pk, &m2, &sig).is_err());
        // every signature bit matters
        let raw = unhex::<64>(&sig).unwrap();
        for i in [0usize, 31, 32, 63] {
            let mut s = raw;
            s[i] ^= 0x01;
            assert!(verify(&pk, msg, &hex(&s)).is_err(), "byte {i}");
        }
        // a different key
        let other = parse_public_key(RFC8032[1].1).unwrap();
        assert!(verify(&other, msg, &sig).is_err());
        // malformed texts
        for bad in ["", "00", &sig[..100], &format!("{sig}00")] {
            assert!(verify(&pk, msg, bad).is_err());
        }
        // S >= L (non-canonical): S = L exactly, R from the real signature
        let mut s = raw;
        let l = bytes("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010");
        s[32..].copy_from_slice(&l);
        assert!(verify(&pk, msg, &hex(&s)).is_err());
    }

    #[test]
    fn keys_are_checked() {
        assert!(parse_public_key("00").is_err());
        assert!(parse_public_key(&"zz".repeat(32)).is_err());
        // identity point (small order): y = 1
        let mut id = [0u8; 32];
        id[0] = 1;
        assert!(parse_public_key(&hex(&id)).is_err());
        // same value in the manager's StoreTest.java
        assert_eq!(fingerprint(&unhex::<32>(RFC8032[0].1).unwrap()), "21fe 31df a154 a261 626b f854 046f d227");
    }

    #[test]
    fn key_file_round_trip_and_no_overwrite() {
        let dir = std::env::temp_dir().join(format!("rhizome-store-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("sub").join("test.key");
        let k = generate().unwrap();
        write_key_file(&path, &k).unwrap();
        assert_eq!(read_key_file(&path).unwrap().to_bytes(), k.to_bytes());
        assert!(write_key_file(&path, &generate().unwrap()).is_err());
        assert_ne!(generate().unwrap().to_bytes(), k.to_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod cross {
    /// The index both clients verify in their tests (the manager's StoreTest.java has the
    /// same text and signature): signed with RFC 8032 test key 1.
    pub(crate) fn cross_index() -> String {
        format!(
            r#"{{"format":1,"name":"Cross-check","maintainer":"","modules":[{{"package":"dev.rhizome.example","name":"Example module","kind":"root","versions":[{{"version_code":9,"version_name":"0.9.0","apk_url":"apks/dev.rhizome.example-9.apk","size":1234,"sha256":"{}","cert_sha256":"{}"}}]}}]}}"#,
            "a".repeat(64),
            "b".repeat(64)
        )
    }

    pub(crate) const CROSS_SIG: &str = "f7d364a72782b77132be82d67564931c716cf773140e46affca7e01bcff573c0325f5c0b64aa3c5e729fe88b89472079c9c5f0e1f643e2b0b6e757253059830b";

    #[test]
    fn cross_signature_is_stable_and_parses() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&crate::unhex::<32>(super::tests::RFC8032[0].0).unwrap());
        assert_eq!(super::sign(&sk, cross_index().as_bytes()).trim(), CROSS_SIG);
        let pk = super::parse_public_key(super::tests::RFC8032[0].1).unwrap();
        super::verify(&pk, cross_index().as_bytes(), CROSS_SIG).unwrap();
        crate::index::parse(cross_index().as_bytes()).unwrap();
    }
}
