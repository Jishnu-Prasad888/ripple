//! Magnitude spectrum for the FFT view.
//!
//! [`Spectrum`] plans a real FFT once and owns every buffer, so
//! [`Spectrum::process`] does not allocate. Output is single-sided, one
//! value per bin `k` at `k · df` Hz (`df = sample_rate / n`), in V RMS or
//! dBV (0 dBV = 1 V RMS), corrected for the window's coherent gain so a
//! sine's peak reads its true RMS amplitude. Averaging is done on power
//! (|X|²), which averages noise without biasing tones.

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Window {
    #[default]
    Hann,
    Hamming,
    Blackman,
    /// Flat-top (5-term, HFT-style): accurate amplitude, wide main lobe.
    Flattop,
    Rect,
}

impl Window {
    /// Cosine-sum coefficients `a0 - a1 cos + a2 cos - …`.
    fn coefficients(self) -> &'static [f64] {
        match self {
            Window::Rect => &[1.0],
            Window::Hann => &[0.5, 0.5],
            Window::Hamming => &[0.54, 0.46],
            Window::Blackman => &[0.42, 0.5, 0.08],
            Window::Flattop => &[
                0.215_578_95,
                0.416_631_58,
                0.277_263_158,
                0.083_578_947,
                0.006_947_368,
            ],
        }
    }

    /// Fill `w` with the periodic (DFT-even) window of length `w.len()`.
    pub fn fill(self, w: &mut [f32]) {
        let m = w.len() as f64;
        let a = self.coefficients();
        for (i, v) in w.iter_mut().enumerate() {
            let x = std::f64::consts::TAU * i as f64 / m;
            let mut s = 0.0;
            for (k, &c) in a.iter().enumerate() {
                let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                s += sign * c * (k as f64 * x).cos();
            }
            *v = s as f32;
        }
    }
}

/// Output units (`Settings.display.fft.scale`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scale {
    /// dBV: 20·log10(V RMS).
    #[default]
    Db,
    /// V RMS.
    Linear,
}

/// Spectrum averaging. Counts below 2 mean no averaging.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Averaging {
    #[default]
    None,
    /// Exponential with weight `1/n` (after a linear start-up over the
    /// first `n` frames, so the first frames are not biased to zero).
    Exponential(u32),
    /// True mean of the last `n` frames (stores `n` spectra).
    Frames(u32),
}

/// A spectral peak.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Peak {
    /// Interpolated frequency, Hz.
    pub freq: f64,
    /// Interpolated magnitude in the spectrum's current scale.
    pub magnitude: f32,
    /// Bin index of the local maximum.
    pub bin: usize,
}

/// Lowest reported level, dBV.
pub const DB_FLOOR: f32 = -200.0;

pub struct Spectrum {
    n: usize,
    window: Window,
    scale: Scale,
    averaging: Averaging,
    fft: Arc<dyn RealToComplex<f32>>,
    /// Window for the current input length (`win_len` samples).
    win: Vec<f32>,
    win_len: usize,
    /// Sum of the window over `win_len` samples (= len × coherent gain).
    win_sum: f64,
    input: Vec<f32>,
    spec: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    /// Averaged power per bin, V RMS².
    power: Vec<f32>,
    /// `Frames` averaging: ring of the last N power spectra and their sum.
    ring: Vec<f32>,
    ring_sum: Vec<f64>,
    ring_pos: usize,
    frames: u32,
    out: Vec<f32>,
    df: f64,
}

impl Spectrum {
    /// Plan an `n`-point FFT (n ≥ 2; powers of two are fastest).
    pub fn new(n: usize, window: Window) -> Spectrum {
        let n = n.max(2);
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(n);
        let bins = n / 2 + 1;
        let mut s = Spectrum {
            n,
            window,
            scale: Scale::Db,
            averaging: Averaging::None,
            input: fft.make_input_vec(),
            spec: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            win: vec![0.0; n],
            win_len: 0,
            win_sum: 0.0,
            power: vec![0.0; bins],
            ring: Vec::new(),
            ring_sum: Vec::new(),
            ring_pos: 0,
            frames: 0,
            out: vec![0.0; bins],
            df: 0.0,
        };
        s.prepare_window(n);
        s
    }

    /// FFT length.
    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// Number of output bins, `n/2 + 1`.
    pub fn bins(&self) -> usize {
        self.n / 2 + 1
    }

