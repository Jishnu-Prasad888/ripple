//! NEC infrared remote protocol, as seen on a demodulating IR receiver's
//! output (active low by default: a burst of carrier pulls the line low).
//!
//! A frame is a 9 ms mark, a 4.5 ms space, then 32 bits LSB first: each is
//! a 562.5 µs mark followed by a 562.5 µs space (0) or 1687.5 µs space
//! (1). The bytes are address, inverted address, command and inverted
//! command; when the address and its inverse do not match the frame is
//! extended NEC with a 16-bit address. A 9 ms mark followed by a 2.25 ms
//! space and a mark is a repeat code. Timings are accepted within ±30 %.

use super::{Annotation, Decoder, Pulses, Segment, code, idx};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NecConfig {
    pub channel: usize,
    pub samples_per_us: f64,
    /// Marks are the low level (true for IR receiver modules).
    pub active_low: bool,
    pub threshold: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Idle,
    /// Leader mark seen (start time); waiting for its space.
    Leader(f64),
    /// Repeat space seen; waiting for the closing mark.
    Repeat(f64),
    /// Reading bits; the next segment should be a bit mark.
    Mark,
    /// Bit mark seen; the space decides the bit.
    Space,
}

pub struct NecDecoder {
    cfg: NecConfig,
    pulses: Pulses,
    state: State,
    bits: u32,
    value: u32,
    /// Start of each byte.
    starts: [f64; 4],
    bit_start: f64,
}

fn near(len_us: f64, want_us: f64) -> bool {
    (len_us - want_us).abs() <= 0.3 * want_us
}

impl NecDecoder {
    pub fn new(cfg: NecConfig) -> NecDecoder {
        NecDecoder {
            cfg: NecConfig {
                channel: cfg.channel.min(1),
                samples_per_us: cfg.samples_per_us.max(1e-3),
                ..cfg
            },
            pulses: Pulses::new(cfg.threshold),
            state: State::Idle,
            bits: 0,
            value: 0,
            starts: [0.0; 4],
            bit_start: 0.0,
        }
    }

    fn segment(&mut self, seg: Segment, out: &mut Vec<Annotation>) {
        let mark = seg.high != self.cfg.active_low;
        let len = seg.len() / self.cfg.samples_per_us;
        let ann = |start: f64, end: f64, code, value| Annotation {
            start: idx(start),
            end: idx(end),
            code,
            value,
        };
        self.state = match (self.state, mark) {
            (_, true) if near(len, 9000.0) => State::Leader(seg.start),
            (State::Leader(t0), false) if near(len, 4500.0) => {
                self.bits = 0;
                self.value = 0;
                let _ = t0;
                State::Mark
            }
            (State::Leader(t0), false) if near(len, 2250.0) => State::Repeat(t0),
            (State::Repeat(t0), true) if near(len, 562.5) => {
                out.push(ann(t0, seg.end, code::NEC_REPEAT, 0));
                State::Idle
            }
            (State::Mark, true) if near(len, 562.5) => {
                self.bit_start = seg.start;
                State::Space
            }
            (State::Space, false) if near(len, 562.5) || near(len, 1687.5) => {
                let byte = (self.bits / 8) as usize;
                if self.bits % 8 == 0 {
                    self.starts[byte] = self.bit_start;
                }
                if near(len, 1687.5) {
                    self.value |= 1 << self.bits;
                }
                self.bits += 1;
                if self.bits < 32 {
                    State::Mark
                } else {
                    let v = self.value;
                    let (a, na, c, nc) = (v & 0xff, v >> 8 & 0xff, v >> 16 & 0xff, v >> 24);
                    let addr = if a ^ na == 0xff { a } else { na << 8 | a };
                    out.push(ann(self.starts[0], self.starts[2], code::NEC_ADDRESS, addr));
                    let code = if c ^ nc == 0xff {
                        code::NEC_COMMAND
                    } else {
                        code::NEC_ERROR
                    };
                    out.push(ann(self.starts[2], seg.end, code, c));
                    State::Idle
                }
            }
            _ => State::Idle,
        };
    }
}

impl Decoder for NecDecoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        for (k, &s) in ch[self.cfg.channel].iter().enumerate() {
            if let Some(seg) = self.pulses.step(first_index + k as u64, s) {
                self.segment(seg, out);
            }
        }
    }

    fn reset(&mut self) {
        self.pulses.reset();
        self.state = State::Idle;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{feed_split, render};
    use super::*;

    /// Active-low line at `s` samples per µs: a frame, then a repeat.
    fn frame(addr: u8, cmd: u8, s: f64, bad: bool) -> Vec<(f64, bool)> {
        let mut v = vec![(2000.0 * s, true), (9000.0 * s, false), (4500.0 * s, true)];
        let ncmd = if bad { cmd } else { !cmd };
        let word =
            u32::from(addr) | u32::from(!addr) << 8 | u32::from(cmd) << 16 | u32::from(ncmd) << 24;
        for i in 0..32 {
            v.push((562.5 * s, false));
            v.push(((if word >> i & 1 == 1 { 1687.5 } else { 562.5 }) * s, true));
        }
        v.extend([(562.5 * s, false), (40_000.0 * s, true)]);
        v.extend([
            (9000.0 * s, false),
            (2250.0 * s, true),
            (562.5 * s, false),
            (3000.0 * s, true),
        ]);
        v
    }

    #[test]
    fn frame_and_repeat() {
        let s = 0.1; // 100 kS/s
        let x = render(&frame(0x04, 0x08, s, false), 3, 9);
        let mut d = NecDecoder::new(NecConfig {
            channel: 0,
            samples_per_us: s,
            active_low: true,
            threshold: 120.0,
        });
        let out = feed_split(&mut d, [&x, &[]], &[500, 2000]);
        let got: Vec<(u16, u32)> = out.iter().map(|a| (a.code, a.value)).collect();
        assert_eq!(
            got,
            [
                (code::NEC_ADDRESS, 0x04),
                (code::NEC_COMMAND, 0x08),
                (code::NEC_REPEAT, 0)
            ]
        );
        let x = render(&frame(0x04, 0x08, s, true), 3, 9);
        d.reset();
        let out = feed_split(&mut d, [&x, &[]], &[]);
        assert_eq!(out[1].code, code::NEC_ERROR);
    }
}
