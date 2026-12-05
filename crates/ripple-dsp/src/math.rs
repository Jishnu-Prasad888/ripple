//! Math channels, filters and acquisition-mode helpers: arithmetic between
//! channels, integrate/differentiate, first/second-order low/high-pass
//! biquads, software AC coupling, waveform averaging, high-resolution
//! (boxcar) decimation and peak detect.
//!
//! Everything writes into caller-owned slices; stateful pieces are structs
//! that allocate only when their configuration or record length changes.

use crate::decimate::{f32_minmax, raw_minmax};
use ripple_core::VoltLut;
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

/// Math channel operation (`Settings.math.op`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MathOp {
    #[default]
    Add,
    Sub,
    Mul,
    Div,
    Integrate,
    Differentiate,
    Lowpass,
    Highpass,
    /// A custom formula (`crate::formula`); the caller evaluates it.
    Formula,
}

impl MathOp {
    /// True if the operation uses both sources `a` and `b`.
    pub fn is_binary(self) -> bool {
        matches!(self, MathOp::Add | MathOp::Sub | MathOp::Mul | MathOp::Div)
    }
}

/// Divisors smaller than this (in volts) give NaN instead of a huge value.
pub const DIV_EPSILON: f32 = 1e-6;

/// `out = a + b` over the common length.
pub fn add(a: &[f32], b: &[f32], out: &mut [f32]) {
    for ((o, &x), &y) in out.iter_mut().zip(a).zip(b) {
        *o = x + y;
    }
}

/// `out = a - b`.
pub fn sub(a: &[f32], b: &[f32], out: &mut [f32]) {
    for ((o, &x), &y) in out.iter_mut().zip(a).zip(b) {
        *o = x - y;
    }
}

/// `out = a · b` (V²; shown as W into 1 Ω).
pub fn mul(a: &[f32], b: &[f32], out: &mut [f32]) {
    for ((o, &x), &y) in out.iter_mut().zip(a).zip(b) {
        *o = x * y;
    }
}

/// `out = a / b`; NaN where `|b| < DIV_EPSILON` (decimation skips NaN, so
/// those points simply don't draw).
pub fn div(a: &[f32], b: &[f32], out: &mut [f32]) {
    for ((o, &x), &y) in out.iter_mut().zip(a).zip(b) {
        *o = if y.abs() < DIV_EPSILON {
            f32::NAN
        } else {
            x / y
        };
    }
}

/// Cumulative trapezoidal integral, starting at 0, in V·s.
pub fn integrate(x: &[f32], dt: f64, out: &mut [f32]) {
    let mut acc = 0.0f64;
    let mut prev: Option<f64> = None;
    for (o, &v) in out.iter_mut().zip(x) {
        let v = f64::from(v);
        if let Some(p) = prev {
            acc += 0.5 * (p + v) * dt;
        }
        prev = Some(v);
        *o = acc as f32;
    }
}

