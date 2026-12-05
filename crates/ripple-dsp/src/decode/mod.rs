//! Serial protocol decoders (UART, I²C, SPI) on raw 8-bit samples.
//!
//! Decoders are incremental: [`Decoder::feed`] takes consecutive blocks of
//! both channels and state spans calls, so a frame may straddle blocks.
//! Each channel is turned into a logic level by a Schmitt detector at the
//! configured threshold (raw ADC codes) with ±[`HYSTERESIS`] codes. Output
//! is a list of [`Annotation`]s with absolute sample indices and the codes
//! of the table in `docs/IPC.md`. No allocation beyond pushing to `out`.

mod i2c;
mod spi;
mod uart;

pub use i2c::{I2cConfig, I2cDecoder};
pub use spi::{SpiConfig, SpiDecoder};
pub use uart::{Parity, UartConfig, UartDecoder};

/// Hysteresis of the logic-level detectors, ± raw codes around the
/// threshold.
pub const HYSTERESIS: f32 = 2.0;

/// Annotation codes (`docs/IPC.md`, "Annotation codes").
pub mod code {
    /// UART data (value: the data bits).
    pub const UART_DATA: u16 = 0;
    /// UART framing error: stop bit was a space (value: data as read).
    pub const UART_FRAMING: u16 = 1;
    /// UART parity error (value: the data bits).
    pub const UART_PARITY: u16 = 2;
    /// UART break: the line was a space for the whole frame.
    pub const UART_BREAK: u16 = 3;
    pub const I2C_START: u16 = 10;
    pub const I2C_REPEATED_START: u16 = 11;
    pub const I2C_STOP: u16 = 12;
    /// I²C address byte (value: `addr7 << 1 | rw`).
    pub const I2C_ADDRESS: u16 = 13;
    pub const I2C_DATA: u16 = 14;
    pub const I2C_ACK: u16 = 15;
    pub const I2C_NACK: u16 = 16;
    /// SPI word (value: the word).
    pub const SPI_DATA: u16 = 20;
    /// SPI word cut short by an idle gap (value: the bits read so far).
    pub const SPI_INCOMPLETE: u16 = 21;
}

/// True for the codes that count as errors for `decode` triggers.
pub fn is_error(code: u16) -> bool {
    matches!(
        code,
        code::UART_FRAMING
            | code::UART_PARITY
            | code::UART_BREAK
            | code::I2C_NACK
            | code::SPI_INCOMPLETE
    )
}

/// One decoded item, spanning absolute sample indices `start..=end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Annotation {
    pub start: u64,
    pub end: u64,
    pub code: u16,
    pub value: u32,
}

/// An incremental protocol decoder.
pub trait Decoder: Send {
    /// Decode the next block. `ch[k]` holds channel `k`'s raw samples, all
    /// starting at absolute sample index `first_index` (which must continue
    /// from the previous call; otherwise call `reset` first). `ch[1]` may be
    /// empty for single-channel decoders. Items are appended to `out`.
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>);

    /// Forget all state (stream discontinuity or settings change).
    fn reset(&mut self);
}

/// Threshold midway between the two dominant levels of `raw` (the most
/// common code below and above the middle of the range), or `None` for a
/// flat line (span under 8 codes).
pub fn auto_threshold(raw: &[u8]) -> Option<f32> {
    let mut hist = [0u32; 256];
    for &s in raw {
        hist[usize::from(s)] += 1;
    }
    let min = hist.iter().position(|&c| c > 0)?;
    let max = hist.iter().rposition(|&c| c > 0)?;
    if max - min < 8 {
        return None;
    }
    let mid = (min + max) / 2;
    let mode = |r: std::ops::Range<usize>| {
        r.clone()
            .max_by_key(|&k| (hist[k], std::cmp::Reverse(k)))
            .unwrap_or(r.start)
    };
    let lo = mode(min..mid + 1);
    let hi = mode(mid + 1..max + 1);
    Some((lo + hi) as f32 / 2.0)
}

/// Logic level of one channel: a Schmitt detector reporting each toggle
/// with the interpolated time of the threshold crossing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Line {
    threshold: f32,
    /// `None` until the signal has left the hysteresis band once.
    pub high: Option<bool>,
    prev: f32,
    cross: f64,
}

