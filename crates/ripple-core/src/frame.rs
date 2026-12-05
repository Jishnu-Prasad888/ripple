//! Binary display-frame format sent from the engine to the UI over the Tauri
//! IPC channel. Specified in `docs/IPC.md`; the TypeScript decoder in
//! `app/ui/src/ipc/frame.ts` must match it.
//!
//! All numbers little-endian. A frame is a 64-byte header followed by
//! `section_count` sections. Each section is an 8-byte header (`kind` u8,
//! `channel` u8, `flags` u16, `count` u32) followed by `count` f32 values.

pub const MAGIC: u32 = 0x464C_5052; // "RPLF" read as LE bytes: R P L F
pub const VERSION: u16 = 1;
pub const HEADER_LEN: usize = 64;
pub const SECTION_HEADER_LEN: usize = 8;

/// Frame-level flags (header `flags`).
pub mod flags {
    pub const PAUSED: u16 = 1 << 0;
    /// The frame is aligned on a trigger (not auto-triggered or free-running).
    pub const TRIGGERED: u16 = 1 << 1;
    pub const ROLL: u16 = 1 << 2;
    /// Source is a replayed file, not live hardware.
    pub const FILE: u16 = 1 << 3;
    /// The frame is the result of a completed Single acquisition.
    pub const SINGLE: u16 = 1 << 4;
}

/// Section kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SectionKind {
    /// `count = 2 * columns`: `min[columns]` then `max[columns]`, volts.
    /// Column `i` covers time `t_start + i * t_step`. NaN marks a column
    /// with no data (e.g. before the record starts).
    Trace = 1,
    /// Magnitude spectrum: `[f0_hz, df_hz, v0, v1, …]`, values in dBV
    /// (section flag bit 0 set) or volts RMS.
    Spectrum = 2,
    /// X/Y pairs in volts: `[x0, y0, x1, y1, …]`.
    Xy = 3,
    /// Actual sample points when fewer samples than columns are visible:
    /// `[t0, v0, t1, v1, …]` (seconds relative to trigger, volts).
    Samples = 4,
}

/// Section `channel` values.
pub mod channel {
    pub const CH1: u8 = 0;
    pub const CH2: u8 = 1;
    pub const MATH: u8 = 2;
    /// Reference waveforms are `REF_BASE + n`.
    pub const REF_BASE: u8 = 3;
}

/// Spectrum section flag: values are dB.
pub const SPECTRUM_DB: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameHeader {
    pub flags: u16,
    pub seq: u64,
    /// Seconds from the trigger point to the centre of column 0.
    pub t_start: f64,
    /// Seconds per column.
    pub t_step: f64,
    pub columns: u32,
    pub sample_rate: f64,
    /// Samples per channel in the full-resolution record behind this frame.
    pub record_len: u64,
}

/// Builds frames into a reusable buffer (no allocation once warmed up).
#[derive(Debug, Default)]
pub struct FrameWriter {
    buf: Vec<u8>,
    sections: u32,
}

impl FrameWriter {
    pub fn new() -> FrameWriter {
        FrameWriter::default()
    }

    pub fn begin(&mut self, h: &FrameHeader) {
        self.buf.clear();
        self.sections = 0;
        self.buf.extend_from_slice(&MAGIC.to_le_bytes());
        self.buf.extend_from_slice(&VERSION.to_le_bytes());
        self.buf.extend_from_slice(&h.flags.to_le_bytes());
        self.buf.extend_from_slice(&h.seq.to_le_bytes());
        self.buf.extend_from_slice(&h.t_start.to_le_bytes());
        self.buf.extend_from_slice(&h.t_step.to_le_bytes());
        self.buf.extend_from_slice(&h.columns.to_le_bytes());
        self.buf.extend_from_slice(&0u32.to_le_bytes()); // section count, patched in finish
        self.buf.extend_from_slice(&h.sample_rate.to_le_bytes());
        self.buf.extend_from_slice(&h.record_len.to_le_bytes());
        self.buf.extend_from_slice(&[0u8; 8]);
        debug_assert_eq!(self.buf.len(), HEADER_LEN);
    }

