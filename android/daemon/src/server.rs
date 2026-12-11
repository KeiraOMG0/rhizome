//! UNIX-socket server. One thread per connection, bounded by `daemon.max_connections` (read
//! for every new connection, so a settings change applies to the next one; connections already
//! open are never dropped when the limit goes down).
//!
//! The socket lives in a root-owned directory (0711) so no other process can create or
//! squat the path; the socket itself is 0666 because access control is done per peer
//! from kernel credentials (SO_PEERCRED + SO_PEERSEC), not file permissions.
//!
//! Crash isolation: a panic while serving one connection is caught here; that connection
//! is dropped, the report goes to crash.log (crash.rs), and the daemon keeps running.
//! The connection slot is released by a drop guard, so it is freed on every exit path.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rhizome_core::oplog::OperationLog;
use rhizome_core::peer::{classify, PeerCred};
use rhizome_core::session::{serve_split, DeviceBackend, SessionEnd};
use rhizome_core::terminal::DuplexWriter;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::{frame, Frame};
use rhizome_protocol::write_frame;

use crate::{debug, error, info, warn};

/// Releases a connection slot however the connection thread ends.
struct Slot(Arc<AtomicUsize>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Idle limit per connection, so abandoned clients do not pin threads forever.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// The terminal's second handle on a connection (a dup of the socket): written by the
/// terminal's output pump while the connection thread reads (core terminal.rs).
struct SocketWriter(UnixStream);
impl io::Write for SocketWriter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl DuplexWriter for SocketWriter {
    fn shutdown(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
    fn set_idle_read_timeout(&mut self, enabled: bool) {
        // Socket options are shared by the dup'd handles. The terminal has its own idle timeout.
        let _ = self.0.set_read_timeout(if enabled { Some(IDLE_TIMEOUT) } else { None });
    }
}

pub fn peer_cred(s: &UnixStream) -> io::Result<PeerCred> {
    let fd = s.as_raw_fd();
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: valid fd, correctly sized out-buffer.
    let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut libc::c_void, &mut len) };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0u8; 256];
    let mut blen = buf.len() as libc::socklen_t;
    // SAFETY: valid fd and buffer; kernel writes at most blen bytes.
    let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERSEC, buf.as_mut_ptr() as *mut libc::c_void, &mut blen) };
    let selinux_context = if r == 0 {
        buf.truncate(blen as usize);
        Some(String::from_utf8_lossy(&buf).trim_end_matches('\0').to_string()).filter(|s| !s.is_empty())
    } else {
        None
    };
    Ok(PeerCred { uid: cred.uid, pid: cred.pid, selinux_context })
}

fn set_label(path: &Path, label: &str) -> io::Result<()> {
    let p = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let name = c"security.selinux";
    // The kernel expects the trailing NUL to be included for SELinux xattrs.
    let mut val = label.as_bytes().to_vec();
    val.push(0);
    // SAFETY: all pointers valid for the duration of the call.
    let r = unsafe { libc::lsetxattr(p.as_ptr(), name.as_ptr(), val.as_ptr() as *const libc::c_void, val.len(), 0) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Creates the socket directory and binds the listener.
pub fn bind(socket: &Path, label: Option<&str>) -> io::Result<UnixListener> {
    let dir = socket.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no parent"))?;
    fs::create_dir_all(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists and is not a directory", dir.display())));
    }
    // SAFETY: plain syscall on a valid path.
    let cdir = CString::new(dir.as_os_str().as_encoded_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    if unsafe { libc::lchown(cdir.as_ptr(), 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o711))?;
    if let Some(l) = label {
        set_label(dir, l)?;
    }
    match fs::symlink_metadata(socket) {
        Ok(m) if m.file_type().is_socket() => fs::remove_file(socket)?, // stale from a previous run
        Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists and is not a socket", socket.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o666))?;
    if let Some(l) = label {
        set_label(socket, l)?;
    }
    Ok(listener)
}

pub fn run<B>(listener: UnixListener, backend: Arc<B>, oplog: Arc<dyn OperationLog>, max_connections: Arc<AtomicUsize>) -> io::Result<()>
where
    B: DeviceBackend + Send + Sync + 'static,
{
    let active = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        let mut stream = match conn {
            Ok(s) => s,
            Err(e) => {
                warn!("accept failed: {e}");
                continue;
            }
        };
        let cred = match peer_cred(&stream) {
            Ok(c) => c,
            Err(e) => {
                warn!("SO_PEERCRED failed, dropping connection: {e}");
                continue;
            }
        };
        let class = classify(&cred);
        let max_connections = max_connections.load(Ordering::SeqCst);
        if active.fetch_add(1, Ordering::SeqCst) >= max_connections {
            active.fetch_sub(1, Ordering::SeqCst);
            warn!("refusing uid={} pid={}: connection limit {max_connections} reached", cred.uid, cred.pid);
            let e = ApiError::new(ErrorCode::DaemonUnavailable, "connect", "connection limit reached");
            let _ = write_frame(&mut stream, &Frame { kind: Some(frame::Kind::Error(e.into())) });
            continue;
        }
        info!("connection uid={} pid={} ctx={} class={}", cred.uid, cred.pid, cred.selinux_context.as_deref().unwrap_or("-"), class.as_str());
        let (backend, oplog, conn_active) = (backend.clone(), oplog.clone(), active.clone());
        let slot = Slot(conn_active);
        let spawned = std::thread::Builder::new().name("conn".into()).spawn(move || {
            let _slot = slot;
            stream.set_read_timeout(Some(IDLE_TIMEOUT)).ok();
            // A client that stops reading (but keeps the connection open) must not hold this
            // thread forever, e.g. in the middle of a perf.stream or a download.
            stream.set_write_timeout(Some(IDLE_TIMEOUT)).ok();
            let split_from = stream.try_clone();
            let split = || -> io::Result<Box<dyn DuplexWriter>> {
                match &split_from {
                    Ok(s) => Ok(Box::new(SocketWriter(s.try_clone()?))),
                    Err(e) => Err(io::Error::new(e.kind(), e.to_string())),
                }
            };
            let served = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| serve_split(&mut stream, &split, &class, backend.as_ref(), oplog.as_ref(), &[])));
            match served {
                Ok(SessionEnd::Closed) => debug!("session closed uid={}", cred.uid),
                Ok(SessionEnd::Rejected(e)) => info!("session rejected uid={}: {e}", cred.uid),
                Ok(SessionEnd::Transport(e)) => debug!("session transport end uid={}: {e}", cred.uid),
                Err(_) => {
                    error!("connection handler panicked (uid={} pid={}); connection dropped, daemon continues; see crash.log", cred.uid, cred.pid);
                    let e = ApiError::new(ErrorCode::Internal, "session", "internal daemon error; see crash.log on the device");
                    let _ = write_frame(&mut stream, &Frame { kind: Some(frame::Kind::Error(e.into())) });
                }
            }
        });
        // On spawn failure the closure (and its Slot) is dropped, which releases the slot.
        if let Err(e) = spawned {
            warn!("could not spawn connection thread: {e}");
        }
    }
    Ok(())
}
