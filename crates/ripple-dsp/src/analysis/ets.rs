//! Equivalent-time sampling: records of a repetitive signal, triggered at
//! random sub-sample phases, are interleaved on a grid `factor` times finer
//! than the sample period.

/// Fraction of the phase bins that must hold data before [`Ets::output`]
/// produces a trace.
pub const ETS_MIN_COVERAGE: f32 = 0.5;

/// ETS accumulator. Record sample `k` lies at time `k − phase` (in sample
/// periods) relative to the record's integer trigger sample, i.e. at fine
/// index `k·factor − round(phase·factor)`. Each fine point is the mean of
/// every sample that landed on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Ets {
    factor: usize,
    len: usize,
    sum: Vec<f64>,
    count: Vec<u32>,
    filled: Vec<bool>,
}

impl Ets {
    /// `factor` ≥ 1 fine points per sample, records of `len` samples.
    pub fn new(factor: usize, len: usize) -> Ets {
        let factor = factor.max(1);
        Ets {
            factor,
            len,
            sum: vec![0.0; factor * len],
            count: vec![0; factor * len],
            filled: vec![false; factor],
        }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Output length, `len · factor`.
    pub fn output_len(&self) -> usize {
        self.factor * self.len
    }

    /// Add a record. `phase` in `[0, 1)` is the trigger's fractional sample
    /// position within the record. Up to `len + 1` samples are used: sample
    /// `len` lands inside the last output sample period whenever the phase
    /// is not 0, so pass one extra sample to fill the end of the trace.
    /// Non-finite samples are skipped. No allocation.
    pub fn add(&mut self, x: &[f32], phase: f64) {
        if !phase.is_finite() {
            return;
        }
        let f = self.factor;
        let p = (phase.clamp(0.0, 1.0) * f as f64).round() as usize;
        self.filled[p % f] = true;
        let total = self.sum.len();
        for (k, &v) in x.iter().take(self.len + 1).enumerate() {
            let Some(j) = (k * f).checked_sub(p) else {
                continue;
            };
            if j < total && v.is_finite() {
                self.sum[j] += f64::from(v);
                self.count[j] += 1;
            }
        }
    }

    /// Fraction of the `factor` phase bins that have received a record.
    pub fn coverage(&self) -> f32 {
        self.filled.iter().filter(|&&b| b).count() as f32 / self.factor as f32
    }

    /// Write the interleaved trace (`len · factor` points, or fewer if
    /// `out` is shorter). Returns false, writing nothing, until the
    /// coverage reaches [`ETS_MIN_COVERAGE`]. Fine points without data are
    /// interpolated linearly from their neighbours (held at the ends).
    pub fn output(&self, out: &mut [f32]) -> bool {
        if self.coverage() < ETS_MIN_COVERAGE {
            return false;
        }
        let n = out.len().min(self.sum.len());
        let value = |j: usize| (self.sum[j] / f64::from(self.count[j])) as f32;
        let mut last: Option<usize> = None;
        for j in 0..n {
            if self.count[j] == 0 {
                continue;
            }
            let v = value(j);
            match last {
                None => out[..j].fill(v),
                Some(l) => {
                    let lv = value(l);
                    for (m, o) in out.iter_mut().enumerate().take(j).skip(l + 1) {
                        let f = (m - l) as f32 / (j - l) as f32;
                        *o = lv + (v - lv) * f;
                    }
                }
            }
            out[j] = v;
            last = Some(j);
        }
        match last {
            Some(l) => {
                let lv = value(l);
                out[l + 1..n].fill(lv);
                true
            }
            None => false,
        }
    }

    pub fn clear(&mut self) {
        self.sum.fill(0.0);
        self.count.fill(0);
        self.filled.fill(false);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn reconstructs_1mhz_sine_at_10x() {
        // 10 MS/s real rate, 1 MHz sine: 10 samples per period.
        let (fs, f, factor, len) = (10e6, 1e6, 10usize, 200usize);
        let sig = |t: f64| (TAU * f * t + 0.4).sin();
        let mut ets = Ets::new(factor, len);
        let mut out = vec![0.0f32; factor * len];
        assert!(!ets.output(&mut out));
        let mut rng = 0x1234_5678_9abc_def0u64;
        for _ in 0..200 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let phase = (rng >> 11) as f64 / (1u64 << 53) as f64;
            // Quantised to 8 bits over ±1.28 V.
            let x: Vec<f32> = (0..=len)
                .map(|k| ((sig((k as f64 - phase) / fs) * 100.0).round() / 100.0) as f32)
                .collect();
            ets.add(&x, phase);
        }
        assert!(ets.coverage() > 0.99);
        assert!(ets.output(&mut out));
        let mut err = 0.0f64;
        for (j, &v) in out.iter().enumerate() {
            let want = sig(j as f64 / factor as f64 / fs);
            err += (f64::from(v) - want).powi(2);
        }
        let rms = (err / out.len() as f64).sqrt();
        let rel = rms / std::f64::consts::FRAC_1_SQRT_2;
        assert!(rel < 0.02, "relative RMS error {rel}");
    }

    #[test]
    fn interpolates_gaps() {
        let mut ets = Ets::new(4, 3);
        ets.add(&[0.0, 4.0, 8.0], 0.0);
        // Sample k at time k − 0.5: fine index 4k − 2.
        ets.add(&[-2.0, 2.0, 6.0], 0.5);
        assert_eq!(ets.coverage(), 0.5);
        let mut out = [0.0f32; 12];
        assert!(ets.output(&mut out));
        // Fine points 0, 2, 4, 6, 8 are measured; the rest interpolated.
        assert_eq!(&out[..9], &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        assert_eq!(out[11], 8.0);
        ets.clear();
        assert_eq!(ets.coverage(), 0.0);
    }
}
