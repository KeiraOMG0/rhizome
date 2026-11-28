//! Minimal client for the stock adb server's host protocol (TCP, default 127.0.0.1:5037).
//!
//! We talk to the unmodified adb server rather than spawning `adb.exe` and scraping its
//! output. Protocol reference: AOSP packages/modules/adb/{protocol.txt,SERVICES.TXT}.
//! Request = 4 hex digit length + payload; reply = "OKAY" or "FAIL" + 4-hex length + message.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::error::{ApiError, ErrorCode};

pub const DEFAULT_PORT: u16 = 5037;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbDevice {
    pub serial: String,
    /// "device", "offline", "unauthorized", "recovery", ...
    pub state: String,
    /// Extra fields from `host:devices-l`: product, model, device, transport_id.
    pub props: BTreeMap<String, String>,
}

impl AdbDevice {
    pub fn model(&self) -> Option<String> {
        self.props.get("model").map(|m| m.replace('_', " "))
    }
}

#[derive(Debug, Clone)]
pub struct AdbServer {
    addr: String,
    timeout: Duration,
}

impl Default for AdbServer {
    fn default() -> Self {
        Self::from_env()
    }
}

fn adb_err(op: &str, reason: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Transport, op, reason).backend("adb")
}

impl AdbServer {
    /// Honors ANDROID_ADB_SERVER_ADDRESS / ANDROID_ADB_SERVER_PORT like adb itself does.
    pub fn from_env() -> Self {
        let host = std::env::var("ANDROID_ADB_SERVER_ADDRESS").unwrap_or_else(|_| "127.0.0.1".into());
        let port = std::env::var("ANDROID_ADB_SERVER_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
        Self { addr: format!("{host}:{port}"), timeout: Duration::from_secs(10) }
    }

    pub fn with_addr(addr: impl Into<String>) -> Self {
        Self { addr: addr.into(), timeout: Duration::from_secs(10) }
    }

    fn connect(&self, op: &str) -> Result<TcpStream, ApiError> {
        let addrs: Vec<SocketAddr> = self
            .addr
            .to_socket_addrs()
            .map_err(|e| adb_err(op, format!("bad adb server address {}: {e}", self.addr)))?
            .collect();
        let addr = addrs.first().ok_or_else(|| adb_err(op, "adb server address resolved to nothing"))?;
        let s = TcpStream::connect_timeout(addr, self.timeout).map_err(|e| {
            ApiError::new(ErrorCode::DaemonUnavailable, op, format!("cannot reach the adb server at {} ({e}); is `adb start-server` running?", self.addr))
                .backend("adb")
        })?;
        s.set_read_timeout(Some(self.timeout)).ok();
        s.set_write_timeout(Some(self.timeout)).ok();
        Ok(s)
    }

    /// Lists devices via `host:devices-l`.
    pub fn devices(&self) -> Result<Vec<AdbDevice>, ApiError> {
        let mut s = self.connect("devices")?;
        send_request(&mut s, "host:devices-l").map_err(|e| adb_err("devices", e.to_string()))?;
        read_status(&mut s, "devices")?;
        let body = read_length_prefixed(&mut s).map_err(|e| adb_err("devices", e.to_string()))?;
        Ok(parse_devices_l(&body))
    }

    /// Opens a raw stream to a device-side service, e.g. `localfilesystem:/dev/x.sock`,
    /// through the adb server. No host TCP port is opened (unlike `adb forward`).
    pub fn open_service(&self, serial: &str, service: &str) -> Result<TcpStream, ApiError> {
        let op = "transport";
        let mut s = self.connect(op)?;
        send_request(&mut s, &format!("host:transport:{serial}")).map_err(|e| adb_err(op, e.to_string()))?;
        read_status(&mut s, op).map_err(|e| e.target(serial))?;
        send_request(&mut s, service).map_err(|e| adb_err(op, e.to_string()))?;
        read_status(&mut s, op).map_err(|e| e.target(service))?;
        Ok(s)
    }

    pub fn set_timeout(&mut self, t: Duration) {
        self.timeout = t;
    }
}

pub fn send_request<W: Write>(w: &mut W, payload: &str) -> std::io::Result<()> {
    if payload.len() > 0xFFFF {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "adb request too long"));
    }
    w.write_all(format!("{:04x}{payload}", payload.len()).as_bytes())?;
    w.flush()
}

