//! The data logger (M9): tees the full-rate raw stream into a chunked
//! `.ripple` file on a background writer thread.
//!
//! The processing thread copies each block into a buffer from a fixed pool
//! and hands full buffers to the writer through a bounded queue; the writer
//! compresses and writes them with `ripple_file::ChunkWriter` and returns the
//! buffers. Nothing on the processing thread allocates, locks or blocks per
//! block: if the pool runs dry (the writer or the disk cannot keep up) the
//! logger stops with an error and acquisition carries on.
//!
//! See `docs/decisions/engine.md` for when logging starts and stops.

use crossbeam_channel::{Receiver, Sender, TryRecvError, TrySendError, bounded};
use ripple_core::hw::DeviceConfig;
use ripple_file::{CaptureMeta, ChunkWriter, WriteOptions};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;

/// Bytes per pooled buffer.
pub const BUFFER_BYTES: usize = 512 * 1024;
/// Buffers in the pool: 32 MiB, about 1 s at the fastest rate and 16 s at
/// 1 MS/s × 2 of slack for a slow disk.
pub const POOL_BUFFERS: usize = 64;
/// A DATA chunk holds about this many seconds, so a crash loses at most
/// that much.
const CHUNK_SECONDS: f64 = 0.25;

/// Why a recording ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StopReason {
    /// `logger_stop`.
    Requested,
    /// The `max_bytes` limit was reached.
    SizeLimit,
    /// The source stopped: disconnect, end of a replayed file, or the
    /// source was replaced.
    SourceEnded,
    /// An error: the disk is full, the writer fell behind, samples were
    /// lost, or the acquisition restarted.
    Error,
}

/// Outcome of a recording.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoggerSummary {
    pub path: String,
    /// Samples per channel in the file.
    pub samples: u64,
    pub bytes: u64,
    pub seconds: f64,
    pub reason: StopReason,
    /// Set when `reason` is `Error` (or for a size limit / source end, the
    /// human-readable cause).
    pub message: Option<String>,
}

pub(crate) enum Msg {
    Data(Vec<u8>),
    Stop {
        reason: StopReason,
        message: Option<String>,
        reply: Option<Sender<Result<LoggerSummary, String>>>,
    },
}

/// Counters the writer updates for the status.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    pub bytes: AtomicU64,
    pub samples: AtomicU64,
    /// The writer has finished (on its own or after `Stop`).
    pub finished: AtomicBool,
}

/// The processing thread's side of a recording.
pub(crate) struct Logger {
    pub path: String,
    pub config: DeviceConfig,
    /// Waiting for the stream segment with `config` before recording.
    pub armed: bool,
    /// Bytes to drop before recording (to start on a whole sample).
    pub skip: usize,
    /// A stop has been sent; waiting for the writer's result.
    pub stopping: bool,
    cur: Option<Vec<u8>>,
    free: Receiver<Vec<u8>>,
    msgs: Sender<Msg>,
    pub done: Receiver<Result<LoggerSummary, String>>,
    pub shared: Arc<Shared>,
    pub handle: Option<JoinHandle<()>>,
}

impl Logger {
    /// Create the file and start the writer thread. Allocates the buffer
    /// pool once, here.
    pub fn start(
        path: PathBuf,
        meta: &CaptureMeta,
        max_bytes: Option<u64>,
    ) -> Result<Logger, String> {
        let rate = f64::from(meta.config.rate.hz());
        let options = WriteOptions {
            chunk_samples: ((rate * CHUNK_SECONDS) as usize).clamp(4096, 1 << 20),
            ..WriteOptions::default()
        };
        let writer = ChunkWriter::create_with(&path, meta, options)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        let (free_tx, free_rx) = bounded(POOL_BUFFERS);
        for _ in 0..POOL_BUFFERS {
            let _ = free_tx.send(Vec::with_capacity(BUFFER_BYTES));
        }
        let (msg_tx, msg_rx) = bounded(POOL_BUFFERS + 4);
        let (done_tx, done_rx) = bounded(1);
        let shared = Arc::new(Shared::default());
        let path_s = path.display().to_string();
        let w = Writer {
            writer: Some(writer),
            channels: meta.channel_count(),
            rate,
            carry: None,
            max_bytes,
            path: path_s.clone(),
            shared: shared.clone(),
        };
        let handle = std::thread::Builder::new()
            .name("ripple-logger".into())
            .spawn(move || w.run(&msg_rx, &free_tx, &done_tx))
            .map_err(|e| format!("cannot start the logger thread: {e}"))?;
        Ok(Logger {
            path: path_s,
            config: meta.config,
            armed: true,
            skip: 0,
            stopping: false,
            cur: None,
            free: free_rx,
            msgs: msg_tx,
            done: done_rx,
            shared,
            handle: Some(handle),
        })
    }

