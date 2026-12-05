//! Advanced analysis: harmonic distortion and noise (THD, SNR, SINAD,
//! ENOB), voltage histogram, bit-clock recovery and eye diagram, mask
//! testing and equivalent-time sampling (ETS).

mod ets;
mod eye;
pub mod mask;

pub use ets::Ets;
pub use eye::{EYE_MAX_CELLS, EyeDiagram, recover_bit_rate};

use crate::fft::{Spectrum, Window};

/// Distortion and noise of a single tone.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Harmonics {
    /// Frequency of the strongest spectral line (DC excluded), Hz.
    pub fundamental_hz: f64,
    /// Total harmonic distortion, harmonics 2..=10 below Nyquist, % of the
    /// fundamental's amplitude.
    pub thd_pct: f64,
    /// Fundamental power over noise (everything except DC, fundamental
    /// and harmonics), dB.
    pub snr_db: f64,
    /// Fundamental power over noise plus distortion, dB.
    pub sinad_db: f64,
    /// Effective number of bits, `(SINAD − 1.76) / 6.02`.
    pub enob: f64,
}

/// Longest record analysed (the most recent samples are used).
pub const HARMONICS_MAX_LEN: usize = 1 << 20;

/// Half-width of a spectral line in bins: the flat-top window's main lobe
/// is ±5 bins; one more bin catches the rest of the leakage.
const LOBE: usize = 6;

/// Highest harmonic included in THD.
const MAX_HARMONIC: usize = 10;

/// THD, SNR, SINAD and ENOB of the dominant tone in `x`, from one
/// flat-top-windowed FFT over the whole record (capped at
/// [`HARMONICS_MAX_LEN`]). Each line's power is the sum over ±6 bins; the
/// noise is the mean power of all remaining bins (DC region excluded),
/// extrapolated to the whole band. `None` if the record is too short (< 64
/// samples), has no tone, or the tone is within 6 bins of DC (fewer than
/// about 7 periods in the record). Allocates (FFT plan and buffers): meant
/// for the measurement rate, not per block.
pub fn harmonics(x: &[f32], sample_rate: f64) -> Option<Harmonics> {
    let x = &x[x.len().saturating_sub(HARMONICS_MAX_LEN)..];
    let n = x.len();
    if n < 64 || sample_rate.is_nan() || sample_rate <= 0.0 {
        return None;
    }
    let (sum, cnt) = x
        .iter()
        .filter(|v| v.is_finite())
        .fold((0.0f64, 0usize), |(s, c), &v| (s + f64::from(v), c + 1));
    if cnt == 0 {
        return None;
    }
    let mean = (sum / cnt as f64) as f32;
    let centred: Vec<f32> = x.iter().map(|&v| v - mean).collect();
    let mut spec = Spectrum::new(n, Window::Flattop);
    spec.process(&centred, sample_rate);
    let p = spec.power();
    let bins = p.len();
    let df = spec.df();
    if bins <= 2 * LOBE + 2 {
        return None;
    }
    let mut used = vec![false; bins];
    used[..=LOBE].fill(true);

    // Fundamental: strongest bin outside the DC region.
    let k0 = (LOBE + 1..bins)
        .max_by(|&a, &b| p[a].total_cmp(&p[b]))
        .filter(|&k| p[k] > 0.0)?;
    let line = |k: usize, used: &mut [bool]| -> f64 {
        let (a, b) = (k.saturating_sub(LOBE), (k + LOBE).min(bins - 1));
        let mut s = 0.0;
        for j in a..=b {
            if !used[j] {
                s += f64::from(p[j]);
                used[j] = true;
            }
        }
        s
    };
    // Power-weighted centroid of the main lobe refines the frequency.
    let (a, b) = (k0.saturating_sub(LOBE), (k0 + LOBE).min(bins - 1));
    let (mut wsum, mut psum) = (0.0f64, 0.0f64);
    for (j, &v) in p.iter().enumerate().take(b + 1).skip(a) {
        wsum += j as f64 * f64::from(v);
        psum += f64::from(v);
    }
    let k_f = if psum > 0.0 { wsum / psum } else { k0 as f64 };
    let f0 = k_f * df;
    let p1 = line(k0, &mut used);
    if p1 <= 0.0 {
        return None;
    }

    let mut ph = 0.0f64;
    for h in 2..=MAX_HARMONIC {
        let kh = k_f * h as f64;
        if kh >= (bins - 1) as f64 {
            break;
        }
        // The harmonic's own peak within ±2 bins of where it should be.
        let c = kh.round() as usize;
        let (a, b) = (c.saturating_sub(2), (c + 2).min(bins - 1));
        let peak = (a..=b).max_by(|&i, &j| p[i].total_cmp(&p[j])).unwrap_or(c);
        ph += line(peak, &mut used);
    }

    let (mut noise, mut free) = (0.0f64, 0usize);
    for (j, &v) in p.iter().enumerate() {
        if !used[j] {
            noise += f64::from(v);
            free += 1;
        }
    }
    if free == 0 {
        return None;
    }
    // Extrapolate the noise density over the bins taken by lines (but not
    // the DC region, which the mean removal and window suppress).
    let noise = noise / free as f64 * (bins - LOBE - 1) as f64;
    let db = |r: f64| 10.0 * r.max(1e-300).log10();
    let snr_db = db(p1 / noise);
    let sinad_db = db(p1 / (noise + ph));
    Some(Harmonics {
        fundamental_hz: f0,
        thd_pct: 100.0 * (ph / p1).sqrt(),
        snr_db,
        sinad_db,
        enob: (sinad_db - 1.76) / 6.02,
    })
}