/// Derivative in V/s: central differences inside, one-sided at the ends.
pub fn differentiate(x: &[f32], dt: f64, out: &mut [f32]) {
    let n = x.len().min(out.len());
    if n < 2 {
        out[..n].fill(0.0);
        return;
    }
    let inv = 1.0 / dt;
    out[0] = ((f64::from(x[1]) - f64::from(x[0])) * inv) as f32;
    out[n - 1] = ((f64::from(x[n - 1]) - f64::from(x[n - 2])) * inv) as f32;
    let half = 0.5 * inv;
    for i in 1..n - 1 {
        out[i] = ((f64::from(x[i + 1]) - f64::from(x[i - 1])) * half) as f32;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterKind {
    Lowpass,
    Highpass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterOrder {
    /// 6 dB/octave.
    First,
    /// Butterworth (Q = 1/√2), 12 dB/octave.
    #[default]
    Second,
}

/// A biquad IIR filter (transposed direct form II, f64 state so very low
/// cutoffs relative to the sample rate stay stable). Coefficients come from
/// the bilinear transform with frequency pre-warping, so the −3 dB point is
/// exactly at the cutoff.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    s1: f64,
    s2: f64,
}

impl Biquad {
    /// `cutoff_hz` is clamped into `(0, 0.49 · sample_rate)`.
    pub fn new(kind: FilterKind, order: FilterOrder, cutoff_hz: f64, sample_rate: f64) -> Biquad {
        let fc = cutoff_hz.clamp(sample_rate * 1e-9, sample_rate * 0.49);
        let k = (PI * fc / sample_rate).tan();
        let (b0, b1, b2, a1, a2) = match order {
            FilterOrder::First => {
                let a1 = (k - 1.0) / (k + 1.0);
                match kind {
                    FilterKind::Lowpass => {
                        let b = k / (1.0 + k);
                        (b, b, 0.0, a1, 0.0)
                    }
                    FilterKind::Highpass => {
                        let b = 1.0 / (1.0 + k);
                        (b, -b, 0.0, a1, 0.0)
                    }
                }
            }
            FilterOrder::Second => {
                let q = std::f64::consts::FRAC_1_SQRT_2;
                let norm = 1.0 / (1.0 + k / q + k * k);
                let a1 = 2.0 * (k * k - 1.0) * norm;
                let a2 = (1.0 - k / q + k * k) * norm;
                match kind {
                    FilterKind::Lowpass => {
                        let b = k * k * norm;
                        (b, 2.0 * b, b, a1, a2)
                    }
                    FilterKind::Highpass => (norm, -2.0 * norm, norm, a1, a2),
                }
            }
        };
        Biquad {
            b0,
            b1,
            b2,
            a1,
            a2,
            s1: 0.0,
            s2: 0.0,
        }
    }

    /// Clear the state (as if the input had been 0 forever).
    pub fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }

    /// Set the state as if the input had been `x0` forever, so a record's
    /// first samples don't show a start-up transient.
    pub fn prime(&mut self, x0: f32) {
        let x = f64::from(x0);
        let den = 1.0 + self.a1 + self.a2;
        let y = if den.abs() > 1e-300 {
            x * (self.b0 + self.b1 + self.b2) / den
        } else {
            0.0
        };
        self.s2 = self.b2 * x - self.a2 * y;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
    }

    #[inline]
    pub fn step(&mut self, x: f32) -> f32 {
        let x = f64::from(x);
        let y = self.b0 * x + self.s1;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y as f32
    }

    /// Filter `x` into `out`, continuing from the current state.
    pub fn process(&mut self, x: &[f32], out: &mut [f32]) {
        for (o, &v) in out.iter_mut().zip(x) {
            *o = self.step(v);
        }
    }

    pub fn process_in_place(&mut self, x: &mut [f32]) {
        for v in x {
            *v = self.step(*v);
        }
    }

    /// Filter one self-contained record (e.g. a triggered capture): prime on
    /// the first sample, then filter.
    pub fn process_record(&mut self, x: &[f32], out: &mut [f32]) {
        if let Some(&x0) = x.first() {
            self.prime(x0);
        }
        self.process(x, out);
    }
}

/// Settings for one math channel computation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MathConfig {
    pub op: MathOp,
    /// Used by `Lowpass`/`Highpass`.
    pub cutoff_hz: f64,
    pub order: FilterOrder,
}

/// Compute a math channel over one record. `b` is ignored by unary ops.
/// Filters start primed on the record's first sample (records are not
/// contiguous, so no state carries between calls).
pub fn compute(cfg: &MathConfig, a: &[f32], b: &[f32], dt: f64, out: &mut [f32]) {
    match cfg.op {
        MathOp::Add => add(a, b, out),
        MathOp::Sub => sub(a, b, out),
        MathOp::Mul => mul(a, b, out),
        MathOp::Div => div(a, b, out),
        MathOp::Integrate => integrate(a, dt, out),
        MathOp::Differentiate => differentiate(a, dt, out),
        MathOp::Lowpass | MathOp::Highpass => {
            let kind = if cfg.op == MathOp::Lowpass {
                FilterKind::Lowpass
            } else {
                FilterKind::Highpass
            };
            Biquad::new(kind, cfg.order, cfg.cutoff_hz, 1.0 / dt).process_record(a, out);
        }
        MathOp::Formula => out.fill(f32::NAN),
    }
}

/// Software AC coupling for a self-contained record: subtract its mean.
/// Returns the removed mean. NaN samples are left as they are.
pub fn remove_dc(x: &mut [f32]) -> f32 {
    let (mut sum, mut n) = (0.0f64, 0usize);
    for &v in x.iter() {
        if v.is_finite() {
            sum += f64::from(v);
            n += 1;
        }
    }
    if n == 0 {
        return 0.0;
    }
    let mean = (sum / n as f64) as f32;
    for v in x.iter_mut() {
        *v -= mean;
    }
    mean
}

/// Cut-off of the streaming software AC coupling, Hz (similar to a scope's
/// hardware AC coupling corner).
pub const AC_CUTOFF_HZ: f64 = 10.0;

