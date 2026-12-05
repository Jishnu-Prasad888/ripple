//! I²C decoder (7-bit addressing).
//!
//! An SDA edge while SCL is high both before and after the sample is a
//! start (falling) or stop (rising); everything else is clocked on SCL
//! rising edges, MSB first. After a start, the first byte is the address
//! (`addr7 << 1 | rw`); the 9th clock of every byte is the ACK (SDA low) or
//! NACK. Byte annotations run from the first bit's SCL rise to the sample
//! before the ACK clock; ACK/NACK from its SCL rise to its SCL fall.

use super::{Annotation, Decoder, Line, code};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct I2cConfig {
    /// Channel carrying SCL (0 or 1).
    pub scl: usize,
    /// Channel carrying SDA (0 or 1, not `scl`).
    pub sda: usize,
    /// Threshold per channel index, raw codes.
    pub threshold: [f32; 2],
}

pub struct I2cDecoder {
    cfg: I2cConfig,
    scl: Line,
    sda: Line,
    /// Inside a transaction (after a start, before a stop).
    active: bool,
    address_next: bool,
    bits: u32,
    byte: u32,
    byte_start: u64,
    /// ACK/NACK waiting for its SCL fall: (start, code).
    ack: Option<(u64, u16)>,
    next: u64,
}

impl I2cDecoder {
    pub fn new(cfg: I2cConfig) -> I2cDecoder {
        let scl = cfg.scl.min(1);
        let sda = cfg.sda.min(1);
        I2cDecoder {
            cfg: I2cConfig { scl, sda, ..cfg },
            scl: Line::new(cfg.threshold[scl]),
            sda: Line::new(cfg.threshold[sda]),
            active: false,
            address_next: false,
            bits: 0,
            byte: 0,
            byte_start: 0,
            ack: None,
            next: 0,
        }
    }

    fn flush_ack(&mut self, end: u64, out: &mut Vec<Annotation>) {
        if let Some((start, code)) = self.ack.take() {
            out.push(Annotation {
                start,
                end: end.max(start),
                code,
                value: 0,
            });
        }
    }
}

impl Decoder for I2cDecoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        if first_index != self.next {
            self.reset();
        }
        let (scl_data, sda_data) = (ch[self.cfg.scl], ch[self.cfg.sda]);
        let n = if self.cfg.scl == self.cfg.sda {
            0
        } else {
            scl_data.len().min(sda_data.len())
        };
        for (k, (&c, &d)) in scl_data[..n].iter().zip(&sda_data[..n]).enumerate() {
            let i = first_index + k as u64;
            let scl_was = self.scl.high;
            let scl_t = self.scl.step(i, c);
            let sda_t = self.sda.step(i, d);
            let (Some(scl), Some(sda)) = (self.scl.high, self.sda.high) else {
                continue;
            };
            if sda_t.is_some() && scl && scl_was == Some(true) {
                self.flush_ack(i, out);
                if sda {
                    if self.active {
                        out.push(Annotation {
                            start: i,
                            end: i,
                            code: code::I2C_STOP,
                            value: 0,
                        });
                    }
                    self.active = false;
                } else {
                    let code = if self.active {
                        code::I2C_REPEATED_START
                    } else {
                        code::I2C_START
                    };
                    out.push(Annotation {
                        start: i,
                        end: i,
                        code,
                        value: 0,
                    });
                    self.active = true;
                    self.address_next = true;
                    self.bits = 0;
                    self.byte = 0;
                }
                continue;
            }
            if scl_t.is_none() || !self.active {
                continue;
            }
            if !scl {
                self.flush_ack(i, out);
                continue;
            }
            // SCL rising: clock in a bit.
            if self.bits < 8 {
                if self.bits == 0 {
                    self.byte_start = i;
                }
                self.byte = (self.byte << 1) | u32::from(sda);
                self.bits += 1;
            } else {
                let code = if self.address_next {
                    code::I2C_ADDRESS
                } else {
                    code::I2C_DATA
                };
                out.push(Annotation {
                    start: self.byte_start,
                    end: i.saturating_sub(1).max(self.byte_start),
                    code,
                    value: self.byte,
                });
                let ack = if sda { code::I2C_NACK } else { code::I2C_ACK };
                self.ack = Some((i, ack));
                self.address_next = false;
                self.bits = 0;
                self.byte = 0;
            }
        }
        self.next = first_index + n as u64;
    }

    fn reset(&mut self) {
        self.scl.reset();
        self.sda.reset();
        self.active = false;
        self.address_next = false;
        self.bits = 0;
        self.byte = 0;
        self.ack = None;
        self.next = 0;
    }
}

/// Line steps `(duration, scl, sda)` for I²C traffic at `q` samples per
/// quarter clock: shared by the tests here and (as a pattern) by the
/// simulator's waveform.
#[cfg(test)]
pub(crate) mod bus {
    pub type Steps = Vec<(f64, bool, bool)>;

