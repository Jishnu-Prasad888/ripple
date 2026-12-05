//! Byte layout of a `.ripple` file. The normative description is
//! `docs/FILE_FORMAT.md`; keep the two in step.

use crate::error::{FileError, Result};

/// First 8 bytes of every `.ripple` file: `\x89RIPPLE\n`.
pub const MAGIC: [u8; 8] = [0x89, b'R', b'I', b'P', b'P', b'L', b'E', b'\n'];
/// Format version this build writes.
pub const FORMAT_VERSION: u16 = 1;
/// Oldest reader version that can read what this build writes.
pub const MIN_READER_VERSION: u16 = 1;

pub const HEADER_LEN: usize = 16;
pub const RECORD_HEADER_LEN: usize = 8;
pub const DATA_HEADER_LEN: usize = 16;
pub const TAIL_LEN: usize = RECORD_HEADER_LEN + 8;

pub const TAG_META: [u8; 4] = *b"META";
pub const TAG_DATA: [u8; 4] = *b"DATA";
pub const TAG_INDEX: [u8; 4] = *b"INDX";
pub const TAG_TAIL: [u8; 4] = *b"TAIL";

/// DATA codec 1: one zstd frame (with content checksum) of the planar
/// samples, CH1 block then CH2 block.
pub const CODEC_ZSTD_PLANAR: u8 = 1;

/// Largest metadata block a reader accepts (sanity limit against garbage).
pub const MAX_META_LEN: u32 = 16 << 20;
/// Largest samples-per-channel in one DATA record a reader accepts.
pub const MAX_CHUNK_SAMPLES: u32 = 64 << 20;

pub fn encode_header() -> [u8; HEADER_LEN] {
    let mut h = [0u8; HEADER_LEN];
    h[..8].copy_from_slice(&MAGIC);
    h[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    h[10..12].copy_from_slice(&MIN_READER_VERSION.to_le_bytes());
    h
}

/// Check the file header; returns the writer's format version.
pub fn decode_header(h: &[u8; HEADER_LEN]) -> Result<u16> {
    if h[..8] != MAGIC {
        return Err(FileError::NotRipple);
    }
    let version = u16::from_le_bytes([h[8], h[9]]);
    let min_reader = u16::from_le_bytes([h[10], h[11]]);
    if version == 0 || min_reader > FORMAT_VERSION {
        return Err(FileError::UnsupportedVersion {
            found: version,
            supported: FORMAT_VERSION,
        });
    }
    Ok(version)
}

pub fn record_header(tag: [u8; 4], len: u32) -> [u8; RECORD_HEADER_LEN] {
    let mut h = [0u8; RECORD_HEADER_LEN];
    h[..4].copy_from_slice(&tag);
    h[4..].copy_from_slice(&len.to_le_bytes());
    h
}

/// Sub-header at the start of a DATA payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataHeader {
    /// Index (per channel) of the first sample in this chunk.
    pub first_sample: u64,
    pub samples: u32,
    pub channels: u8,
    pub codec: u8,
}

impl DataHeader {
    pub fn encode(&self) -> [u8; DATA_HEADER_LEN] {
        let mut h = [0u8; DATA_HEADER_LEN];
        h[..8].copy_from_slice(&self.first_sample.to_le_bytes());
        h[8..12].copy_from_slice(&self.samples.to_le_bytes());
        h[12] = self.channels;
        h[13] = self.codec;
        h
    }

    pub fn decode(h: &[u8; DATA_HEADER_LEN]) -> DataHeader {
        DataHeader {
            first_sample: u64::from_le_bytes([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]]),
            samples: u32::from_le_bytes([h[8], h[9], h[10], h[11]]),
            channels: h[12],
            codec: h[13],
        }
    }
}

/// One entry of the optional INDX record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexEntry {
    /// Byte offset of the DATA record header.
    pub offset: u64,
    pub first_sample: u64,
    pub samples: u32,
}

/// The optional INDX record written when a file is finished.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Index {
    /// Byte offset of the authoritative (last) META record header.
    pub meta_offset: u64,
    pub total_samples: u64,
    pub chunks: Vec<IndexEntry>,
}

const INDEX_FIXED: usize = 20;
const INDEX_ENTRY: usize = 20;

impl Index {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(INDEX_FIXED + INDEX_ENTRY * self.chunks.len());
        out.extend_from_slice(&self.meta_offset.to_le_bytes());
        out.extend_from_slice(&self.total_samples.to_le_bytes());
        out.extend_from_slice(&(self.chunks.len() as u32).to_le_bytes());
        for c in &self.chunks {
            out.extend_from_slice(&c.offset.to_le_bytes());
            out.extend_from_slice(&c.first_sample.to_le_bytes());
            out.extend_from_slice(&c.samples.to_le_bytes());
        }
        out
    }

    pub fn decode(p: &[u8]) -> Option<Index> {
        let u64_at = |i: usize| -> Option<u64> {
            Some(u64::from_le_bytes(p.get(i..i + 8)?.try_into().ok()?))
        };
        let u32_at = |i: usize| -> Option<u32> {
            Some(u32::from_le_bytes(p.get(i..i + 4)?.try_into().ok()?))
        };
        let count = u32_at(16)? as usize;
        if p.len() != INDEX_FIXED + INDEX_ENTRY * count {
            return None;
        }
        let chunks = (0..count)
            .map(|k| {
                let b = INDEX_FIXED + k * INDEX_ENTRY;
                Some(IndexEntry {
                    offset: u64_at(b)?,
                    first_sample: u64_at(b + 8)?,
                    samples: u32_at(b + 16)?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Index {
            meta_offset: u64_at(0)?,
            total_samples: u64_at(8)?,
            chunks,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn header_roundtrip_and_versions() {
        let h = encode_header();
        assert_eq!(decode_header(&h).unwrap(), FORMAT_VERSION);
        let mut newer = h;
        newer[8..10].copy_from_slice(&7u16.to_le_bytes());
        assert_eq!(decode_header(&newer).unwrap(), 7, "newer but readable");
        newer[10..12].copy_from_slice(&7u16.to_le_bytes());
        assert!(matches!(
            decode_header(&newer),
            Err(FileError::UnsupportedVersion { found: 7, .. })
        ));
        let mut bad = h;
        bad[1] = b'X';
        assert!(matches!(decode_header(&bad), Err(FileError::NotRipple)));
    }

    #[test]
    fn index_roundtrip() {
        let idx = Index {
            meta_offset: 16,
            total_samples: 3000,
            chunks: vec![
                IndexEntry {
                    offset: 100,
                    first_sample: 0,
                    samples: 2000,
                },
                IndexEntry {
                    offset: 900,
                    first_sample: 2000,
                    samples: 1000,
                },
            ],
        };
        assert_eq!(Index::decode(&idx.encode()), Some(idx.clone()));
        assert_eq!(Index::decode(&idx.encode()[..30]), None);
    }
}
