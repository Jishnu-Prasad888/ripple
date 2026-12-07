//! Binary display-frame format sent from the engine to the UI over the Tauri
//! IPC channel. Specified in `docs/IPC.md`; the TypeScript decoder in
//! `app/ui/src/ipc/frame.ts` must match it.
//!
//! All numbers little-endian. A frame is a 64-byte header followed by
//! `section_count` sections. Each section is an 8-byte header (`kind` u8,
//! `channel` u8, `flags` u16, `count` u32) followed by `count` f32 values.
//!
//! Section kinds 5–8 and channel 10 (MASK) were added for M7–M11 ("v2" in
//! `docs/IPC.md`). They are additive: a decoder skips kinds it does not know
//! (every section carries its own length), so `VERSION` stays 1.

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
    /// Decoder output for lane `channel` (0 or 1): tuples
    /// `[t0, t1, code, value]`, seconds from the trigger; codes in
    /// [`annotation`].
    Annotations = 5,
    /// Voltage histogram: `[v0, dv, n0, n1, …]`; bin `i` counts samples in
    /// `[v0 + i·dv, v0 + (i+1)·dv)`.
    Histogram = 6,
    /// Eye-diagram density: `[w, h, t0, dt, v0, dv, c0, c1, …]` with `w·h`
    /// counts, row-major, row 0 = lowest voltage.
    Density = 7,
    /// Zoom-window trace: `[t_start, t_step, min[columns], max[columns]]`
    /// (seconds from the trigger to the centre of column 0, seconds per
    /// column, volts).
    ZoomTrace = 8,
    /// Timing histogram of single periods (v3): `[p0, dp, mean, rms,
    /// n0, n1, …]`; bin `i` counts periods in `[p0 + i·dp, p0 + (i+1)·dp)`,
    /// seconds. `mean` and `rms` are over every period, binned or not.
    PeriodHistogram = 9,
    /// Search hits over the whole record (v3): triples `[t, width, dir]`,
    /// seconds from the trigger, seconds (0 for edges), 1 = rising or
    /// positive. Section flag bit 0: more hits than were sent.
    SearchHits = 10,
}

impl SectionKind {
    pub fn from_u8(v: u8) -> Option<SectionKind> {
        Some(match v {
            1 => SectionKind::Trace,
            2 => SectionKind::Spectrum,
            3 => SectionKind::Xy,
            4 => SectionKind::Samples,
            5 => SectionKind::Annotations,
            6 => SectionKind::Histogram,
            7 => SectionKind::Density,
            8 => SectionKind::ZoomTrace,
            9 => SectionKind::PeriodHistogram,
            10 => SectionKind::SearchHits,
            _ => return None,
        })
    }
}

/// Section `channel` values.
pub mod channel {
    pub const CH1: u8 = 0;
    pub const CH2: u8 = 1;
    pub const MATH: u8 = 2;
    /// Reference waveforms are `REF_BASE + n`.
    pub const REF_BASE: u8 = 3;
    /// Mask envelope: a Trace whose min/max are the lower/upper limit.
    pub const MASK: u8 = 10;
}

/// Annotation codes (`SectionKind::Annotations`, `docs/IPC.md`).
pub mod annotation {
    pub const UART_DATA: u32 = 0;
    pub const UART_FRAMING_ERROR: u32 = 1;
    pub const UART_PARITY_ERROR: u32 = 2;
    pub const UART_BREAK: u32 = 3;
    pub const I2C_START: u32 = 10;
    pub const I2C_REPEATED_START: u32 = 11;
    pub const I2C_STOP: u32 = 12;
    /// Value: `addr7 << 1 | rw`.
    pub const I2C_ADDRESS: u32 = 13;
    pub const I2C_DATA: u32 = 14;
    pub const I2C_ACK: u32 = 15;
    pub const I2C_NACK: u32 = 16;
    pub const SPI_DATA: u32 = 20;
    /// Value: the bits read so far.
    pub const SPI_INCOMPLETE: u32 = 21;
    // v3 (see `ripple_dsp::decode::code` for the meanings)
    pub const OW_RESET: u32 = 30;
    pub const OW_PRESENCE: u32 = 31;
    pub const OW_DATA: u32 = 32;
    pub const WS_LED: u32 = 40;
    pub const WS_RESET: u32 = 41;
    pub const NEC_ADDRESS: u32 = 50;
    pub const NEC_COMMAND: u32 = 51;
    pub const NEC_REPEAT: u32 = 52;
    pub const NEC_ERROR: u32 = 53;
    pub const PWM_PERIOD: u32 = 60;
    pub const CAN_ID: u32 = 70;
    pub const CAN_EXT_ID: u32 = 71;
    pub const CAN_DLC: u32 = 72;
    pub const CAN_DATA: u32 = 73;
    pub const CAN_CRC: u32 = 74;
    pub const CAN_CRC_ERROR: u32 = 75;
    pub const CAN_ACK: u32 = 76;
    pub const CAN_NACK: u32 = 77;
    pub const CAN_STUFF_ERROR: u32 = 78;

