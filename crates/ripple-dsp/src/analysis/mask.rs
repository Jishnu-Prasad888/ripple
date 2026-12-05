//! Mask testing on decimated traces (one min/max pair per column). NaN
//! means "no data" and is ignored everywhere.

/// Mask envelope from a reference trace: `lo[i]` is the smallest
/// `ref_min` within `±tol_cols` columns of `i`, minus `tol_v`; `hi[i]` the
/// largest `ref_max` in the same window, plus `tol_v`. Columns whose window
/// holds no data get NaN. Processes the shortest of the four slices. No
/// allocation; O(columns × tol_cols).
pub fn envelope(
    ref_min: &[f32],
    ref_max: &[f32],
    tol_cols: usize,
    tol_v: f32,
    lo: &mut [f32],
    hi: &mut [f32],
) {
    let n = ref_min.len().min(ref_max.len()).min(lo.len()).min(hi.len());
    for i in 0..n {
        let (a, b) = (i.saturating_sub(tol_cols), (i + tol_cols).min(n - 1));
        let mn = ref_min[a..=b]
            .iter()
            .filter(|v| !v.is_nan())
            .fold(f32::INFINITY, |m, &v| m.min(v));
        let mx = ref_max[a..=b]
            .iter()
            .filter(|v| !v.is_nan())
            .fold(f32::NEG_INFINITY, |m, &v| m.max(v));
        lo[i] = if mn.is_finite() { mn - tol_v } else { f32::NAN };
        hi[i] = if mx.is_finite() { mx + tol_v } else { f32::NAN };
    }
}

/// Number of columns where the trace leaves the envelope (`min < lo` or
/// `max > hi`). Columns with NaN in the trace or the envelope do not count.
pub fn violations(min: &[f32], max: &[f32], lo: &[f32], hi: &[f32]) -> usize {
    min.iter()
        .zip(max)
        .zip(lo.iter().zip(hi))
        .filter(|((mn, mx), (l, h))| {
            // NaN compares false, so missing data never fails.
            *mn < *l || *mx > *h
        })
        .count()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn envelope_and_violations() {
        let nan = f32::NAN;
        let rmin = [0.0f32, 0.0, 1.0, 0.0, 0.0, nan, nan, nan];
        let rmax = [0.5f32, 0.5, 2.0, 0.5, 0.5, nan, nan, nan];
        let (mut lo, mut hi) = ([0.0f32; 8], [0.0f32; 8]);
        envelope(&rmin, &rmax, 1, 0.1, &mut lo, &mut hi);
        assert_eq!(&hi[..5], &[0.6, 2.1, 2.1, 2.1, 0.6]);
        assert_eq!(&lo[..5], &[-0.1, -0.1, -0.1, -0.1, -0.1]);
        assert!(hi[5] == 0.6 && hi[6].is_nan() && lo[7].is_nan());
        // Same as reference: passes. Spikes in columns 0 and 4, a dip in 3,
        // and an out-of-range column where the envelope has no data.
        assert_eq!(violations(&rmin, &rmax, &lo, &hi), 0);
        let tmin = [0.0f32, 0.0, 1.0, -0.5, 0.0, 0.0, 9.0, nan];
        let tmax = [0.7f32, 0.5, 2.0, 0.5, 0.65, 0.1, 9.0, nan];
        assert_eq!(violations(&tmin, &tmax, &lo, &hi), 3);
    }
}
