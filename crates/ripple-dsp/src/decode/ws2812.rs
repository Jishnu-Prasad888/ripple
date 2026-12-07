//! WS2812 ("NeoPixel") LED data: each bit is a high pulse, short for 0
//! (about 0.4 µs) and long for 1 (about 0.8 µs). 24 bits per LED in G, R,
//! B order, MSB first. A low gap longer than [`RESET_US`] latches the
//! colours and starts the chain again.

use super::{Annotation, Decoder, Pulses, code, idx};

/// High pulses longer than this are 1s.
pub const ONE_MIN_US: f64 = 0.6;
/// Low gaps longer than this are a reset (50 µs in the original datasheet;
/// newer parts need 280 µs, so anything above 50 µs counts).
pub const RESET_US: f64 = 50.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ws2812Config {
    pub channel: usize,
    pub samples_per_us: f64,
    pub threshold: f32,
}

pub struct Ws2812Decoder {
    cfg: Ws2812Config,
    pulses: Pulses,
    bits: u32,
    value: u32,
    start: f64,
}

impl Ws2812Decoder {
    pub fn new(cfg: Ws2812Config) -> Ws2812Decoder {
        Ws2812Decoder {
            cfg: Ws2812Config {
                channel: cfg.channel.min(1),
                samples_per_us: cfg.samples_per_us.max(1e-3),
                ..cfg
            },
            pulses: Pulses::new(cfg.threshold),
            bits: 0,
            value: 0,
            start: 0.0,
        }
    }
}

impl Decoder for Ws2812Decoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        let us = self.cfg.samples_per_us;
        for (k, &s) in ch[self.cfg.channel].iter().enumerate() {
            let Some(seg) = self.pulses.step(first_index + k as u64, s) else {
                continue;
            };
            let len = seg.len() / us;
            if !seg.high {
                if len > RESET_US {
                    out.push(Annotation {
                        start: idx(seg.start),
                        end: idx(seg.end),
                        code: code::WS_RESET,
                        value: 0,
                    });
                    self.bits = 0;
                    self.value = 0;
                }
                continue;
            }
            if self.bits == 0 {
                self.start = seg.start;
            }
            self.value = (self.value << 1) | u32::from(len > ONE_MIN_US);
            self.bits += 1;
            if self.bits == 24 {
                let grb = self.value;
                let (g, r, b) = (grb >> 16 & 0xff, grb >> 8 & 0xff, grb & 0xff);
                // The bit period is about 1.25 µs; end the LED there.
                let end = seg.end.max(seg.start + 1.25 * us - 1.0);
                out.push(Annotation {
                    start: idx(self.start),
                    end: idx(end),
                    code: code::WS_LED,
                    value: r << 16 | g << 8 | b,
                });
                self.bits = 0;
                self.value = 0;
            }
        }
    }

    fn reset(&mut self) {
        self.pulses.reset();
        self.bits = 0;
        self.value = 0;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{feed_split, render};
    use super::*;

    #[test]
    fn colours_in_rgb_order_and_reset() {
        // 20 samples per µs (20 MS/s); colours as 0xRRGGBB.
        let s = 20.0;
        let leds = [0xFF0000u32, 0x00FF00, 0x123456];
        let mut v = vec![(10.0 * s, false)];
        for round in 0..2 {
            for &c in &leds {
                let grb = (c >> 8 & 0xff) << 16 | (c >> 16 & 0xff) << 8 | (c & 0xff);
                for i in (0..24).rev() {
                    let one = grb >> i & 1 == 1;
                    v.extend(if one {
                        [(0.8 * s, true), (0.45 * s, false)]
                    } else {
                        [(0.4 * s, true), (0.85 * s, false)]
                    });
                }
            }
            v.push(((if round == 0 { 80.0 } else { 10.0 }) * s, false));
        }
        v.push((0.5 * s, true)); // ends the last gap
        let x = render(&v, 3, 3);
        let mut d = Ws2812Decoder::new(Ws2812Config {
            channel: 0,
            samples_per_us: s,
            threshold: 120.0,
        });
        let out = feed_split(&mut d, [&x, &[]], &[777, 3000]);
        let got: Vec<(u16, u32)> = out.iter().map(|a| (a.code, a.value)).collect();
        let mut want: Vec<(u16, u32)> = leds.iter().map(|&c| (code::WS_LED, c)).collect();
        want.push((code::WS_RESET, 0));
        want.extend(leds.iter().map(|&c| (code::WS_LED, c)));
        assert_eq!(got, want);
    }
}
