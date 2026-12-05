//! Asynchronous serial (UART) decoder.
//!
//! A frame starts at a mark→space edge (time = interpolated threshold
//! crossing). Each bit is read at the sample nearest its centre:
//! start, `data_bits` data bits LSB first, the optional parity bit, then
//! the first stop bit. A start bit that is no longer a space at its centre
//! is a glitch and is ignored. The next start edge is looked for after the
//! centre of the first stop bit, so 1.5 and 2 stop bits only lengthen the
//! annotation. A frame whose stop bit is a space is a framing error, or a
//! break if every bit (including parity) was a space.

use super::{Annotation, Decoder, Line, code, idx};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UartConfig {
    /// Input channel, 0 or 1.
    pub channel: usize,
    /// Sample rate / baud rate.
    pub samples_per_bit: f64,
    /// 5–9.
    pub data_bits: u32,
    pub parity: Parity,
    /// 1, 1.5 or 2.
    pub stop_bits: f32,
    /// Inverted line: idle (mark) is the low level.
    pub idle_low: bool,
    /// Raw ADC code.
    pub threshold: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    t0: f64,
    /// Next bit to read: 0 = start, 1..=data_bits data, then parity, stop.
    bit: u32,
    /// Absolute sample index at which to read it.
    at: u64,
    value: u32,
    ones: u32,
    any_mark: bool,
}

pub struct UartDecoder {
    cfg: UartConfig,
    line: Line,
    frame: Option<Frame>,
    /// Bits before the stop bit: start + data + parity.
    stop_index: u32,
    next: u64,
}

impl UartDecoder {
    pub fn new(cfg: UartConfig) -> UartDecoder {
        let cfg = UartConfig {
            channel: cfg.channel.min(1),
            samples_per_bit: cfg.samples_per_bit.max(1.0),
            data_bits: cfg.data_bits.clamp(5, 9),
            stop_bits: cfg.stop_bits.clamp(1.0, 2.0),
            ..cfg
        };
        let parity = u32::from(cfg.parity != Parity::None);
        UartDecoder {
            cfg,
            line: Line::new(cfg.threshold),
            frame: None,
            stop_index: 1 + cfg.data_bits + parity,
            next: 0,
        }
    }

    pub fn config(&self) -> &UartConfig {
        &self.cfg
    }

    fn centre(&self, t0: f64, bit: u32) -> u64 {
        idx(t0 + (f64::from(bit) + 0.5) * self.cfg.samples_per_bit)
    }

    /// Read one bit (`mark` = logical 1) into the frame; returns the
    /// finished annotation at the stop bit, and whether the frame is over.
    fn take(&self, f: &mut Frame, mark: bool) -> (Option<Annotation>, bool) {
        let c = &self.cfg;
        let b = f.bit;
        f.any_mark |= mark;
        if b == 0 {
            // Start bit must still be a space.
            return (None, mark);
        }
        if b <= c.data_bits {
            f.value |= u32::from(mark) << (b - 1);
            f.ones += u32::from(mark);
            return (None, false);
        }
        if b < self.stop_index {
            f.ones += u32::from(mark);
            return (None, false);
        }
        // Stop bit.
        let parity_ok = match c.parity {
            Parity::None => true,
            Parity::Even => f.ones % 2 == 0,
            Parity::Odd => f.ones % 2 == 1,
        };
        let code = if mark {
            if parity_ok {
                code::UART_DATA
            } else {
                code::UART_PARITY
            }
        } else if !f.any_mark {
            code::UART_BREAK
        } else {
            code::UART_FRAMING
        };
        let len = f64::from(self.stop_index) + f64::from(c.stop_bits);
        let end = idx(f.t0 + len * c.samples_per_bit).saturating_sub(1);
        let a = Annotation {
            start: idx(f.t0),
            end: end.max(idx(f.t0)),
            code,
            value: f.value,
        };
        (Some(a), true)
    }
}

