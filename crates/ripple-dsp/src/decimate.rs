//! Screen-width reduction of a record: min/max decimation when many samples
//! fall in each pixel column, interpolation when fewer samples than columns
//! are visible, and the real sample points for the "Samples" section.
//!
//! The view is a window `[start, start + len)` in fractional sample indices
//! of the record (index 0 = first sample). It is split into `columns` equal
//! columns: column `i` covers `[start + i·spc, start + (i+1)·spc)` with
//! `spc = len / columns`, and owns every integer sample index in that range.
//! Column centres are at `start + (i + 0.5)·spc`, matching the frame header's
//! `t_start` ("centre of column 0").
//!
//! Nothing here allocates: outputs are caller-owned slices, or a `Vec` whose
//! capacity is reused across calls.

use ripple_core::VoltLut;
use serde::{Deserialize, Serialize};

/// How a trace is drawn when fewer samples than columns are visible
/// (`Settings.display.interpolation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpolation {
    /// Windowed-sinc (Lanczos, 16 taps) reconstruction.
    #[default]
    Sinc,
    /// Straight lines between samples.
    Linear,
    /// The UI draws the real samples as dots; the trace itself is linear.
    Dots,
}

/// Half-width of the Lanczos kernel; the kernel uses `2 * LANCZOS_A` taps.
pub const LANCZOS_A: usize = 8;

/// Lane count for the min/max reductions. Wide enough for AVX2 on `u8`.
const LANES_U8: usize = 32;
const LANES_F32: usize = 16;

