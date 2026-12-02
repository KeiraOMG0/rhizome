//! Minimal streaming POSIX tar (ustar + pax extended headers), writer and reader.
//!
//! Only what Rhizome backups need, written so archives open with GNU tar / bsdtar:
//! regular files, directories and symlinks; long names, long link targets, large sizes,
//! large ids and extended attributes go into a pax `x` header (POSIX.1-2001, keys `path`,
//! `linkpath`, `size`, `uid`, `gid`, `mtime`, `SCHILY.xattr.<name>`). The reader also accepts
//! GNU `L`/`K` long-name entries and skips global `g` headers; hard links and special files are
//! reported (as [`Kind::Hardlink`] / [`Kind::Other`]) so the caller can refuse them.
//!
//! Both sides stream: the writer copies exactly `size` bytes from a `Read` (zero-padding a
//! source that ended early and reporting it), the reader hands out the data through
//! [`TarReader::read_data`] without buffering a whole file.

use std::io::{self, Read, Write};

pub const BLOCK: usize = 512;
/// Longest path or link target accepted (bytes).
pub const MAX_PATH: usize = 4096;
/// Largest pax / GNU long-name payload accepted when reading.
pub const MAX_EXT_HEADER: u64 = 1 << 20;
/// Most extended attributes accepted per entry.
pub const MAX_XATTRS: usize = 64;

/// Entry type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    /// Symlink with its target as stored (may be relative or dangling).
    Symlink(String),
    /// Hard link to an earlier entry (reader only; never written).
    Hardlink(String),
    /// Anything else (char/block device, FIFO, ...), with its typeflag (reader only).
    Other(u8),
}

impl Kind {
    pub fn name(&self) -> &'static str {
        match self {
            Kind::File => "file",
            Kind::Dir => "dir",
            Kind::Symlink(_) => "symlink",
            Kind::Hardlink(_) => "hardlink",
            Kind::Other(_) => "other",
        }
    }
}

/// Metadata of one entry. `path` is relative, `/`-separated, without a trailing slash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryMeta {
    pub path: String,
    pub kind: Kind,
    /// Permission bits incl. setuid/setgid/sticky (`& 0o7777`).
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    /// Seconds since the epoch.
    pub mtime: i64,
    /// Data size; 0 for everything but regular files.
    pub size: u64,
    /// Extended attributes (name, raw value), in a stable order.
    pub xattrs: Vec<(String, Vec<u8>)>,
}

impl EntryMeta {
    pub fn file(path: &str, mode: u32, size: u64) -> Self {
        Self { path: path.into(), kind: Kind::File, mode, uid: 0, gid: 0, mtime: 0, size, xattrs: vec![] }
    }
    pub fn dir(path: &str, mode: u32) -> Self {
        Self { path: path.into(), kind: Kind::Dir, mode, uid: 0, gid: 0, mtime: 0, size: 0, xattrs: vec![] }
    }
    pub fn symlink(path: &str, target: &str) -> Self {
        Self { path: path.into(), kind: Kind::Symlink(target.into()), mode: 0o777, uid: 0, gid: 0, mtime: 0, size: 0, xattrs: vec![] }
    }
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// What [`TarWriter::append`] did with the data source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AppendOutcome {
    /// The source ended before `size` bytes; the rest was written as zeros.
    pub short: bool,
}

/// Streaming tar writer.
pub struct TarWriter<W: Write> {
    w: W,
    pax_seq: u64,
}

/// Fits `v` in an octal field of `len` bytes (incl. the terminating NUL).
fn octal_fits(v: u64, len: usize) -> bool {
    let digits = len - 1;
    digits >= 22 || v < (1u64 << (3 * digits as u32))
}

fn put_octal(field: &mut [u8], v: u64) {
    let digits = field.len() - 1;
    let s = format!("{v:0digits$o}");
    let s = &s.as_bytes()[s.len().saturating_sub(digits)..];
    field[..digits].copy_from_slice(s);
    field[digits] = 0;
}