    /// Bin spacing of the last processed frame, Hz.
    pub fn df(&self) -> f64 {
        self.df
    }

    pub fn window(&self) -> Window {
        self.window
    }

    pub fn scale(&self) -> Scale {
        self.scale
    }

    /// Change the window; clears the average.
    pub fn set_window(&mut self, window: Window) {
        if window != self.window {
            self.window = window;
            let len = self.win_len;
            self.win_len = 0;
            self.prepare_window(len);
            self.reset();
        }
    }

    /// Change output units (no reset needed: averages are kept as power).
    pub fn set_scale(&mut self, scale: Scale) {
        self.scale = scale;
        self.render();
    }

    /// Change averaging; clears the average. `Frames(n)` allocates `n`
    /// spectra here, never in `process`.
    pub fn set_averaging(&mut self, averaging: Averaging) {
        if averaging == self.averaging {
            return;
        }
        self.averaging = averaging;
        let bins = self.bins();
        match averaging {
            Averaging::Frames(k) if k >= 2 => {
                self.ring = vec![0.0; bins * k as usize];
                self.ring_sum = vec![0.0; bins];
            }
            _ => {
                self.ring = Vec::new();
                self.ring_sum = Vec::new();
            }
        }
        self.reset();
    }

    /// Forget the average (call when the source or rate changes).
    pub fn reset(&mut self) {
        self.frames = 0;
        self.ring_pos = 0;
        self.power.fill(0.0);
        self.ring.fill(0.0);
        self.ring_sum.fill(0.0);
    }

    fn prepare_window(&mut self, len: usize) {
        let len = len.clamp(1, self.n);
        if len == self.win_len {
            return;
        }
        self.window.fill(&mut self.win[..len]);
        self.win_sum = self.win[..len].iter().map(|&w| f64::from(w)).sum();
        self.win_len = len;
    }

    /// Transform the most recent `n` samples of `x` (all of `x`, zero-padded,
    /// if shorter) and update the average. Returns the magnitudes, one per
    /// bin, in the current scale.
    pub fn process(&mut self, x: &[f32], sample_rate: f64) -> &[f32] {
        let n = self.n;
        let bins = self.bins();
        self.df = sample_rate / n as f64;
        let x = &x[x.len().saturating_sub(n)..];
        if x.is_empty() {
            return &self.out;
        }
        // Windowing a shorter record over its own length keeps the
        // amplitude correction exact; recomputed only when the length changes.
        self.prepare_window(x.len());
        let m = x.len();
        for ((d, &s), &w) in self.input[..m].iter_mut().zip(x).zip(&self.win[..m]) {
            *d = if s.is_finite() { s * w } else { 0.0 };
        }
        self.input[m..].fill(0.0);
        if self
            .fft
            .process_with_scratch(&mut self.input, &mut self.spec, &mut self.scratch)
            .is_err()
        {
            return &self.out;
        }

        // |X_k| / Σw is the peak amplitude for DC and Nyquist, half of it
        // elsewhere. Power in V RMS²: DC/Nyquist A², others (2A)²/2 = 2A².
        let norm = 1.0 / (self.win_sum * self.win_sum).max(f64::MIN_POSITIVE);
        self.frames = self.frames.saturating_add(1);
        let nyquist = if n % 2 == 0 { bins - 1 } else { usize::MAX };
        let avg = self.averaging;
        let frames = self.frames;
        let ring_frame = self.ring_pos * bins;
        for k in 0..bins {
            let c = self.spec[k];
            let mag2 = f64::from(c.re) * f64::from(c.re) + f64::from(c.im) * f64::from(c.im);
            let p = if k == 0 || k == nyquist {
                mag2 * norm
            } else {
                2.0 * mag2 * norm
            };
            let p32 = p as f32;
            match avg {
                Averaging::Exponential(len) if len >= 2 => {
                    let w = 1.0 / frames.min(len) as f32;
                    self.power[k] += (p32 - self.power[k]) * w;
                }
                Averaging::Frames(len) if len >= 2 => {
                    let slot = &mut self.ring[ring_frame + k];
                    self.ring_sum[k] += p - f64::from(*slot);
                    *slot = p32;
                    let count = frames.min(len);
                    self.power[k] = (self.ring_sum[k].max(0.0) / f64::from(count)) as f32;
                }
                _ => self.power[k] = p32,
            }
        }
        if let Averaging::Frames(len) = avg {
            if len >= 2 {
                self.ring_pos = (self.ring_pos + 1) % len as usize;
            }
        }
        self.render();
        &self.out
    }

