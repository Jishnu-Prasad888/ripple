//! Bit-clock recovery and the eye diagram for NRZ signals.

/// Calls `f` with the interpolated time (fractional sample index) of every
/// transition of `x` through `threshold`. A transition is confirmed when
/// the signal leaves the band `threshold ± h` on the far side; its time is
/// the last crossing of `threshold` before that. Non-finite samples are
/// skipped.
fn transitions(x: &[f32], threshold: f32, h: f32, mut f: impl FnMut(f64)) {
    let mut state: Option<bool> = None;
    let mut prev = f32::NAN;
    let mut cross = 0.0f64;
    let interp = |p: f32, v: f32, i: usize| {
        let frac = if v != p {
            (threshold - p) / (v - p)
        } else {
            1.0
        };
        i as f64 - 1.0 + f64::from(frac)
    };
    for (i, &v) in x.iter().enumerate() {
        if !v.is_finite() {
            continue;
        }
        match state {
            Some(false) => {
                if prev < threshold && v >= threshold {
                    cross = interp(prev, v, i);
                }
                if v > threshold + h {
                    state = Some(true);
                    f(cross);
                }
            }
            Some(true) => {
                if prev >= threshold && v < threshold {
                    cross = interp(prev, v, i);
                }
                if v < threshold - h {
                    state = Some(false);
                    f(cross);
                }
            }
            None => {
                if v > threshold + h {
                    state = Some(true);
                } else if v < threshold - h {
                    state = Some(false);
                }
            }
        }
        prev = v;
    }
}

/// Finite min and max of `x`.
fn span(x: &[f32]) -> Option<(f32, f32)> {
    let (mn, mx) = x
        .iter()
        .filter(|v| v.is_finite())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), &v| {
            (a.min(v), b.max(v))
        });
    (mx > mn).then_some((mn, mx))
}

/// Hysteresis of the transition detector, as a fraction of the signal's
/// peak-to-peak span.
const HYST: f32 = 0.05;

/// Most cells one [`EyeDiagram::add`] call draws (about 10 ms); a longer
/// record contributes only its first part (thousands of overlaid bits,
/// plenty for the density).
pub const EYE_MAX_CELLS: usize = 4_000_000;

/// Bit rate (bits/s) of an NRZ signal sampled every `dt` seconds, from the
/// intervals between its transitions through `threshold`: the shortest
/// interval gives a first unit interval (UI); the mean of the intervals
/// shorter than 1.5 of it refines the UI; finally the UI is the total
/// span divided by the total number of UIs (each interval rounded to whole
/// UIs). Needs at least 4 transitions. No allocation (three passes).
pub fn recover_bit_rate(x: &[f32], dt: f64, threshold: f32) -> Option<f64> {
    let (mn, mx) = span(x)?;
    if dt.is_nan() || dt <= 0.0 || threshold <= mn || threshold >= mx {
        return None;
    }
    let h = HYST * (mx - mn);
    let mut last: Option<f64> = None;
    let mut min_iv = f64::INFINITY;
    let mut count = 0usize;
    transitions(x, threshold, h, |t| {
        if let Some(l) = last {
            min_iv = min_iv.min(t - l);
        }
        last = Some(t);
        count += 1;
    });
    if count < 4 || min_iv.is_nan() || min_iv <= 0.0 {
        return None;
    }
    let (mut s, mut c) = (0.0f64, 0u32);
    last = None;
    transitions(x, threshold, h, |t| {
        if let Some(l) = last {
            let iv = t - l;
            if iv < 1.5 * min_iv {
                s += iv;
                c += 1;
            }
        }
        last = Some(t);
    });
    let ui1 = s / f64::from(c.max(1));
    let (mut total, mut uis) = (0.0f64, 0.0f64);
    last = None;
    transitions(x, threshold, h, |t| {
        if let Some(l) = last {
            let iv = t - l;
            total += iv;
            uis += (iv / ui1).round().max(1.0);
        }
        last = Some(t);
    });
    let ui = total / uis;
    (ui > 0.0).then(|| 1.0 / (ui * dt))
}