    /// Codes that count as errors for `decode` triggers and the
    /// `decode-error` badge.
    pub fn is_error(code: u32) -> bool {
        matches!(
            code,
            UART_FRAMING_ERROR
                | UART_PARITY_ERROR
                | UART_BREAK
                | I2C_NACK
                | SPI_INCOMPLETE
                | NEC_ERROR
                | CAN_CRC_ERROR
                | CAN_NACK
                | CAN_STUFF_ERROR
        )
    }

    /// Codes that carry a data value (matched by `decode` triggers with
    /// `match: "value"`).
    pub fn is_data(code: u32) -> bool {
        matches!(
            code,
            UART_DATA
                | I2C_ADDRESS
                | I2C_DATA
                | SPI_DATA
                | OW_DATA
                | WS_LED
                | NEC_ADDRESS
                | NEC_COMMAND
                | CAN_ID
                | CAN_EXT_ID
                | CAN_DATA
        )
    }
}

/// One decoded item, as carried in an `Annotations` section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Annotation {
    /// Seconds from the trigger.
    pub t0: f64,
    pub t1: f64,
    pub code: u32,
    pub value: u32,
}

impl Annotation {
    /// The four f32 values of the wire format. Codes and values up to 2^24
    /// are exact in an f32.
    pub fn to_f32(&self) -> [f32; 4] {
        [
            self.t0 as f32,
            self.t1 as f32,
            self.code as f32,
            self.value as f32,
        ]
    }

    /// Parse the values of an `Annotations` section.
    pub fn parse(values: &[f32]) -> impl Iterator<Item = Annotation> + '_ {
        values.chunks_exact(4).map(|c| Annotation {
            t0: f64::from(c[0]),
            t1: f64::from(c[1]),
            code: c[2] as u32,
            value: c[3] as u32,
        })
    }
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

    #[test]
    fn v2_sections_roundtrip() {
        let h = FrameHeader {
            columns: 2,
            ..FrameHeader::default()
        };
        let mut w = FrameWriter::new();
        w.begin(&h);
        let ann = Annotation {
            t0: -1e-3,
            t1: -0.9e-3,
            code: annotation::I2C_ADDRESS,
            value: 0x51 << 1 | 1,
        };
        w.section(SectionKind::Annotations, 1, 0, &[&ann.to_f32()]);
        w.section(SectionKind::Histogram, 0, 0, &[&[-1.0, 0.5, 3.0, 4.0]]);
        w.section(
            SectionKind::Density,
            0,
            0,
            &[&[1.0, 2.0, -1.0, 1.0, 0.0, 1.0, 5.0, 6.0]],
        );
        w.section(
            SectionKind::ZoomTrace,
            channel::MATH,
            0,
            &[&[-1e-6, 1e-7], &[0.0, 1.0], &[0.5, 1.5]],
        );
        w.section(SectionKind::Trace, channel::MASK, 0, &[&[0.0; 4]]);
        let bytes = w.finish().to_vec();
        let (_, s) = decode(&bytes).unwrap();
        let kinds: Vec<_> = s.iter().map(|x| SectionKind::from_u8(x.kind)).collect();
        assert_eq!(
            kinds,
            [
                Some(SectionKind::Annotations),
                Some(SectionKind::Histogram),
                Some(SectionKind::Density),
                Some(SectionKind::ZoomTrace),
                Some(SectionKind::Trace),
            ]
        );
        assert_eq!(s[4].channel, 10);
        let parsed: Vec<_> = Annotation::parse(&s[0].values).collect();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].code, 13);
        assert_eq!(parsed[0].value, 0xA3);
        assert!((parsed[0].t0 + 1e-3).abs() < 1e-9);
        assert_eq!(s[3].values.len(), 6);
        assert!(annotation::is_error(annotation::I2C_NACK));
        assert!(!annotation::is_error(annotation::I2C_ACK));
        assert_eq!(SectionKind::from_u8(9), Some(SectionKind::PeriodHistogram));
        assert!(SectionKind::from_u8(11).is_none());
    }
}
