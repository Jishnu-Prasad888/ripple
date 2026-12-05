//! Classic CAN (2.0A standard and 2.0B extended frames) on one logic line,
//! as seen at a transceiver's RX pin: dominant (0) is low unless `invert`.
//!
//! A frame starts at a dominant edge after at least seven recessive bits.
//! Each bit is sampled at 60 % of its time, and every edge resynchronises
//! the bit clock. Stuff bits (inserted after five equal bits up to the end
//! of the CRC) are removed; a sixth equal bit is a stuff error. The CRC-15
//! (polynomial 0x4599) is checked over start-of-frame through the data.
//! Extended IDs are reported as the 11-bit base and the 18-bit extension,
//! which keeps every value exact in the f32 annotation stream.

use super::{Annotation, Decoder, Line, code, idx};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanConfig {
    pub channel: usize,
    /// Sample rate / bit rate.
    pub samples_per_bit: f64,
    /// Dominant is the high level.
    pub invert: bool,
    pub threshold: f32,
}

/// Sample point, as a fraction of the bit time.
const SAMPLE_POINT: f64 = 0.6;
/// Longest frame in bits after destuffing: extended header 39, 64 data, 15 CRC.
const MAX_BITS: usize = 128;

pub struct CanDecoder {
    cfg: CanConfig,
    line: Line,
    /// Where the line went recessive while idle.
    idle_since: Option<f64>,
    in_frame: bool,
    next_sample: f64,
    run_level: bool,
    run_len: u32,
    stuffing: bool,
    bits: [bool; MAX_BITS],
    times: [f64; MAX_BITS],
    n: usize,
    header_end: usize,
    data_len: usize,
    tail: u32,
}

/// CRC-15/CAN of `bits`.
pub fn crc15(bits: &[bool]) -> u16 {
    let mut crc = 0u16;
    for &b in bits {
        let top = (crc >> 14) & 1 == 1;
        crc = (crc << 1) & 0x7fff;
        if b != top {
            crc ^= 0x4599;
        }
    }
    crc
}

fn value(bits: &[bool]) -> u32 {
    bits.iter().fold(0, |v, &b| v << 1 | u32::from(b))
}

impl CanDecoder {
    pub fn new(cfg: CanConfig) -> CanDecoder {
        CanDecoder {
            cfg: CanConfig {
                channel: cfg.channel.min(1),
                samples_per_bit: cfg.samples_per_bit.max(2.0),
                ..cfg
            },
            line: Line::new(cfg.threshold),
            idle_since: None,
            in_frame: false,
            next_sample: 0.0,
            run_level: false,
            run_len: 0,
            stuffing: true,
            bits: [false; MAX_BITS],
            times: [0.0; MAX_BITS],
            n: 0,
            header_end: usize::MAX,
            data_len: 0,
            tail: 0,
        }
    }

    fn abort(&mut self) {
        self.in_frame = false;
        self.idle_since = None;
    }

    fn emit(&self, out: &mut Vec<Annotation>, from: usize, to_end: f64, code: u16, value: u32) {
        out.push(Annotation {
            start: idx(self.times[from]),
            end: idx(to_end),
            code,
            value,
        });
    }

    fn raw_bit(&mut self, bit: bool, t: f64, out: &mut Vec<Annotation>) {
        let spb = self.cfg.samples_per_bit;
        if !self.stuffing {
            match self.tail {
                1 => out.push(Annotation {
                    start: idx(t),
                    end: idx(t + spb),
                    code: if bit { code::CAN_NACK } else { code::CAN_ACK },
                    value: 0,
                }),
                2 => {
                    self.abort();
                    return;
                }
                _ => {}
            }
            self.tail += 1;
            return;
        }
        if self.run_len == 5 {
            if bit == self.run_level {
                out.push(Annotation {
                    start: idx(t - 5.0 * spb),
                    end: idx(t + spb),
                    code: code::CAN_STUFF_ERROR,
                    value: 0,
                });
                self.abort();
                return;
            }
            self.run_level = bit;
            self.run_len = 1;
            return;
        }
        if self.n > 0 && bit == self.run_level {
            self.run_len += 1;
        } else {
            self.run_level = bit;
            self.run_len = 1;
        }
        self.data_bit(bit, t, out);
    }

