//! Reading `.ripple` files: whole captures (`load`), metadata only
//! (`read_meta`) and chunk-by-chunk streaming (`ChunkReader`).

use crate::error::{FileError, Result};
use crate::format::{
    CODEC_ZSTD_PLANAR, DATA_HEADER_LEN, DataHeader, HEADER_LEN, Index, MAX_CHUNK_SAMPLES,
    MAX_META_LEN, RECORD_HEADER_LEN, TAG_DATA, TAG_INDEX, TAG_META, TAG_TAIL, TAIL_LEN,
    decode_header,
};
use crate::meta::{Capture, CaptureMeta};
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;

/// Load a whole capture. A file cut short (e.g. its writer crashed) loads
/// up to its last complete chunk.
pub fn load(path: impl AsRef<Path>) -> Result<Capture> {
    let mut r = ChunkReader::open(path)?;
    let c = r.meta().channel_count();
    let hint = usize::try_from(r.meta().samples_per_channel).unwrap_or(0);
    let mut channels: Vec<Vec<u8>> = (0..c).map(|_| Vec::with_capacity(hint)).collect();
    let mut chunk = Chunk::default();
    while r.next_chunk_into(&mut chunk)? {
        for (dst, k) in channels.iter_mut().zip(0..) {
            dst.extend_from_slice(chunk.channel(k));
        }
    }
    let meta = r.meta().clone();
    // The metadata exactly as stored (a file written before thumbnails
    // existed loads without one).
    Capture::checked(meta, channels)
}

/// Read only the metadata, with `samples_per_channel` correct. Fast for
/// finished files (header, tail, index, metadata: a few small reads); a
/// file without an index is scanned record by record without decompressing.
pub fn read_meta(path: impl AsRef<Path>) -> Result<CaptureMeta> {
    let mut r = ChunkReader::open(path)?;
    if r.indexed {
        return Ok(r.meta);
    }
    r.scan_headers()?;
    Ok(r.meta)
}

/// One decoded DATA record. Reuse it with `ChunkReader::next_chunk_into`
/// to avoid allocating per chunk.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chunk {
    /// Index (per channel) of the first sample.
    pub first_sample: u64,
    /// Samples per channel.
    pub samples: usize,
    pub channels: usize,
    /// Planar samples: channel k is `data[k*samples..(k+1)*samples]`.
    pub data: Vec<u8>,
}

impl Chunk {
    pub fn channel(&self, k: usize) -> &[u8] {
        self.data
            .get(k * self.samples..(k + 1) * self.samples)
            .unwrap_or(&[])
    }

    /// Samples in device order (interleaved for two channels).
    pub fn interleave_into(&self, out: &mut Vec<u8>) {
        out.clear();
        out.resize(self.samples * self.channels, 0);
        for k in 0..self.channels {
            for (dst, &src) in out
                .iter_mut()
                .skip(k)
                .step_by(self.channels.max(1))
                .zip(self.channel(k))
            {
                *dst = src;
            }
        }
    }
}

/// Streams the chunks of a `.ripple` file in order.
pub struct ChunkReader<R: Read + Seek = BufReader<File>> {
    src: R,
    len: u64,
    pos: u64,
    data_start: u64,
    meta: CaptureMeta,
    version: u16,
    indexed: bool,
    next_sample: u64,
    truncated: bool,
    decompressor: zstd::bulk::Decompressor<'static>,
    payload: Vec<u8>,
}

impl ChunkReader<BufReader<File>> {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let file = File::open(path)?;
        ChunkReader::new(BufReader::with_capacity(1 << 16, file))
    }
}

enum Record {
    Header { tag: [u8; 4], len: u32 },
    End,
}