/// Software AC coupling for a continuous stream (roll mode): a first-order
/// high-pass at `AC_CUTOFF_HZ` whose state carries across blocks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcCoupler {
    filter: Biquad,
    primed: bool,
}

impl AcCoupler {
    pub fn new(sample_rate: f64) -> AcCoupler {
        AcCoupler {
            filter: Biquad::new(
                FilterKind::Highpass,
                FilterOrder::First,
                AC_CUTOFF_HZ,
                sample_rate,
            ),
            primed: false,
        }
    }

    /// Call at a stream discontinuity.
    pub fn reset(&mut self) {
        self.filter.reset();
        self.primed = false;
    }

    pub fn process(&mut self, x: &[f32], out: &mut [f32]) {
        if !self.primed {
            if let Some(&x0) = x.first() {
                self.filter.prime(x0);
                self.primed = true;
            }
        }
        self.filter.process(x, out);
    }
}

/// Waveform averaging (acquisition mode "average").
///
/// The first `n` records are averaged exactly (cumulative mean); after that
/// each new record is blended in with weight `1/n` (the "stable"
/// exponential average bench scopes use). This approximates an N-record
/// running mean without storing N records. Call `reset` on any settings
/// change; a change of record length resets automatically.
#[derive(Debug, Clone, Default)]
pub struct WaveformAverager {
    avg: Vec<f32>,
    count: u32,
    n: u32,
}

impl WaveformAverager {
    pub fn new(n: u32) -> WaveformAverager {
        WaveformAverager {
            avg: Vec::new(),
            count: 0,
            n: n.max(1),
        }
    }

    /// Change the number of averages (resets if it differs).
    pub fn set_averages(&mut self, n: u32) {
        let n = n.max(1);
        if n != self.n {
            self.n = n;
            self.reset();
        }
    }

    pub fn reset(&mut self) {
        self.count = 0;
    }

    /// Records averaged so far (saturates at `n`).
    pub fn count(&self) -> u32 {
        self.count
    }

    /// Add a record and return the current average.
    pub fn push(&mut self, x: &[f32]) -> &[f32] {
        if self.avg.len() != x.len() {
            self.avg.clear();
            self.avg.resize(x.len(), 0.0);
            self.count = 0;
        }
        if self.count == 0 {
            self.avg.copy_from_slice(x);
            self.count = 1;
            return &self.avg;
        }
        self.count = (self.count + 1).min(self.n);
        let w = 1.0 / self.count as f32;
        for (a, &v) in self.avg.iter_mut().zip(x) {
            *a += (v - *a) * w;
        }
        &self.avg
    }

    pub fn average(&self) -> &[f32] {
        &self.avg
    }
}

/// Effective resolution gained by averaging `k` samples: ½·log2(k) bits.
///
/// Holds when the noise is at least ~1 LSB and uncorrelated between
/// samples (true for the 6022BE's front end at the ×1–×10 gains); averaging
/// also low-passes the signal to about `sample_rate / k`. Examples: k = 4 →
/// +1 bit (9 bits), k = 16 → +2 bits, k = 256 → +4 bits (12 bits).
pub fn hires_bits_gained(k: usize) -> f64 {
    0.5 * (k.max(1) as f64).log2()
}

/// High-resolution mode: average each run of `k` raw codes and convert to
/// volts. Writes `raw.len() / k` values (fewer if `out` is shorter) and
/// returns the count. The LUT is linear, so the mean code maps exactly.
pub fn hires_u8(raw: &[u8], lut: &VoltLut, k: usize, out: &mut [f32]) -> usize {
    let k = k.max(1);
    let v0 = lut.volts(0);
    let scale = lut.lsb() / k as f32;
    let mut n = 0;
    for (o, c) in out.iter_mut().zip(raw.chunks_exact(k)) {
        let s: u32 = c.iter().map(|&v| u32::from(v)).sum();
        *o = v0 + s as f32 * scale;
        n += 1;
    }
    n
}

/// High-resolution mode on volts: mean of each run of `k` samples.
pub fn hires_f32(x: &[f32], k: usize, out: &mut [f32]) -> usize {
    let k = k.max(1);
    let mut n = 0;
    for (o, c) in out.iter_mut().zip(x.chunks_exact(k)) {
        let s: f64 = c.iter().map(|&v| f64::from(v)).sum();
        *o = (s / k as f64) as f32;
        n += 1;
    }
    n
}

