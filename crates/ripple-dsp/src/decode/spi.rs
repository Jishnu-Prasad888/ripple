//! SPI decoder for clock plus one data line, without chip select.
//!
//! Words are framed by idle gaps: a word starts at the first clock edge
//! after the clock has been idle for at least `gap_samples` (also at the
//! start of the stream, which counts as idle from the first sample fed),
//! or at the first edge after the previous word completed. Data is read on
//! the sampling edge of the mode (rising when CPOL = CPHA, else falling).
//! A word cut short by a gap is reported as incomplete with the bits read
//! so far (in the order received).

use super::{Annotation, Decoder, Line, code};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpiConfig {
    /// Channel carrying the clock (0 or 1).
    pub clk: usize,
    /// Channel carrying the data line (0 or 1, not `clk`).
    pub data: usize,
    /// Clock idle level.
    pub cpol: bool,
    /// Sample on the trailing (second) edge.
    pub cpha: bool,
    /// Bits per word, 1–32.
    pub bits: u32,
    pub msb_first: bool,
    /// Minimum idle time that separates words, samples.
    pub gap_samples: f64,
    /// Threshold per channel index, raw codes.
    pub threshold: [f32; 2],
}

pub struct SpiDecoder {
    cfg: SpiConfig,
    clk: Line,
    data: Line,
    /// Sample index of the last clock edge (or of the first sample fed).
    last_edge: Option<u64>,
    /// A gap has been seen, so edges are at word boundaries.
    aligned: bool,
    in_word: bool,
    count: u32,
    value: u32,
    word_start: u64,
    next: u64,
}

impl SpiDecoder {
    pub fn new(cfg: SpiConfig) -> SpiDecoder {
        let clk = cfg.clk.min(1);
        let data = cfg.data.min(1);
        SpiDecoder {
            cfg: SpiConfig {
                clk,
                data,
                bits: cfg.bits.clamp(1, 32),
                gap_samples: cfg.gap_samples.max(1.0),
                ..cfg
            },
            clk: Line::new(cfg.threshold[clk]),
            data: Line::new(cfg.threshold[data]),
            last_edge: None,
            aligned: false,
            in_word: false,
            count: 0,
            value: 0,
            word_start: 0,
            next: 0,
        }
    }

    fn flush_incomplete(&mut self, out: &mut Vec<Annotation>) {
        if self.in_word && self.count > 0 {
            out.push(Annotation {
                start: self.word_start,
                end: self
                    .last_edge
                    .unwrap_or(self.word_start)
                    .max(self.word_start),
                code: code::SPI_INCOMPLETE,
                value: self.value,
            });
        }
        self.in_word = false;
        self.count = 0;
        self.value = 0;
    }
}