fn read_length_prefixed<R: Read>(r: &mut R) -> std::io::Result<String> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = std::str::from_utf8(&len)
        .ok()
        .and_then(|s| usize::from_str_radix(s, 16).ok())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad length prefix from adb server"))?;
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn read_status<R: Read>(r: &mut R, op: &str) -> Result<(), ApiError> {
    let mut st = [0u8; 4];
    r.read_exact(&mut st).map_err(|e| adb_err(op, format!("no status from adb server: {e}")))?;
    match &st {
        b"OKAY" => Ok(()),
        b"FAIL" => {
            let msg = read_length_prefixed(r).unwrap_or_else(|_| "unknown failure".into());
            let code = if msg.contains("not found") { ErrorCode::NotFound } else { ErrorCode::Transport };
            Err(ApiError::new(code, op, format!("adb server: {msg}")).backend("adb"))
        }
        other => Err(adb_err(op, format!("unexpected status {:?}", String::from_utf8_lossy(other)))),
    }
}

/// Parses the `host:devices-l` listing: `<serial> <state> key:value ...` per line.
pub fn parse_devices_l(body: &str) -> Vec<AdbDevice> {
    body.lines()
        .filter_map(|line| {
            let mut toks = line.split_whitespace();
            let serial = toks.next()?.to_string();
            let mut state = toks.next()?.to_string();
            let mut props = BTreeMap::new();
            for t in toks {
                match t.split_once(':') {
                    Some((k, v)) if !k.is_empty() => {
                        props.insert(k.to_string(), v.to_string());
                    }
                    // multi-word states such as "no permissions (...)"
                    _ if props.is_empty() => {
                        state.push(' ');
                        state.push_str(t);
                    }
                    _ => {}
                }
            }
            Some(AdbDevice { serial, state, props })
        })
        .collect()
}

/// Max payload of one sync DATA packet (adb's SYNC_DATA_MAX).
pub const SYNC_DATA_MAX: usize = 64 * 1024;

/// Uploads `src` to `remote` on the device with adb's file-sync protocol (the one `adb push`
/// uses): SEND "<path>,<mode>", DATA chunks, DONE <mtime>, then OKAY or FAIL <message>.
/// All integers are little-endian u32. See AOSP packages/modules/adb/SYNC.TXT.
pub fn sync_send<S: Read + Write, R: Read>(s: &mut S, src: &mut R, remote: &str, mode: u32, mtime: u32) -> std::io::Result<Result<u64, String>> {
    let spec = format!("{remote},{mode}");
    s.write_all(b"SEND")?;
    s.write_all(&(spec.len() as u32).to_le_bytes())?;
    s.write_all(spec.as_bytes())?;
    let mut buf = vec![0u8; SYNC_DATA_MAX];
    let mut total = 0u64;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        s.write_all(b"DATA")?;
        s.write_all(&(n as u32).to_le_bytes())?;
        s.write_all(&buf[..n])?;
        total += n as u64;
    }
    s.write_all(b"DONE")?;
    s.write_all(&mtime.to_le_bytes())?;
    s.flush()?;
    let mut hdr = [0u8; 8];
    s.read_exact(&mut hdr)?;
    let len = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
    match &hdr[0..4] {
        b"OKAY" => Ok(Ok(total)),
        b"FAIL" => {
            let mut msg = vec![0u8; len.min(64 * 1024)];
            s.read_exact(&mut msg)?;
            Ok(Err(String::from_utf8_lossy(&msg).into_owned()))
        }
        other => Ok(Err(format!("unexpected sync reply {:?}", String::from_utf8_lossy(other)))),
    }
}