    pub fn start(s: &mut Steps, q: f64) {
        s.push((q, true, true));
        s.push((q, true, false));
        s.push((q, false, false));
    }

    pub fn repeated_start(s: &mut Steps, q: f64) {
        s.push((q, false, true));
        s.push((q, true, true));
        start(s, q);
    }

    /// Bit: SDA changes a quarter into the low phase, SCL high for half.
    pub fn bit(s: &mut Steps, q: f64, b: bool) {
        let prev = s.last().is_none_or(|x| x.2);
        s.push((q, false, prev));
        s.push((q, false, b));
        s.push((2.0 * q, true, b));
    }

    pub fn byte(s: &mut Steps, q: f64, v: u8, nack: bool) {
        for k in (0..8).rev() {
            bit(s, q, (v >> k) & 1 == 1);
        }
        bit(s, q, nack);
    }

    pub fn stop(s: &mut Steps, q: f64) {
        s.push((q, false, s.last().is_none_or(|x| x.2)));
        s.push((q, false, false));
        s.push((q, true, false));
        s.push((2.0 * q, true, true));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{HIGH, LOW, feed_split, render2};
    use super::*;
    use proptest::prelude::*;

    fn decoder(swap: bool) -> I2cDecoder {
        let t = f32::from(LOW + HIGH) / 2.0;
        I2cDecoder::new(I2cConfig {
            scl: usize::from(swap),
            sda: usize::from(!swap),
            threshold: [t, t],
        })
    }

    #[test]
    fn transaction() {
        let q = 3.0;
        let mut s = vec![(10.0, true, true)];
        bus::start(&mut s, q);
        bus::byte(&mut s, q, 0x50 << 1, false);
        bus::byte(&mut s, q, 0xA5, false);
        bus::repeated_start(&mut s, q);
        bus::byte(&mut s, q, (0x50 << 1) | 1, false);
        bus::byte(&mut s, q, 0x3C, true);
        bus::stop(&mut s, q);
        s.push((10.0, true, true));
        let [scl, sda] = render2(&s, 4, 7);
        let got = feed_split(&mut decoder(false), [&scl, &sda], &[50, 51, 200]);
        let items: Vec<(u16, u32)> = got.iter().map(|a| (a.code, a.value)).collect();
        assert_eq!(
            items,
            vec![
                (10, 0),
                (13, 0xA0),
                (15, 0),
                (14, 0xA5),
                (15, 0),
                (11, 0),
                (13, 0xA1),
                (15, 0),
                (14, 0x3C),
                (16, 0),
                (12, 0),
            ]
        );
        // Channels swapped.
        let got2 = feed_split(&mut decoder(true), [&sda, &scl], &[]);
        assert_eq!(got, got2);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn random_traffic(
            txs in proptest::collection::vec(
                (0u8..128, any::<bool>(), proptest::collection::vec((any::<u8>(), any::<bool>()), 0..6), any::<bool>(), any::<bool>()),
                1..8,
            ),
            q in 2.5f64..8.0,
            noise in 0u8..15,
            cuts in proptest::collection::vec(0usize..20_000, 0..10),
            seed in any::<u64>(),
        ) {
            let mut s = vec![(4.0 * q, true, true)];
            let mut want = Vec::new();
            for (k, (addr, rw, bytes, addr_nack, repeated)) in txs.iter().enumerate() {
                if *repeated && k > 0 {
                    bus::repeated_start(&mut s, q);
                    want.push((code::I2C_REPEATED_START, 0));
                } else {
                    if k > 0 {
                        bus::stop(&mut s, q);
                        want.push((code::I2C_STOP, 0));
                    }
                    bus::start(&mut s, q);
                    want.push((code::I2C_START, 0));
                }
                let a = (addr << 1) | u8::from(*rw);
                bus::byte(&mut s, q, a, *addr_nack);
                want.push((code::I2C_ADDRESS, u32::from(a)));
                want.push((if *addr_nack { code::I2C_NACK } else { code::I2C_ACK }, 0));
                for &(b, nack) in bytes {
                    bus::byte(&mut s, q, b, nack);
                    want.push((code::I2C_DATA, u32::from(b)));
                    want.push((if nack { code::I2C_NACK } else { code::I2C_ACK }, 0));
                }
            }
            bus::stop(&mut s, q);
            want.push((code::I2C_STOP, 0));
            s.push((4.0 * q, true, true));
            let [scl, sda] = render2(&s, noise, seed);
            let got = feed_split(&mut decoder(false), [&scl, &sda], &cuts);
            let items: Vec<(u16, u32)> = got.iter().map(|a| (a.code, a.value)).collect();
            prop_assert_eq!(items, want);
            for w in got.windows(2) {
                prop_assert!(w[0].start <= w[1].start && w[0].start <= w[0].end);
            }
        }
    }
}
