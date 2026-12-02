//! The `.rzb` archive (docs/BACKUP.md): one gzip stream holding one tar archive.
//!
//! ```text
//! rhizome-backup.json            manifest (first)
//! apk/base.apk, apk/split_*.apk  APKs, content SHA-256 in the manifest
//! data/ce/<path> ...             credential-encrypted data   \
//! data/de/<path> ...             device-encrypted data        | one contiguous run per part
//! data/external/<path> ...       Android/data/<pkg>           |
//! data/obb/<path> ...            Android/obb/<pkg>           /
//! rhizome-checksums.json         per-part digests (last)
//! ```
//!
//! Everything streams: the writer never holds more than one buffer of file data, the reader
//! hands out entry data as it decompresses it. `tar xzf x.rzb` extracts an archive with
//! standard tools.
//!
//! **What a part digest covers.** For each entry of the part, in archive order: a canonical
//! metadata record ([`hash_meta`]: path, type, link target, mode, uid, gid, mtime, size,
//! extended attributes), then the entry's content bytes. Independent of the tar encoding, so
//! the reader recomputes it from what it parsed. The digests detect corruption and edits;
//! they are not a signature (anyone can recompute them), see docs/BACKUP.md "Security".

use std::io::{self, Read, Write};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};

use crate::backup::manifest::{ApkInfo, Checksums, Manifest, PartSum, CHECKSUMS_NAME, FORMAT_VERSION, MANIFEST_NAME, MAX_JSON};
use crate::backup::tar::{AppendOutcome, EntryMeta, Kind, TarReader, TarWriter};

pub const DEFAULT_LEVEL: u32 = 3;

pub fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// The canonical metadata record of one entry, fed to the part digest before its content.
pub fn hash_meta(h: &mut Sha256, m: &EntryMeta) {
    h.update(m.path.as_bytes());
    h.update([0]);
    h.update(m.kind.name().as_bytes());
    h.update([0]);
    if let Kind::Symlink(t) | Kind::Hardlink(t) = &m.kind {
        h.update(t.as_bytes());
    }
    h.update([0]);
    h.update(format!("{:o} {} {} {} {}\n", m.mode, m.uid, m.gid, m.mtime, m.size).as_bytes());
    for (k, v) in &m.xattrs {
        h.update(k.as_bytes());
        h.update([0]);
        h.update((v.len() as u64).to_le_bytes());
        h.update(v);
    }
    h.update(b"\n");
}

struct Running {
    name: String,
    hasher: Sha256,
    entries: u64,
    bytes: u64,
}

impl Running {
    fn new(name: &str) -> Self {
        Self { name: name.into(), hasher: Sha256::new(), entries: 0, bytes: 0 }
    }
    fn sum(self) -> PartSum {
        PartSum { name: self.name, entries: self.entries, bytes: self.bytes, sha256: hex(&self.hasher.finalize()) }
    }
}

/// Reads through `inner`, hashing and counting what passes.
struct Tee<'a, R: Read + ?Sized> {
    inner: &'a mut R,
    hasher: &'a mut Sha256,
    n: u64,
}

impl<R: Read + ?Sized> Read for Tee<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.hasher.update(&buf[..k]);
        self.n += k as u64;
        Ok(k)
    }
}

/// Streaming `.rzb` writer.
pub struct ArchiveWriter<W: Write> {
    tar: TarWriter<GzEncoder<W>>,
    manifest_sha256: String,
    mtime: i64,
    parts: Vec<PartSum>,
    current: Option<Running>,
    warnings: Vec<String>,
    data_started: bool,
}

impl<W: Write> ArchiveWriter<W> {
    /// Starts the archive with `manifest` (validated first). `level`: gzip 1..=9, 0 = default.
    pub fn new(w: W, level: u32, manifest: &Manifest) -> io::Result<Self> {
        manifest.validate().map_err(invalid)?;
        let level = if level == 0 { DEFAULT_LEVEL } else { level.min(9) };
        let json = manifest.to_json().into_bytes();
        let mtime = (manifest.created_at_ms / 1000) as i64;
        let mut tar = TarWriter::new(GzEncoder::new(w, Compression::new(level)));
        let mut meta = EntryMeta::file(MANIFEST_NAME, 0o644, json.len() as u64);
        meta.mtime = mtime;
        tar.append(&meta, &mut &json[..])?;
        Ok(Self { tar, manifest_sha256: hex(&Sha256::digest(&json)), mtime, parts: vec![], current: None, warnings: vec![], data_started: false })
    }