impl<R: Read + Seek> ChunkReader<R> {
    /// Read the header and metadata. If the file has a valid tail and index,
    /// the authoritative metadata it points to is used.
    pub fn new(mut src: R) -> Result<Self> {
        let len = src.seek(SeekFrom::End(0))?;
        src.seek(SeekFrom::Start(0))?;
        let mut h = [0u8; HEADER_LEN];
        match src.read_exact(&mut h) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Err(FileError::NotRipple),
            Err(e) => return Err(e.into()),
        }
        let version = decode_header(&h)?;
        let mut r = ChunkReader {
            src,
            len,
            pos: HEADER_LEN as u64,
            data_start: 0,
            meta: placeholder_meta(),
            version,
            indexed: false,
            next_sample: 0,
            truncated: false,
            decompressor: zstd::bulk::Decompressor::new()?,
            payload: Vec::new(),
        };
        // The first record must be META.
        match r.read_record_header()? {
            Record::Header { tag, len } if tag == TAG_META => {
                let at = r.pos - RECORD_HEADER_LEN as u64;
                if len > MAX_META_LEN || !r.read_payload(len)? {
                    return Err(FileError::NoMeta);
                }
                r.meta = parse_meta(&r.payload, at)?;
            }
            Record::Header { .. } => {
                return Err(FileError::Corrupt {
                    offset: HEADER_LEN as u64,
                    reason: "first record is not META".into(),
                });
            }
            Record::End => return Err(FileError::NoMeta),
        }
        r.data_start = r.pos;
        if let Some(index) = r.try_index() {
            if index.meta_offset != HEADER_LEN as u64 {
                if let Some(meta) = r.meta_at(index.meta_offset) {
                    r.meta = meta;
                }
            }
            r.meta.samples_per_channel = index.total_samples;
            r.indexed = true;
        }
        r.src.seek(SeekFrom::Start(r.data_start))?;
        r.pos = r.data_start;
        Ok(r)
    }

    /// Metadata. Without an index it is the first metadata block until a
    /// later one is read; `samples_per_channel` is only final once the
    /// stream has ended (or if `is_indexed`).
    pub fn meta(&self) -> &CaptureMeta {
        &self.meta
    }

    /// Format version of the writer.
    pub fn format_version(&self) -> u16 {
        self.version
    }

    /// True if the file was finished cleanly (has a valid tail and index).
    pub fn is_indexed(&self) -> bool {
        self.indexed
    }

    /// True if reading stopped at an incomplete final record.
    pub fn was_truncated(&self) -> bool {
        self.truncated
    }

    /// Decode the next chunk into `chunk`. Returns `false` at the end of the
    /// data (including a truncated or damaged final record).
    pub fn next_chunk_into(&mut self, chunk: &mut Chunk) -> Result<bool> {
        loop {
            let at = self.pos;
            let (tag, len) = match self.read_record_header()? {
                Record::Header { tag, len } => (tag, len),
                Record::End => return self.finish_stream(),
            };
            match tag {
                TAG_DATA => {
                    if !self.read_payload(len)? {
                        return self.finish_stream();
                    }
                    match self.decode_data(at, chunk) {
                        Ok(()) => return Ok(true),
                        // Damage in the very last record is what a crash
                        // mid-write can leave behind: treat it as the end.
                        Err(_) if self.pos == self.len => {
                            self.truncated = true;
                            return self.finish_stream();
                        }
                        Err(e) => return Err(e),
                    }
                }
                TAG_META => {
                    if len > MAX_META_LEN || !self.read_payload(len)? {
                        return self.finish_stream();
                    }
                    match parse_meta(&self.payload, at) {
                        Ok(m) => {
                            let samples = self.meta.samples_per_channel;
                            self.meta = m;
                            if self.indexed {
                                self.meta.samples_per_channel = samples;
                            }
                        }
                        Err(_) if self.pos == self.len => {
                            self.truncated = true;
                            return self.finish_stream();
                        }
                        Err(e) => return Err(e),
                    }
                }
                TAG_INDEX | TAG_TAIL => {
                    if !self.skip_payload(len)? {
                        return self.finish_stream();
                    }
                }
                // Unknown records from newer versions are skipped.
                _ => {
                    if !self.skip_payload(len)? {
                        return self.finish_stream();
                    }
                }
            }
        }
    }

    /// Convenience wrapper allocating a new `Chunk`.
    pub fn next_chunk(&mut self) -> Result<Option<Chunk>> {
        let mut c = Chunk::default();
        Ok(self.next_chunk_into(&mut c)?.then_some(c))
    }

    /// Go back to the first chunk.
    pub fn rewind(&mut self) -> Result<()> {
        self.src.seek(SeekFrom::Start(self.data_start))?;
        self.pos = self.data_start;
        self.next_sample = 0;
        self.truncated = false;
        Ok(())
    }

    fn finish_stream(&mut self) -> Result<bool> {
        if !self.indexed {
            self.meta.samples_per_channel = self.next_sample;
        }
        Ok(false)
    }

    fn decode_data(&mut self, at: u64, chunk: &mut Chunk) -> Result<()> {
        let corrupt = |reason: &str| FileError::Corrupt {
            offset: at,
            reason: reason.into(),
        };
        let hb: [u8; DATA_HEADER_LEN] = self
            .payload
            .get(..DATA_HEADER_LEN)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| corrupt("DATA record too short"))?;
        let h = DataHeader::decode(&hb);
        if h.codec != CODEC_ZSTD_PLANAR {
            return Err(corrupt(&format!("unknown DATA codec {}", h.codec)));
        }
        if usize::from(h.channels) != self.meta.channel_count() {
            return Err(corrupt("DATA channel count differs from metadata"));
        }
        if h.samples > MAX_CHUNK_SAMPLES {
            return Err(corrupt("DATA chunk too large"));
        }
        if h.first_sample != self.next_sample {
            return Err(corrupt(
                "DATA chunk is not contiguous with the previous one",
            ));
        }
        let raw_len = h.samples as usize * usize::from(h.channels);
        chunk.data.clear();
        chunk.data.reserve(raw_len);
        let n = self
            .decompressor
            .decompress_to_buffer(&self.payload[DATA_HEADER_LEN..], &mut chunk.data)
            .map_err(|e| corrupt(&format!("zstd: {e}")))?;
        if n != raw_len {
            return Err(corrupt("DATA decompressed to the wrong size"));
        }
        chunk.first_sample = h.first_sample;
        chunk.samples = h.samples as usize;
        chunk.channels = usize::from(h.channels);
        self.next_sample += u64::from(h.samples);
        Ok(())
    }

    /// Walk the record headers from the data start, reading only META
    /// payloads and DATA sub-headers, to find the last metadata and the
    /// sample count of a file without an index.
    fn scan_headers(&mut self) -> Result<()> {
        self.rewind()?;
        loop {
            let at = self.pos;
            let (tag, len) = match self.read_record_header()? {
                Record::Header { tag, len } => (tag, len),
                Record::End => break,
            };
            if self.pos + u64::from(len) > self.len {
                self.truncated = true;
                break;
            }
            match tag {
                TAG_DATA if len as usize >= DATA_HEADER_LEN => {
                    let mut hb = [0u8; DATA_HEADER_LEN];
                    self.src.read_exact(&mut hb)?;
                    let h = DataHeader::decode(&hb);
                    let is_last = self.pos + u64::from(len) == self.len;
                    // A damaged final chunk is not counted (`load` drops it).
                    let ok = !is_last || self.last_chunk_decodes(len, &hb)?;
                    if ok {
                        self.next_sample = h.first_sample + u64::from(h.samples);
                    }
                    self.pos += u64::from(len);
                    self.src.seek(SeekFrom::Start(self.pos))?;
                }
                TAG_META if len <= MAX_META_LEN => {
                    if self.read_payload(len)? {
                        if let Ok(m) = parse_meta(&self.payload, at) {
                            self.meta = m;
                        }
                    }
                }
                _ => {
                    if !self.skip_payload(len)? {
                        break;
                    }
                }
            }
        }
        self.meta.samples_per_channel = self.next_sample;
        self.rewind()
    }

    fn last_chunk_decodes(&mut self, len: u32, hb: &[u8; DATA_HEADER_LEN]) -> Result<bool> {
        let rest = len as usize - DATA_HEADER_LEN;
        self.payload.clear();
        self.payload.extend_from_slice(hb);
        self.payload.resize(len as usize, 0);
        if self
            .src
            .read_exact(&mut self.payload[DATA_HEADER_LEN..DATA_HEADER_LEN + rest])
            .is_err()
        {
            return Ok(false);
        }
        let mut scratch = Chunk::default();
        let saved = self.next_sample;
        self.next_sample = DataHeader::decode(hb).first_sample;
        let ok = self.decode_data(0, &mut scratch).is_ok();
        self.next_sample = saved;
        Ok(ok)
    }

    fn read_record_header(&mut self) -> Result<Record> {
        let mut h = [0u8; RECORD_HEADER_LEN];
        match read_full(&mut self.src, &mut h)? {
            n if n == RECORD_HEADER_LEN => {}
            0 => return Ok(Record::End),
            _ => {
                self.truncated = true;
                return Ok(Record::End);
            }
        }
        self.pos += RECORD_HEADER_LEN as u64;
        let tag = [h[0], h[1], h[2], h[3]];
        let len = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
        Ok(Record::Header { tag, len })
    }

    /// Read a payload into `self.payload`; `false` if the file ends first.
    fn read_payload(&mut self, len: u32) -> Result<bool> {
        if self.pos + u64::from(len) > self.len {
            self.truncated = true;
            return Ok(false);
        }
        self.payload.clear();
        self.payload.resize(len as usize, 0);
        self.src.read_exact(&mut self.payload)?;
        self.pos += u64::from(len);
        Ok(true)
    }

    fn skip_payload(&mut self, len: u32) -> Result<bool> {
        if self.pos + u64::from(len) > self.len {
            self.truncated = true;
            return Ok(false);
        }
        self.pos += u64::from(len);
        self.src.seek(SeekFrom::Start(self.pos))?;
        Ok(true)
    }

    /// The index, if the file ends with a valid tail pointing at one.
    fn try_index(&mut self) -> Option<Index> {
        if self.len < (HEADER_LEN + TAIL_LEN) as u64 {
            return None;
        }
        let mut tail = [0u8; TAIL_LEN];
        self.src
            .seek(SeekFrom::Start(self.len - TAIL_LEN as u64))
            .ok()?;
        self.src.read_exact(&mut tail).ok()?;
        if tail[..4] != TAG_TAIL || u32::from_le_bytes(tail[4..8].try_into().ok()?) != 8 {
            return None;
        }
        let index_at = u64::from_le_bytes(tail[8..16].try_into().ok()?);
        if index_at < self.data_start || index_at >= self.len - TAIL_LEN as u64 {
            return None;
        }
        self.src.seek(SeekFrom::Start(index_at)).ok()?;
        let mut h = [0u8; RECORD_HEADER_LEN];
        self.src.read_exact(&mut h).ok()?;
        let len = u32::from_le_bytes(h[4..8].try_into().ok()?);
        if h[..4] != TAG_INDEX || index_at + (RECORD_HEADER_LEN as u64) + u64::from(len) > self.len
        {
            return None;
        }
        let mut p = vec![0u8; len as usize];
        self.src.read_exact(&mut p).ok()?;
        Index::decode(&p)
    }

    fn meta_at(&mut self, offset: u64) -> Option<CaptureMeta> {
        self.src.seek(SeekFrom::Start(offset)).ok()?;
        let mut h = [0u8; RECORD_HEADER_LEN];
        self.src.read_exact(&mut h).ok()?;
        let len = u32::from_le_bytes(h[4..8].try_into().ok()?);
        if h[..4] != TAG_META || len > MAX_META_LEN {
            return None;
        }
        let mut p = vec![0u8; len as usize];
        self.src.read_exact(&mut p).ok()?;
        parse_meta(&p, offset).ok()
    }
}

/// `read_exact` that reports how many bytes it got before EOF.
fn read_full(src: &mut impl Read, buf: &mut [u8]) -> Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match src.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(got)
}

fn parse_meta(json: &[u8], offset: u64) -> Result<CaptureMeta> {
    let meta: CaptureMeta = serde_json::from_slice(json)?;
    if meta.channel_count() == 0 {
        return Err(FileError::Corrupt {
            offset,
            reason: "no channels".into(),
        });
    }
    Ok(meta)
}

fn placeholder_meta() -> CaptureMeta {
    CaptureMeta::new(
        ripple_core::DeviceInfo {
            kind: ripple_core::DeviceKind::File,
            name: String::new(),
            serial: None,
            firmware: None,
        },
        ripple_core::DeviceConfig::default(),
        ripple_core::Calibration::default(),
    )
}