/// Peak detect: min and max code of each run of `k` samples (a trailing
/// partial run included). Returns the number of runs written.
pub fn peak_detect_u8(raw: &[u8], k: usize, min: &mut [u8], max: &mut [u8]) -> usize {
    let k = k.max(1);
    let mut n = 0;
    for ((lo, hi), c) in min.iter_mut().zip(max.iter_mut()).zip(raw.chunks(k)) {
        (*lo, *hi) = raw_minmax(c);
        n += 1;
    }
    n
}

/// Peak detect on volts (NaN ignored; an all-NaN run gives NaN).
pub fn peak_detect_f32(x: &[f32], k: usize, min: &mut [f32], max: &mut [f32]) -> usize {
    let k = k.max(1);
    let mut n = 0;
    for ((lo, hi), c) in min.iter_mut().zip(max.iter_mut()).zip(x.chunks(k)) {
        let (a, b) = f32_minmax(c);
        (*lo, *hi) = if a <= b { (a, b) } else { (f32::NAN, f32::NAN) };
        n += 1;
    }
    n
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::testsig::{lut_x10, sine};

    fn sine32(n: usize, fs: f64, f: f64, peak: f64) -> Vec<f32> {
        sine(n, fs, f, peak, 0.0, 0.0)
            .into_iter()
            .map(|v| v as f32)
            .collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn arithmetic() {
        let a = [1.0, 2.0, 3.0];
        let b = [0.5, 0.0, -1.0];
        let mut o = [0.0; 3];
        add(&a, &b, &mut o);
        assert_eq!(o, [1.5, 2.0, 2.0]);
        sub(&a, &b, &mut o);
        assert_eq!(o, [0.5, 2.0, 4.0]);
        mul(&a, &b, &mut o);
        assert_eq!(o, [0.5, 0.0, -3.0]);
        div(&a, &b, &mut o);
        assert_eq!(o[0], 2.0);
        assert!(o[1].is_nan());
        assert_eq!(o[2], -3.0);
    }

    #[test]
    fn integrate_and_differentiate_sine() {
        let fs = 1e6;
        let dt = 1.0 / fs;
        let f = 1000.0;
        let x = sine32(5000, fs, f, 1.0);
        let mut d = vec![0.0; x.len()];
        differentiate(&x, dt, &mut d);
        // d/dt sin(ωt) = ω cos(ωt): amplitude ω.
        let w = std::f64::consts::TAU * f;
        assert!(((rms(&d[1..4999]) * 2f64.sqrt()) / w - 1.0).abs() < 1e-3);
        let mut i = vec![0.0; x.len()];
        integrate(&x, dt, &mut i);
        // ∫ sin = (1 - cos)/ω: ranges 0 … 2/ω.
        let max = i.iter().cloned().fold(f32::MIN, f32::max);
        assert!((f64::from(max) * w / 2.0 - 1.0).abs() < 1e-3);
        assert_eq!(i[0], 0.0);
    }

    fn gain_at(kind: FilterKind, order: FilterOrder, fc: f64, f: f64) -> f64 {
        let fs = 1e6;
        let x = sine32(200_000, fs, f, 1.0);
        let mut y = vec![0.0; x.len()];
        Biquad::new(kind, order, fc, fs).process(&x, &mut y);
        rms(&y[100_000..]) / rms(&x[100_000..])
    }

    #[test]
    fn filter_responses() {
        let m3 = std::f64::consts::FRAC_1_SQRT_2;
        for order in [FilterOrder::First, FilterOrder::Second] {
            for kind in [FilterKind::Lowpass, FilterKind::Highpass] {
                let g = gain_at(kind, order, 10_000.0, 10_000.0);
                assert!((g - m3).abs() < 0.01, "{kind:?} {order:?} {g}");
            }
        }
        // A decade into the stop band: −20 dB (first) and −40 dB (second).
        let g1 = gain_at(FilterKind::Lowpass, FilterOrder::First, 1000.0, 10_000.0);
        let g2 = gain_at(FilterKind::Lowpass, FilterOrder::Second, 1000.0, 10_000.0);
        assert!((20.0 * g1.log10() + 20.0).abs() < 0.5, "{g1}");
        assert!((20.0 * g2.log10() + 40.0).abs() < 0.5, "{g2}");
        let h2 = gain_at(FilterKind::Highpass, FilterOrder::Second, 10_000.0, 1000.0);
        assert!((20.0 * h2.log10() + 40.0).abs() < 0.5, "{h2}");
    }

    #[test]
    fn primed_filter_has_no_transient() {
        let x = vec![0.7f32; 100];
        let mut y = vec![0.0; 100];
        Biquad::new(FilterKind::Lowpass, FilterOrder::Second, 100.0, 1e6)
            .process_record(&x, &mut y);
        assert!(y.iter().all(|&v| (v - 0.7).abs() < 1e-5));
        Biquad::new(FilterKind::Highpass, FilterOrder::First, 100.0, 1e6)
            .process_record(&x, &mut y);
        assert!(y.iter().all(|&v| v.abs() < 1e-5));
    }

    #[test]
    fn compute_dispatch() {
        let a = [1.0f32, 2.0];
        let b = [3.0f32, 4.0];
        let mut o = [0.0; 2];
        let cfg = MathConfig {
            op: MathOp::Sub,
            cutoff_hz: 1.0,
            order: FilterOrder::Second,
        };
        compute(&cfg, &a, &b, 1.0, &mut o);
        assert_eq!(o, [-2.0, -2.0]);
        assert!(MathOp::Div.is_binary() && !MathOp::Lowpass.is_binary());
    }

    #[test]
    fn ac_coupling() {
        let mut x: Vec<f32> = sine32(1000, 1000.0, 10.0, 1.0)
            .iter()
            .map(|v| v + 2.0)
            .collect();
        let m = remove_dc(&mut x);
        assert!((m - 2.0).abs() < 1e-4);
        assert!(x.iter().sum::<f32>().abs() < 1e-2);

        let fs = 100_000.0;
        let x: Vec<f32> = sine32(100_000, fs, 1000.0, 1.0)
            .iter()
            .map(|v| v + 1.5)
            .collect();
        let mut ac = AcCoupler::new(fs);
        let mut y = vec![0.0; x.len()];
        for (xc, yc) in x.chunks(1000).zip(y.chunks_mut(1000)) {
            ac.process(xc, yc);
        }
        let tail = &y[50_000..];
        let mean = tail.iter().map(|&v| f64::from(v)).sum::<f64>() / tail.len() as f64;
        assert!(mean.abs() < 0.01, "{mean}");
        assert!((rms(tail) * 2f64.sqrt() - 1.0).abs() < 0.01);
    }

    #[test]
    fn averaging() {
        let mut av = WaveformAverager::new(4);
        assert_eq!(av.push(&[4.0, 0.0]), &[4.0, 0.0]);
        assert_eq!(av.push(&[0.0, 4.0]), &[2.0, 2.0]);
        av.push(&[2.0, 2.0]);
        av.push(&[2.0, 2.0]);
        assert_eq!(av.count(), 4);
        assert_eq!(av.average(), &[2.0, 2.0]);
        // Steady state: weight 1/4.
        av.push(&[6.0, 6.0]);
        assert_eq!(av.average(), &[3.0, 3.0]);
        // Length change resets.
        assert_eq!(av.push(&[1.0]), &[1.0]);
        av.set_averages(8);
        assert_eq!(av.count(), 0);
    }

    #[test]
    fn hires_gains_resolution() {
        assert_eq!(hires_bits_gained(4), 1.0);
        assert_eq!(hires_bits_gained(256), 4.0);
        let lut = lut_x10();
        // Codes 128 and 129 alternating → mean code 128.5.
        let raw: Vec<u8> = (0..64).map(|i| 128 + (i % 2) as u8).collect();
        let mut out = [0.0; 8];
        assert_eq!(hires_u8(&raw, &lut, 16, &mut out), 4);
        let want = lut.volts(128) + 0.5 * lut.lsb();
        assert!((out[0] - want).abs() < 1e-7);
        let x: Vec<f32> = raw.iter().map(|&r| lut.volts(r)).collect();
        assert_eq!(hires_f32(&x, 16, &mut out), 4);
        assert!((out[3] - want).abs() < 1e-6);
    }

    #[test]
    fn peak_detect() {
        let raw = [5u8, 9, 1, 7, 3];
        let (mut mn, mut mx) = ([0u8; 4], [0u8; 4]);
        assert_eq!(peak_detect_u8(&raw, 2, &mut mn, &mut mx), 3);
        assert_eq!((&mn[..3], &mx[..3]), (&[5, 1, 3][..], &[9, 7, 3][..]));
        let x = [1.0f32, -1.0, f32::NAN, f32::NAN];
        let (mut a, mut b) = ([0.0f32; 2], [0.0f32; 2]);
        assert_eq!(peak_detect_f32(&x, 2, &mut a, &mut b), 2);
        assert_eq!((a[0], b[0]), (-1.0, 1.0));
        assert!(a[1].is_nan() && b[1].is_nan());
    }
}
