//! Size-capped append-only log file. When a write would push the file past `max` bytes,
//! the file is renamed to `<name>.1` (replacing any older copy) and a fresh one is started.
//! So each log uses at most about 2 x `max` on disk, whatever a client or crash loop does.
//! A full /data can itself break boot, so no daemon log may grow without bound.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct RotatingFile {
    path: PathBuf,
    max: u64,
    file: File,
    size: u64,
}

impl RotatingFile {
    pub fn open(path: &Path, max: u64) -> io::Result<Self> {
        let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size >= max {
            let _ = fs::rename(path, backup(path));
        }
        let file = open_append(path)?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self { path: path.to_path_buf(), max, file, size })
    }

    fn rotate(&mut self) -> io::Result<()> {
        let _ = fs::rename(&self.path, backup(&self.path));
        self.file = open_append(&self.path)?;
        self.size = 0;
        Ok(())
    }
}

/// Opens a log for appending, owner-only (0600) on unix. Logs can hold package names, paths and
/// error details, so they are never group/world readable, and an older file with looser bits
/// is tightened.
pub fn open_append(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        o.mode(0o600);
        let f = o.open(path)?;
        let _ = f.set_permissions(fs::Permissions::from_mode(0o600));
        Ok(f)
    }
    #[cfg(not(unix))]
    o.open(path)
}

pub fn backup(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".1");
    PathBuf::from(s)
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.size > 0 && self.size + buf.len() as u64 > self.max {
            self.rotate()?;
        }
        let n = self.file.write(buf)?;
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("au-rotate-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.join("x.log")
    }

    #[test]
    fn stays_bounded() {
        let p = tmp("bounded");
        let mut f = RotatingFile::open(&p, 100).unwrap();
        for i in 0..1000 {
            writeln!(f, "line {i:04}").unwrap();
        }
        let main = fs::metadata(&p).unwrap().len();
        let old = fs::metadata(backup(&p)).unwrap().len();
        assert!(main <= 100 && old <= 100, "main={main} old={old}");
        assert!(fs::read_to_string(&p).unwrap().contains("line 0999"));
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn rotates_oversized_file_on_open() {
        let p = tmp("open");
        fs::write(&p, vec![b'a'; 500]).unwrap();
        let mut f = RotatingFile::open(&p, 100).unwrap();
        f.write_all(b"new\n").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "new\n");
        assert_eq!(fs::metadata(backup(&p)).unwrap().len(), 500);
        let _ = fs::remove_dir_all(p.parent().unwrap());
    }
}