impl AdbServer {
    /// `adb push` equivalent through the adb server (works without the daemon).
    pub fn push<R: Read>(&self, serial: &str, src: &mut R, remote: &str, mode: u32) -> Result<u64, ApiError> {
        let op = "sync.push";
        let mut s = self.open_service(serial, "sync:")?;
        s.set_write_timeout(Some(Duration::from_secs(300))).ok();
        s.set_read_timeout(Some(Duration::from_secs(300))).ok();
        let mtime = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
        match sync_send(&mut s, src, remote, mode, mtime) {
            Ok(Ok(n)) => {
                let _ = s.write_all(b"QUIT\0\0\0\0");
                Ok(n)
            }
            Ok(Err(msg)) => Err(adb_err(op, format!("device refused the upload: {msg}")).target(remote)),
            Err(e) => Err(adb_err(op, e.to_string()).target(remote)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_devices_l() {
        let body = "127.0.0.1:15555        device product:husky model:Pixel_8_Pro device:husky transport_id:3\n\
                    emulator-5554          offline transport_id:1\n\
                    XYZ  unauthorized usb:1-1 transport_id:7\n";
        let d = parse_devices_l(body);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].serial, "127.0.0.1:15555");
        assert_eq!(d[0].state, "device");
        assert_eq!(d[0].model().as_deref(), Some("Pixel 8 Pro"));
        assert_eq!(d[1].state, "offline");
        assert_eq!(d[2].props.get("usb").map(String::as_str), Some("1-1"));
    }

    #[test]
    fn request_framing() {
        let mut out = Vec::new();
        send_request(&mut out, "host:devices-l").unwrap();
        assert_eq!(out, b"000ehost:devices-l");
    }

    #[test]
    fn fail_status_is_structured() {
        let mut r = std::io::Cursor::new(b"FAIL0010device not found".to_vec());
        let e = read_status(&mut r, "transport").unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(e.backend, "adb");
    }

    /// In-memory duplex: reads come from `input`, writes go to `output`.
    struct Fake {
        input: std::io::Cursor<Vec<u8>>,
        output: Vec<u8>,
    }
    impl Read for Fake {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(b)
        }
    }
    impl Write for Fake {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.output.write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn sync_send_wire_format() {
        let data = vec![7u8; SYNC_DATA_MAX + 10]; // two DATA packets
        let mut f = Fake { input: std::io::Cursor::new(b"OKAY\0\0\0\0".to_vec()), output: vec![] };
        let n = sync_send(&mut f, &mut &data[..], "/data/local/tmp/x.apk", 0o644, 5).unwrap().unwrap();
        assert_eq!(n, data.len() as u64);
        let o = &f.output;
        let spec = b"/data/local/tmp/x.apk,420";
        assert_eq!(&o[0..4], b"SEND");
        assert_eq!(u32::from_le_bytes(o[4..8].try_into().unwrap()) as usize, spec.len());
        assert_eq!(&o[8..8 + spec.len()], spec);
        let mut p = 8 + spec.len();
        assert_eq!(&o[p..p + 4], b"DATA");
        assert_eq!(u32::from_le_bytes(o[p + 4..p + 8].try_into().unwrap()) as usize, SYNC_DATA_MAX);
        p += 8 + SYNC_DATA_MAX;
        assert_eq!(&o[p..p + 4], b"DATA");
        assert_eq!(u32::from_le_bytes(o[p + 4..p + 8].try_into().unwrap()), 10);
        p += 8 + 10;
        assert_eq!(&o[p..p + 4], b"DONE");
        assert_eq!(u32::from_le_bytes(o[p + 4..p + 8].try_into().unwrap()), 5);
        assert_eq!(o.len(), p + 8);
    }

    #[test]
    fn sync_send_reports_fail_message() {
        let mut reply = b"FAIL".to_vec();
        reply.extend_from_slice(&(9u32).to_le_bytes());
        reply.extend_from_slice(b"no space!");
        let mut f = Fake { input: std::io::Cursor::new(reply), output: vec![] };
        let r = sync_send(&mut f, &mut &b"abc"[..], "/x", 0o644, 0).unwrap();
        assert_eq!(r, Err("no space!".to_string()));
    }
}
