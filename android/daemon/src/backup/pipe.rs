//! Thread plumbing between the session's push/pull streaming and the backup code, which reads
//! and writes plain `Read` / `Write` streams:
//!
//! * a download (`backup.create`): a producer thread writes the archive into a [`PipeWriter`];
//!   the session pulls it through the [`PipeReader`] handed to it as the `Download` source.
//!   Bounded channel = backpressure; when the session drops the reader (client gone), the
//!   producer's next write fails and it stops. A producer that ends without [`PipeWriter::end`]
//!   (panic, early return) is reported as an error, never as a clean end of the archive.
//! * an upload (`backup.restore` / `backup.inspect`): [`ThreadSink`] runs the consumer on its
//!   own thread over a [`ChunkReader`]; each received chunk is passed through a bounded
//!   channel. Dropping the sink without `finish` (disconnect, failed chunk) marks the stream
//!   cancelled so the consumer sees an error (not a clean EOF) and cleans up; the drop waits
//!   for it.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;

use rhizome_core::stream::UploadSink;
use rhizome_core::{ApiError, ErrorCode};
use rhizome_protocol::v1::response;

const DEPTH: usize = 8;
const PIECE: usize = 256 * 1024;

enum Msg {
    Data(Vec<u8>),
    End,
    Err(ApiError),
}

/// Producer side of a download.
pub struct PipeWriter {
    tx: SyncSender<Msg>,
    buf: Vec<u8>,
}

/// Session side of a download.
pub struct PipeReader {
    rx: Receiver<Msg>,
    cur: Vec<u8>,
    pos: usize,
    ended: bool,
    op: String,
}

pub fn pipe(op: &str) -> (PipeWriter, PipeReader) {
    let (tx, rx) = sync_channel(DEPTH);
    (PipeWriter { tx, buf: Vec::with_capacity(PIECE) }, PipeReader { rx, cur: vec![], pos: 0, ended: false, op: op.into() })
}

fn gone() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the client stopped reading")
}

impl PipeWriter {
    fn send_buf(&mut self) -> io::Result<()> {
        if !self.buf.is_empty() {
            let b = std::mem::replace(&mut self.buf, Vec::with_capacity(PIECE));
            self.tx.send(Msg::Data(b)).map_err(|_| gone())?;
        }
        Ok(())
    }

    /// Clean end of the stream.
    pub fn end(mut self) -> io::Result<()> {
        self.send_buf()?;
        self.tx.send(Msg::End).map_err(|_| gone())
    }

    /// Ends the stream with a structured error (sent to the client as the final Response).
    pub fn fail(mut self, e: ApiError) {
        let _ = self.send_buf();
        let _ = self.tx.send(Msg::Err(e));
    }
}

impl Write for PipeWriter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let room = PIECE - self.buf.len();
        let n = b.len().min(room);
        self.buf.extend_from_slice(&b[..n]);
        if self.buf.len() >= PIECE {
            self.send_buf()?;
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.send_buf()
    }
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.cur.len() {
                let n = out.len().min(self.cur.len() - self.pos);
                out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if self.ended {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(Msg::Data(d)) => {
                    self.cur = d;
                    self.pos = 0;
                }
                Ok(Msg::End) => self.ended = true,
                Ok(Msg::Err(e)) => return Err(io::Error::other(e)),
                Err(_) => return Err(io::Error::other(ApiError::new(ErrorCode::Internal, &self.op, "the backup stopped unexpectedly (see daemon.log); the archive is incomplete"))),
            }
        }
    }
}

/// Consumer side of an upload: the received bytes, in order. EOF after `finish`; an error
/// when the upload was abandoned.
pub struct ChunkReader {
    rx: Receiver<Vec<u8>>,
    cur: Vec<u8>,
    pos: usize,
    cancelled: Arc<AtomicBool>,
}

impl Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.cur.len() {
                let n = out.len().min(self.cur.len() - self.pos);
                out[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            match self.rx.recv() {
                Ok(d) => {
                    self.cur = d;
                    self.pos = 0;
                }
                Err(_) if self.cancelled.load(Ordering::SeqCst) => return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "upload abandoned by the client")),
                Err(_) => return Ok(0),
            }
        }
    }
}

type Outcome = Result<response::Result, ApiError>;

/// An [`UploadSink`] whose consumer runs on its own thread.
pub struct ThreadSink {
    op: String,
    tx: Option<SyncSender<Vec<u8>>>,
    handle: Option<JoinHandle<Outcome>>,
    cancelled: Arc<AtomicBool>,
    /// Set when the consumer finished early (it stopped reading).
    early: Option<Outcome>,
}

impl ThreadSink {
    pub fn spawn<F>(op: &str, f: F) -> Result<Self, ApiError>
    where
        F: FnOnce(ChunkReader) -> Outcome + Send + 'static,
    {
        let (tx, rx) = sync_channel(DEPTH);
        let cancelled = Arc::new(AtomicBool::new(false));
        let reader = ChunkReader { rx, cur: vec![], pos: 0, cancelled: cancelled.clone() };
        let handle = std::thread::Builder::new()
            .name(format!("{op}-worker"))
            .spawn(move || f(reader))
            .map_err(|e| ApiError::new(ErrorCode::Internal, op, format!("cannot start a worker thread: {e}")))?;
        Ok(Self { op: op.into(), tx: Some(tx), handle: Some(handle), cancelled, early: None })
    }