/// Voltage histogram: `out[i]` counts the samples in `[v0 + i·dv, v0 +
/// (i+1)·dv)`. `out` is overwritten; samples outside the range and
/// non-finite samples are not counted. No allocation.
pub fn histogram(x: &[f32], v0: f32, dv: f32, out: &mut [u32]) {
    out.fill(0);
    let n = out.len();
    if n == 0 || !dv.is_finite() || dv <= 0.0 || !v0.is_finite() {
        return;
    }
    let inv = 1.0 / dv;
    let top = n as f32;
    for &v in x {
        let b = (v - v0) * inv;
        // NaN fails both comparisons.
        if b >= 0.0 && b < top {
            let i = (b as usize).min(n - 1);
            out[i] += 1;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    /// Deterministic Gaussian noise (Box–Muller on an LCG).
    fn gauss(seed: &mut u64) -> f64 {
        let mut u = || {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((*seed >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        let (a, b) = (u(), u());
        (-2.0 * a.ln()).sqrt() * (TAU * b).cos()
    }

    fn tone(n: usize, fs: f64, f: f64, amps: &[f64], sigma: f64, dc: f64) -> Vec<f32> {
        let mut seed = 42u64;
        (0..n)
            .map(|k| {
                let t = k as f64 / fs;
                let mut v = dc;
                for (h, &a) in amps.iter().enumerate() {
                    v += a * (TAU * f * (h + 1) as f64 * t + 0.3 * h as f64).sin();
                }
                (v + sigma * gauss(&mut seed)) as f32
            })
            .collect()
    }

    fn db(r: f64) -> f64 {
        10.0 * r.log10()
    }

    #[test]
    fn thd_snr_sinad_known_tone() {
        let (fs, f) = (1e6, 1234.5);
        // 1 % second and 0.5 % third harmonic, noise for 60 dB SNR.
        let a = 0.4;
        let p1 = a * a / 2.0;
        let sigma = (p1 / 1e6f64).sqrt();
        let x = tone(100_000, fs, f, &[a, 0.01 * a, 0.005 * a], sigma, 0.05);
        let h = harmonics(&x, fs).unwrap();
        let thd = 100.0 * (0.01f64.powi(2) + 0.005f64.powi(2)).sqrt();
        assert!(
            (h.fundamental_hz - f).abs() < 1.0,
            "f0 {}",
            h.fundamental_hz
        );
        assert!(
            (h.thd_pct - thd).abs() < 0.1,
            "thd {} want {thd}",
            h.thd_pct
        );
        assert!((h.snr_db - 60.0).abs() < 0.5, "snr {}", h.snr_db);
        let ph = p1 * (thd / 100.0).powi(2);
        let sinad = db(p1 / (sigma * sigma + ph));
        assert!(
            (h.sinad_db - sinad).abs() < 0.5,
            "sinad {} want {sinad}",
            h.sinad_db
        );
        assert!((h.enob - (sinad - 1.76) / 6.02).abs() < 0.1);
    }

    #[test]
    fn harmonics_noise_only_levels() {
        // Pure tone + noise for 40 dB, harmonic above Nyquist ignored.
        let fs = 1e6;
        let a = 1.0;
        let sigma = (a * a / 2.0 / 1e4f64).sqrt();
        let x = tone(65_536, fs, 97_000.0, &[a], sigma, 0.0);
        let h = harmonics(&x, fs).unwrap();
        assert!(h.thd_pct < 0.1, "thd {}", h.thd_pct);
        assert!((h.snr_db - 40.0).abs() < 0.5, "snr {}", h.snr_db);
        assert!((h.sinad_db - 40.0).abs() < 0.5);
        // High THD (10 %), little noise.
        let x = tone(65_536, fs, 10_000.0, &[a, 0.0, 0.1 * a], 1e-5, 0.0);
        let h = harmonics(&x, fs).unwrap();
        assert!((h.thd_pct - 10.0).abs() < 0.1, "thd {}", h.thd_pct);
        assert!((h.sinad_db - 20.0).abs() < 0.5, "sinad {}", h.sinad_db);
    }

    #[test]
    fn harmonics_not_measurable() {
        assert_eq!(harmonics(&[0.0; 10], 1e6), None);
        assert_eq!(harmonics(&[0.25; 4096], 1e6), None);
        assert_eq!(harmonics(&[f32::NAN; 4096], 1e6), None);
    }

    #[test]
    fn histogram_counts() {
        let x = [0.0f32, 0.05, 0.12, 0.15, 0.99, -0.01, 1.0, f32::NAN, 0.55];
        let mut out = [7u32; 10];
        histogram(&x, 0.0, 0.1, &mut out);
        assert_eq!(out, [2, 2, 0, 0, 0, 1, 0, 0, 0, 1]);
        // Everything in range: counts sum to the samples.
        let y: Vec<f32> = (0..1000).map(|k| (k as f32 * 0.37).sin()).collect();
        let mut h = vec![0u32; 64];
        histogram(&y, -1.0, 2.0 / 63.0, &mut h);
        assert_eq!(h.iter().sum::<u32>(), 1000);
    }
}