impl Decoder for SpiDecoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        if first_index != self.next {
            self.reset();
        }
        let (clk_data, dat_data) = (ch[self.cfg.clk], ch[self.cfg.data]);
        let n = if self.cfg.clk == self.cfg.data {
            0
        } else {
            clk_data.len().min(dat_data.len())
        };
        let gap = self.cfg.gap_samples;
        let sample_rising = self.cfg.cpol == self.cfg.cpha;
        let mut last = *self.last_edge.get_or_insert(first_index);
        for (k, (&c, &d)) in clk_data[..n].iter().zip(&dat_data[..n]).enumerate() {
            let i = first_index + k as u64;
            self.data.step(i, d);
            let edge = self.clk.step(i, c).is_some();
            let idle = (i - last) as f64 >= gap;
            if idle && self.in_word {
                self.flush_incomplete(out);
            }
            if !edge {
                continue;
            }
            if idle {
                self.aligned = true;
            }
            last = i;
            self.last_edge = Some(i);
            if !self.aligned {
                continue;
            }
            let (Some(rising), Some(bit)) = (self.clk.high, self.data.high) else {
                continue;
            };
            if !self.in_word {
                // Words begin on a leading edge (away from the idle level).
                if rising == self.cfg.cpol {
                    continue;
                }
                self.in_word = true;
                self.word_start = i;
                self.count = 0;
                self.value = 0;
            }
            if rising != sample_rising {
                continue;
            }
            let bit = u32::from(bit);
            if self.cfg.msb_first {
                self.value = (self.value << 1) | bit;
            } else {
                self.value |= bit << self.count;
            }
            self.count += 1;
            if self.count == self.cfg.bits {
                out.push(Annotation {
                    start: self.word_start,
                    end: i,
                    code: code::SPI_DATA,
                    value: self.value,
                });
                self.in_word = false;
                self.count = 0;
                self.value = 0;
            }
        }
        self.next = first_index + n as u64;
    }

    fn reset(&mut self) {
        self.clk.reset();
        self.data.reset();
        self.last_edge = None;
        self.aligned = false;
        self.in_word = false;
        self.count = 0;
        self.value = 0;
        self.next = 0;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{HIGH, LOW, feed_split, render2};
    use super::*;
    use proptest::prelude::*;

    /// Steps `(duration, clk, data)` for one word of `bits` bits at `h`
    /// samples per half clock.
    fn word(s: &mut Vec<(f64, bool, bool)>, h: f64, c: &SpiConfig, v: u32, bits: u32) {
        for k in 0..bits {
            let pos = if c.msb_first { c.bits - 1 - k } else { k };
            let b = (v >> pos) & 1 == 1;
            if c.cpha {
                s.push((h, !c.cpol, b));
                s.push((h, c.cpol, b));
            } else {
                s.push((h, c.cpol, b));
                s.push((h, !c.cpol, b));
            }
        }
        // Back to idle (CPHA = 0 ends on the active level).
        let last = s.last().is_some_and(|x| x.2);
        s.push((h, c.cpol, last));
    }

    fn cfg(cpol: bool, cpha: bool, bits: u32, msb_first: bool, gap: f64) -> SpiConfig {
        let t = f32::from(LOW + HIGH) / 2.0;
        SpiConfig {
            clk: 0,
            data: 1,
            cpol,
            cpha,
            bits,
            msb_first,
            gap_samples: gap,
            threshold: [t, t],
        }
    }

    #[test]
    fn incomplete_word() {
        let c = cfg(false, false, 8, true, 50.0);
        let h = 5.0;
        let mut s = vec![(100.0, false, false)];
        word(&mut s, h, &c, 0xA5, 8);
        s.push((100.0, false, true));
        word(&mut s, h, &c, 0xF0, 5); // cut after 5 bits: 11110
        s.push((100.0, false, false));
        word(&mut s, h, &c, 0x3C, 8);
        s.push((100.0, false, false));
        let [clk, dat] = render2(&s, 3, 9);
        let mut d = SpiDecoder::new(c);
        let got = feed_split(&mut d, [&clk, &dat], &[120, 333]);
        let items: Vec<(u16, u32)> = got.iter().map(|a| (a.code, a.value)).collect();
        assert_eq!(items, vec![(20, 0xA5), (21, 0b11110), (20, 0x3C)]);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(150))]

        #[test]
        fn random_traffic(
            groups in proptest::collection::vec(proptest::collection::vec(any::<u32>(), 1..5), 1..8),
            cpol in any::<bool>(), cpha in any::<bool>(),
            bits in 4u32..=16, msb_first in any::<bool>(),
            h in 5.0f64..15.0,
            noise in 0u8..15,
            cuts in proptest::collection::vec(0usize..20_000, 0..10),
            seed in any::<u64>(),
        ) {
            // Gap: 4 clocks; idle between groups: 6 clocks.
            let gap = 8.0 * h;
            let c = cfg(cpol, cpha, bits, msb_first, gap);
            let mask = if bits == 32 { u32::MAX } else { (1u32 << bits) - 1 };
            let mut s = vec![(gap * 1.5, cpol, false)];
            let mut want = Vec::new();
            for g in &groups {
                for &v in g {
                    word(&mut s, h, &c, v & mask, bits);
                    want.push(v & mask);
                }
                s.push((gap * 1.5, cpol, seed & 1 == 1));
            }
            let [clk, dat] = render2(&s, noise, seed);
            let mut d = SpiDecoder::new(c);
            let got = feed_split(&mut d, [&clk, &dat], &cuts);
            prop_assert!(got.iter().all(|a| a.code == code::SPI_DATA), "{:?}", got);
            let vals: Vec<u32> = got.iter().map(|a| a.value).collect();
            prop_assert_eq!(vals, want);
        }
    }
}
