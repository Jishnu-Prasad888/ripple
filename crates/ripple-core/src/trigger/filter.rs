//! HF / LF reject on the trigger path: a one-pole filter with a 50 kHz
//! corner. HF reject outputs the low-pass; LF reject outputs the input minus
//! the low-pass, re-centred on code 128 (one-pole high-pass). The filter
//! state starts at the first sample, so there is no start-up step, and
//! carries across blocks. Output is rounded and clamped to 0–255.

use super::Reject;

/// Corner frequency of the reject filters, Hz.
pub const REJECT_CORNER_HZ: f64 = 50_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TriggerFilter {
    pub reject: Reject,
    /// Smoothing factor per sample, `1 - exp(-2π fc / fs)`.
    a: f32,
    y: f32,
    primed: bool,
}

impl TriggerFilter {
    pub fn new(reject: Reject, sample_rate_hz: f64) -> TriggerFilter {
        let a = if sample_rate_hz > 0.0 {
            1.0 - (-std::f64::consts::TAU * REJECT_CORNER_HZ / sample_rate_hz).exp()
        } else {
            1.0
        };
        TriggerFilter {
            reject,
            a: a.clamp(0.0, 1.0) as f32,
            y: 0.0,
            primed: false,
        }
    }

    /// Forget the filter state (call at a stream discontinuity).
    pub fn reset(&mut self) {
        self.primed = false;
    }

    /// Filter `input` into `out` (the first `min(len)` samples). No
    /// allocation.
    pub fn process(&mut self, input: &[u8], out: &mut [u8]) {
        let n = input.len().min(out.len());
        let (input, out) = (&input[..n], &mut out[..n]);
        if self.reject == Reject::None {
            out.copy_from_slice(input);
            return;
        }
        let Some(&first) = input.first() else {
            return;
        };
        if !self.primed {
            self.y = f32::from(first);
            self.primed = true;
        }
        let (a, mut y) = (self.a, self.y);
        match self.reject {
            Reject::Hf => {
                for (o, &x) in out.iter_mut().zip(input) {
                    y += a * (f32::from(x) - y);
                    *o = (y + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
            _ => {
                for (o, &x) in out.iter_mut().zip(input) {
                    let x = f32::from(x);
                    y += a * (x - y);
                    *o = (x - y + 128.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        self.y = y;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::trigger::{Edge, EdgeTrigger};
    use std::f64::consts::TAU;

    const FS: f64 = 10e6;

    /// 1 kHz sine (±60 codes) with a 1 MHz burst (±40 codes, 20 µs) starting
    /// at each rising zero crossing. Returns the codes and the burst
    /// windows.
    fn burst_signal(periods: usize) -> (Vec<u8>, Vec<(usize, usize)>) {
        let per = (FS / 1e3) as usize;
        let burst = 200;
        let mut windows = Vec::new();
        let data = (0..periods * per)
            .map(|k| {
                let t = k as f64 / FS;
                let mut v = 128.0 + 60.0 * (TAU * 1e3 * t).sin();
                if k % per < burst {
                    v += 40.0 * (TAU * 1e6 * t).sin();
                }
                v.round().clamp(0.0, 255.0) as u8
            })
            .collect();
        for p in 0..periods {
            windows.push((p * per, p * per + burst + 20));
        }
        (data, windows)
    }

    fn filtered(reject: Reject, data: &[u8], block: usize) -> Vec<u8> {
        let mut f = TriggerFilter::new(reject, FS);
        let mut out = vec![0u8; data.len()];
        for (i, o) in data.chunks(block).zip(out.chunks_mut(block)) {
            f.process(i, o);
        }
        out
    }

    #[test]
    fn hf_reject_ignores_burst() {
        let (data, _) = burst_signal(5);
        let mut raw = EdgeTrigger::new(Edge::Rising, 128.0, 5.0);
        assert!(raw.find_all(&data).len() > 5 * 10);
        let lp = filtered(Reject::Hf, &data, 4096);
        let mut t = EdgeTrigger::new(Edge::Rising, 128.0, 5.0);
        // One per 1 kHz period (the first crossing happens at k = 0, before
        // the trigger is armed).
        assert_eq!(t.find_all(&lp).len(), 4);
    }

    #[test]
    fn lf_reject_keeps_only_burst() {
        let (data, windows) = burst_signal(5);
        let hp = filtered(Reject::Lf, &data, 1000);
        let mut t = EdgeTrigger::new(Edge::Rising, 128.0, 5.0);
        let hits = t.find_all(&hp);
        assert!(hits.len() >= 5 * 15, "{}", hits.len());
        for h in hits {
            let i = h as usize;
            assert!(
                windows.iter().any(|&(a, b)| i >= a && i < b),
                "trigger outside a burst at {i}"
            );
        }
    }

    #[test]
    fn none_is_identity_and_split_invariant() {
        let (data, _) = burst_signal(1);
        assert_eq!(filtered(Reject::None, &data, 333), data);
        assert_eq!(
            filtered(Reject::Hf, &data, 333),
            filtered(Reject::Hf, &data, 10_000)
        );
        assert_eq!(
            filtered(Reject::Lf, &data, 7),
            filtered(Reject::Lf, &data, 10_000)
        );
    }
}
