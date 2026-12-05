//! XY mode: reduce paired CH1/CH2 volts to at most N points.
//!
//! Points are picked at evenly spaced sample indices across the record
//! (fractional stride), not averaged: averaging X and Y separately would
//! pull points off the curve, while picking real pairs keeps every point on
//! the true trajectory. A record already short enough is copied whole.

/// Write up to `out.len() / 2` interleaved `[x0, y0, x1, y1, …]` pairs from
/// `x` (CH1) and `y` (CH2) into `out` and return the number of points.
/// Pairs with a non-finite coordinate are skipped.
pub fn xy_decimate(x: &[f32], y: &[f32], out: &mut [f32]) -> usize {
    let n = x.len().min(y.len());
    let max_points = out.len() / 2;
    if n == 0 || max_points == 0 {
        return 0;
    }
    let mut count = 0;
    let mut put = |i: usize, count: &mut usize| {
        let (a, b) = (x[i], y[i]);
        if a.is_finite() && b.is_finite() {
            out[2 * *count] = a;
            out[2 * *count + 1] = b;
            *count += 1;
        }
    };
    if n <= max_points {
        for i in 0..n {
            put(i, &mut count);
        }
    } else {
        let stride = n as f64 / max_points as f64;
        for p in 0..max_points {
            let i = ((p as f64 * stride) as usize).min(n - 1);
            put(i, &mut count);
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_records_are_copied() {
        let x = [1.0, 2.0, 3.0];
        let y = [4.0, f32::NAN, 6.0];
        let mut out = [0.0; 10];
        assert_eq!(xy_decimate(&x, &y, &mut out), 2);
        assert_eq!(&out[..4], &[1.0, 4.0, 3.0, 6.0]);
    }

    #[test]
    fn long_records_are_strided() {
        let x: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        let y: Vec<f32> = x.iter().map(|v| -v).collect();
        let mut out = vec![0.0; 2 * 300];
        assert_eq!(xy_decimate(&x, &y, &mut out), 300);
        // Monotonic, spans the record, every point a real pair.
        for p in out.chunks_exact(2) {
            assert_eq!(p[1], -p[0]);
        }
        assert_eq!(out[0], 0.0);
        assert!(out[2 * 299] > 990.0);
        assert!(
            out.chunks_exact(2)
                .zip(out.chunks_exact(2).skip(1))
                .all(|(a, b)| b[0] > a[0])
        );
    }

    #[test]
    fn empty() {
        let mut out = [0.0; 1];
        assert_eq!(xy_decimate(&[1.0], &[2.0], &mut out), 0);
        assert_eq!(xy_decimate(&[], &[], &mut [0.0; 4]), 0);
    }
}