    fn join(&mut self) -> Outcome {
        match self.handle.take() {
            Some(h) => h.join().unwrap_or_else(|_| Err(ApiError::new(ErrorCode::Internal, &self.op, "the worker panicked (see crash.log)"))),
            None => Err(ApiError::new(ErrorCode::Internal, &self.op, "worker already joined")),
        }
    }
}

impl UploadSink for ThreadSink {
    fn write(&mut self, data: &[u8]) -> Result<(), ApiError> {
        if let Some(r) = &self.early {
            // The consumer is done (e.g. head-only inspection, or everything after the
            // trailer): discard the rest, or keep reporting its error.
            return r.as_ref().map(|_| ()).map_err(Clone::clone);
        }
        if data.is_empty() {
            return Ok(());
        }
        let sent = self.tx.as_ref().map(|t| t.send(data.to_vec()).is_ok()).unwrap_or(false);
        if !sent {
            self.tx = None;
            let r = self.join();
            let ret = r.as_ref().map(|_| ()).map_err(Clone::clone);
            self.early = Some(r);
            return ret;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Outcome {
        if let Some(r) = self.early.take() {
            return r;
        }
        self.tx = None; // clean EOF
        self.join()
    }
}

impl Drop for ThreadSink {
    fn drop(&mut self) {
        if self.handle.is_some() {
            self.cancelled.store(true, Ordering::SeqCst);
            self.tx = None;
            // Wait for the consumer to clean up (staging directories) before the session goes on.
            let _ = self.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhizome_protocol::v1;

    fn ok(n: usize) -> Outcome {
        Ok(response::Result::AppOp(v1::AppOpResult { package: n.to_string(), message: String::new() }))
    }

    #[test]
    fn pipe_streams_and_reports_errors() {
        let (mut w, mut r) = pipe("t");
        let t = std::thread::spawn(move || {
            for i in 0..1000u32 {
                w.write_all(&i.to_le_bytes()).unwrap();
            }
            w.end().unwrap();
        });
        let mut v = vec![];
        r.read_to_end(&mut v).unwrap();
        t.join().unwrap();
        assert_eq!(v.len(), 4000);

        let (w, mut r) = pipe("t");
        w.fail(ApiError::new(ErrorCode::NotFound, "t", "gone"));
        let e = r.read_to_end(&mut vec![]).unwrap_err();
        assert_eq!(rhizome_core::stream::source_error("t", e).code, ErrorCode::NotFound);

        // producer vanished without end(): an error, never a clean EOF
        let (w, mut r) = pipe("t");
        drop(w);
        assert!(r.read_to_end(&mut vec![]).is_err());

        // reader dropped: producer's writes fail
        let (mut w, r) = pipe("t");
        drop(r);
        assert!(w.write_all(&vec![0u8; PIECE * 2]).is_err());
    }

    #[test]
    fn sink_finish_gives_eof_and_result() {
        let mut s = Box::new(ThreadSink::spawn("t", |mut r| {
            let mut v = vec![];
            r.read_to_end(&mut v).map_err(|e| ApiError::new(ErrorCode::Internal, "t", e.to_string()))?;
            ok(v.len())
        }).unwrap());
        s.write(b"abc").unwrap();
        s.write(b"").unwrap();
        s.write(b"de").unwrap();
        assert_eq!(s.finish().unwrap(), ok(5).unwrap());
    }

    #[test]
    fn sink_reports_early_errors_and_discards_after_early_success() {
        let mut s = Box::new(ThreadSink::spawn("t", |_r| Err(ApiError::new(ErrorCode::PermissionDenied, "t", "refused"))).unwrap());
        let mut err = None;
        for _ in 0..100 {
            if let Err(e) = s.write(b"x") {
                err = Some(e);
                break;
            }
        }
        assert_eq!(err.unwrap().code, ErrorCode::PermissionDenied);
        assert_eq!(s.finish().unwrap_err().code, ErrorCode::PermissionDenied);

        let mut s = Box::new(ThreadSink::spawn("t", |mut r| {
            let mut b = [0u8; 1];
            r.read_exact(&mut b).unwrap();
            ok(1)
        }).unwrap());
        for _ in 0..100 {
            s.write(b"xyz").unwrap();
        }
        assert_eq!(s.finish().unwrap(), ok(1).unwrap());
    }

    #[test]
    fn dropped_sink_cancels_the_consumer() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut s = ThreadSink::spawn("t", move |mut r| {
            let res = r.read_to_end(&mut vec![]);
            tx.send(res.is_err()).unwrap();
            ok(0)
        }).unwrap();
        s.write(b"partial").unwrap();
        drop(s);
        assert!(rx.recv().unwrap(), "consumer saw an error, not EOF");
    }
}
