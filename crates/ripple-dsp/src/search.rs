//! Search a record for events: edges through a level, runts (pulses that
//! cross one threshold but not the other) and glitches (pulses narrower
//! than a width). Each hit is a fractional sample index plus a width in
//! samples (0 for edges). The caller converts to seconds.

/// What to look for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Query {
    /// Crossings of `level` (with `hyst` volts of hysteresis); `rising`
    /// and/or `falling` select the direction.
    Edge {
        level: f32,
        hyst: f32,
        rising: bool,
        falling: bool,
    },
    /// Pulses that cross `lo` but turn back before `hi` (positive runts),
    /// or cross `hi` downwards but turn back before `lo` (negative runts).
    Runt { lo: f32, hi: f32 },
    /// Positive or negative pulses at `level` narrower than `width` samples.
    Glitch { level: f32, hyst: f32, width: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// Fractional sample index of the event (the leading crossing).
    pub at: f64,
    /// Width in samples (pulses), 0 for edges.
    pub width: f64,
    /// True for rising edges and positive pulses.
    pub rising: bool,
}

/// Fractional index where the segment from `x[i-1]` to `x[i]` crosses `level`.
fn cross(prev: f32, v: f32, level: f32, i: usize) -> f64 {
    let d = f64::from(v) - f64::from(prev);
    let f = if d != 0.0 {
        (f64::from(level) - f64::from(prev)) / d
    } else {
        1.0
    };
    i as f64 - 1.0 + f.clamp(0.0, 1.0)
}

/// Hysteresis crossings of `level`: calls `f(at, rising)` for each
/// completed transition, timed at the level crossing itself.
fn crossings(x: &[f32], level: f32, hyst: f32, mut f: impl FnMut(f64, bool)) {
    let h = hyst.abs().max(0.0) * 0.5;
    let (lo, hi) = (level - h, level + h);
    // None until the signal has been clearly on one side.
    let mut high: Option<bool> = None;
    let mut at: Option<f64> = None;
    let mut prev: Option<f32> = None;
    for (i, &v) in x.iter().enumerate() {
        if !v.is_finite() {
            prev = None;
            continue;
        }
        if let Some(p) = prev {
            if (p < level) != (v < level) {
                at = Some(cross(p, v, level, i));
            }
        }
        match high {
            Some(false) if v > hi => {
                f(at.unwrap_or(i as f64), true);
                high = Some(true);
            }
            Some(true) if v < lo => {
                f(at.unwrap_or(i as f64), false);
                high = Some(false);
            }
            None if v > hi => high = Some(true),
            None if v < lo => high = Some(false),
            _ => {}
        }
        prev = Some(v);
    }
}

/// Every hit of `q` in `x`, at most `max`; returns true if more were found.
pub fn search(x: &[f32], q: Query, max: usize, out: &mut Vec<Hit>) -> bool {
    out.clear();
    let mut more = false;
    let mut push = |h: Hit| {
        if out.len() < max {
            out.push(h);
        } else {
            more = true;
        }
    };
    match q {
        Query::Edge {
            level,
            hyst,
            rising,
            falling,
        } => crossings(x, level, hyst, |at, up| {
            if (up && rising) || (!up && falling) {
                push(Hit {
                    at,
                    width: 0.0,
                    rising: up,
                });
            }
        }),
        Query::Glitch { level, hyst, width } => {
            let mut last: Option<(f64, bool)> = None;
            crossings(x, level, hyst, |at, up| {
                if let Some((t, was_up)) = last {
                    // A pulse is the stretch between opposite crossings.
                    if was_up != up && at - t < width {
                        push(Hit {
                            at: t,
                            width: at - t,
                            rising: was_up,
                        });
                    }
                }
                last = Some((at, up));
            });
        }
        Query::Runt { lo, hi } => {
            let (lo, hi) = (lo.min(hi), lo.max(hi));
            // Zones: 0 below lo, 1 between, 2 above hi.
            let zone = |v: f32| u8::from(v >= lo) + u8::from(v > hi);
            let mut prev: Option<f32> = None;
            let mut from: Option<u8> = None;
            let mut start = 0.0f64;
            for (i, &v) in x.iter().enumerate() {
                if !v.is_finite() {
                    prev = None;
                    from = None;
                    continue;
                }
                let z = zone(v);
                if let Some(p) = prev {
                    let pz = zone(p);
                    if pz != z {
                        match (pz, z) {
                            // Leaving an outer zone into the middle starts a candidate.
                            (0, 1) => {
                                from = Some(0);
                                start = cross(p, v, lo, i);
                            }
                            (2, 1) => {
                                from = Some(2);
                                start = cross(p, v, hi, i);
                            }
                            // Back where it came from without reaching the far side: a runt.
                            (1, 0) if from == Some(0) => {
                                push(Hit {
                                    at: start,
                                    width: cross(p, v, lo, i) - start,
                                    rising: true,
                                });
                                from = None;
                            }
                            (1, 2) if from == Some(2) => {
                                push(Hit {
                                    at: start,
                                    width: cross(p, v, hi, i) - start,
                                    rising: false,
                                });
                                from = None;
                            }
                            _ => from = None,
                        }
                    }
                }
                prev = Some(v);
            }
        }
    }
    more
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Square wave 0/1 V, `half` samples per level, starting low.
    fn square(n: usize, half: usize) -> Vec<f32> {
        (0..n)
            .map(|i| if (i / half) % 2 == 1 { 1.0 } else { 0.0 })
            .collect()
    }

    #[test]
    fn finds_edges_by_direction() {
        let x = square(1000, 100);
        let mut out = Vec::new();
        let q = |r, f| Query::Edge {
            level: 0.5,
            hyst: 0.1,
            rising: r,
            falling: f,
        };
        search(&x, q(true, false), 100, &mut out);
        assert_eq!(out.len(), 5);
        assert!((out[0].at - 99.5).abs() < 1e-9, "{}", out[0].at);
        assert!(out.iter().all(|h| h.rising));
        search(&x, q(true, true), 100, &mut out);
        assert_eq!(out.len(), 9);
        assert!(search(&x, q(true, true), 4, &mut out));
        assert_eq!(out.len(), 4);
    }

    #[test]
    fn finds_glitches_narrower_than_a_width() {
        let mut x = square(1000, 200);
        // A 3-sample high glitch inside a low stretch, and a 2-sample dip.
        x[50..53].fill(1.0);
        x[300..302].fill(0.0);
        let mut out = Vec::new();
        search(
            &x,
            Query::Glitch {
                level: 0.5,
                hyst: 0.1,
                width: 10.0,
            },
            100,
            &mut out,
        );
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].rising && (out[0].width - 3.0).abs() < 1e-9);
        assert!(!out[1].rising && (out[1].width - 2.0).abs() < 1e-9);
    }

    #[test]
    fn finds_runts_both_ways() {
        let mut x = vec![0.0f32; 400];
        x[50..60].fill(0.6); // positive runt: above lo = 0.3, never above hi = 0.8
        x[100..200].fill(1.0); // a full pulse
        x[120..130].fill(0.5); // negative runt inside it
        let mut out = Vec::new();
        search(&x, Query::Runt { lo: 0.3, hi: 0.8 }, 100, &mut out);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].rising && (out[0].at - 49.5).abs() < 0.6);
        assert!(!out[1].rising && (out[1].at - 119.5).abs() < 0.6);
    }
}
