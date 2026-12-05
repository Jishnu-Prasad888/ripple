//! Amplitude and phase of a tone of known frequency (Bode plot, M11).
//!
//! A three-parameter least-squares sine fit (IEEE 1057): x[i] ≈
//! a·cos(ωi) + b·sin(ωi) + c over a whole number of periods. Unlike a single
//! DFT bin it is unbiased for any record length, and fitting the DC term
//! keeps an offset out of the amplitude.

use std::f64::consts::TAU;

/// Fit `A·sin(2π·freq_hz·t + φ) + c` to `x` sampled at `sample_rate`
/// (t = i / sample_rate). Returns `(A, φ)`, φ in radians in (−π, π].
///
/// Uses the largest whole number of periods in `x` (at least one).
/// Returns `None` if `x` holds less than one period or fewer than 8
/// samples, if the frequency is not below Nyquist, or if the inputs are
/// not finite.
pub fn tone(x: &[f32], freq_hz: f64, sample_rate: f64) -> Option<(f64, f64)> {
    if !(freq_hz > 0.0 && sample_rate > 0.0 && freq_hz.is_finite() && sample_rate.is_finite()) {
        return None;
    }
    if freq_hz >= sample_rate / 2.0 {
        return None;
    }
    let per_period = sample_rate / freq_hz;
    let periods = (x.len() as f64 / per_period).floor();
    if periods < 1.0 {
        return None;
    }
    let n = ((periods * per_period).round() as usize).min(x.len());
    if n < 8 {
        return None;
    }
    let w = TAU * freq_hz / sample_rate;
    // Normal equations for [a, b, c] with basis [cos, sin, 1].
    let (mut cc, mut ss, mut cs, mut c1, mut s1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let (mut xc, mut xs, mut x1) = (0.0, 0.0, 0.0);
    for (i, &v) in x[..n].iter().enumerate() {
        let v = f64::from(v);
        if !v.is_finite() {
            return None;
        }
        let (s, c) = (w * i as f64).sin_cos();
        cc += c * c;
        ss += s * s;
        cs += c * s;
        c1 += c;
        s1 += s;
        xc += v * c;
        xs += v * s;
        x1 += v;
    }
    let m = [[cc, cs, c1], [cs, ss, s1], [c1, s1, n as f64]];
    let [a, b, _c] = solve3(m, [xc, xs, x1])?;
    let amp = a.hypot(b);
    // a·cos + b·sin = A·sin(ωi + φ) with A·sin φ = a, A·cos φ = b.
    let phase = a.atan2(b);
    Some((amp, phase))
}

/// Gain (dB) and phase (degrees, in (−180, 180]) of `y` relative to `x`,
/// both containing a tone at `freq_hz`.
pub fn transfer(x: &[f32], y: &[f32], freq_hz: f64, sample_rate: f64) -> Option<(f64, f64)> {
    let (ax, px) = tone(x, freq_hz, sample_rate)?;
    let (ay, py) = tone(y, freq_hz, sample_rate)?;
    if ax <= 0.0 || ay <= 0.0 {
        return None;
    }
    let gain_db = 20.0 * (ay / ax).log10();
    Some((gain_db, wrap_degrees((py - px).to_degrees())))
}

/// Wrap an angle in degrees into (−180, 180].
pub fn wrap_degrees(d: f64) -> f64 {
    let r = d.rem_euclid(360.0);
    if r > 180.0 { r - 360.0 } else { r }
}

/// Solve a 3×3 linear system by Gaussian elimination with partial pivoting.
fn solve3(mut m: [[f64; 3]; 3], mut r: [f64; 3]) -> Option<[f64; 3]> {
    let scale = m
        .iter()
        .flatten()
        .fold(0.0f64, |acc, v| acc.max(v.abs()))
        .max(f64::MIN_POSITIVE);
    for col in 0..3 {
        let p = (col..3).max_by(|&i, &j| m[i][col].abs().total_cmp(&m[j][col].abs()))?;
        if m[p][col].abs() < 1e-12 * scale {
            return None;
        }
        m.swap(col, p);
        r.swap(col, p);
        for row in col + 1..3 {
            let f = m[row][col] / m[col][col];
            for k in col..3 {
                m[row][k] -= f * m[col][k];
            }
            r[row] -= f * r[col];
        }
    }
    let mut out = [0.0; 3];
    for row in (0..3).rev() {
        let mut v = r[row];
        for k in row + 1..3 {
            v -= m[row][k] * out[k];
        }
        out[row] = v / m[row][row];
    }
    out.iter().all(|v| v.is_finite()).then_some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::testsig::{sine, through_adc};

    fn f32s(v: &[f64]) -> Vec<f32> {
        v.iter().map(|&x| x as f32).collect()
    }

    #[test]
    fn exact_sine_any_phase_and_offset() {
        for &(f, phase, offset) in &[
            (1000.0, 0.0, 0.0),
            (1234.5, 1.0, 0.3),
            (60.0, -2.5, -1.0),
            (199_000.0, 3.0, 0.0),
        ] {
            let x = f32s(&sine(20_000, 1e6, f, 0.8, phase, offset));
            let (a, p) = tone(&x, f, 1e6).unwrap();
            assert!((a - 0.8).abs() < 1e-5, "{f}: amp {a}");
            assert!(
                (wrap_degrees((p - phase).to_degrees())).abs() < 1e-3,
                "{f}: phase {p}"
            );
        }
    }

    #[test]
    fn non_integer_periods_and_quantisation() {
        // 7.3 periods in the buffer; through the 8-bit ADC at ×10.
        let x = through_adc(&sine(7300, 1e6, 1000.0, 0.4, 0.7, 0.0));
        let (a, p) = tone(&x, 1000.0, 1e6).unwrap();
        assert!((a - 0.4).abs() / 0.4 < 0.005, "{a}");
        assert!((p - 0.7).abs().to_degrees() < 0.5, "{p}");
    }

    #[test]
    fn rejects_other_tones_and_noise() {
        // A strong 3rd harmonic and noise barely move the fundamental.
        let f = 1000.0;
        let base = sine(50_000, 1e6, f, 1.0, 0.2, 0.0);
        let h3 = sine(50_000, 1e6, 3.0 * f, 0.5, 1.1, 0.0);
        let mut seed = 7u64;
        let x: Vec<f32> = base
            .iter()
            .zip(&h3)
            .map(|(a, b)| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let noise = (seed % 1000) as f64 / 1000.0 - 0.5;
                (a + b + 0.1 * noise) as f32
            })
            .collect();
        let (a, p) = tone(&x, f, 1e6).unwrap();
        assert!((a - 1.0).abs() < 0.002, "{a}");
        assert!((p - 0.2).abs().to_degrees() < 0.2, "{p}");
    }

    #[test]
    fn transfer_of_known_gain_and_phase() {
        let x = f32s(&sine(10_000, 48_000.0, 440.0, 0.5, 0.0, 0.0));
        let y = f32s(&sine(10_000, 48_000.0, 440.0, 0.25, -0.5, 0.01));
        let (g, ph) = transfer(&x, &y, 440.0, 48_000.0).unwrap();
        assert!((g - 20.0 * 0.5f64.log10()).abs() < 1e-4, "{g}");
        assert!((ph + 0.5f64.to_degrees()).abs() < 1e-3, "{ph}");
    }

    #[test]
    fn degenerate_inputs() {
        assert!(
            tone(&[0.0; 100], 1000.0, 1e6).is_none(),
            "less than a period"
        );
        assert!(tone(&[0.0; 4], 250_000.0, 1e6).is_none(), "too few samples");
        assert!(
            tone(&[0.0; 1000], 600_000.0, 1e6).is_none(),
            "above Nyquist"
        );
        assert!(tone(&[f32::NAN; 2000], 1000.0, 1e6).is_none());
        assert_eq!(tone(&[0.0; 2000], 1000.0, 1e6).unwrap().0, 0.0);
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-180.0), 180.0);
    }
}