    /// Writes an APK. Its content must hash to `apk.sha256` (computed when the manifest was
    /// built); a file that changed since is an error.
    pub fn append_apk(&mut self, apk: &ApkInfo, data: &mut dyn Read) -> io::Result<()> {
        if self.data_started {
            return Err(invalid("APKs must come before the data parts"));
        }
        let mut h = Sha256::new();
        let mut tee = Tee { inner: data, hasher: &mut h, n: 0 };
        let mut meta = EntryMeta::file(&format!("apk/{}", apk.name), 0o644, apk.size);
        meta.mtime = self.mtime;
        let out = self.tar.append(&meta, &mut tee)?;
        let got = hex(&h.finalize());
        if out.short || got != apk.sha256 {
            return Err(invalid(format!("{} changed while it was being backed up", apk.name)));
        }
        Ok(())
    }

    /// Starts data part `name` (closing the previous one).
    pub fn begin_part(&mut self, name: &str) {
        self.end_part();
        self.data_started = true;
        self.current = Some(Running::new(name));
    }

    pub fn end_part(&mut self) {
        if let Some(r) = self.current.take() {
            self.parts.push(r.sum());
        }
    }

    /// Appends an entry of the current part; `meta.path` is relative to the part root.
    pub fn append(&mut self, meta: &EntryMeta, data: &mut dyn Read) -> io::Result<AppendOutcome> {
        let Some(cur) = self.current.as_mut() else { return Err(invalid("no data part started")) };
        let mut full = meta.clone();
        full.path = format!("data/{}/{}", cur.name, meta.path);
        hash_meta(&mut cur.hasher, meta);
        let mut tee = Tee { inner: data, hasher: &mut cur.hasher, n: 0 };
        let out = self.tar.append(&full, &mut tee)?;
        if out.short {
            // The written bytes are the data plus zero padding: hash the padding as well.
            let missing = meta.size.saturating_sub(tee.n);
            let zeros = [0u8; 8192];
            let mut left = missing;
            while left > 0 {
                let k = left.min(zeros.len() as u64) as usize;
                cur.hasher.update(&zeros[..k]);
                left -= k as u64;
            }
            self.warnings.push(format!("{}: shrank while it was being read ({} bytes zero-filled)", full.path, missing));
        }
        cur.entries += 1;
        cur.bytes += meta.size;
        Ok(out)
    }

    pub fn warn(&mut self, w: impl Into<String>) {
        if self.warnings.len() < 1000 {
            self.warnings.push(w.into());
        }
    }

    /// Writes the checksums trailer, ends the tar and gzip streams and returns the writer.
    pub fn finish(mut self) -> io::Result<(W, Checksums)> {
        self.end_part();
        let c = Checksums { format_version: FORMAT_VERSION, manifest_sha256: self.manifest_sha256.clone(), parts: self.parts.clone(), warnings: self.warnings.clone() };
        let json = serde_json::to_vec_pretty(&c).map_err(io::Error::other)?;
        let mut meta = EntryMeta::file(CHECKSUMS_NAME, 0o644, json.len() as u64);
        meta.mtime = self.mtime;
        self.tar.append(&meta, &mut &json[..])?;
        let gz = self.tar.finish()?;
        Ok((gz.finish()?, c))
    }
}

/// One item of an archive, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Apk(ApkInfo),
    /// An entry of a data part; `meta.path` is relative to the part root.
    Entry { part: String, meta: EntryMeta },
    /// The checksums trailer was read (see [`ArchiveReader::problems`]).
    End,
}

enum Current {
    None,
    Apk(ApkInfo, Sha256),
    Entry,
}

/// Streaming `.rzb` reader. Every structural rule is enforced; digest mismatches are
/// collected in [`ArchiveReader::problems`] once [`Item::End`] was returned.
pub struct ArchiveReader<R: Read> {
    tar: TarReader<GzDecoder<R>>,
    manifest: Manifest,
    manifest_json: Vec<u8>,
    current: Current,
    part: Option<Running>,
    done_parts: Vec<PartSum>,
    apks_seen: Vec<String>,
    data_started: bool,
    checksums: Option<Checksums>,
    problems: Vec<String>,
    ended: bool,
}