impl Line {
    pub fn new(threshold: f32) -> Line {
        Line {
            threshold,
            high: None,
            prev: threshold,
            cross: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.high = None;
        self.prev = self.threshold;
    }

    /// Feed sample `s` at absolute index `i`; returns the crossing time
    /// when the level toggled.
    #[inline]
    pub fn step(&mut self, i: u64, s: u8) -> Option<f64> {
        let s = f32::from(s);
        let t = self.threshold;
        let p = self.prev;
        self.prev = s;
        match self.high {
            Some(false) => {
                if p < t && s >= t {
                    self.cross = cross(p, s, t, i);
                }
                if s > t + HYSTERESIS {
                    self.high = Some(true);
                    return Some(self.cross);
                }
            }
            Some(true) => {
                if p >= t && s < t {
                    self.cross = cross(p, s, t, i);
                }
                if s < t - HYSTERESIS {
                    self.high = Some(false);
                    return Some(self.cross);
                }
            }
            None => {
                if s > t + HYSTERESIS {
                    self.high = Some(true);
                } else if s < t - HYSTERESIS {
                    self.high = Some(false);
                }
            }
        }
        None
    }
}

#[inline]
fn cross(p: f32, s: f32, t: f32, i: u64) -> f64 {
    let frac = if s != p { (t - p) / (s - p) } else { 1.0 };
    i as f64 - 1.0 + f64::from(frac)
}

/// Absolute sample index nearest to a fractional time (clamped at 0).
#[inline]
pub(crate) fn idx(t: f64) -> u64 {
    t.round().max(0.0) as u64
}

/// Shared helpers for the decoder tests: a two-level line generator and a
/// block-splitting feeder.
#[cfg(test)]
pub(crate) mod testgen {
    use super::{Annotation, Decoder};

    pub const LOW: u8 = 40;
    pub const HIGH: u8 = 200;

    /// Renders `(duration_samples, level)` segments as codes with ±`noise`
    /// pseudo-random noise. Durations are fractional; segment boundaries
    /// fall where the running time passes a sample instant.
    pub fn render(segs: &[(f64, bool)], noise: u8, seed: u64) -> Vec<u8> {
        let total: f64 = segs.iter().map(|s| s.0).sum();
        let mut out = Vec::with_capacity(total as usize + 1);
        let mut rng = seed | 1;
        let mut t_end = 0.0;
        for &(dur, level) in segs {
            t_end += dur;
            while (out.len() as f64) < t_end {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                let span = u64::from(noise) * 2 + 1;
                let d = (rng % span) as i16 - i16::from(noise);
                let base = if level { HIGH } else { LOW };
                out.push((i16::from(base) + d).clamp(0, 255) as u8);
            }
        }
        out
    }

    /// Two lines described by a common list of `(duration, a, b)` steps.
    pub fn render2(steps: &[(f64, bool, bool)], noise: u8, seed: u64) -> [Vec<u8>; 2] {
        let a: Vec<(f64, bool)> = steps.iter().map(|s| (s.0, s.1)).collect();
        let b: Vec<(f64, bool)> = steps.iter().map(|s| (s.0, s.2)).collect();
        [render(&a, noise, seed), render(&b, noise, seed ^ 0x5555)]
    }

    /// Feed in blocks split at `cuts` (sorted, clamped) and collect.
    pub fn feed_split(d: &mut dyn Decoder, ch: [&[u8]; 2], cuts: &[usize]) -> Vec<Annotation> {
        let n = ch[0].len().max(ch[1].len());
        let mut bounds: Vec<usize> = cuts.iter().map(|&c| c.min(n)).collect();
        bounds.sort_unstable();
        bounds.push(n);
        let mut out = Vec::new();
        let mut start = 0usize;
        for end in bounds {
            if end < start {
                continue;
            }
            let part =
                |c: &[u8]| -> std::ops::Range<usize> { start.min(c.len())..end.min(c.len()) };
            let a = &ch[0][part(ch[0])];
            let b = &ch[1][part(ch[1])];
            d.feed([a, b], start as u64, &mut out);
            start = end;
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn error_codes() {
        for c in [1, 2, 3, 16, 21] {
            assert!(is_error(c));
        }
        for c in [0, 10, 11, 12, 13, 14, 15, 20] {
            assert!(!is_error(c));
        }
    }

    #[test]
    fn auto_threshold_two_levels() {
        let mut v = vec![40u8; 300];
        v.extend([200u8; 100]);
        v.extend([230u8; 5]); // overshoot
        v.extend([41u8, 39, 199, 201]);
        assert_eq!(auto_threshold(&v), Some(120.0));
        assert_eq!(auto_threshold(&[128, 130, 127, 131]), None);
        assert_eq!(auto_threshold(&[]), None);
    }
}