    fn data_bit(&mut self, bit: bool, t: f64, out: &mut Vec<Annotation>) {
        let spb = self.cfg.samples_per_bit;
        if self.n >= MAX_BITS {
            self.abort();
            return;
        }
        self.bits[self.n] = bit;
        self.times[self.n] = t;
        self.n += 1;
        let n = self.n;
        let end = t + spb;
        let b = &self.bits;
        let ide = n > 13 && b[13];
        let dlc_done = |me: &mut CanDecoder, first: usize, rtr: bool, out: &mut Vec<Annotation>| {
            let dlc = value(&me.bits[first..first + 4]);
            me.data_len = if rtr { 0 } else { dlc.min(8) as usize };
            me.header_end = first + 4;
            me.emit(out, first, end, code::CAN_DLC, dlc | u32::from(rtr) << 8);
        };
        match n {
            12 => {
                let id = value(&b[1..12]);
                self.emit(out, 1, end, code::CAN_ID, id);
            }
            19 if !ide => {
                let rtr = b[12];
                dlc_done(self, 15, rtr, out);
            }
            32 if ide => {
                let ext = value(&b[14..32]);
                self.emit(out, 14, end, code::CAN_EXT_ID, ext);
            }
            39 if ide => {
                let rtr = b[32];
                dlc_done(self, 35, rtr, out);
            }
            _ => {}
        }
        let h = self.header_end;
        if h == usize::MAX || n <= h {
            return;
        }
        let crc_start = h + 8 * self.data_len;
        if n <= crc_start {
            if (n - h) % 8 == 0 {
                let v = value(&self.bits[n - 8..n]);
                self.emit(out, n - 8, end, code::CAN_DATA, v);
            }
        } else if n == crc_start + 15 {
            let got = value(&self.bits[crc_start..n]);
            let want = u32::from(crc15(&self.bits[..crc_start]));
            let c = if got == want {
                code::CAN_CRC
            } else {
                code::CAN_CRC_ERROR
            };
            self.emit(out, crc_start, end, c, got);
            self.stuffing = false;
            self.tail = 0;
        }
    }
}