/// Min and max raw code in `raw`; `(255, 0)` for an empty slice.
#[inline]
pub fn raw_minmax(raw: &[u8]) -> (u8, u8) {
    let mut mn = [u8::MAX; LANES_U8];
    let mut mx = [u8::MIN; LANES_U8];
    let chunks = raw.chunks_exact(LANES_U8);
    let rem = chunks.remainder();
    for c in chunks {
        for j in 0..LANES_U8 {
            mn[j] = mn[j].min(c[j]);
            mx[j] = mx[j].max(c[j]);
        }
    }
    let mut lo = u8::MAX;
    let mut hi = u8::MIN;
    for j in 0..LANES_U8 {
        lo = lo.min(mn[j]);
        hi = hi.max(mx[j]);
    }
    for &v in rem {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    (lo, hi)
}

/// Min and max of `data`, ignoring NaN; `(+inf, -inf)` if there is none.
#[inline]
pub fn f32_minmax(data: &[f32]) -> (f32, f32) {
    let mut mn = [f32::INFINITY; LANES_F32];
    let mut mx = [f32::NEG_INFINITY; LANES_F32];
    let chunks = data.chunks_exact(LANES_F32);
    let rem = chunks.remainder();
    for c in chunks {
        for j in 0..LANES_F32 {
            // f32::min/max ignore NaN and benchmark fastest here.
            mn[j] = mn[j].min(c[j]);
            mx[j] = mx[j].max(c[j]);
        }
    }
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for j in 0..LANES_F32 {
        lo = lo.min(mn[j]);
        hi = hi.max(mx[j]);
    }
    for &v in rem {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    (lo, hi)
}

/// Integer sample range `[lo, hi)` owned by column `i`, clamped to `0..n`.
#[inline]
fn column_range(start: f64, spc: f64, i: usize, n: usize) -> (usize, usize) {
    let edge = |i: usize| {
        let e = (start + i as f64 * spc).ceil();
        if e <= 0.0 {
            0
        } else if e >= n as f64 {
            n
        } else {
            e as usize
        }
    };
    (edge(i), edge(i + 1))
}

/// Min/max decimation of raw codes into `min.len()` columns, converted to
/// volts with `lut`. Columns with no samples get NaN. `min` and `max` must
/// have the same length (the shorter one sets the column count).
pub fn minmax_u8(
    raw: &[u8],
    lut: &VoltLut,
    start: f64,
    len: f64,
    min: &mut [f32],
    max: &mut [f32],
) {
    let columns = min.len().min(max.len());
    if columns == 0 {
        return;
    }
    let spc = len / columns as f64;
    let n = raw.len();
    for (i, (mn, mx)) in min.iter_mut().zip(max.iter_mut()).enumerate() {
        let (lo, hi) = column_range(start, spc, i, n);
        if lo >= hi {
            *mn = f32::NAN;
            *mx = f32::NAN;
            continue;
        }
        let (a, b) = raw_minmax(&raw[lo..hi]);
        let (va, vb) = (lut.volts(a), lut.volts(b));
        // A LUT with negative slope (inverted channel) swaps the extremes.
        if va <= vb {
            *mn = va;
            *mx = vb;
        } else {
            *mn = vb;
            *mx = va;
        }
    }
}

/// Min/max decimation of a volts record (math channels, references).
/// NaN samples are ignored; columns with no finite samples get NaN.
pub fn minmax_f32(data: &[f32], start: f64, len: f64, min: &mut [f32], max: &mut [f32]) {
    let columns = min.len().min(max.len());
    if columns == 0 {
        return;
    }
    let spc = len / columns as f64;
    let n = data.len();
    for (i, (mn, mx)) in min.iter_mut().zip(max.iter_mut()).enumerate() {
        let (lo, hi) = column_range(start, spc, i, n);
        let (a, b) = if lo < hi {
            f32_minmax(&data[lo..hi])
        } else {
            (f32::INFINITY, f32::NEG_INFINITY)
        };
        if a <= b {
            *mn = a;
            *mx = b;
        } else {
            *mn = f32::NAN;
            *mx = f32::NAN;
        }
    }
}

/// Precomputed `sin`/`cos` of `j·π/a` for the Lanczos angle recurrence.
struct LanczosTable {
    sin_j: [f64; 2 * LANCZOS_A],
    cos_j: [f64; 2 * LANCZOS_A],
}

impl LanczosTable {
    fn new() -> Self {
        let mut sin_j = [0.0; 2 * LANCZOS_A];
        let mut cos_j = [0.0; 2 * LANCZOS_A];
        let phi = std::f64::consts::PI / LANCZOS_A as f64;
        for t in 0..2 * LANCZOS_A {
            let j = t as f64 - (LANCZOS_A as f64 - 1.0);
            sin_j[t] = (j * phi).sin();
            cos_j[t] = (j * phi).cos();
        }
        LanczosTable { sin_j, cos_j }
    }
}

/// Core interpolation over any sample accessor. `x` positions are column
/// centres; columns outside `[0, n-1]` get NaN.
fn interpolate_with<F: Fn(usize) -> f32>(
    n: usize,
    get: F,
    start: f64,
    len: f64,
    mode: Interpolation,
    out: &mut [f32],
) {
    let columns = out.len();
    if columns == 0 {
        return;
    }
    let spc = len / columns as f64;
    let last = n as f64 - 1.0;
    let table = match mode {
        Interpolation::Sinc => Some(LanczosTable::new()),
        _ => None,
    };
    let a = LANCZOS_A as f64;
    let pi = std::f64::consts::PI;
    for (i, o) in out.iter_mut().enumerate() {
        let x = start + (i as f64 + 0.5) * spc;
        if n == 0 || !(0.0..=last).contains(&x) {
            *o = f32::NAN;
            continue;
        }
        let k0 = x.floor();
        let f = x - k0;
        let k0 = k0 as usize;
        match &table {
            None => {
                let s0 = f64::from(get(k0));
                let s1 = if k0 + 1 < n {
                    f64::from(get(k0 + 1))
                } else {
                    s0
                };
                *o = (s0 + (s1 - s0) * f) as f32;
            }
            Some(tab) => {
                if f < 1e-9 {
                    *o = get(k0);
                    continue;
                }
                // L(d) = a·sin(πd)·sin(πd/a) / (π²d²), d = f - j.
                // sin(π(f-j)) = (-1)^j sin(πf); sin(π(f-j)/a) by angle subtraction.
                let sin_pf = (pi * f).sin();
                let theta = pi * f / a;
                let (st, ct) = theta.sin_cos();
                let mut acc = 0.0;
                let mut wsum = 0.0;
                for t in 0..2 * LANCZOS_A {
                    let j = t as isize - (LANCZOS_A as isize - 1);
                    let k = k0 as isize + j;
                    if k < 0 || k as usize >= n {
                        continue;
                    }
                    let d = f - j as f64;
                    let sign = if j.rem_euclid(2) == 0 { 1.0 } else { -1.0 };
                    let s_a = st * tab.cos_j[t] - ct * tab.sin_j[t];
                    let w = a * sign * sin_pf * s_a / (pi * pi * d * d);
                    acc += w * f64::from(get(k as usize));
                    wsum += w;
                }
                *o = if wsum.abs() > 1e-12 {
                    (acc / wsum) as f32
                } else {
                    f32::NAN
                };
            }
        }
    }
}

/// Reconstruct raw codes at column centres (used when fewer samples than
/// columns are visible). Output is volts, one value per column.
pub fn interpolate_u8(
    raw: &[u8],
    lut: &VoltLut,
    start: f64,
    len: f64,
    mode: Interpolation,
    out: &mut [f32],
) {
    interpolate_with(raw.len(), |k| lut.volts(raw[k]), start, len, mode, out);
}

/// Reconstruct a volts record at column centres.
pub fn interpolate_f32(data: &[f32], start: f64, len: f64, mode: Interpolation, out: &mut [f32]) {
    interpolate_with(data.len(), |k| data[k], start, len, mode, out);
}

/// Fill a Trace section's `min`/`max` for a raw channel: min/max decimation
/// when there is at least one sample per column, otherwise interpolation
/// (written to both, so `min == max`). Returns true if it interpolated.
pub fn trace_u8(
    raw: &[u8],
    lut: &VoltLut,
    start: f64,
    len: f64,
    mode: Interpolation,
    min: &mut [f32],
    max: &mut [f32],
) -> bool {
    let columns = min.len().min(max.len());
    if columns > 0 && len < columns as f64 {
        interpolate_u8(raw, lut, start, len, mode, &mut min[..columns]);
        max[..columns].copy_from_slice(&min[..columns]);
        true
    } else {
        minmax_u8(raw, lut, start, len, min, max);
        false
    }
}

/// `trace_u8` for a volts record.
pub fn trace_f32(
    data: &[f32],
    start: f64,
    len: f64,
    mode: Interpolation,
    min: &mut [f32],
    max: &mut [f32],
) -> bool {
    let columns = min.len().min(max.len());
    if columns > 0 && len < columns as f64 {
        interpolate_f32(data, start, len, mode, &mut min[..columns]);
        max[..columns].copy_from_slice(&min[..columns]);
        true
    } else {
        minmax_f32(data, start, len, min, max);
        false
    }
}

fn samples_with<F: Fn(usize) -> f32>(
    n: usize,
    get: F,
    start: f64,
    len: f64,
    t0: f64,
    dt: f64,
    out: &mut Vec<f32>,
) {
    out.clear();
    let lo = start.ceil().max(0.0);
    let hi = (start + len).min(n as f64);
    if lo >= hi {
        return;
    }
    let mut k = lo as usize;
    while (k as f64) < hi {
        out.push((t0 + k as f64 * dt) as f32);
        out.push(get(k));
        k += 1;
    }
}

/// Real sample points in the window, interleaved `[t0, v0, t1, v1, …]` for
/// the Samples section. `t_of_0` is the time (seconds from trigger) of
/// record index 0 and `dt` the sample period. `out` is cleared; its
/// capacity is reused.
pub fn samples_u8(
    raw: &[u8],
    lut: &VoltLut,
    start: f64,
    len: f64,
    t_of_0: f64,
    dt: f64,
    out: &mut Vec<f32>,
) {
    samples_with(
        raw.len(),
        |k| lut.volts(raw[k]),
        start,
        len,
        t_of_0,
        dt,
        out,
    );
}

/// `samples_u8` for a volts record.
pub fn samples_f32(data: &[f32], start: f64, len: f64, t_of_0: f64, dt: f64, out: &mut Vec<f32>) {
    samples_with(data.len(), |k| data[k], start, len, t_of_0, dt, out);
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use ripple_core::{Gain, GainCalibration};

    fn lut() -> VoltLut {
        VoltLut::new(&GainCalibration::default(), Gain::X1, 1_000_000, 1.0)
    }

    #[test]
    fn exact_columns() {
        let raw: Vec<u8> = (0..100).map(|i| i as u8).collect();
        let mut mn = [0.0; 10];
        let mut mx = [0.0; 10];
        let l = lut();
        minmax_u8(&raw, &l, 0.0, 100.0, &mut mn, &mut mx);
        for i in 0..10 {
            assert_eq!(mn[i], l.volts((i * 10) as u8));
            assert_eq!(mx[i], l.volts((i * 10 + 9) as u8));
        }
    }

    #[test]
    fn outside_record_is_nan() {
        let raw = [128u8; 50];
        let mut mn = [0.0; 10];
        let mut mx = [0.0; 10];
        minmax_u8(&raw, &lut(), -50.0, 150.0, &mut mn, &mut mx);
        // 15 samples per column: columns 0..3 end at 45, column 3 is [-5, 10).
        assert!(mn[0].is_nan() && mn[2].is_nan());
        assert_eq!(mn[3], 0.0);
        assert_eq!(mn[6], 0.0); // [40, 55) holds 40..50
        assert!(mx[7].is_nan() && mx[9].is_nan());
    }

    #[test]
    fn f32_ignores_nan() {
        let data = [1.0, f32::NAN, -2.0, 3.0, f32::NAN, f32::NAN];
        let mut mn = [0.0; 3];
        let mut mx = [0.0; 3];
        minmax_f32(&data, 0.0, 6.0, &mut mn, &mut mx);
        assert_eq!((mn[0], mx[0]), (1.0, 1.0));
        assert_eq!((mn[1], mx[1]), (-2.0, 3.0));
        assert!(mn[2].is_nan() && mx[2].is_nan());
    }

    #[test]
    fn linear_interpolation() {
        let data = [0.0f32, 1.0, 2.0, 3.0];
        let mut out = [0.0; 6];
        // Window [0, 3): centres at 0.25, 0.75, … 2.75.
        interpolate_f32(&data, 0.0, 3.0, Interpolation::Linear, &mut out);
        for (i, v) in out.iter().enumerate() {
            assert!((v - (0.25 + 0.5 * i as f32)).abs() < 1e-6);
        }
    }

    #[test]
    fn sinc_reconstructs_bandlimited_sine() {
        // 0.1 cycles/sample: far below Nyquist, sinc should be near exact.
        let n = 200;
        let f = 0.1;
        let data: Vec<f32> = (0..n)
            .map(|k| (2.0 * std::f64::consts::PI * f * k as f64).sin() as f32)
            .collect();
        let mut out = [0.0f32; 400];
        let (start, len) = (80.0, 20.0);
        interpolate_f32(&data, start, len, Interpolation::Sinc, &mut out);
        let mut worst = 0.0f64;
        for (i, v) in out.iter().enumerate() {
            let x = start + (i as f64 + 0.5) * len / 400.0;
            let truth = (2.0 * std::f64::consts::PI * f * x).sin();
            worst = worst.max((f64::from(*v) - truth).abs());
        }
        assert!(worst < 0.01, "worst error {worst}");
        // And linear is visibly worse on the same signal.
        let mut lin = [0.0f32; 400];
        interpolate_f32(&data, start, len, Interpolation::Linear, &mut lin);
        let lin_worst = lin
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let x = start + (i as f64 + 0.5) * len / 400.0;
                (f64::from(*v) - (2.0 * std::f64::consts::PI * f * x).sin()).abs()
            })
            .fold(0.0, f64::max);
        assert!(lin_worst > worst * 2.0);
    }

    #[test]
    fn trace_switches_mode() {
        let raw = [100u8, 150, 100, 150, 100, 150, 100, 150];
        let l = lut();
        let mut mn = [0.0; 16];
        let mut mx = [0.0; 16];
        assert!(trace_u8(
            &raw,
            &l,
            0.0,
            8.0,
            Interpolation::Linear,
            &mut mn,
            &mut mx
        ));
        assert!(mn.iter().zip(&mx).all(|(a, b)| a.to_bits() == b.to_bits()));
        assert!(mn[15].is_nan()); // centre 7.75 lies past the last sample
        let mut mn2 = [0.0; 4];
        let mut mx2 = [0.0; 4];
        assert!(!trace_u8(
            &raw,
            &l,
            0.0,
            8.0,
            Interpolation::Linear,
            &mut mn2,
            &mut mx2
        ));
        assert_eq!(mn2, [l.volts(100); 4]);
        assert_eq!(mx2, [l.volts(150); 4]);
    }

    #[test]
    fn samples_in_view() {
        let raw = [128u8, 153, 103, 128];
        let mut out = Vec::new();
        samples_u8(&raw, &lut(), 0.5, 2.5, -1e-6, 1e-6, &mut out);
        assert_eq!(out.len(), 4);
        assert!((out[0] - 0.0).abs() < 1e-9 && (out[1] - 1.0).abs() < 1e-6);
        assert!((out[2] - 1e-6).abs() < 1e-9 && (out[3] + 1.0).abs() < 1e-6);
    }

    proptest! {
        /// Every sample lands in exactly one column, and each column's
        /// min/max equal a brute-force scan of its range.
        #[test]
        fn matches_brute_force(
            raw in proptest::collection::vec(any::<u8>(), 0..3000),
            start in -500.0f64..2000.0,
            len in 1.0f64..5000.0,
            columns in 1usize..300,
        ) {
            let l = lut();
            let mut mn = vec![0.0; columns];
            let mut mx = vec![0.0; columns];
            minmax_u8(&raw, &l, start, len, &mut mn, &mut mx);
            let spc = len / columns as f64;
            let mut seen = 0usize;
            for i in 0..columns {
                let (lo, hi) = column_range(start, spc, i, raw.len());
                if lo < hi {
                    seen += hi - lo;
                    let a = *raw[lo..hi].iter().min().unwrap();
                    let b = *raw[lo..hi].iter().max().unwrap();
                    prop_assert_eq!(mn[i], l.volts(a));
                    prop_assert_eq!(mx[i], l.volts(b));
                } else {
                    prop_assert!(mn[i].is_nan() && mx[i].is_nan());
                }
            }
            let lo = start.ceil().max(0.0).min(raw.len() as f64) as usize;
            let hi = (start + len).ceil().max(0.0).min(raw.len() as f64) as usize;
            prop_assert_eq!(seen, hi.saturating_sub(lo));
        }
    }
}