fn pax_record(out: &mut Vec<u8>, key: &str, value: &[u8]) {
    // "<len> <key>=<value>\n", where <len> counts the whole record including its own digits.
    let base = 1 + key.len() + 1 + value.len() + 1;
    let mut len = base + 1;
    loop {
        let total = base + len.to_string().len();
        if total == len {
            break;
        }
        len = total;
    }
    out.extend_from_slice(len.to_string().as_bytes());
    out.push(b' ');
    out.extend_from_slice(key.as_bytes());
    out.push(b'=');
    out.extend_from_slice(value);
    out.push(b'\n');
}

fn checksum(h: &[u8; BLOCK]) -> u32 {
    h.iter().enumerate().map(|(i, b)| if (148..156).contains(&i) { b' ' as u32 } else { *b as u32 }).sum()
}

#[allow(clippy::too_many_arguments)]
fn header(name: &[u8], typeflag: u8, mode: u32, uid: u32, gid: u32, size: u64, mtime: i64, link: &[u8]) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    h[..name.len().min(100)].copy_from_slice(&name[..name.len().min(100)]);
    put_octal(&mut h[100..108], (mode & 0o7777) as u64);
    put_octal(&mut h[108..116], if octal_fits(uid as u64, 8) { uid as u64 } else { 0 });
    put_octal(&mut h[116..124], if octal_fits(gid as u64, 8) { gid as u64 } else { 0 });
    put_octal(&mut h[124..136], if octal_fits(size, 12) { size } else { 0 });
    put_octal(&mut h[136..148], if mtime >= 0 && octal_fits(mtime as u64, 12) { mtime as u64 } else { 0 });
    h[156] = typeflag;
    h[157..157 + link.len().min(100)].copy_from_slice(&link[..link.len().min(100)]);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let sum = checksum(&h);
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    h
}

/// Path / link checks shared by writer and reader: relative, no empty / `.` / `..` component,
/// no NUL, bounded length.
pub fn check_rel_path(p: &str) -> Result<(), String> {
    if p.is_empty() {
        return Err("empty path".into());
    }
    if p.len() > MAX_PATH {
        return Err(format!("path longer than {MAX_PATH} bytes"));
    }
    if p.starts_with('/') {
        return Err(format!("absolute path {p:?}"));
    }
    if p.contains('\0') {
        return Err("path contains NUL".into());
    }
    for c in p.split('/') {
        if c.is_empty() || c == "." || c == ".." {
            return Err(format!("path {p:?} has an empty, `.` or `..` component"));
        }
        if c.len() > 255 {
            return Err(format!("path {p:?} has a component longer than 255 bytes"));
        }
    }
    Ok(())
}

impl<W: Write> TarWriter<W> {
    pub fn new(w: W) -> Self {
        Self { w, pax_seq: 0 }
    }

    pub fn get_mut(&mut self) -> &mut W {
        &mut self.w
    }

