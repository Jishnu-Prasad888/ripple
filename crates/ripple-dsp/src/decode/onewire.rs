//! Dallas/Maxim 1-Wire at standard speed, from the low pulses of the bus.
//!
//! A low pulse of at least [`RESET_MIN_US`] is a reset. The next low pulse
//! that starts within [`PRESENCE_WINDOW_US`] of the reset's end and lasts
//! 50–300 µs is a device's presence pulse. Every other low pulse is a time
//! slot: shorter than [`ONE_MAX_US`] reads as 1, longer as 0 (a write-0
//! or a device holding the line for a read-0). Eight slots, LSB first, make
//! a byte; a reset discards a partial byte.

use super::{Annotation, Decoder, Pulses, code, idx};

pub const RESET_MIN_US: f64 = 380.0;
pub const PRESENCE_WINDOW_US: f64 = 80.0;
pub const ONE_MAX_US: f64 = 30.0;
/// A slot lasts at least this long; byte annotations end there.
const SLOT_US: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OneWireConfig {
    pub channel: usize,
    /// Samples per microsecond (sample rate / 1e6).
    pub samples_per_us: f64,
    /// Raw ADC code.
    pub threshold: f32,
}

pub struct OneWireDecoder {
    cfg: OneWireConfig,
    pulses: Pulses,
    /// End of the last reset while a presence pulse may still come.
    after_reset: Option<f64>,
    bits: u32,
    value: u32,
    byte_start: f64,
}

impl OneWireDecoder {
    pub fn new(cfg: OneWireConfig) -> OneWireDecoder {
        OneWireDecoder {
            cfg: OneWireConfig {
                channel: cfg.channel.min(1),
                samples_per_us: cfg.samples_per_us.max(1e-3),
                ..cfg
            },
            pulses: Pulses::new(cfg.threshold),
            after_reset: None,
            bits: 0,
            value: 0,
            byte_start: 0.0,
        }
    }
}

impl Decoder for OneWireDecoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        let us = self.cfg.samples_per_us;
        for (k, &s) in ch[self.cfg.channel].iter().enumerate() {
            let Some(seg) = self.pulses.step(first_index + k as u64, s) else {
                continue;
            };
            if seg.high {
                continue;
            }
            let len = seg.len() / us;
            let ann = |code, value, end: f64| Annotation {
                start: idx(seg.start),
                end: idx(end),
                code,
                value,
            };
            if len >= RESET_MIN_US {
                out.push(ann(code::OW_RESET, 0, seg.end));
                self.after_reset = Some(seg.end);
                self.bits = 0;
                self.value = 0;
                continue;
            }
            if let Some(r) = self.after_reset.take() {
                if (seg.start - r) / us <= PRESENCE_WINDOW_US && (50.0..=300.0).contains(&len) {
                    out.push(ann(code::OW_PRESENCE, 0, seg.end));
                    continue;
                }
            }
            if self.bits == 0 {
                self.byte_start = seg.start;
            }
            if len < ONE_MAX_US {
                self.value |= 1 << self.bits;
            }
            self.bits += 1;
            if self.bits == 8 {
                let end = seg.end.max(seg.start + SLOT_US * us);
                out.push(Annotation {
                    start: idx(self.byte_start),
                    end: idx(end),
                    code: code::OW_DATA,
                    value: self.value,
                });
                self.bits = 0;
                self.value = 0;
            }
        }
    }

    fn reset(&mut self) {
        self.pulses.reset();
        self.after_reset = None;
        self.bits = 0;
        self.value = 0;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{feed_split, render};
    use super::*;

    /// Segments (µs at 10 samples/µs) for reset, presence and bytes.
    fn bus(bytes: &[u8]) -> Vec<(f64, bool)> {
        let s = 10.0;
        let mut v = vec![
            (100.0 * s, true),
            (500.0 * s, false),
            (30.0 * s, true),
            (120.0 * s, false),
            (350.0 * s, true),
        ];
        for &b in bytes {
            for i in 0..8 {
                if b >> i & 1 == 1 {
                    v.extend([(6.0 * s, false), (64.0 * s, true)]);
                } else {
                    v.extend([(65.0 * s, false), (5.0 * s, true)]);
                }
            }
        }
        v.push((100.0 * s, true));
        v
    }

    #[test]
    fn reset_presence_and_bytes() {
        let x = render(&bus(&[0xCC, 0x44, 0xA5]), 3, 7);
        let mut d = OneWireDecoder::new(OneWireConfig {
            channel: 0,
            samples_per_us: 10.0,
            threshold: 120.0,
        });
        let out = feed_split(&mut d, [&x, &[]], &[1234, 9000]);
        let codes: Vec<u16> = out.iter().map(|a| a.code).collect();
        assert_eq!(
            codes,
            [
                code::OW_RESET,
                code::OW_PRESENCE,
                code::OW_DATA,
                code::OW_DATA,
                code::OW_DATA
            ]
        );
        let bytes: Vec<u32> = out[2..].iter().map(|a| a.value).collect();
        assert_eq!(bytes, [0xCC, 0x44, 0xA5]);
    }
}
