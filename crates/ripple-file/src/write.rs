//! Writing `.ripple` files: whole captures (`save`) and chunk-by-chunk
//! streaming for long recordings (`ChunkWriter`).

use crate::error::{FileError, Result};
use crate::format::{
    CODEC_ZSTD_PLANAR, DataHeader, Index, IndexEntry, MAX_CHUNK_SAMPLES, TAG_DATA, TAG_INDEX,
    TAG_META, TAG_TAIL, encode_header, record_header,
};
use crate::meta::{Capture, CaptureMeta};
use crate::thumbnail::{Thumbnail, ThumbnailBuilder};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Default samples per channel per DATA record (see `docs/decisions/file-sim.md`).
pub const DEFAULT_CHUNK_SAMPLES: usize = 1 << 20;
/// Default zstd level (see `docs/decisions/file-sim.md`).
pub const DEFAULT_LEVEL: i32 = 3;

/// Tuning for writers. The defaults suit both one-shot saves and logging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteOptions {
    /// Samples per channel buffered before a DATA record is written.
    pub chunk_samples: usize,
    /// zstd compression level (1–19; 0 means zstd's default).
    pub level: i32,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions {
            chunk_samples: DEFAULT_CHUNK_SAMPLES,
            level: DEFAULT_LEVEL,
        }
    }
}

/// Save a whole capture with default options.
pub fn save(path: impl AsRef<Path>, capture: &Capture) -> Result<()> {
    save_with(path, capture, WriteOptions::default())
}

/// Save a whole capture.
pub fn save_with(path: impl AsRef<Path>, capture: &Capture, options: WriteOptions) -> Result<()> {
    let mut meta = capture.meta.clone();
    meta.samples_per_channel = capture.samples_per_channel() as u64;
    let mut w = ChunkWriter::create_with(path, &meta, options)?;
    let refs: Vec<&[u8]> = capture.channels.iter().map(Vec::as_slice).collect();
    w.append_channels(&refs)?;
    w.finish()?;
    Ok(())
}

/// Streams samples into a `.ripple` file in self-delimiting chunks.
///
/// Every complete chunk is readable even if the process dies before
/// `finish` (the file then lacks its index and corrected metadata, which
/// readers reconstruct by scanning). Dropping the writer without `finish`
/// leaves exactly that state; buffered samples not yet in a chunk are lost.
pub struct ChunkWriter<W: Write = BufWriter<File>> {
    out: W,
    pos: u64,
    meta: CaptureMeta,
    meta_json: Vec<u8>,
    meta_offset: u64,
    channels: usize,
    chunk_samples: usize,
    /// Planar staging: channel k lives at `stage[k*chunk_samples..]`.
    stage: Vec<u8>,
    staged: usize,
    written: u64,
    compressor: zstd::bulk::Compressor<'static>,
    packed: Vec<u8>,
    index: Vec<IndexEntry>,
    thumbs: Vec<ThumbnailBuilder>,
}

impl ChunkWriter<BufWriter<File>> {
    /// Create (truncate) `path` and write the header and `meta`.
    pub fn create(path: impl AsRef<Path>, meta: &CaptureMeta) -> Result<Self> {
        Self::create_with(path, meta, WriteOptions::default())
    }

    pub fn create_with(
        path: impl AsRef<Path>,
        meta: &CaptureMeta,
        options: WriteOptions,
    ) -> Result<Self> {
        let file = File::create(path)?;
        ChunkWriter::new(BufWriter::with_capacity(1 << 16, file), meta, options)
    }
}

impl<W: Write> ChunkWriter<W> {
    /// Start a capture on any writer (positioned at its start).
    pub fn new(mut out: W, meta: &CaptureMeta, options: WriteOptions) -> Result<Self> {
        meta.validate()?;
        if options.chunk_samples == 0 || options.chunk_samples > MAX_CHUNK_SAMPLES as usize {
            return Err(FileError::Invalid(format!(
                "chunk_samples must be 1..={MAX_CHUNK_SAMPLES}"
            )));
        }
        let mut compressor = zstd::bulk::Compressor::new(options.level)?;
        compressor.set_parameter(zstd::zstd_safe::CParameter::ChecksumFlag(true))?;
        let channels = meta.channel_count();
        let header = encode_header();
        out.write_all(&header)?;
        let mut w = ChunkWriter {
            out,
            pos: header.len() as u64,
            meta: meta.clone(),
            meta_json: Vec::new(),
            meta_offset: 0,
            channels,
            chunk_samples: options.chunk_samples,
            stage: vec![0; options.chunk_samples * channels],
            staged: 0,
            written: 0,
            compressor,
            packed: Vec::new(),
            index: Vec::new(),
            thumbs: vec![ThumbnailBuilder::new(); channels],
        };
        w.meta.format_version = crate::format::FORMAT_VERSION;
        w.meta_json = serde_json::to_vec(&w.meta)?;
        w.meta_offset = w.pos;
        let json = std::mem::take(&mut w.meta_json);
        w.write_record(TAG_META, &[&json])?;
        w.meta_json = json;
        w.out.flush()?;
        Ok(w)
    }

    /// Metadata to be written by `finish` (edit the note, tags, trigger...).
    pub fn meta_mut(&mut self) -> &mut CaptureMeta {
        &mut self.meta
    }

    /// Previews of the samples written in chunks so far, one per channel.
    pub fn thumbnails(&self) -> Vec<Thumbnail> {
        self.thumbs.iter().map(ThumbnailBuilder::finish).collect()
    }