    /// Writes one entry. Regular files copy exactly `meta.size` bytes from `data` (a shorter
    /// source is zero-padded, see [`AppendOutcome::short`]); other kinds ignore `data`.
    pub fn append(&mut self, meta: &EntryMeta, data: &mut dyn Read) -> io::Result<AppendOutcome> {
        check_rel_path(&meta.path).map_err(invalid)?;
        let (typeflag, link, size) = match &meta.kind {
            Kind::File => (b'0', "", meta.size),
            Kind::Dir => (b'5', "", 0),
            Kind::Symlink(t) => {
                if t.is_empty() || t.len() > MAX_PATH || t.contains('\0') {
                    return Err(invalid(format!("bad symlink target for {}", meta.path)));
                }
                (b'2', t.as_str(), 0)
            }
            Kind::Hardlink(_) | Kind::Other(_) => return Err(invalid(format!("{}: only files, directories and symlinks are written", meta.path))),
        };
        if meta.xattrs.len() > MAX_XATTRS {
            return Err(invalid(format!("{}: more than {MAX_XATTRS} extended attributes", meta.path)));
        }
        let mut name = meta.path.clone();
        if typeflag == b'5' {
            name.push('/');
        }
        let ascii = |s: &str| s.bytes().all(|b| (0x20..0x7f).contains(&b));
        let mut pax = Vec::new();
        if name.len() > 100 || !ascii(&name) {
            pax_record(&mut pax, "path", name.as_bytes());
        }
        if link.len() > 100 || !ascii(link) {
            pax_record(&mut pax, "linkpath", link.as_bytes());
        }
        if !octal_fits(size, 12) {
            pax_record(&mut pax, "size", size.to_string().as_bytes());
        }
        if !octal_fits(meta.uid as u64, 8) {
            pax_record(&mut pax, "uid", meta.uid.to_string().as_bytes());
        }
        if !octal_fits(meta.gid as u64, 8) {
            pax_record(&mut pax, "gid", meta.gid.to_string().as_bytes());
        }
        if meta.mtime < 0 || !octal_fits(meta.mtime as u64, 12) {
            pax_record(&mut pax, "mtime", meta.mtime.to_string().as_bytes());
        }
        for (k, v) in &meta.xattrs {
            if k.is_empty() || k.contains('=') || k.contains('\0') || k.contains('\n') {
                return Err(invalid(format!("{}: bad extended attribute name {k:?}", meta.path)));
            }
            pax_record(&mut pax, &format!("SCHILY.xattr.{k}"), v);
        }
        if !pax.is_empty() {
            self.pax_seq += 1;
            let pname = format!("PaxHeaders.{}/{}", self.pax_seq, short_tail(&name, 60));
            let h = header(pname.as_bytes(), b'x', 0o644, 0, 0, pax.len() as u64, meta.mtime.max(0), b"");
            self.w.write_all(&h)?;
            self.w.write_all(&pax)?;
            self.pad(pax.len() as u64)?;
        }
        let h = header(name.as_bytes(), typeflag, meta.mode, meta.uid, meta.gid, size, meta.mtime, link.as_bytes());
        self.w.write_all(&h)?;
        let mut out = AppendOutcome::default();
        if typeflag == b'0' {
            let mut left = size;
            let mut buf = vec![0u8; 256 * 1024];
            while left > 0 {
                let want = left.min(buf.len() as u64) as usize;
                let n = match data.read(&mut buf[..want]) {
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                if n == 0 {
                    out.short = true;
                    buf[..want].fill(0);
                    while left > 0 {
                        let k = left.min(buf.len() as u64) as usize;
                        self.w.write_all(&buf[..k])?;
                        left -= k as u64;
                    }
                    break;
                }
                self.w.write_all(&buf[..n])?;
                left -= n as u64;
            }
            self.pad(size)?;
        }
        Ok(out)
    }

    fn pad(&mut self, size: u64) -> io::Result<()> {
        let rem = (size % BLOCK as u64) as usize;
        if rem != 0 {
            self.w.write_all(&[0u8; BLOCK][..BLOCK - rem])?;
        }
        Ok(())
    }

    /// Writes the end-of-archive marker (two zero blocks) and returns the inner writer.
    pub fn finish(mut self) -> io::Result<W> {
        self.w.write_all(&[0u8; 2 * BLOCK])?;
        Ok(self.w)
    }
}

/// The last `max` bytes of `s`, cut at a char boundary (for pax header names).
fn short_tail(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = s.len() - max;
    while !s.is_char_boundary(i) {
        i += 1;
    }
    &s[i..]
}

/// Streaming tar reader.
pub struct TarReader<R: Read> {
    r: R,
    /// Data bytes of the current entry not read yet.
    remaining: u64,
    /// Padding after the current entry's data.
    padding: u64,
    done: bool,
}

fn parse_octal(field: &[u8]) -> io::Result<u64> {
    // GNU base-256 for large values: high bit of the first byte set.
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        let mut v: u64 = (field[0] & 0x7f) as u64;
        for b in &field[1..] {
            v = v.checked_mul(256).and_then(|v| v.checked_add(*b as u64)).ok_or_else(|| invalid("numeric field overflows"))?;
        }
        return Ok(v);
    }
    let s: Vec<u8> = field.iter().copied().take_while(|b| *b != 0).filter(|b| *b != b' ').collect();
    if s.is_empty() {
        return Ok(0);
    }
    let s = std::str::from_utf8(&s).map_err(|_| invalid("bad octal field"))?;
    u64::from_str_radix(s, 8).map_err(|_| invalid(format!("bad octal field {s:?}")))
}

fn cstr(field: &[u8]) -> &[u8] {
    let n = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    &field[..n]
}