/// Eye diagram: records folded onto two unit intervals, accumulated as a
/// density of `w × h` cells (row-major, row 0 = `v0`, the lowest voltage).
/// The horizontal axis spans −1 UI to +1 UI around a bit centre, so the
/// eye opening is centred and the crossings sit at ±0.5 UI. Each record is
/// aligned on its own transitions (circular mean of their phase within the
/// UI), and the trace between consecutive samples is drawn with linear
/// interpolation, so every column it passes through gets a count.
#[derive(Debug, Clone, PartialEq)]
pub struct EyeDiagram {
    w: usize,
    h: usize,
    v0: f32,
    v1: f32,
    counts: Vec<f32>,
}

impl EyeDiagram {
    pub fn new(w: usize, h: usize, v0: f32, v1: f32) -> EyeDiagram {
        let (w, h) = (w.max(2), h.max(1));
        EyeDiagram {
            w,
            h,
            v0,
            v1,
            counts: vec![0.0; w * h],
        }
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    /// Voltage of the bottom edge of row 0 and the top edge of the last row.
    pub fn range(&self) -> (f32, f32) {
        (self.v0, self.v1)
    }

    /// Fold a record sampled every `dt` seconds onto the eye, at
    /// `bit_rate` bits/s. Alignment uses the whole record; drawing stops
    /// after [`EYE_MAX_CELLS`] cells. Records without at least two
    /// transitions (no alignment) are ignored. No allocation.
    pub fn add(&mut self, x: &[f32], dt: f64, bit_rate: f64) {
        let ui = 1.0 / (bit_rate * dt);
        if !ui.is_finite() || ui <= 0.0 || self.v1.is_nan() || self.v1 <= self.v0 {
            return;
        }
        let Some((mn, mx)) = span(x) else {
            return;
        };
        let threshold = 0.5 * (mn + mx);
        // Phase of the transitions within the UI (circular mean).
        let (mut c, mut s, mut n) = (0.0f64, 0.0f64, 0u32);
        transitions(x, threshold, HYST * (mx - mn), |t| {
            let a = std::f64::consts::TAU * t / ui;
            c += a.cos();
            s += a.sin();
            n += 1;
        });
        if n < 2 || (c * c + s * s).sqrt() < 1e-6 * f64::from(n) {
            return;
        }
        let phi = s.atan2(c).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU * ui;
        let w = self.w as f64;
        let cols_per_ui = 0.5 * w;
        let step = cols_per_ui / ui;
        // Column of sample 0: bit centres at phi + (m + 0.5)·UI map to the
        // middle column.
        let u0 = -phi / ui - 0.5;
        let mut col = ((u0 + 1.0).rem_euclid(2.0)) * cols_per_ui;
        let scale = self.h as f32 / (self.v1 - self.v0);
        // Work budget: draw only the first part of a long record.
        let segments = (EYE_MAX_CELLS as f64 / step.max(1.0)) as usize;
        let x = &x[..x.len().min(segments.saturating_add(1))];
        for pair in x.windows(2) {
            let next = col + step;
            self.segment(col, next, pair[0], pair[1], scale);
            col = if next >= w { next - w } else { next };
        }
    }

    /// Draw the trace from column `ca` (value `va`) to `cb` (value `vb`);
    /// `cb` may run past the right edge, which wraps to the left.
    #[inline]
    fn segment(&mut self, ca: f64, cb: f64, va: f32, vb: f32, scale: f32) {
        if !(va.is_finite() && vb.is_finite()) || cb <= ca {
            return;
        }
        let w = self.w;
        let j0 = ca.ceil() as usize;
        let j1 = (cb.ceil() as usize).min(2 * w);
        if j1 <= j0 {
            return;
        }
        // Row coordinate at column j0 and its step per column.
        let dr = ((f64::from(vb - va) / (cb - ca)) as f32) * scale;
        let r0 = (va - self.v0) * scale + dr * (j0 as f64 - ca) as f32;
        let h = self.h as f32;
        let mut put = |cols: std::ops::Range<usize>, shift: usize, r: f32| -> f32 {
            let mut r = r;
            for j in cols {
                if r >= 0.0 && r < h {
                    let idx = r as usize * w + (j - shift);
                    if let Some(c) = self.counts.get_mut(idx) {
                        *c += 1.0;
                    }
                }
                r += dr;
            }
            r
        };
        let split = j1.min(w).max(j0);
        let r = put(j0..split, 0, r0);
        put(split..j1, w, r);
    }

    /// Multiply every count by `factor` (persistence decay).
    pub fn decay(&mut self, factor: f32) {
        for c in &mut self.counts {
            *c *= factor;
        }
    }

    /// `w·h` counts, row-major, row 0 = lowest voltage.
    pub fn counts(&self) -> &[f32] {
        &self.counts
    }

    pub fn clear(&mut self) {
        self.counts.fill(0.0);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Random NRZ at `spb` samples per bit, levels ±0.5, edges smoothed
    /// over 3 samples, uniform noise ±`noise`.
    fn nrz(bits: usize, spb: f64, noise: f32, seed: u64) -> Vec<f32> {
        let mut rng = seed | 1;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let pattern: Vec<bool> = (0..bits).map(|_| next() & 1 == 1).collect();
        let n = (bits as f64 * spb) as usize;
        let square: Vec<f32> = (0..n)
            .map(|k| {
                if pattern[(k as f64 / spb) as usize] {
                    0.5
                } else {
                    -0.5
                }
            })
            .collect();
        (0..n)
            .map(|k| {
                let a = square[k.saturating_sub(1)];
                let b = square[(k + 1).min(n - 1)];
                let u = (next() >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
                (a + square[k] + b) / 3.0 + 2.0 * noise * u
            })
            .collect()
    }

    #[test]
    fn bit_rate_within_1_percent() {
        let dt = 1e-6;
        for (spb, seed) in [(10.0, 1), (10.3, 2), (13.7, 3), (25.0, 4)] {
            let x = nrz(500, spb, 0.05, seed);
            let br = recover_bit_rate(&x, dt, 0.0).unwrap();
            let want = 1.0 / (spb * dt);
            assert!(
                ((br - want) / want).abs() < 0.01,
                "spb {spb}: {br} vs {want}"
            );
        }
        assert_eq!(recover_bit_rate(&[0.0; 100], dt, 0.0), None);
    }

    #[test]
    fn eye_is_open_and_centred() {
        let dt = 1e-6;
        let spb = 10.3;
        let (w, h) = (200usize, 64usize);
        let mut eye = EyeDiagram::new(w, h, -1.0, 1.0);
        for seed in 1..5 {
            let x = nrz(300, spb, 0.03, seed);
            let br = recover_bit_rate(&x, dt, 0.0).unwrap();
            eye.add(&x, dt, br);
        }
        let c = eye.counts();
        let col =
            |j: usize, rows: std::ops::Range<usize>| -> f32 { rows.map(|r| c[r * w + j]).sum() };
        // Middle rows (|v| < 0.25 V): empty across the centre of the eye,
        // busy at the crossings (±0.5 UI = columns 50 and 150).
        let mid = 24..40;
        for j in 85..115 {
            assert_eq!(col(j, mid.clone()), 0.0, "eye closed at column {j}");
        }
        assert!(col(50, mid.clone()) > 10.0);
        assert!(col(150, mid.clone()) > 10.0);
        // Both levels present at the centre.
        assert!(col(100, 44..52) > 50.0 && col(100, 12..20) > 50.0);
        let total: f32 = c.iter().sum();
        eye.decay(0.5);
        assert!((eye.counts().iter().sum::<f32>() - total / 2.0).abs() < 1e-3 * total);
        eye.clear();
        assert!(eye.counts().iter().all(|&v| v == 0.0));
    }
}
