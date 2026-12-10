//! Config file watcher (docs/SETTINGS.md "Applying changes"): a hand edit of the daemon config
//! applies without any command, like `settings.reload`.
//!
//! inotify(7) on the config's directory, not on the file: editors and `settings.set` replace
//! the file by renaming a new one over it, which a watch on the old inode would miss. Events
//! for other names in the directory (grants.json, manager.json, temporary files) are ignored.
//! A burst of events (create, write, close, rename) is folded into one reload after the
//! directory has been quiet for [`SETTLE`]. The reload itself decides what changed; one that
//! finds nothing new (e.g. the daemon's own `settings.set`) does nothing.
//!
//! If the directory goes away (IN_IGNORED) or reading fails, the watcher stops and logs it;
//! `rhizome settings reload` still works.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::time::Duration;

use crate::{debug, warn};

/// Quiet time after the last event before the file is read.
pub const SETTLE: Duration = Duration::from_millis(300);
const MASK: u32 = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM;
/// inotify_event header: wd (i32), mask, cookie, len (u32).
const HEADER: usize = 16;

/// The names of the events in `buf` (a read from an inotify fd), and whether the watch ended.
pub fn parse_events(buf: &[u8]) -> (Vec<(u32, String)>, bool) {
    let mut out = Vec::new();
    let mut ended = false;
    let mut i = 0;
    while i + HEADER <= buf.len() {
        let mask = u32::from_ne_bytes([buf[i + 4], buf[i + 5], buf[i + 6], buf[i + 7]]);
        let len = u32::from_ne_bytes([buf[i + 12], buf[i + 13], buf[i + 14], buf[i + 15]]) as usize;
        let end = (i + HEADER + len).min(buf.len());
        let raw = &buf[i + HEADER..end];
        let name = String::from_utf8_lossy(&raw[..raw.iter().position(|b| *b == 0).unwrap_or(raw.len())]).into_owned();
        if mask & (libc::IN_IGNORED | libc::IN_Q_OVERFLOW) != 0 {
            ended |= mask & libc::IN_IGNORED != 0;
            // Overflow: events were lost; treat it as a change of the file.
            if mask & libc::IN_Q_OVERFLOW != 0 {
                out.push((mask, String::new()));
            }
        } else {
            out.push((mask, name));
        }
        i = end;
    }
    (out, ended)
}

/// Whether an event concerns the config file (`name`); an empty name = overflow.
fn relevant(events: &[(u32, String)], name: &str) -> bool {
    events.iter().any(|(_, n)| n.is_empty() || n == name)
}

fn read_events(fd: &OwnedFd, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        // SAFETY: buf is valid for its length.
        let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n >= 0 {
            return Ok(n as usize);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Whether the fd has more events within `wait`.
fn readable(fd: &OwnedFd, wait: Duration) -> bool {
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd.
    unsafe { libc::poll(&mut p, 1, wait.as_millis() as libc::c_int) > 0 }
}

/// Starts the watcher thread for `config`; `on_change` runs (on that thread) after each settled
/// change of the file.
pub fn spawn(config: &Path, on_change: impl Fn() + Send + 'static) -> io::Result<()> {
    let dir = config.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = config.file_name().and_then(|n| n.to_str()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the config path has no file name"))?.to_string();
    let cdir = CString::new(dir.as_os_str().as_encoded_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: plain syscalls; the fd is owned at once.
    let fd = unsafe {
        let fd = libc::inotify_init1(libc::IN_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        OwnedFd::from_raw_fd(fd)
    };
    // SAFETY: valid fd and NUL-terminated path.
    if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), cdir.as_ptr(), MASK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    std::thread::Builder::new().name("config-watch".into()).spawn(move || {
        let mut buf = vec![0u8; 4096];
        loop {
            let n = match read_events(&fd, &mut buf) {
                Ok(n) => n,
                Err(e) => {
                    warn!("config watcher stopped: {e}; apply hand edits with `rhizome settings reload`");
                    return;
                }
            };
            let (events, mut ended) = parse_events(&buf[..n]);
            let mut changed = relevant(&events, &name);
            // Fold the rest of the burst into this change.
            while !ended && readable(&fd, SETTLE) {
                let Ok(n) = read_events(&fd, &mut buf) else { break };
                let (more, end) = parse_events(&buf[..n]);
                changed |= relevant(&more, &name);
                ended |= end;
            }
            if changed {
                debug!("config file changed on disk: reloading");
                on_change();
            }
            if ended {
                warn!("config watcher stopped: the config directory is gone; apply hand edits with `rhizome settings reload`");
                return;
            }
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    fn event(mask: u32, name: &str) -> Vec<u8> {
        let mut padded = name.as_bytes().to_vec();
        if !name.is_empty() {
            padded.resize(name.len().div_ceil(16) * 16, 0);
        }
        let mut v = Vec::new();
        v.extend(1i32.to_ne_bytes());
        v.extend(mask.to_ne_bytes());
        v.extend(0u32.to_ne_bytes());
        v.extend((padded.len() as u32).to_ne_bytes());
        v.extend(padded);
        v
    }

    #[test]
    fn events_are_parsed_and_filtered() {
        let mut buf = event(libc::IN_CREATE, ".config.rhizome-tmp-12");
        buf.extend(event(libc::IN_MOVED_TO, "config"));
        buf.extend(event(libc::IN_CLOSE_WRITE, "grants.json"));
        let (ev, ended) = parse_events(&buf);
        assert_eq!(ev.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), [".config.rhizome-tmp-12", "config", "grants.json"]);
        assert!(!ended && relevant(&ev, "config") && !relevant(&ev[..1], "config"));
        let (ev, ended) = parse_events(&event(libc::IN_IGNORED, ""));
        assert!(ended && ev.is_empty());
        let (ev, _) = parse_events(&event(libc::IN_Q_OVERFLOW, ""));
        assert!(relevant(&ev, "config"), "lost events count as a change");
        // A truncated buffer does not panic.
        let b = event(libc::IN_MOVED_TO, "config");
        let _ = parse_events(&b[..b.len() - 3]);
    }

    fn wait_for(n: &AtomicUsize, at_least: usize) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if n.load(Ordering::SeqCst) >= at_least {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn a_hand_edit_and_a_rename_trigger_one_reload_each() {
        let d = std::env::temp_dir().join(format!("rz-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("config");
        std::fs::write(&p, "a = 1\n").unwrap();
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        spawn(&p, move || {
            n2.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        // Another file in the directory: ignored.
        std::fs::write(d.join("grants.json"), "{}").unwrap();
        std::thread::sleep(SETTLE * 2);
        assert_eq!(n.load(Ordering::SeqCst), 0);
        // In-place edit (several writes, one settled reload).
        std::fs::write(&p, "a = 2\n").unwrap();
        std::fs::write(&p, "a = 3\n").unwrap();
        assert!(wait_for(&n, 1));
        std::thread::sleep(SETTLE * 2);
        assert_eq!(n.load(Ordering::SeqCst), 1);
        // Replaced by rename, like settings.set and most editors.
        let tmp = d.join(".config.tmp");
        std::fs::write(&tmp, "a = 4\n").unwrap();
        std::fs::rename(&tmp, &p).unwrap();
        assert!(wait_for(&n, 2));
        let _ = std::fs::remove_dir_all(&d);
    }
}
