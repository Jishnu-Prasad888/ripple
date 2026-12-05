//! PWM: one annotation per period, from one active edge to the next, with
//! the duty cycle in 0.01 % units. The pulse width follows from the span
//! and the duty (servo signals read it in µs).

use super::{Annotation, Decoder, Pulses, Segment, code, idx};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PwmConfig {
    pub channel: usize,
    /// Pulses are the low level.
    pub active_low: bool,
    pub threshold: f32,
}

pub struct PwmDecoder {
    cfg: PwmConfig,
    pulses: Pulses,
    /// The last active pulse.
    pulse: Option<Segment>,
}

impl PwmDecoder {
    pub fn new(cfg: PwmConfig) -> PwmDecoder {
        PwmDecoder {
            cfg: PwmConfig {
                channel: cfg.channel.min(1),
                ..cfg
            },
            pulses: Pulses::new(cfg.threshold),
            pulse: None,
        }
    }
}

impl Decoder for PwmDecoder {
    fn feed(&mut self, ch: [&[u8]; 2], first_index: u64, out: &mut Vec<Annotation>) {
        for (k, &s) in ch[self.cfg.channel].iter().enumerate() {
            let Some(seg) = self.pulses.step(first_index + k as u64, s) else {
                continue;
            };
            if seg.high != self.cfg.active_low {
                self.pulse = Some(seg);
            } else if let Some(p) = self.pulse.take() {
                // The idle stretch ends at the next active edge: one period.
                let period = seg.end - p.start;
                if period > 0.0 {
                    out.push(Annotation {
                        start: idx(p.start),
                        end: idx(seg.end),
                        code: code::PWM_PERIOD,
                        value: (10_000.0 * p.len() / period).round() as u32,
                    });
                }
            }
        }
    }

    fn reset(&mut self) {
        self.pulses.reset();
        self.pulse = None;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::testgen::{feed_split, render};
    use super::*;

    #[test]
    fn duty_per_period() {
        // 1 kHz at 1 MS/s: 1000 samples per period, duty 25 %, 50 %, 7.5 %.
        let mut v = vec![(300.0, false)];
        for d in [250.0, 500.0, 75.0] {
            v.extend([(d, true), (1000.0 - d, false)]);
        }
        v.push((10.0, true));
        let x = render(&v, 3, 1);
        let mut d = PwmDecoder::new(PwmConfig {
            channel: 0,
            active_low: false,
            threshold: 120.0,
        });
        let out = feed_split(&mut d, [&x, &[]], &[1500]);
        let duty: Vec<u32> = out.iter().map(|a| a.value).collect();
        assert_eq!(duty.len(), 3);
        for (got, want) in duty.iter().zip([2500, 5000, 750]) {
            assert!(got.abs_diff(want) <= 2, "{got} vs {want}");
        }
        assert!(out.iter().all(|a| (a.end - a.start).abs_diff(1000) <= 1));
    }
}