    /// Append a section whose values come from the given slices, in order.
    pub fn section(&mut self, kind: SectionKind, channel: u8, flags: u16, parts: &[&[f32]]) {
        let count: usize = parts.iter().map(|p| p.len()).sum();
        self.buf.push(kind as u8);
        self.buf.push(channel);
        self.buf.extend_from_slice(&flags.to_le_bytes());
        self.buf.extend_from_slice(&(count as u32).to_le_bytes());
        for part in parts {
            for v in *part {
                self.buf.extend_from_slice(&v.to_le_bytes());
            }
        }
        self.sections += 1;
    }

    /// Finish and return the encoded frame.
    pub fn finish(&mut self) -> &[u8] {
        if self.buf.len() >= HEADER_LEN {
            self.buf[36..40].copy_from_slice(&self.sections.to_le_bytes());
        }
        &self.buf
    }
}

/// A decoded section (for tests and tools).
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub kind: u8,
    pub channel: u8,
    pub flags: u16,
    pub values: Vec<f32>,
}

/// Decode a frame. Returns `None` if it is malformed.
pub fn decode(bytes: &[u8]) -> Option<(FrameHeader, Vec<Section>)> {
    let u16_at = |o: usize| Some(u16::from_le_bytes(bytes.get(o..o + 2)?.try_into().ok()?));
    let u32_at = |o: usize| Some(u32::from_le_bytes(bytes.get(o..o + 4)?.try_into().ok()?));
    let u64_at = |o: usize| Some(u64::from_le_bytes(bytes.get(o..o + 8)?.try_into().ok()?));
    let f64_at = |o: usize| Some(f64::from_le_bytes(bytes.get(o..o + 8)?.try_into().ok()?));
    if u32_at(0)? != MAGIC || u16_at(4)? != VERSION {
        return None;
    }
    let h = FrameHeader {
        flags: u16_at(6)?,
        seq: u64_at(8)?,
        t_start: f64_at(16)?,
        t_step: f64_at(24)?,
        columns: u32_at(32)?,
        sample_rate: f64_at(40)?,
        record_len: u64_at(48)?,
    };
    let n = u32_at(36)?;
    let mut off = HEADER_LEN;
    let mut sections = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let kind = *bytes.get(off)?;
        let channel = *bytes.get(off + 1)?;
        let flags = u16_at(off + 2)?;
        let count = u32_at(off + 4)? as usize;
        off += SECTION_HEADER_LEN;
        let raw = bytes.get(off..off + count * 4)?;
        let values = raw
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        off += count * 4;
        sections.push(Section {
            kind,
            channel,
            flags,
            values,
        });
    }
    Some((h, sections))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let h = FrameHeader {
            flags: flags::TRIGGERED,
            seq: 42,
            t_start: -5e-3,
            t_step: 1e-5,
            columns: 3,
            sample_rate: 1e6,
            record_len: 10_000,
        };
        let mut w = FrameWriter::new();
        w.begin(&h);
        w.section(
            SectionKind::Trace,
            channel::CH1,
            0,
            &[&[0.0, 1.0, 2.0], &[0.5, 1.5, 2.5]],
        );
        w.section(
            SectionKind::Spectrum,
            channel::CH2,
            SPECTRUM_DB,
            &[&[0.0, 10.0, -20.0]],
        );
        let bytes = w.finish().to_vec();
        assert_eq!(&bytes[0..4], b"RPLF");
        let (h2, s) = decode(&bytes).unwrap();
        assert_eq!(h2, h);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].values, vec![0.0, 1.0, 2.0, 0.5, 1.5, 2.5]);
        assert_eq!(s[1].flags, SPECTRUM_DB);
        assert!(decode(&bytes[..bytes.len() - 1]).is_none());
    }
}