    fn render(&mut self) {
        match self.scale {
            Scale::Linear => {
                for (o, &p) in self.out.iter_mut().zip(&self.power) {
                    *o = p.max(0.0).sqrt();
                }
            }
            Scale::Db => {
                for (o, &p) in self.out.iter_mut().zip(&self.power) {
                    *o = power_to_db(p);
                }
            }
        }
    }

    /// Magnitudes from the last `process`, in the current scale.
    pub fn magnitudes(&self) -> &[f32] {
        &self.out
    }

    /// Averaged power per bin, V RMS².
    pub fn power(&self) -> &[f32] {
        &self.power
    }

    /// The largest local maxima (DC excluded), strongest first, written to
    /// `out`; returns how many were found. Frequency and magnitude are
    /// refined by fitting a parabola to the log power of the peak bin and
    /// its neighbours.
    pub fn peaks(&self, out: &mut [Peak]) -> usize {
        let p = &self.power;
        let mut found = 0usize;
        if out.is_empty() || p.len() < 3 {
            return 0;
        }
        for k in 1..p.len() - 1 {
            if !(p[k] > p[k - 1] && p[k] >= p[k + 1] && p[k] > 0.0) {
                continue;
            }
            // Insertion into the sorted top-k list.
            let pos = out[..found]
                .iter()
                .position(|q| p[k] > p[q.bin])
                .unwrap_or(found);
            if pos >= out.len() {
                continue;
            }
            let end = found.min(out.len() - 1);
            out.copy_within(pos..end, pos + 1);
            out[pos] = Peak {
                freq: 0.0,
                magnitude: 0.0,
                bin: k,
            };
            found = (found + 1).min(out.len());
        }
        for q in &mut out[..found] {
            let k = q.bin;
            let floor = f64::from(f32::MIN_POSITIVE);
            let (a, b, c) = (
                f64::from(p[k - 1]).max(floor).ln(),
                f64::from(p[k]).max(floor).ln(),
                f64::from(p[k + 1]).max(floor).ln(),
            );
            let den = a - 2.0 * b + c;
            let delta = if den.abs() > 1e-12 {
                (0.5 * (a - c) / den).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let peak_ln = b - 0.25 * (a - c) * delta;
            let power = peak_ln.exp() as f32;
            q.freq = (k as f64 + delta) * self.df;
            q.magnitude = match self.scale {
                Scale::Linear => power.sqrt(),
                Scale::Db => power_to_db(power),
            };
        }
        found
    }
}

#[inline]
fn power_to_db(p: f32) -> f32 {
    if p > 0.0 {
        (10.0 * p.log10()).max(DB_FLOOR)
    } else {
        DB_FLOOR
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::testsig::sine;

    fn tone(n: usize, fs: f64, f: f64, peak: f64) -> Vec<f32> {
        sine(n, fs, f, peak, 0.4, 0.0)
            .into_iter()
            .map(|v| v as f32)
            .collect()
    }

    #[test]
    fn ten_khz_sine_is_minus_3_dbv() {
        let fs = 1e6;
        let n = 65_536;
        let x = tone(n, fs, 10_000.0, 1.0);
        for w in [
            Window::Hann,
            Window::Hamming,
            Window::Blackman,
            Window::Flattop,
            Window::Rect,
        ] {
            let mut s = Spectrum::new(n, w);
            s.process(&x, fs);
            let mut pk = [Peak::default(); 3];
            assert!(s.peaks(&mut pk) >= 1);
            let df = s.df();
            assert!((pk[0].freq - 10_000.0).abs() < df, "{w:?} f {}", pk[0].freq);
            let db = pk[0].magnitude;
            let tol = if w == Window::Rect { 4.0 } else { 0.5 };
            assert!((db + 3.0103).abs() < tol, "{w:?} {db} dBV");
        }
    }

    #[test]
    fn flattop_amplitude_is_exact_at_bin_level() {
        let fs = 1e6;
        let n = 8192;
        // Halfway between two bins: worst case scalloping.
        let df = fs / n as f64;
        let x = tone(n, fs, 100.5 * df, 0.5);
        let mut s = Spectrum::new(n, Window::Flattop);
        s.set_scale(Scale::Linear);
        let mags = s.process(&x, fs);
        let best = mags.iter().cloned().fold(0.0f32, f32::max);
        let want = 0.5 / 2f32.sqrt();
        assert!(((best - want) / want).abs() < 0.002, "{best} vs {want}");
    }

    #[test]
    fn dc_and_rect_bin_centred() {
        let n = 1024;
        let fs = 1024.0;
        let x: Vec<f32> = tone(n, fs, 64.0, 1.0).iter().map(|v| v + 0.25).collect();
        let mut s = Spectrum::new(n, Window::Rect);
        s.set_scale(Scale::Linear);
        let m = s.process(&x, fs).to_vec();
        assert!((m[0] - 0.25).abs() < 1e-4);
        assert!((m[64] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
        assert!(m[100] < 1e-4);
        assert_eq!(s.df(), 1.0);
    }

    #[test]
    fn short_record_is_zero_padded_with_correct_amplitude() {
        let fs = 1e6;
        let x = tone(3000, fs, 50_000.0, 1.0);
        let mut s = Spectrum::new(4096, Window::Flattop);
        s.process(&x, fs);
        let mut pk = [Peak::default(); 1];
        s.peaks(&mut pk);
        assert!((pk[0].magnitude + 3.01).abs() < 0.1, "{}", pk[0].magnitude);
    }

    #[test]
    fn averaging_reduces_noise_variance() {
        let n = 1024;
        let mut seed = 1u32;
        let mut noise = || {
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (f64::from(seed >> 8) / f64::from(1u32 << 24) - 0.5) as f32
                })
                .collect::<Vec<f32>>()
        };
        let spread = |m: &[f32]| {
            let v = &m[10..500];
            let mean = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
        };
        for avg in [Averaging::Exponential(16), Averaging::Frames(16)] {
            let mut single = Spectrum::new(n, Window::Hann);
            let mut many = Spectrum::new(n, Window::Hann);
            many.set_averaging(avg);
            let mut last_single = Vec::new();
            for _ in 0..32 {
                let x = noise();
                last_single = single.process(&x, 1.0).to_vec();
                many.process(&x, 1.0);
            }
            assert!(
                spread(many.magnitudes()) < 0.5 * spread(&last_single),
                "{avg:?}"
            );
        }
    }

    #[test]
    fn frames_average_is_exact_mean() {
        let n = 64;
        let mut s = Spectrum::new(n, Window::Rect);
        s.set_scale(Scale::Linear);
        s.set_averaging(Averaging::Frames(2));
        let a = tone(n, 64.0, 8.0, 1.0);
        let b = tone(n, 64.0, 8.0, 2.0);
        let z = vec![0.0f32; n];
        s.process(&a, 64.0);
        s.process(&b, 64.0);
        // Mean power of 0.5 and 2.0 V² = 1.25 → 1.118 V RMS.
        assert!((s.magnitudes()[8] - 1.25f32.sqrt()).abs() < 1e-4);
        s.process(&z, 64.0); // drops `a`
        assert!((s.magnitudes()[8] - 1.0).abs() < 1e-4);
        s.reset();
        s.process(&a, 64.0);
        assert!((s.magnitudes()[8] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
    }

    #[test]
    fn top_k_peaks_sorted() {
        let fs = 1e6;
        let n = 16_384;
        let x: Vec<f32> = tone(n, fs, 20_000.0, 1.0)
            .iter()
            .zip(tone(n, fs, 70_000.0, 0.3))
            .zip(tone(n, fs, 150_000.0, 0.1))
            .map(|((a, b), c)| a + b + c)
            .collect();
        let mut s = Spectrum::new(n, Window::Blackman);
        s.process(&x, fs);
        let mut pk = [Peak::default(); 3];
        assert_eq!(s.peaks(&mut pk), 3);
        let df = s.df();
        assert!((pk[0].freq - 20_000.0).abs() < 0.2 * df);
        assert!((pk[1].freq - 70_000.0).abs() < 0.2 * df);
        assert!((pk[2].freq - 150_000.0).abs() < 0.2 * df);
    }
}