    /// Copy a block from the stream. Returns an error message if the
    /// recording must stop (the writer fell behind or died). No allocation,
    /// no blocking.
    pub fn push(&mut self, mut data: &[u8]) -> Result<(), &'static str> {
        if self.armed || self.stopping || self.shared.finished.load(Ordering::Relaxed) {
            return Ok(());
        }
        if self.skip > 0 {
            let k = self.skip.min(data.len());
            self.skip -= k;
            data = &data[k..];
        }
        while !data.is_empty() {
            if self.cur.is_none() {
                match self.free.try_recv() {
                    Ok(b) => self.cur = Some(b),
                    Err(TryRecvError::Empty) => {
                        return Err("the disk cannot keep up: logging stopped");
                    }
                    Err(TryRecvError::Disconnected) => return Err("the logger thread stopped"),
                }
            }
            let Some(buf) = self.cur.as_mut() else {
                return Ok(());
            };
            let take = (buf.capacity() - buf.len()).min(data.len());
            buf.extend_from_slice(&data[..take]);
            data = &data[take..];
            if buf.len() == buf.capacity() {
                self.send_current()?;
            }
        }
        Ok(())
    }

    fn send_current(&mut self) -> Result<(), &'static str> {
        if let Some(b) = self.cur.take() {
            if b.is_empty() {
                self.cur = Some(b);
                return Ok(());
            }
            match self.msgs.try_send(Msg::Data(b)) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => return Err("the logger queue is full"),
                Err(TrySendError::Disconnected(_)) => return Err("the logger thread stopped"),
            }
        }
        Ok(())
    }

    /// Flush what is buffered and ask the writer to finish the file. The
    /// result arrives on `done` (and on `reply`, if given).
    pub fn stop(
        &mut self,
        reason: StopReason,
        message: Option<String>,
        reply: Option<Sender<Result<LoggerSummary, String>>>,
    ) {
        if self.stopping {
            if let Some(r) = reply {
                let _ = r.send(Err("the logger is already stopping".into()));
            }
            return;
        }
        if !self.armed {
            let _ = self.send_current();
        }
        self.stopping = true;
        let msg = Msg::Stop {
            reason,
            message,
            reply,
        };
        if let Err(e) = self.msgs.try_send(msg) {
            // The writer is gone (it finished on its own) or the queue is
            // somehow full: answer directly.
            if let Msg::Stop { reply: Some(r), .. } = e.into_inner() {
                let _ = r.send(Err("the logger had already stopped".into()));
            }
        }
    }

    /// Wait for the writer thread (shutdown only).
    pub fn join(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// The writer thread.
struct Writer {
    writer: Option<ChunkWriter>,
    channels: usize,
    rate: f64,
    /// Half a two-channel sample left over from the previous buffer.
    carry: Option<u8>,
    max_bytes: Option<u64>,
    path: String,
    shared: Arc<Shared>,
}

impl Writer {
    fn run(
        mut self,
        msgs: &Receiver<Msg>,
        free: &Sender<Vec<u8>>,
        done: &Sender<Result<LoggerSummary, String>>,
    ) {
        let mut outcome: Option<(StopReason, Option<String>)> = None;
        let mut reply = None;
        while outcome.is_none() {
            match msgs.recv() {
                Ok(Msg::Data(mut buf)) => {
                    if let Err(e) = self.write(&buf) {
                        outcome = Some((StopReason::Error, Some(format!("logger: {e}"))));
                    } else if let Some(max) = self.max_bytes {
                        if self.shared.bytes.load(Ordering::Relaxed) >= max {
                            outcome = Some((
                                StopReason::SizeLimit,
                                Some("size limit reached".to_string()),
                            ));
                        }
                    }
                    buf.clear();
                    let _ = free.try_send(buf);
                }
                Ok(Msg::Stop {
                    reason,
                    message,
                    reply: r,
                }) => {
                    outcome = Some((reason, message));
                    reply = r;
                }
                Err(_) => outcome = Some((StopReason::Requested, None)),
            }
        }
        let (reason, message) = outcome.unwrap_or((StopReason::Requested, None));
        self.shared.finished.store(true, Ordering::Relaxed);
        let result = self.finish(reason, message);
        if let Some(r) = reply {
            let _ = r.send(result.clone());
        }
        let _ = done.send(result);
    }

    fn write(&mut self, mut data: &[u8]) -> ripple_file::Result<()> {
        let Some(w) = self.writer.as_mut() else {
            return Ok(());
        };
        if self.channels == 2 {
            if let Some(c) = self.carry.take() {
                match data.split_first() {
                    Some((&b, rest)) => {
                        w.append_interleaved(&[c, b])?;
                        data = rest;
                    }
                    None => {
                        self.carry = Some(c);
                        return Ok(());
                    }
                }
            }
            if data.len() % 2 == 1 {
                self.carry = data.last().copied();
                data = &data[..data.len() - 1];
            }
        }
        w.append_interleaved(data)?;
        self.shared
            .bytes
            .store(w.bytes_written(), Ordering::Relaxed);
        self.shared.samples.store(w.samples(), Ordering::Relaxed);
        Ok(())
    }

    fn finish(
        &mut self,
        reason: StopReason,
        message: Option<String>,
    ) -> Result<LoggerSummary, String> {
        let Some(w) = self.writer.take() else {
            return Err("logger already finished".into());
        };
        let samples = w.samples();
        let summary = |bytes: u64, samples: u64, reason, message| LoggerSummary {
            path: self.path.clone(),
            samples,
            bytes,
            seconds: samples as f64 / self.rate.max(1.0),
            reason,
            message,
        };
        if reason == StopReason::Error {
            // Don't write more to a failing disk: the chunks already written
            // stay readable without the index.
            let bytes = w.bytes_written();
            drop(w);
            return Ok(summary(bytes, samples, reason, message));
        }
        match w.finish() {
            Ok(meta) => {
                let bytes = std::fs::metadata(&self.path).map_or(0, |m| m.len());
                self.shared.bytes.store(bytes, Ordering::Relaxed);
                self.shared
                    .samples
                    .store(meta.samples_per_channel, Ordering::Relaxed);
                Ok(summary(bytes, meta.samples_per_channel, reason, message))
            }
            Err(e) => Ok(summary(
                self.shared.bytes.load(Ordering::Relaxed),
                samples,
                StopReason::Error,
                Some(format!("logger: {e}")),
            )),
        }
    }
}