fn utf8(b: &[u8], what: &str) -> io::Result<String> {
    String::from_utf8(b.to_vec()).map_err(|_| invalid(format!("{what} is not valid UTF-8")))
}

#[derive(Default)]
struct Overrides {
    path: Option<String>,
    link: Option<String>,
    size: Option<u64>,
    uid: Option<u32>,
    gid: Option<u32>,
    mtime: Option<i64>,
    xattrs: Vec<(String, Vec<u8>)>,
}

fn parse_pax(data: &[u8], o: &mut Overrides) -> io::Result<()> {
    let mut rest = data;
    while !rest.is_empty() {
        let sp = rest.iter().position(|b| *b == b' ').ok_or_else(|| invalid("bad pax record"))?;
        let len: usize = std::str::from_utf8(&rest[..sp]).ok().and_then(|s| s.parse().ok()).ok_or_else(|| invalid("bad pax record length"))?;
        if len <= sp + 1 || len > rest.len() || rest[len - 1] != b'\n' {
            return Err(invalid("bad pax record length"));
        }
        let rec = &rest[sp + 1..len - 1];
        let eq = rec.iter().position(|b| *b == b'=').ok_or_else(|| invalid("bad pax record"))?;
        let key = std::str::from_utf8(&rec[..eq]).map_err(|_| invalid("bad pax key"))?;
        let val = &rec[eq + 1..];
        let num = |v: &[u8]| -> io::Result<i64> {
            // mtime may carry a fraction ("1700000000.123"): keep the seconds.
            let s = std::str::from_utf8(v).map_err(|_| invalid("bad pax number"))?;
            let s = s.split('.').next().unwrap_or("");
            s.parse::<i64>().map_err(|_| invalid(format!("bad pax number {s:?}")))
        };
        match key {
            "path" => o.path = Some(utf8(val, "pax path")?),
            "linkpath" => o.link = Some(utf8(val, "pax linkpath")?),
            "size" => o.size = Some(u64::try_from(num(val)?).map_err(|_| invalid("negative size"))?),
            "uid" => o.uid = Some(u32::try_from(num(val)?).map_err(|_| invalid("bad uid"))?),
            "gid" => o.gid = Some(u32::try_from(num(val)?).map_err(|_| invalid("bad gid"))?),
            "mtime" => o.mtime = Some(num(val)?),
            k if k.starts_with("SCHILY.xattr.") => {
                if o.xattrs.len() >= MAX_XATTRS {
                    return Err(invalid("too many extended attributes"));
                }
                o.xattrs.push((k["SCHILY.xattr.".len()..].to_string(), val.to_vec()));
            }
            _ => {} // atime, ctime, comments, vendor keys: ignored
        }
        rest = &rest[len..];
    }
    Ok(())
}

impl<R: Read> TarReader<R> {
    pub fn new(r: R) -> Self {
        Self { r, remaining: 0, padding: 0, done: false }
    }

    pub fn into_inner(self) -> R {
        self.r
    }

    fn read_block(&mut self, b: &mut [u8; BLOCK]) -> io::Result<bool> {
        let n = crate::stream::read_full(&mut self.r, b)?;
        match n {
            0 => Ok(false),
            BLOCK => Ok(true),
            _ => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive ends inside a header")),
        }
    }

    fn skip(&mut self, mut n: u64) -> io::Result<()> {
        let mut buf = [0u8; 8192];
        while n > 0 {
            let k = n.min(buf.len() as u64) as usize;
            let got = crate::stream::read_full(&mut self.r, &mut buf[..k])?;
            if got < k {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive ends inside an entry"));
            }
            n -= k as u64;
        }
        Ok(())
    }

    fn read_ext(&mut self, size: u64) -> io::Result<Vec<u8>> {
        if size > MAX_EXT_HEADER {
            return Err(invalid("extended header too large"));
        }
        let mut v = vec![0u8; size as usize];
        if crate::stream::read_full(&mut self.r, &mut v)? < v.len() {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive ends inside an extended header"));
        }
        let rem = size % BLOCK as u64;
        if rem != 0 {
            self.skip(BLOCK as u64 - rem)?;
        }
        Ok(v)
    }

