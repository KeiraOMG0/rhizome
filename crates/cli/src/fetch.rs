//! HTTPS downloads for `rhizome store` (docs/STORE.md#networking): ureq with rustls and the
//! Mozilla root store (webpki-roots), HTTPS only (also after redirects), connect / read
//! timeouts, and a hard size cap on every body. The daemon never touches the network.

use std::io::Read;
use std::time::Duration;

use rhizome_core::{ApiError, ErrorCode};
use rhizome_store::url;

pub struct Fetcher {
    agent: ureq::Agent,
}

impl Fetcher {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .https_only(true)
            .redirects(5)
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(30))
            .timeout_write(Duration::from_secs(30))
            .user_agent(concat!("rhizome-cli/", env!("CARGO_PKG_VERSION")))
            .build();
        Fetcher { agent }
    }

    fn open(&self, op: &str, u: &str, max: u64) -> Result<Box<dyn Read + Send + Sync + 'static>, ApiError> {
        url::check_https(u).map_err(|e| ApiError::new(ErrorCode::InvalidRequest, op, e.to_string()).target(u))?;
        let resp = match self.agent.get(u).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => {
                let ec = if code == 404 { ErrorCode::NotFound } else { ErrorCode::Transport };
                return Err(ApiError::new(ec, op, format!("HTTP {code}")).target(u).backend("https"));
            }
            Err(e) => return Err(ApiError::new(ErrorCode::Transport, op, e.to_string()).target(u).backend("https")),
        };
        if let Some(len) = resp.header("Content-Length").and_then(|l| l.trim().parse::<u64>().ok()) {
            if len > max {
                return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("{len} bytes is more than the {max} allowed")).target(u));
            }
        }
        Ok(resp.into_reader())
    }

    /// GET `u` into memory, at most `max` bytes.
    pub fn get(&self, op: &str, u: &str, max: u64) -> Result<Vec<u8>, ApiError> {
        let mut out = Vec::new();
        self.open(op, u, max)?
            .take(max + 1)
            .read_to_end(&mut out)
            .map_err(|e| ApiError::new(ErrorCode::Transport, op, e.to_string()).target(u).backend("https"))?;
        if out.len() as u64 > max {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("more than the {max} bytes allowed")).target(u));
        }
        Ok(out)
    }

    /// GET an APK of exactly `size` bytes (the size the signed index states).
    pub fn get_exact(&self, op: &str, u: &str, size: u64, progress: &mut dyn FnMut(u64)) -> Result<Vec<u8>, ApiError> {
        let mut r = self.open(op, u, size)?.take(size + 1);
        let mut out = Vec::with_capacity(size.min(64 << 20) as usize);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = r.read(&mut buf).map_err(|e| ApiError::new(ErrorCode::Transport, op, e.to_string()).target(u).backend("https"))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            progress(out.len() as u64);
        }
        if out.len() as u64 != size {
            return Err(ApiError::new(ErrorCode::InvalidRequest, op, format!("got {} bytes, the signed index says {size}", out.len())).target(u));
        }
        Ok(out)
    }
}

impl Default for Fetcher {
    fn default() -> Self {
        Self::new()
    }
}
