//! Reads the signing certificate of an installed APK from its APK Signing Block
//! (signature scheme v3, else v2), the same block PackageManager verified at install time.
//!
//! We only *read* the certificate; we do not re-verify signatures. Files under /data/app
//! are written only by PackageManager after verification, so the block there is trusted.
//! Apps signed only with v1 (JAR) signatures are not supported (minSdk 24+ tooling signs
//! v2 by default); they are reported as unresolvable and therefore never granted.
//!
//! Layout (from the end of the file): End of Central Directory -> central directory offset;
//! the signing block sits right before the central directory:
//!   u64 size | pairs: (u64 len, u32 id, value[len-4])... | u64 size | "APK Sig Block 42"
//! v2/v3 value: lp(signers: lp(signer: lp(signed_data: lp(digests) lp(certs: lp(cert)...) ...) ...))
//! where lp(x) is a u32 little-endian length prefix.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use sha2::{Digest, Sha256};

const EOCD_MAGIC: u32 = 0x0605_4b50;
const SIG_BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";
const ID_V2: u32 = 0x7109_871a;
const ID_V3: u32 = 0xf053_68c0;
const ID_V31: u32 = 0x1b93_ad61;
/// Signing blocks are small (a few KiB); refuse absurd sizes from a corrupt file.
const MAX_BLOCK: u64 = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ApkSigError {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("not a zip file (no end of central directory)")]
    NoEocd,
    #[error("no APK signing block (v1-only or unsigned APK)")]
    NoSigBlock,
    #[error("no v2/v3 signature in the signing block")]
    NoV2V3,
    #[error("malformed signing block: {0}")]
    Malformed(&'static str),
}

/// SHA-256 (lowercase hex) of the first signer's certificate, DER-encoded.
pub fn cert_sha256(path: &Path) -> Result<String, ApkSigError> {
    let cert = first_cert(&mut File::open(path)?)?;
    Ok(hex(&Sha256::digest(&cert)))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn first_cert<R: Read + Seek>(f: &mut R) -> Result<Vec<u8>, ApkSigError> {
    let cd_offset = central_directory_offset(f)?;
    let block = signing_block(f, cd_offset)?;
    // Prefer v3.1/v3 (they carry the current cert after rotation), then v2.
    for id in [ID_V31, ID_V3, ID_V2] {
        if let Some(v) = find_pair(&block, id)? {
            return cert_from_scheme_value(v);
        }
    }
    Err(ApkSigError::NoV2V3)
}

fn central_directory_offset<R: Read + Seek>(f: &mut R) -> Result<u64, ApkSigError> {
    let len = f.seek(SeekFrom::End(0))?;
    // EOCD is 22 bytes + a comment of up to 65535 bytes.
    let tail_len = len.min(22 + 65535);
    f.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail)?;
    if tail.len() < 22 {
        return Err(ApkSigError::NoEocd);
    }
    for i in (0..=tail.len() - 22).rev() {
        if u32::from_le_bytes(tail[i..i + 4].try_into().unwrap()) == EOCD_MAGIC {
            let comment_len = u16::from_le_bytes(tail[i + 20..i + 22].try_into().unwrap()) as usize;
            if i + 22 + comment_len == tail.len() {
                return Ok(u32::from_le_bytes(tail[i + 16..i + 20].try_into().unwrap()) as u64);
            }
        }
    }
    Err(ApkSigError::NoEocd)
}

/// Returns the ID-value pairs region of the signing block.
fn signing_block<R: Read + Seek>(f: &mut R, cd_offset: u64) -> Result<Vec<u8>, ApkSigError> {
    if cd_offset < 32 {
        return Err(ApkSigError::NoSigBlock);
    }
    f.seek(SeekFrom::Start(cd_offset - 24))?;
    let mut footer = [0u8; 24];
    f.read_exact(&mut footer)?;
    if &footer[8..24] != SIG_BLOCK_MAGIC {
        return Err(ApkSigError::NoSigBlock);
    }
    let size = u64::from_le_bytes(footer[0..8].try_into().unwrap());
    // size counts everything after the leading u64: pairs + trailing u64 + magic.
    if !(24..=MAX_BLOCK).contains(&size) || size + 8 > cd_offset {
        return Err(ApkSigError::Malformed("block size"));
    }
    let start = cd_offset - size - 8;
    f.seek(SeekFrom::Start(start))?;
    let mut lead = [0u8; 8];
    f.read_exact(&mut lead)?;
    if u64::from_le_bytes(lead) != size {
        return Err(ApkSigError::Malformed("size fields differ"));
    }
    let mut pairs = vec![0u8; (size - 24) as usize];
    f.read_exact(&mut pairs)?;
    Ok(pairs)
}

fn find_pair(pairs: &[u8], want: u32) -> Result<Option<&[u8]>, ApkSigError> {
    let mut p = pairs;
    while !p.is_empty() {
        if p.len() < 12 {
            return Err(ApkSigError::Malformed("pair header"));
        }
        let len = u64::from_le_bytes(p[0..8].try_into().unwrap());
        if len < 4 || len > (p.len() - 8) as u64 {
            return Err(ApkSigError::Malformed("pair length"));
        }
        let id = u32::from_le_bytes(p[8..12].try_into().unwrap());
        let value = &p[12..8 + len as usize];
        if id == want {
            return Ok(Some(value));
        }
        p = &p[8 + len as usize..];
    }
    Ok(None)
}