impl Decoder for CanDecoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        let spb = self.cfg.samples_per_bit;
        let dominant_high = self.cfg.invert;
        for (k, &s) in ch[self.cfg.channel].iter().enumerate() {
            let i = first_index + k as u64;
            let edge = self.line.step(i, s);
            let Some(high) = self.line.high else {
                continue;
            };
            let dominant = high == dominant_high;
            if let Some(c) = edge {
                if self.in_frame {
                    self.next_sample = c + SAMPLE_POINT * spb;
                } else if dominant {
                    let idle = self.idle_since.is_some_and(|t0| c - t0 >= 7.0 * spb - 1.0);
                    if idle {
                        self.in_frame = true;
                        self.next_sample = c + SAMPLE_POINT * spb;
                        self.n = 0;
                        self.run_len = 0;
                        self.stuffing = true;
                        self.header_end = usize::MAX;
                        self.data_len = 0;
                    }
                    self.idle_since = None;
                } else {
                    self.idle_since = Some(c);
                }
            } else if !self.in_frame && !dominant && self.idle_since.is_none() {
                // Recessive since before this block (or the record) began.
                self.idle_since = Some(i as f64 - 7.0 * spb);
            }
            if self.in_frame && i as f64 >= self.next_sample {
                let t = self.next_sample - SAMPLE_POINT * spb;
                self.next_sample += spb;
                self.raw_bit(!dominant, t, out);
            }
        }
    }

    fn reset(&mut self) {
        self.line.reset();
        self.idle_since = None;
        self.in_frame = false;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{feed_split, render};
    use super::*;

    fn push_bits(v: &mut Vec<bool>, x: u32, n: u32) {
        for i in (0..n).rev() {
            v.push(x >> i & 1 == 1);
        }
    }

    /// The bits of a frame on the wire, stuffed, with ACK and EOF.
    fn frame(id: u32, ext: bool, data: &[u8], ack: bool) -> Vec<bool> {
        let mut f = vec![false];
        if ext {
            push_bits(&mut f, id >> 18, 11);
            f.extend([true, true]); // SRR, IDE
            push_bits(&mut f, id & 0x3ffff, 18);
            f.extend([false, false, false]); // RTR, r1, r0
        } else {
            push_bits(&mut f, id, 11);
            f.extend([false, false, false]); // RTR, IDE, r0
        }
        push_bits(&mut f, data.len() as u32, 4);
        for &d in data {
            push_bits(&mut f, u32::from(d), 8);
        }
        let crc = crc15(&f);
        push_bits(&mut f, u32::from(crc), 15);
        let mut wire = Vec::new();
        let (mut last, mut run): (Option<bool>, u32) = (None, 0);
        for b in f {
            if run == 5 {
                wire.push(!last.unwrap());
                last = Some(!last.unwrap());
                run = 1;
            }
            if Some(b) == last {
                run += 1;
            } else {
                last = Some(b);
                run = 1;
            }
            wire.push(b);
        }
        wire.extend([true, !ack, true]);
        wire.extend([true; 10]);
        wire
    }

    fn segments(frames: &[Vec<bool>], spb: f64) -> Vec<(f64, bool)> {
        let mut v = vec![(20.0 * spb, true)];
        for f in frames {
            v.extend(f.iter().map(|&b| (spb, b)));
        }
        v
    }

    fn decode(frames: &[Vec<bool>]) -> Vec<(u16, u32)> {
        let spb = 10.0;
        let x = render(&segments(frames, spb), 3, 5);
        let mut d = CanDecoder::new(CanConfig {
            channel: 0,
            samples_per_bit: spb,
            invert: false,
            threshold: 120.0,
        });
        feed_split(&mut d, [&x, &[]], &[333, 1500])
            .iter()
            .map(|a| (a.code, a.value))
            .collect()
    }

    #[test]
    fn standard_and_extended_frames() {
        let got = decode(&[
            frame(0x123, false, &[0xDE, 0xAD, 0x00, 0xFF], true),
            frame(0x1ABC_DEF0 & 0x1fff_ffff, true, &[0x55], false),
        ]);
        let crc1 = {
            let mut f = vec![false];
            push_bits(&mut f, 0x123, 11);
            f.extend([false, false, false]);
            push_bits(&mut f, 4, 4);
            for d in [0xDE, 0xAD, 0x00, 0xFF] {
                push_bits(&mut f, d, 8);
            }
            u32::from(crc15(&f))
        };
        let id2 = 0x1ABC_DEF0u32 & 0x1fff_ffff;
        assert_eq!(
            got[..7],
            [
                (code::CAN_ID, 0x123),
                (code::CAN_DLC, 4),
                (code::CAN_DATA, 0xDE),
                (code::CAN_DATA, 0xAD),
                (code::CAN_DATA, 0x00),
                (code::CAN_DATA, 0xFF),
                (code::CAN_CRC, crc1)
            ]
        );
        assert_eq!(got[7], (code::CAN_ACK, 0));
        assert_eq!(
            got[8..12],
            [
                (code::CAN_ID, id2 >> 18),
                (code::CAN_EXT_ID, id2 & 0x3ffff),
                (code::CAN_DLC, 1),
                (code::CAN_DATA, 0x55)
            ]
        );
        assert_eq!(got[12].0, code::CAN_CRC);
        assert_eq!(got[13], (code::CAN_NACK, 0));
        assert_eq!(got.len(), 14);
    }

    #[test]
    fn crc_and_stuff_errors() {
        let mut f = frame(0x7FF, false, &[0x01], true);
        // Flip a data bit after the header without breaking the stuffing:
        // find a lone bit between two different neighbours.
        let k = (25..f.len() - 30)
            .find(|&k| f[k - 1] != f[k] && f[k + 1] != f[k])
            .unwrap();
        f[k] = !f[k];
        let got = decode(&[f]);
        assert!(
            got.iter()
                .any(|a| a.0 == code::CAN_CRC_ERROR || a.0 == code::CAN_STUFF_ERROR),
            "{got:?}"
        );
        // Six dominant bits in a row break the stuffing rule.
        let mut g = frame(0x000, false, &[], true);
        g.splice(1..1, [false; 6]);
        let got = decode(&[g]);
        assert!(got.iter().any(|a| a.0 == code::CAN_STUFF_ERROR), "{got:?}");
    }

    #[test]
    fn crc15_reference() {
        // CRC of nothing is 0; one dominant SOF bit stays 0.
        assert_eq!(crc15(&[]), 0);
        assert_eq!(crc15(&[false]), 0);
        assert_eq!(crc15(&[true]), 0x4599);
    }
}