    /// The next entry, skipping whatever is left of the current one. `None` at the end marker
    /// (or a clean end of input exactly at a block boundary after at least one zero block).
    pub fn next_entry(&mut self) -> io::Result<Option<EntryMeta>> {
        if self.done {
            return Ok(None);
        }
        let left = self.remaining + self.padding;
        self.remaining = 0;
        self.padding = 0;
        self.skip(left)?;
        let mut o = Overrides::default();
        let mut b = [0u8; BLOCK];
        loop {
            if !self.read_block(&mut b)? {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive ends without an end-of-archive marker"));
            }
            if b.iter().all(|x| *x == 0) {
                // End marker: one zero block is enough; consume a second one if present.
                let mut b2 = [0u8; BLOCK];
                let _ = self.read_block(&mut b2);
                self.done = true;
                return Ok(None);
            }
            let stored = parse_octal(&b[148..156])? as u32;
            let unsigned = checksum(&b);
            let signed: i64 = b.iter().enumerate().map(|(i, x)| if (148..156).contains(&i) { b' ' as i64 } else { *x as i8 as i64 }).sum();
            if stored != unsigned && stored as i64 != signed {
                return Err(invalid("tar header checksum mismatch (corrupt or not a tar archive)"));
            }
            let typeflag = b[156];
            let size = parse_octal(&b[124..136])?;
            match typeflag {
                b'x' => {
                    let d = self.read_ext(size)?;
                    parse_pax(&d, &mut o)?;
                    continue;
                }
                b'g' => {
                    self.read_ext(size)?;
                    continue;
                }
                b'L' => {
                    let d = self.read_ext(size)?;
                    o.path = Some(utf8(cstr(&d), "GNU long name")?);
                    continue;
                }
                b'K' => {
                    let d = self.read_ext(size)?;
                    o.link = Some(utf8(cstr(&d), "GNU long link")?);
                    continue;
                }
                _ => {}
            }
            let mut path = match o.path.take() {
                Some(p) => p,
                None => {
                    let name = utf8(cstr(&b[0..100]), "entry name")?;
                    let prefix = if &b[257..262] == b"ustar" { utf8(cstr(&b[345..500]), "entry prefix")? } else { String::new() };
                    if prefix.is_empty() {
                        name
                    } else {
                        format!("{prefix}/{name}")
                    }
                }
            };
            let link = match o.link.take() {
                Some(l) => l,
                None => utf8(cstr(&b[157..257]), "link name")?,
            };
            let size = o.size.unwrap_or(size);
            let is_dir_name = path.ends_with('/');
            while path.ends_with('/') {
                path.pop();
            }
            while let Some(p) = path.strip_prefix("./") {
                path = p.to_string();
            }
            let kind = match typeflag {
                b'0' | 0 | b'7' if !is_dir_name => Kind::File,
                b'0' | 0 | b'5' => Kind::Dir,
                b'2' => Kind::Symlink(link),
                b'1' => Kind::Hardlink(link),
                t => Kind::Other(t),
            };
            check_rel_path(&path).map_err(invalid)?;
            let data = if matches!(kind, Kind::File | Kind::Other(_)) { size } else { 0 };
            // Hard links and dirs carry no data; anything that claims some is skipped as padding.
            let carried = if matches!(kind, Kind::Hardlink(_) | Kind::Dir | Kind::Symlink(_)) { size } else { 0 };
            self.remaining = data;
            let total = data + carried;
            self.padding = carried + (BLOCK as u64 - total % BLOCK as u64) % BLOCK as u64;
            return Ok(Some(EntryMeta {
                path,
                mode: parse_octal(&b[100..108])? as u32 & 0o7777,
                uid: o.uid.map(Ok).unwrap_or_else(|| parse_octal(&b[108..116]).map(|v| v as u32))?,
                gid: o.gid.map(Ok).unwrap_or_else(|| parse_octal(&b[116..124]).map(|v| v as u32))?,
                mtime: o.mtime.map(Ok).unwrap_or_else(|| parse_octal(&b[136..148]).map(|v| v as i64))?,
                size: data,
                kind,
                xattrs: std::mem::take(&mut o.xattrs),
            }));
        }
    }