/// Splits off one u32-length-prefixed field.
fn lp(buf: &[u8]) -> Result<(&[u8], &[u8]), ApkSigError> {
    if buf.len() < 4 {
        return Err(ApkSigError::Malformed("length prefix"));
    }
    let n = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
    if n > buf.len() - 4 {
        return Err(ApkSigError::Malformed("length exceeds buffer"));
    }
    Ok((&buf[4..4 + n], &buf[4 + n..]))
}

fn cert_from_scheme_value(v: &[u8]) -> Result<Vec<u8>, ApkSigError> {
    let (signers, _) = lp(v)?;
    let (signer, _) = lp(signers)?; // first signer
    let (signed_data, _) = lp(signer)?;
    let (_digests, rest) = lp(signed_data)?;
    let (certs, _) = lp(rest)?;
    let (cert, _) = lp(certs)?; // first certificate
    if cert.is_empty() {
        return Err(ApkSigError::Malformed("empty certificate"));
    }
    Ok(cert.to_vec())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    fn lpv(x: &[u8]) -> Vec<u8> {
        let mut v = (x.len() as u32).to_le_bytes().to_vec();
        v.extend_from_slice(x);
        v
    }

    /// Builds a minimal "APK": filler, signing block with one scheme pair, empty central
    /// directory, EOCD (+ optional comment).
    pub(crate) fn fake_apk(scheme_id: u32, cert: &[u8], comment: &[u8]) -> Vec<u8> {
        let signed_data = [lpv(b"digests"), lpv(&lpv(cert)), lpv(b"attrs")].concat();
        let signer = [lpv(&signed_data), lpv(b"sigs"), lpv(b"pubkey")].concat();
        let value = lpv(&lpv(&signer));
        let mut pair = ((value.len() + 4) as u64).to_le_bytes().to_vec();
        pair.extend_from_slice(&scheme_id.to_le_bytes());
        pair.extend_from_slice(&value);
        // an unrelated pair first (padding id), to exercise iteration
        let mut other = 8u64.to_le_bytes().to_vec();
        other.extend_from_slice(&0x4272_7574u32.to_le_bytes());
        other.extend_from_slice(&[0, 0, 0, 0]);
        let pairs = [other, pair].concat();
        let size = (pairs.len() + 24) as u64;
        let mut apk = b"PK\x03\x04 local file data".to_vec();
        apk.extend_from_slice(&size.to_le_bytes());
        apk.extend_from_slice(&pairs);
        apk.extend_from_slice(&size.to_le_bytes());
        apk.extend_from_slice(SIG_BLOCK_MAGIC);
        let cd_offset = apk.len() as u32;
        // EOCD
        apk.extend_from_slice(&EOCD_MAGIC.to_le_bytes());
        apk.extend_from_slice(&[0u8; 12]);
        apk.extend_from_slice(&cd_offset.to_le_bytes());
        apk.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        apk.extend_from_slice(comment);
        apk
    }

    #[test]
    fn reads_v2_cert() {
        let apk = fake_apk(ID_V2, b"CERT-DER", b"");
        assert_eq!(first_cert(&mut Cursor::new(apk)).unwrap(), b"CERT-DER");
    }

    #[test]
    fn reads_v3_cert_with_zip_comment() {
        let apk = fake_apk(ID_V3, b"V3CERT", b"a zip comment");
        assert_eq!(first_cert(&mut Cursor::new(apk)).unwrap(), b"V3CERT");
    }

    #[test]
    fn unsigned_zip_is_rejected() {
        let mut apk = b"PK\x03\x04 data without a signing block, long enough".to_vec();
        let cd = apk.len() as u32;
        apk.extend_from_slice(&EOCD_MAGIC.to_le_bytes());
        apk.extend_from_slice(&[0u8; 12]);
        apk.extend_from_slice(&cd.to_le_bytes());
        apk.extend_from_slice(&[0, 0]);
        assert!(matches!(first_cert(&mut Cursor::new(apk)), Err(ApkSigError::NoSigBlock)));
    }

    #[test]
    fn garbage_never_panics() {
        for n in [0usize, 1, 21, 22, 100, 5000] {
            let data: Vec<u8> = (0..n).map(|i| (i * 31 % 251) as u8).collect();
            let _ = first_cert(&mut Cursor::new(data));
        }
        // truncated / corrupted real structure
        let apk = fake_apk(ID_V2, b"CERT", b"");
        for cut in 0..apk.len() {
            let mut a = apk.clone();
            a[cut] ^= 0xff;
            let _ = first_cert(&mut Cursor::new(a));
        }
    }

    /// Cross-check against a real APK from scripts/build_apks.py (skipped if not built):
    /// the cert hash we read must equal the one keytool reported (module/manager.cert).
    #[test]
    fn real_apk_matches_keytool() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let apk = root.join(format!("dist/rhizome-manager-v{}.apk", env!("CARGO_PKG_VERSION")));
        let Ok(want) = std::fs::read_to_string(root.join("module/manager.cert")) else { return };
        if !apk.is_file() {
            return;
        }
        assert_eq!(cert_sha256(&apk).unwrap(), want.trim());
    }

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0xab, 0x01]), "ab01");
    }
}