    /// Bytes written to the output so far.
    pub fn bytes_written(&self) -> u64 {
        self.pos
    }

    /// Samples per channel accepted so far (written or buffered).
    pub fn samples(&self) -> u64 {
        self.written + self.staged as u64
    }

    /// Append device-order bytes (interleaved CH1, CH2 when two channels are
    /// stored). Must be a whole number of samples.
    pub fn append_interleaved(&mut self, data: &[u8]) -> Result<()> {
        let c = self.channels;
        if data.len() % c != 0 {
            return Err(FileError::Invalid(format!(
                "{} bytes is not a whole number of {c}-channel samples",
                data.len()
            )));
        }
        let mut frames = data.chunks_exact(c);
        loop {
            let room = self.chunk_samples - self.staged;
            let take = room.min(frames.len());
            if take == 0 {
                break;
            }
            for (i, frame) in frames.by_ref().take(take).enumerate() {
                for (k, &b) in frame.iter().enumerate() {
                    self.stage[k * self.chunk_samples + self.staged + i] = b;
                }
            }
            self.staged += take;
            if self.staged == self.chunk_samples {
                self.emit_chunk()?;
            }
        }
        Ok(())
    }

    /// Append one equal-length block per stored channel.
    pub fn append_channels(&mut self, channels: &[&[u8]]) -> Result<()> {
        if channels.len() != self.channels {
            return Err(FileError::Invalid(format!(
                "{} channel blocks for a {}-channel capture",
                channels.len(),
                self.channels
            )));
        }
        let n = channels.first().map_or(0, |c| c.len());
        if channels.iter().any(|c| c.len() != n) {
            return Err(FileError::Invalid("channel block lengths differ".into()));
        }
        let mut done = 0;
        while done < n {
            let take = (self.chunk_samples - self.staged).min(n - done);
            for (k, src) in channels.iter().enumerate() {
                let dst = k * self.chunk_samples + self.staged;
                self.stage[dst..dst + take].copy_from_slice(&src[done..done + take]);
            }
            self.staged += take;
            done += take;
            if self.staged == self.chunk_samples {
                self.emit_chunk()?;
            }
        }
        Ok(())
    }

    /// Write any buffered samples as a (short) chunk and flush the writer,
    /// so everything appended so far survives a crash of this process.
    pub fn flush(&mut self) -> Result<()> {
        self.emit_chunk()?;
        self.out.flush()?;
        Ok(())
    }

    /// Write remaining samples, the final metadata (if it changed), the
    /// index and the tail. Returns the metadata as finally written. The
    /// metadata gets the channel thumbnails unless it already has some.
    pub fn finish(mut self) -> Result<CaptureMeta> {
        self.emit_chunk()?;
        self.meta.samples_per_channel = self.written;
        if self.meta.thumbnail.is_none() {
            self.meta.thumbnail = Some(self.thumbnails());
        }
        let json = serde_json::to_vec(&self.meta)?;
        if json != self.meta_json {
            self.meta_offset = self.pos;
            self.write_record(TAG_META, &[&json])?;
        }
        let index = Index {
            meta_offset: self.meta_offset,
            total_samples: self.written,
            chunks: std::mem::take(&mut self.index),
        };
        let index_offset = self.pos;
        self.write_record(TAG_INDEX, &[&index.encode()])?;
        self.write_record(TAG_TAIL, &[&index_offset.to_le_bytes()])?;
        self.out.flush()?;
        Ok(self.meta)
    }

    /// The underlying writer (e.g. to `sync_all` a file after `flush`).
    pub fn get_ref(&self) -> &W {
        &self.out
    }

    fn emit_chunk(&mut self) -> Result<()> {
        let n = self.staged;
        if n == 0 {
            return Ok(());
        }
        let c = self.channels;
        if n < self.chunk_samples {
            for k in 1..c {
                let from = k * self.chunk_samples;
                self.stage.copy_within(from..from + n, k * n);
            }
        }
        let raw = &self.stage[..n * c];
        for (k, t) in self.thumbs.iter_mut().enumerate() {
            t.push(&raw[k * n..(k + 1) * n]);
        }
        self.packed.clear();
        self.packed.reserve(zstd::compress_bound(raw.len()));
        self.compressor.compress_to_buffer(raw, &mut self.packed)?;
        let header = DataHeader {
            first_sample: self.written,
            samples: n as u32,
            channels: c as u8,
            codec: CODEC_ZSTD_PLANAR,
        };
        let offset = self.pos;
        let packed = std::mem::take(&mut self.packed);
        let res = self.write_record(TAG_DATA, &[&header.encode(), &packed]);
        self.packed = packed;
        res?;
        self.index.push(IndexEntry {
            offset,
            first_sample: self.written,
            samples: n as u32,
        });
        self.written += n as u64;
        self.staged = 0;
        // Push the chunk to the OS so a crash of this process keeps it.
        self.out.flush()?;
        Ok(())
    }

    fn write_record(&mut self, tag: [u8; 4], parts: &[&[u8]]) -> Result<()> {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let len32 = u32::try_from(len)
            .map_err(|_| FileError::Invalid(format!("record of {len} bytes is too large")))?;
        self.out.write_all(&record_header(tag, len32))?;
        for p in parts {
            self.out.write_all(p)?;
        }
        self.pos += (crate::format::RECORD_HEADER_LEN + len) as u64;
        Ok(())
    }
}