    /// Reads data of the current entry (0 = all of it was read).
    pub fn read_data(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return Ok(0);
        }
        let k = self.remaining.min(buf.len() as u64) as usize;
        let n = self.r.read(&mut buf[..k])?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "archive ends inside an entry"));
        }
        self.remaining -= n as u64;
        Ok(n)
    }

    /// Data bytes of the current entry not read yet.
    pub fn remaining(&self) -> u64 {
        self.remaining
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(entries: &[(EntryMeta, Vec<u8>)]) -> Vec<(EntryMeta, Vec<u8>)> {
        let mut w = TarWriter::new(Vec::new());
        for (m, d) in entries {
            w.append(m, &mut &d[..]).unwrap();
        }
        let bytes = w.finish().unwrap();
        assert_eq!(bytes.len() % BLOCK, 0);
        let mut r = TarReader::new(&bytes[..]);
        let mut out = vec![];
        while let Some(m) = r.next_entry().unwrap() {
            let mut d = vec![];
            let mut buf = [0u8; 100];
            loop {
                let n = r.read_data(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                d.extend_from_slice(&buf[..n]);
            }
            out.push((m, d));
        }
        out
    }

    #[test]
    fn roundtrip_files_dirs_symlinks_modes_ids() {
        let long = format!("{}/{}", "d".repeat(120), "f".repeat(200));
        let mut f = EntryMeta::file("files/a.txt", 0o640, 5);
        f.uid = 10123;
        f.gid = 20123;
        f.mtime = 1_700_000_000;
        let mut big_ids = EntryMeta::file("ids", 0o600, 0);
        big_ids.uid = 1_010_123; // > 7 octal digits
        big_ids.gid = 4_294_967_294;
        big_ids.mtime = -5;
        let mut x = EntryMeta::dir("cache", 0o2771);
        x.xattrs = vec![("user.k".into(), vec![0, 1, 2, 255, b'\n']), ("user.other".into(), b"v".to_vec())];
        let entries = vec![
            (EntryMeta::dir("files", 0o771), vec![]),
            (f, b"hello".to_vec()),
            (EntryMeta::symlink("lib", "/data/app/x/lib/arm64"), vec![]),
            (EntryMeta::symlink("deep/link", &"t/".repeat(80)), vec![]),
            (EntryMeta::file(&long, 0o644, 3), b"abc".to_vec()),
            (EntryMeta::file("ünïcödé ✓.db", 0o660, 1), b"z".to_vec()),
            (EntryMeta::file("empty", 0o644, 0), vec![]),
            (EntryMeta::file("block", 0o644, 512), vec![7u8; 512]),
            (big_ids, vec![]),
            (x, vec![]),
        ];
        let got = roundtrip(&entries);
        assert_eq!(got, entries);
    }

    #[test]
    fn short_source_is_zero_padded_and_reported() {
        let mut w = TarWriter::new(Vec::new());
        let out = w.append(&EntryMeta::file("f", 0o644, 10), &mut &b"abc"[..]).unwrap();
        assert!(out.short);
        let longer = w.append(&EntryMeta::file("g", 0o644, 2), &mut &b"abcdef"[..]).unwrap();
        assert!(!longer.short, "extra source bytes are ignored");
        let bytes = w.finish().unwrap();
        let mut r = TarReader::new(&bytes[..]);
        let m = r.next_entry().unwrap().unwrap();
        assert_eq!(m.size, 10);
        let mut buf = [0u8; 20];
        let mut d = vec![];
        loop {
            let n = r.read_data(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            d.extend_from_slice(&buf[..n]);
        }
        assert_eq!(d, b"abc\0\0\0\0\0\0\0");
        let g = r.next_entry().unwrap().unwrap();
        assert_eq!((g.path.as_str(), g.size), ("g", 2));
        assert!(r.next_entry().unwrap().is_none());
    }

    #[test]
    fn writer_refuses_bad_paths_and_kinds() {
        let mut w = TarWriter::new(Vec::new());
        for p in ["", "/abs", "a/../b", "a//b", "./a", "a\0b"] {
            assert!(w.append(&EntryMeta::file(p, 0o644, 0), &mut io::empty()).is_err(), "{p:?}");
        }
        let mut h = EntryMeta::file("h", 0o644, 0);
        h.kind = Kind::Hardlink("x".into());
        assert!(w.append(&h, &mut io::empty()).is_err());
    }

    #[test]
    fn reader_rejects_traversal_and_corruption() {
        // Hand-made header with "../evil".
        let h = header(b"../evil", b'0', 0o644, 0, 0, 0, 0, b"");
        let mut bytes = h.to_vec();
        bytes.extend_from_slice(&[0u8; 1024]);
        assert!(TarReader::new(&bytes[..]).next_entry().is_err());
        let h = header(b"/etc/passwd", b'0', 0o644, 0, 0, 0, 0, b"");
        let mut bytes = h.to_vec();
        bytes.extend_from_slice(&[0u8; 1024]);
        assert!(TarReader::new(&bytes[..]).next_entry().is_err());
        // Flip a byte: checksum mismatch.
        let mut w = TarWriter::new(Vec::new());
        w.append(&EntryMeta::file("ok", 0o644, 0), &mut io::empty()).unwrap();
        let mut bytes = w.finish().unwrap();
        bytes[3] ^= 0x20;
        assert!(TarReader::new(&bytes[..]).next_entry().is_err());
        // Truncated archive.
        let mut w = TarWriter::new(Vec::new());
        w.append(&EntryMeta::file("f", 0o644, 1000), &mut &[1u8; 1000][..]).unwrap();
        let bytes = w.finish().unwrap();
        let mut r = TarReader::new(&bytes[..700]);
        r.next_entry().unwrap().unwrap();
        assert!(r.next_entry().is_err());
    }

    #[test]
    fn reader_reports_hardlinks_and_specials_and_skips_unread_data() {
        let mut bytes = header(b"hl", b'1', 0o644, 0, 0, 0, 0, b"target").to_vec();
        bytes.extend_from_slice(&header(b"fifo", b'6', 0o644, 0, 0, 0, 0, b""));
        bytes.extend_from_slice(&header(b"data", b'0', 0o644, 0, 0, 3, 0, b""));
        bytes.extend_from_slice(b"xyz");
        bytes.extend_from_slice(&[0u8; BLOCK - 3]);
        bytes.extend_from_slice(&header(b"after", b'5', 0o755, 0, 0, 0, 0, b""));
        bytes.extend_from_slice(&[0u8; 1024]);
        let mut r = TarReader::new(&bytes[..]);
        assert_eq!(r.next_entry().unwrap().unwrap().kind, Kind::Hardlink("target".into()));
        assert_eq!(r.next_entry().unwrap().unwrap().kind, Kind::Other(b'6'));
        assert_eq!(r.next_entry().unwrap().unwrap().path, "data");
        // data not read: skipped
        let d = r.next_entry().unwrap().unwrap();
        assert_eq!((d.path.as_str(), d.kind), ("after", Kind::Dir));
        assert!(r.next_entry().unwrap().is_none());
    }

    #[test]
    fn pax_record_lengths_are_self_consistent() {
        for n in [0usize, 1, 5, 80, 89, 90, 91, 994, 995, 996, 10_000] {
            let mut out = vec![];
            pax_record(&mut out, "path", &vec![b'a'; n]);
            let sp = out.iter().position(|b| *b == b' ').unwrap();
            let len: usize = std::str::from_utf8(&out[..sp]).unwrap().parse().unwrap();
            assert_eq!(len, out.len(), "value length {n}");
        }
    }

    #[test]
    fn gnu_long_names_are_read() {
        let long = "x".repeat(150);
        let mut bytes = header(b"././@LongLink", b'L', 0o644, 0, 0, long.len() as u64 + 1, 0, b"").to_vec();
        let mut payload = long.clone().into_bytes();
        payload.push(0);
        payload.resize(BLOCK, 0);
        bytes.extend_from_slice(&payload);
        bytes.extend_from_slice(&header(b"short", b'0', 0o644, 0, 0, 0, 0, b""));
        bytes.extend_from_slice(&[0u8; 1024]);
        let mut r = TarReader::new(&bytes[..]);
        assert_eq!(r.next_entry().unwrap().unwrap().path, long);
    }
}