fn read_json<R: Read>(tar: &mut TarReader<R>, meta: &EntryMeta, what: &str) -> io::Result<Vec<u8>> {
    if meta.kind != Kind::File || meta.size > MAX_JSON {
        return Err(invalid(format!("{what} entry is not a small regular file")));
    }
    let mut v = vec![0u8; meta.size as usize];
    let mut n = 0;
    while n < v.len() {
        let k = tar.read_data(&mut v[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(v)
}

impl<R: Read> ArchiveReader<R> {
    /// Reads and validates the manifest (the first entry).
    pub fn open(r: R) -> io::Result<Self> {
        let mut tar = TarReader::new(GzDecoder::new(r));
        let first = tar.next_entry().map_err(|e| if e.kind() == io::ErrorKind::InvalidInput { invalid("not a gzip stream (not a .rzb file)") } else { e })?;
        let Some(first) = first else { return Err(invalid("empty archive")) };
        if first.path != MANIFEST_NAME {
            return Err(invalid(format!("not a Rhizome backup: first entry is {:?}, expected {MANIFEST_NAME}", first.path)));
        }
        let json = read_json(&mut tar, &first, "manifest")?;
        let manifest = Manifest::from_json(&json).map_err(invalid)?;
        Ok(Self {
            tar,
            manifest,
            manifest_json: json,
            current: Current::None,
            part: None,
            done_parts: vec![],
            apks_seen: vec![],
            data_started: false,
            checksums: None,
            problems: vec![],
            ended: false,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn manifest_json(&self) -> &[u8] {
        &self.manifest_json
    }

    /// The trailer, once [`Item::End`] was returned.
    pub fn checksums(&self) -> Option<&Checksums> {
        self.checksums.as_ref()
    }

    /// Digest / completeness problems found at the end (empty = verified).
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Per-part digests computed while reading (closed parts).
    pub fn computed_parts(&self) -> &[PartSum] {
        &self.done_parts
    }

    /// Reads data of the current APK or entry; hashes it on the way.
    pub fn read_data(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.tar.read_data(buf)?;
        match &mut self.current {
            Current::Apk(_, h) => h.update(&buf[..n]),
            Current::Entry => {
                if let Some(p) = self.part.as_mut() {
                    p.hasher.update(&buf[..n]);
                }
            }
            Current::None => {}
        }
        Ok(n)
    }

    /// Copies the rest of the current item's data to `w`; returns the bytes copied.
    pub fn copy_data(&mut self, w: &mut dyn Write) -> io::Result<u64> {
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0;
        loop {
            let n = self.read_data(&mut buf)?;
            if n == 0 {
                return Ok(total);
            }
            w.write_all(&buf[..n])?;
            total += n as u64;
        }
    }

    fn finish_current(&mut self) -> io::Result<()> {
        if !matches!(self.current, Current::None) {
            self.copy_data(&mut io::sink())?;
        }
        if let Current::Apk(info, h) = std::mem::replace(&mut self.current, Current::None) {
            let got = hex(&h.finalize());
            if got != info.sha256 {
                return Err(invalid(format!("{}: SHA-256 mismatch (archive corrupt or modified)", info.name)));
            }
        }
        Ok(())
    }

    fn close_part(&mut self) {
        if let Some(p) = self.part.take() {
            self.done_parts.push(p.sum());
        }
    }

    /// The next item. Errors are fatal (corrupt or truncated archive, rule violation).
    pub fn next_item(&mut self) -> io::Result<Item> {
        if self.ended {
            return Ok(Item::End);
        }
        self.finish_current()?;
        let Some(meta) = self.tar.next_entry()? else {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("archive ends without {CHECKSUMS_NAME} (incomplete backup)")));
        };
        if meta.path == CHECKSUMS_NAME {
            let json = read_json(&mut self.tar, &meta, "checksums")?;
            let c = Checksums::from_json(&json).map_err(invalid)?;
            if self.tar.next_entry()?.is_some() {
                return Err(invalid(format!("entries after {CHECKSUMS_NAME}")));
            }
            self.close_part();
            self.verify(&c);
            self.checksums = Some(c);
            self.ended = true;
            return Ok(Item::End);
        }
        if let Some(name) = meta.path.strip_prefix("apk/") {
            if self.data_started {
                return Err(invalid(format!("{}: APKs must come before the data", meta.path)));
            }
            let Some(info) = self.manifest.apks.iter().find(|a| a.name == name).cloned() else {
                return Err(invalid(format!("{}: not listed in the manifest", meta.path)));
            };
            if self.apks_seen.iter().any(|s| s == name) {
                return Err(invalid(format!("{}: appears twice", meta.path)));
            }
            if meta.kind != Kind::File || meta.size != info.size {
                return Err(invalid(format!("{}: type or size differs from the manifest", meta.path)));
            }
            self.apks_seen.push(name.to_string());
            self.current = Current::Apk(info.clone(), Sha256::new());
            return Ok(Item::Apk(info));
        }
        if let Some(rest) = meta.path.strip_prefix("data/") {
            let (part, rel) = rest.split_once('/').unwrap_or((rest, ""));
            if !self.manifest.has_part(part) {
                return Err(invalid(format!("{}: data part {part:?} is not listed in the manifest", meta.path)));
            }
            if rel.is_empty() {
                return Err(invalid(format!("{}: part root entries are not allowed", meta.path)));
            }
            self.data_started = true;
            if self.part.as_ref().map(|p| p.name.as_str()) != Some(part) {
                self.close_part();
                if self.done_parts.iter().any(|p| p.name == part) {
                    return Err(invalid(format!("data part {part} is not contiguous")));
                }
                self.part = Some(Running::new(part));
            }
            let mut m = meta.clone();
            m.path = rel.to_string();
            let p = self.part.as_mut().expect("just set");
            hash_meta(&mut p.hasher, &m);
            p.entries += 1;
            p.bytes += m.size;
            self.current = Current::Entry;
            return Ok(Item::Entry { part: part.to_string(), meta: m });
        }
        Err(invalid(format!("unexpected entry {:?}", meta.path)))
    }

    fn verify(&mut self, c: &Checksums) {
        let mut p = vec![];
        if hex(&Sha256::digest(&self.manifest_json)) != c.manifest_sha256 {
            p.push("manifest: SHA-256 mismatch (modified after the backup was made)".to_string());
        }
        for a in &self.manifest.apks {
            if !self.apks_seen.contains(&a.name) {
                p.push(format!("apk/{}: listed in the manifest but missing", a.name));
            }
        }
        let empty = Running::new("").sum();
        for part in &self.manifest.parts {
            let got = self.done_parts.iter().find(|d| d.name == part.name).cloned().unwrap_or(PartSum { name: part.name.clone(), ..empty.clone() });
            match c.parts.iter().find(|s| s.name == part.name) {
                None => p.push(format!("{}: no checksum in the trailer", part.name)),
                Some(want) if want.sha256 != got.sha256 || want.entries != got.entries || want.bytes != got.bytes => {
                    p.push(format!("{}: SHA-256 mismatch ({} entries / {} bytes read, {} / {} expected)", part.name, got.entries, got.bytes, want.entries, want.bytes))
                }
                Some(_) => {}
            }
        }
        for s in &c.parts {
            if !self.manifest.has_part(&s.name) {
                p.push(format!("{}: checksum for a part the manifest does not list", s.name));
            }
        }
        self.problems = p;
    }
}

/// Result of [`inspect`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InspectReport {
    pub manifest: Option<Manifest>,
    pub manifest_json: String,
    /// `apk:<name>` items and data parts, with what was read.
    pub parts: Vec<PartReport>,
    /// The whole archive was read (up to and including the trailer).
    pub complete: bool,
    /// Complete and every digest matched.
    pub verified: bool,
    pub problems: Vec<String>,
    pub entries: Vec<EntryReport>,
    pub entries_truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartReport {
    pub name: String,
    pub entries: u64,
    pub bytes: u64,
    pub sha256: String,
    pub verified: bool,
    pub problem: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryReport {
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub mode: u32,
}

/// Reads an archive without side effects: the manifest, and unless `head_only` every entry
/// (listing up to `max_entries` of them) with digest verification.
pub fn inspect<R: Read>(r: R, head_only: bool, max_entries: usize) -> InspectReport {
    let mut rep = InspectReport::default();
    let mut ar = match ArchiveReader::open(r) {
        Ok(a) => a,
        Err(e) => {
            rep.problems.push(e.to_string());
            return rep;
        }
    };
    rep.manifest = Some(ar.manifest().clone());
    rep.manifest_json = String::from_utf8_lossy(ar.manifest_json()).into_owned();
    if head_only {
        return rep;
    }
    let mut apk_reports: Vec<PartReport> = vec![];
    loop {
        match ar.next_item() {
            Ok(Item::End) => {
                rep.complete = true;
                break;
            }
            Ok(Item::Apk(a)) => {
                if rep.entries.len() < max_entries {
                    rep.entries.push(EntryReport { path: format!("apk/{}", a.name), kind: "file".into(), size: a.size, mode: 0o644 });
                } else if max_entries > 0 {
                    rep.entries_truncated = true;
                }
                apk_reports.push(PartReport { name: format!("apk:{}", a.name), entries: 1, bytes: a.size, sha256: a.sha256.clone(), verified: true, problem: String::new() });
            }
            Ok(Item::Entry { part, meta }) => {
                if rep.entries.len() < max_entries {
                    rep.entries.push(EntryReport { path: format!("{part}/{}", meta.path), kind: meta.kind.name().into(), size: meta.size, mode: meta.mode });
                } else if max_entries > 0 {
                    rep.entries_truncated = true;
                }
            }
            Err(e) => {
                let msg = e.to_string();
                // An APK digest failure is reported on its own line.
                if let Some(last) = apk_reports.last_mut() {
                    if msg.starts_with(&last.name["apk:".len()..]) {
                        last.verified = false;
                        last.problem = msg.clone();
                    }
                }
                rep.problems.push(msg);
                break;
            }
        }
    }
    let m = ar.manifest().clone();
    for a in &m.apks {
        if !apk_reports.iter().any(|r| r.name == format!("apk:{}", a.name)) {
            apk_reports.push(PartReport { name: format!("apk:{}", a.name), entries: 0, bytes: a.size, sha256: a.sha256.clone(), verified: false, problem: "not read".into() });
        }
    }
    rep.parts = apk_reports;
    for p in &m.parts {
        let got = ar.computed_parts().iter().find(|d| d.name == p.name);
        let problem = ar.problems().iter().find(|x| x.starts_with(&format!("{}:", p.name))).cloned().unwrap_or_default();
        rep.parts.push(PartReport {
            name: p.name.clone(),
            entries: got.map_or(0, |g| g.entries),
            bytes: got.map_or(0, |g| g.bytes),
            sha256: got.map(|g| g.sha256.clone()).unwrap_or_default(),
            verified: rep.complete && problem.is_empty(),
            problem: if rep.complete { problem } else { "not verified (archive incomplete)".into() },
        });
    }
    rep.problems.extend(ar.problems().iter().cloned());
    rep.verified = rep.complete && rep.problems.is_empty();
    rep
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::manifest::{tests::sample, PartInfo};

    fn apk(name: &str, data: &[u8]) -> ApkInfo {
        ApkInfo { name: name.into(), size: data.len() as u64, sha256: hex(&Sha256::digest(data)) }
    }

    fn part(name: &str) -> PartInfo {
        PartInfo { name: name.into(), source: format!("/src/{name}"), excluded: vec![], estimated_bytes: 0, estimated_entries: 0 }
    }

    /// A small archive: base + split APK, ce with a dir/file/symlink, de with one file, obb empty.
    fn build() -> (Manifest, Vec<u8>, Checksums) {
        let mut m = sample();
        m.apks = vec![apk("base.apk", b"BASE"), apk("split_config.en.apk", b"SPLIT")];
        m.parts = vec![part("ce"), part("de"), part("obb")];
        let mut w = ArchiveWriter::new(Vec::new(), 0, &m).unwrap();
        w.append_apk(&m.apks[0], &mut &b"BASE"[..]).unwrap();
        w.append_apk(&m.apks[1], &mut &b"SPLIT"[..]).unwrap();
        w.begin_part("ce");
        w.append(&EntryMeta::dir("files", 0o771), &mut io::empty()).unwrap();
        let mut f = EntryMeta::file("files/db.sqlite", 0o660, 6);
        f.xattrs = vec![("user.x".into(), b"1".to_vec())];
        w.append(&f, &mut &b"qwerty"[..]).unwrap();
        w.append(&EntryMeta::symlink("files/link", "db.sqlite"), &mut io::empty()).unwrap();
        w.begin_part("de");
        w.append(&EntryMeta::file("shared_prefs/a.xml", 0o660, 3), &mut &b"<a>"[..]).unwrap();
        w.begin_part("obb");
        let (bytes, c) = w.finish().unwrap();
        (m, bytes, c)
    }

    fn read_all(bytes: &[u8]) -> io::Result<(Vec<Item>, Vec<String>)> {
        let mut r = ArchiveReader::open(bytes)?;
        let mut items = vec![];
        loop {
            let it = r.next_item()?;
            let end = it == Item::End;
            items.push(it);
            if end {
                return Ok((items, r.problems().to_vec()));
            }
        }
    }

    #[test]
    fn roundtrip_and_verification() {
        let (m, bytes, c) = build();
        assert_eq!(&bytes[..2], &[0x1f, 0x8b], "gzip stream");
        assert_eq!(c.parts.iter().map(|p| (p.name.as_str(), p.entries, p.bytes)).collect::<Vec<_>>(), vec![("ce", 3, 6), ("de", 1, 3), ("obb", 0, 0)]);
        let (items, problems) = read_all(&bytes).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(items[0], Item::Apk(m.apks[0].clone()));
        assert_eq!(items.len(), 2 + 4 + 1);
        let Item::Entry { part, meta } = &items[3] else { panic!() };
        assert_eq!((part.as_str(), meta.path.as_str(), meta.xattrs.len()), ("ce", "files/db.sqlite", 1));
        let rep = inspect(&bytes[..], false, 100);
        assert!(rep.verified, "{:?}", rep.problems);
        assert_eq!(rep.parts.len(), 5);
        assert_eq!(rep.entries.len(), 6);
        assert_eq!(rep.manifest.unwrap(), m);
    }

    #[test]
    fn reader_copies_data() {
        let (_, bytes, _) = build();
        let mut r = ArchiveReader::open(&bytes[..]).unwrap();
        let mut apks = vec![];
        loop {
            match r.next_item().unwrap() {
                Item::Apk(a) => {
                    let mut v = vec![];
                    r.copy_data(&mut v).unwrap();
                    apks.push((a.name, v));
                }
                Item::Entry { .. } => {}
                Item::End => break,
            }
        }
        assert_eq!(apks, vec![("base.apk".to_string(), b"BASE".to_vec()), ("split_config.en.apk".to_string(), b"SPLIT".to_vec())]);
    }

    /// Re-encodes the archive's tar with `edit` applied to the raw (decompressed) bytes.
    fn tamper(bytes: &[u8], edit: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut raw = vec![];
        GzDecoder::new(bytes).read_to_end(&mut raw).unwrap();
        edit(&mut raw);
        let mut e = GzEncoder::new(Vec::new(), Compression::fast());
        e.write_all(&raw).unwrap();
        e.finish().unwrap()
    }

    fn replace(raw: &mut [u8], from: &[u8], to: &[u8]) {
        assert_eq!(from.len(), to.len());
        let i = raw.windows(from.len()).position(|w| w == from).expect("pattern present");
        raw[i..i + from.len()].copy_from_slice(to);
    }

    #[test]
    fn tampered_data_is_detected() {
        let (_, bytes, _) = build();
        // file content changed (same length: the tar stays well-formed)
        let t = tamper(&bytes, |raw| replace(raw, b"qwerty", b"QWERTY"));
        let (_, problems) = read_all(&t).unwrap();
        assert!(problems.iter().any(|p| p.starts_with("ce: SHA-256 mismatch")), "{problems:?}");
        let rep = inspect(&t[..], false, 0);
        assert!(rep.complete && !rep.verified);
        assert!(!rep.parts.iter().find(|p| p.name == "ce").unwrap().verified);
        assert!(rep.parts.iter().find(|p| p.name == "de").unwrap().verified);
        // APK content changed: fatal at the APK
        let t = tamper(&bytes, |raw| replace(raw, b"BASE", b"BAZE"));
        let e = read_all(&t).unwrap_err();
        assert!(e.to_string().contains("base.apk: SHA-256 mismatch"), "{e}");
        let rep = inspect(&t[..], false, 0);
        assert!(!rep.verified && !rep.parts[0].verified);
        // manifest edited (version code 42 -> 43): manifest digest mismatch
        let t = tamper(&bytes, |raw| replace(raw, b"\"version_code\": 42", b"\"version_code\": 43"));
        let (_, problems) = read_all(&t).unwrap();
        assert!(problems.iter().any(|p| p.starts_with("manifest:")), "{problems:?}");
    }

    #[test]
    fn truncated_archive_is_incomplete() {
        let (_, bytes, _) = build();
        let mut raw = vec![];
        GzDecoder::new(&bytes[..]).read_to_end(&mut raw).unwrap();
        let cut = tamper(&bytes, |r| r.truncate(r.len() - 2048));
        assert!(read_all(&cut).is_err());
        let rep = inspect(&cut[..], false, 0);
        assert!(!rep.complete && !rep.verified);
        assert!(rep.manifest.is_some());
        // head-only inspection works on just the start of the file
        let mut m = sample();
        m.parts = vec![part("ce")];
        let mut w = ArchiveWriter::new(Vec::new(), 1, &m).unwrap();
        w.begin_part("ce");
        let noise: Vec<u8> = (0..300_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        w.append(&EntryMeta::file("big", 0o600, noise.len() as u64), &mut &noise[..]).unwrap();
        let (big, _) = w.finish().unwrap();
        let head = inspect(&big[..big.len() / 2], true, 0);
        assert!(head.manifest.is_some() && head.problems.is_empty() && !head.complete);
        // garbage
        assert!(inspect(&b"not an archive at all"[..], false, 0).manifest.is_none());
    }

    #[test]
    fn structural_rules() {
        let mut m = sample();
        m.parts = vec![part("ce")];
        // data entry for a part not in the manifest
        let mut w = ArchiveWriter::new(Vec::new(), 1, &m).unwrap();
        w.begin_part("de");
        w.append(&EntryMeta::file("x", 0o600, 0), &mut io::empty()).unwrap();
        let (b, _) = w.finish().unwrap();
        assert!(read_all(&b).unwrap_err().to_string().contains("not listed"));
        // APK not listed
        let extra = apk("base.apk", b"B");
        let mut w = ArchiveWriter::new(Vec::new(), 1, &m).unwrap();
        w.append_apk(&extra, &mut &b"B"[..]).unwrap();
        let (b, _) = w.finish().unwrap();
        assert!(read_all(&b).unwrap_err().to_string().contains("not listed"));
        // non-contiguous part
        let mut m2 = sample();
        m2.parts = vec![part("ce"), part("de")];
        let mut w = ArchiveWriter::new(Vec::new(), 1, &m2).unwrap();
        w.begin_part("ce");
        w.append(&EntryMeta::file("a", 0o600, 0), &mut io::empty()).unwrap();
        w.begin_part("de");
        w.append(&EntryMeta::file("b", 0o600, 0), &mut io::empty()).unwrap();
        w.begin_part("ce");
        w.append(&EntryMeta::file("c", 0o600, 0), &mut io::empty()).unwrap();
        let (b, _) = w.finish().unwrap();
        assert!(read_all(&b).unwrap_err().to_string().contains("contiguous"));
        // APK changed between hashing and streaming
        let mut m3 = sample();
        m3.apks = vec![apk("base.apk", b"OLD")];
        let mut w = ArchiveWriter::new(Vec::new(), 1, &m3).unwrap();
        assert!(w.append_apk(&m3.apks[0], &mut &b"NEW"[..]).is_err());
        // a listed APK that never came
        let mut w = ArchiveWriter::new(Vec::new(), 1, &m3).unwrap();
        w.begin_part("ce");
        let (b, _) = w.finish().unwrap();
        let rep = inspect(&b[..], false, 0);
        assert!(!rep.verified);
    }

    #[test]
    fn shrinking_file_is_padded_and_still_verifies() {
        let mut m = sample();
        m.parts = vec![part("ce")];
        let mut w = ArchiveWriter::new(Vec::new(), 1, &m).unwrap();
        w.begin_part("ce");
        let out = w.append(&EntryMeta::file("grew-small", 0o600, 10), &mut &b"abc"[..]).unwrap();
        assert!(out.short);
        let (b, c) = w.finish().unwrap();
        assert_eq!(c.warnings.len(), 1);
        assert!(inspect(&b[..], false, 0).verified);
    }
}