impl Decoder for UartDecoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        if first_index != self.next {
            self.reset();
        }
        let data = ch[self.cfg.channel];
        let idle_low = self.cfg.idle_low;
        for (k, &s) in data.iter().enumerate() {
            let i = first_index + k as u64;
            let toggled = self.line.step(i, s);
            let Some(high) = self.line.high else {
                continue;
            };
            let mark = high != idle_low;
            let mut frame = match self.frame.take() {
                Some(f) => f,
                None => match toggled {
                    Some(t0) if !mark => Frame {
                        t0,
                        bit: 0,
                        at: self.centre(t0, 0),
                        value: 0,
                        ones: 0,
                        any_mark: false,
                    },
                    _ => continue,
                },
            };
            let mut done = false;
            while !done && i >= frame.at {
                let (ann, over) = self.take(&mut frame, mark);
                if let Some(a) = ann {
                    out.push(a);
                }
                done = over;
                frame.bit += 1;
                frame.at = self.centre(frame.t0, frame.bit);
            }
            if !done {
                self.frame = Some(frame);
            }
        }
        self.next = first_index + data.len() as u64;
    }

    fn reset(&mut self) {
        self.line.reset();
        self.frame = None;
        self.next = 0;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{HIGH, LOW, feed_split, render};
    use super::*;
    use proptest::prelude::*;

    /// One frame as line segments (`true` = mark), before inversion.
    fn frame(segs: &mut Vec<(f64, bool)>, cfg: &UartConfig, v: u32, parity_flip: bool, stop: bool) {
        let spb = cfg.samples_per_bit;
        segs.push((spb, false));
        let mut ones = 0;
        for k in 0..cfg.data_bits {
            let b = (v >> k) & 1 == 1;
            ones += u32::from(b);
            segs.push((spb, b));
        }
        let p = match cfg.parity {
            Parity::None => None,
            Parity::Even => Some(ones % 2 == 1),
            Parity::Odd => Some(ones % 2 == 0),
        };
        if let Some(p) = p {
            segs.push((spb, p != parity_flip));
        }
        segs.push((spb * f64::from(cfg.stop_bits), stop));
    }

    fn invert(segs: &mut [(f64, bool)], idle_low: bool) {
        if idle_low {
            for s in segs {
                s.1 = !s.1;
            }
        }
    }

    fn cfg(spb: f64, data_bits: u32, parity: Parity, stop_bits: f32, idle_low: bool) -> UartConfig {
        UartConfig {
            channel: 0,
            samples_per_bit: spb,
            data_bits,
            parity,
            stop_bits,
            idle_low,
            threshold: f32::from(LOW + HIGH) / 2.0,
        }
    }

    #[test]
    fn errors_and_break() {
        let c = cfg(10.0, 8, Parity::Even, 1.0, false);
        let mut segs = vec![(20.0, true)];
        frame(&mut segs, &c, 0x41, false, true);
        segs.push((5.0, true));
        frame(&mut segs, &c, 0x42, true, true); // parity error
        segs.push((5.0, true));
        frame(&mut segs, &c, 0x43, false, false); // framing error
        segs.push((25.0, true));
        segs.push((200.0, false)); // break
        segs.push((30.0, true));
        frame(&mut segs, &c, 0x44, false, true);
        segs.push((20.0, true));
        let data = render(&segs, 3, 1);
        let mut d = UartDecoder::new(c);
        let got = feed_split(&mut d, [&data, &[]], &[37, 400]);
        let codes: Vec<(u16, u32)> = got.iter().map(|a| (a.code, a.value)).collect();
        assert_eq!(
            codes,
            vec![(0, 0x41), (2, 0x42), (1, 0x43), (3, 0), (0, 0x44)],
            "{got:?}"
        );
        // First frame: start edge at 20, 11 bits × 10 samples.
        assert!(
            got[0].start.abs_diff(20) <= 1 && got[0].end.abs_diff(129) <= 1,
            "{:?}",
            got[0]
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(150))]

        /// Random traffic in every format at ≥ 10 samples per bit decodes
        /// with zero errors, for any block split.
        #[test]
        fn random_traffic(
            bytes in proptest::collection::vec((any::<u16>(), 0.0f64..3.0), 1..40),
            spb in 10.0f64..40.0,
            data_bits in 5u32..=9,
            parity in 0u8..3,
            stop in 0usize..3,
            idle_low in any::<bool>(),
            noise in 0u8..15,
            cuts in proptest::collection::vec(0usize..20_000, 0..10),
            seed in any::<u64>(),
        ) {
            let parity = [Parity::None, Parity::Even, Parity::Odd][parity as usize];
            let c = cfg(spb, data_bits, parity, [1.0, 1.5, 2.0][stop], idle_low);
            let mask = (1u32 << data_bits) - 1;
            let mut segs = vec![(spb * 2.0, true)];
            for &(v, gap) in &bytes {
                frame(&mut segs, &c, u32::from(v) & mask, false, true);
                if gap > 0.0 {
                    segs.push((gap * spb, true));
                }
            }
            segs.push((spb * 2.0, true));
            invert(&mut segs, idle_low);
            let data = render(&segs, noise, seed);
            let mut d = UartDecoder::new(c);
            let got = feed_split(&mut d, [&data, &[]], &cuts);
            let want: Vec<u32> = bytes.iter().map(|&(v, _)| u32::from(v) & mask).collect();
            let vals: Vec<u32> = got.iter().map(|a| a.value).collect();
            prop_assert!(got.iter().all(|a| a.code == code::UART_DATA), "{:?}", got);
            prop_assert_eq!(vals, want);
        }
    }
}
