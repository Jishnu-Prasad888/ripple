//! Automatic measurements on a record of volts (`MeasureKind` in
//! `docs/IPC.md`), plus a running-statistics accumulator.
//!
//! Conventions:
//! - Values are SI base units: volts, seconds, hertz, percent, degrees.
//! - `None` means "not measurable", e.g. no complete period in the record.
//! - `vrms` is the true RMS of the whole record including DC.
//! - `vtop`/`vbase` use the histogram mode method (falls back to max/min
//!   when the signal has no flat top/bottom, e.g. a triangle).
//! - Timing uses crossings of the mid level `(top + base) / 2` with a
//!   hysteresis band of ±10 % of the amplitude, averaged over every
//!   complete period in the record.
//! - Rise/fall are 10 %–90 % of the base→top amplitude, interpolated
//!   between samples, averaged over every complete edge.
//! - `delay(a, b)` is how far `b`'s rising edges lag `a`'s, in
//!   `(-T/2, T/2]` where `T` is `a`'s period; `phase(a, b)` is the same in
//!   degrees. Both use a circular mean over every rising edge of `b`.
//! - `power(a, b)` is `mean(a · b)` over the samples where both are finite
//!   (watts when `b` is a current read at 1 V/A).
//! - `overshoot` is `(max − top) / (top − base)` and `preshoot`
//!   `(base − min) / (top − base)`, in percent (the positive and negative
//!   overshoot of a square wave; 0 when the extremes are the flat levels).
//! - `thd`, `snr`, `sinad`, `enob` come from [`crate::analysis::harmonics`]
//!   (one FFT); `Analysis::new` skips it, `Analysis::with_harmonics`
//!   includes it.
//!
//! No allocation, except for the spectral kinds: every other function is a
//! fixed number of passes over the slice with stack-only state. Non-finite
//! samples are skipped.

use crate::analysis::{Harmonics, harmonics};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeasureKind {
    Vpp,
    Vmax,
    Vmin,
    Vmean,
    Vrms,
    Vamp,
    Vtop,
    Vbase,
    Freq,
    Period,
    Duty,
    Rise,
    Fall,
    Pwidth,
    Nwidth,
    Phase,
    Delay,
    Power,
    Overshoot,
    Preshoot,
    Thd,
    Snr,
    Sinad,
    Enob,
    /// 2 % settling time after each edge, from its 50 % crossing (v3).
    Settle,
    /// Frequency of the ringing after each edge (v3).
    Ringfreq,
    /// Period jitter, RMS (standard deviation of single periods) (v3).
    Jitter,
    /// Period jitter, peak to peak (longest − shortest period) (v3).
    Jitterpp,
}

impl MeasureKind {
    pub const ALL: [MeasureKind; 28] = [
        MeasureKind::Vpp,
        MeasureKind::Vmax,
        MeasureKind::Vmin,
        MeasureKind::Vmean,
        MeasureKind::Vrms,
        MeasureKind::Vamp,
        MeasureKind::Vtop,
        MeasureKind::Vbase,
        MeasureKind::Freq,
        MeasureKind::Period,
        MeasureKind::Duty,
        MeasureKind::Rise,
        MeasureKind::Fall,
        MeasureKind::Pwidth,
        MeasureKind::Nwidth,
        MeasureKind::Phase,
        MeasureKind::Delay,
        MeasureKind::Power,
        MeasureKind::Overshoot,
        MeasureKind::Preshoot,
        MeasureKind::Thd,
        MeasureKind::Snr,
        MeasureKind::Sinad,
        MeasureKind::Enob,
        MeasureKind::Settle,
        MeasureKind::Ringfreq,
        MeasureKind::Jitter,
        MeasureKind::Jitterpp,
    ];

    /// Unit string as used in `MeasurementValue.unit`.
    pub fn unit(self) -> &'static str {
        use MeasureKind::*;
        match self {
            Vpp | Vmax | Vmin | Vmean | Vrms | Vamp | Vtop | Vbase => "V",
            Freq | Ringfreq => "Hz",
            Period | Rise | Fall | Pwidth | Nwidth | Delay | Settle | Jitter | Jitterpp => "s",
            Duty | Overshoot | Preshoot | Thd => "%",
            Phase => "°",
            Power => "W",
            Snr | Sinad => "dB",
            Enob => "bits",
        }
    }

    /// True for measurements between two channels.
    pub fn is_pair(self) -> bool {
        matches!(
            self,
            MeasureKind::Phase | MeasureKind::Delay | MeasureKind::Power
        )
    }

    /// True for the measurements that need the spectrum
    /// ([`Analysis::with_harmonics`]).
    /// Measured from the step response of each edge ([`step_response`]).
    pub fn is_step(self) -> bool {
        matches!(self, MeasureKind::Settle | MeasureKind::Ringfreq)
    }

    /// Measured from single periods ([`period_jitter`]).
    pub fn is_jitter(self) -> bool {
        matches!(self, MeasureKind::Jitter | MeasureKind::Jitterpp)
    }

    pub fn is_spectral(self) -> bool {
        matches!(
            self,
            MeasureKind::Thd | MeasureKind::Snr | MeasureKind::Sinad | MeasureKind::Enob
        )
    }
}

/// Amplitude statistics of a record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub rms: f64,
    pub top: f64,
    pub base: f64,
}

impl Levels {
    pub fn vpp(&self) -> f64 {
        self.max - self.min
    }
    pub fn amplitude(&self) -> f64 {
        self.top - self.base
    }
    pub fn mid(&self) -> f64 {
        0.5 * (self.top + self.base)
    }
}

const HIST_BINS: usize = 256;

const LANES: usize = 8;
/// Samples summed in f32 before folding into the f64 totals. 512 per lane
/// keeps the f32 rounding error near 3e-5 of the block's magnitude, far
/// below one 8-bit LSB, while letting the inner loop run in f32 vectors.
const BLOCK: usize = LANES * 512;

/// Min, max, mean, RMS, top and base. `None` if no finite sample.
pub fn levels(x: &[f32]) -> Option<Levels> {
    // Lane-parallel accumulators so the loop vectorises; non-finite
    // samples are masked out rather than branched over.
    let mut n = 0u64;
    let mut mn = [f32::INFINITY; LANES];
    let mut mx = [f32::NEG_INFINITY; LANES];
    let mut total = 0.0f64;
    let mut total2 = 0.0f64;
    for block in x.chunks(BLOCK) {
        let mut cnt = [0u32; LANES];
        let mut sum = [0.0f32; LANES];
        let mut sum2 = [0.0f32; LANES];
        let mut lane = |j: usize, v: f32| {
            let ok = v.is_finite();
            let d = if ok { v } else { 0.0 };
            cnt[j] += u32::from(ok);
            mn[j] = mn[j].min(if ok { v } else { f32::INFINITY });
            mx[j] = mx[j].max(if ok { v } else { f32::NEG_INFINITY });
            sum[j] += d;
            sum2[j] += d * d;
        };
        let chunks = block.chunks_exact(LANES);
        let rem = chunks.remainder();
        for c in chunks {
            for (j, &v) in c.iter().enumerate() {
                lane(j, v);
            }
        }
        for (j, &v) in rem.iter().enumerate() {
            lane(j, v);
        }
        n += cnt.iter().map(|&c| u64::from(c)).sum::<u64>();
        total += sum.iter().map(|&v| f64::from(v)).sum::<f64>();
        total2 += sum2.iter().map(|&v| f64::from(v)).sum::<f64>();
    }
    let count = n;
    if count == 0 {
        return None;
    }
    let min = f64::from(mn.iter().copied().fold(f32::INFINITY, f32::min));
    let max = f64::from(mx.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    let (top, base) = top_base(x, min, max);
    Some(Levels {
        min,
        max,
        mean: total / count as f64,
        rms: (total2 / count as f64).max(0.0).sqrt(),
        top,
        base,
    })
}

/// Histogram mode method: the most common level in the upper half is the
/// top, in the lower half the base. The mode is accepted only when it
/// clearly stands out: it holds at least 5 % of its half's samples and at
/// least 1.5× the average count of the occupied bins in that half.
/// Otherwise (e.g. a triangle, whose histogram is flat) the extreme
/// (max/min) is used. The level reported is the mean of the samples in the
/// mode bin, which for 8-bit data is exactly the dominant code's voltage.
fn top_base(x: &[f32], min: f64, max: f64) -> (f64, f64) {
    let span = max - min;
    if span <= f64::EPSILON * max.abs().max(1.0) {
        return (max, min);
    }
    // Four interleaved sub-histograms avoid store-to-load stalls when
    // consecutive samples land in the same bin (the common case). Bin
    // `HIST_BINS` collects non-finite samples so the loop has no branch.
    let mut sub = [[0u32; HIST_BINS + 1]; 4];
    let (minf, scale) = (min as f32, ((HIST_BINS as f64 - 1e-3) / span) as f32);
    // Clamp in float and convert through i32: the f32 → usize cast is a
    // long saturating sequence on x86-64 and dominated this loop.
    let top_bin_f = (HIST_BINS - 1) as f32;
    let bin = |v: f32| -> usize {
        let b = ((v - minf) * scale).clamp(0.0, top_bin_f) as i32 as usize;
        if v.is_finite() { b } else { HIST_BINS }
    };
    let chunks = x.chunks_exact(4);
    let rem = chunks.remainder();
    for c in chunks {
        for (h, &v) in sub.iter_mut().zip(c) {
            h[bin(v)] += 1;
        }
    }
    for &v in rem {
        sub[0][bin(v)] += 1;
    }
    let mut count = [0u32; HIST_BINS];
    for (b, c) in count.iter_mut().enumerate() {
        *c = sub[0][b] + sub[1][b] + sub[2][b] + sub[3][b];
    }
    let half = HIST_BINS / 2;
    let mode = |range: &mut dyn Iterator<Item = usize>| -> Option<usize> {
        let mut best: Option<usize> = None;
        let mut occupied = 0u64;
        let mut total = 0u64;
        for b in range {
            let c = count[b];
            if c > 0 {
                occupied += 1;
                total += u64::from(c);
                if best.is_none_or(|k| c > count[k]) {
                    best = Some(b);
                }
            }
        }
        let k = best?;
        let c = u64::from(count[k]);
        (20 * c >= total && 2 * c * occupied >= 3 * total).then_some(k)
    };
    // Scan outward-in so ties favour the extreme bin.
    let top_bin = mode(&mut (half..HIST_BINS).rev());
    let base_bin = mode(&mut (0..half));
    if top_bin.is_none() && base_bin.is_none() {
        return (max, min);
    }
    // Mean of the samples in each mode bin (one more pass).
    let (mut st, mut sb) = (0.0f64, 0.0f64);
    // Bins as i32 with -1 for "none", so the loop is branch-free.
    let tb = top_bin.map_or(-1, |k| k as i32);
    let bb = base_bin.map_or(-1, |k| k as i32);
    // Lane accumulators: one scalar f64 chain would be latency-bound.
    let mut lt = [0.0f64; LANES];
    let mut lb = [0.0f64; LANES];
    let mut lane = |j: usize, v: f32| {
        let ok = v.is_finite();
        let b = ((v - minf) * scale).clamp(0.0, top_bin_f) as i32;
        let d = if ok { f64::from(v) } else { 0.0 };
        lt[j] += if b == tb { d } else { 0.0 };
        lb[j] += if b == bb { d } else { 0.0 };
    };
    let chunks = x.chunks_exact(LANES);
    let rem = chunks.remainder();
    for c in chunks {
        for (j, &v) in c.iter().enumerate() {
            lane(j, v);
        }
    }
    for (j, &v) in rem.iter().enumerate() {
        lane(j, v);
    }
    st += lt.iter().sum::<f64>();
    sb += lb.iter().sum::<f64>();
    let top = top_bin.map_or(max, |k| st / f64::from(count[k]));
    let base = base_bin.map_or(min, |k| sb / f64::from(count[k]));
    (top, base)
}

/// One transition through a hysteresis band.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Transition {
    rising: bool,
    /// Last crossing of the reference level before the transition completed.
    t_ref: f64,
    /// Crossing of the far band edge that completed the transition.
    t_far: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BandState {
    Unknown,
    Low,
    High,
}

/// Hysteresis state machine. A rising transition starts once the signal is
/// below `lo` and completes when it goes above `hi`; `t_ref` is the last
/// upward crossing of `ref_up` in between (the robust edge time). Falling
/// is the mirror with `ref_down`. Times are fractional sample indices.
struct Band {
    lo: f64,
    hi: f64,
    ref_up: f64,
    ref_down: f64,
    state: BandState,
    prev: Option<f64>,
    up: Option<f64>,
    down: Option<f64>,
}

impl Band {
    fn new(lo: f64, hi: f64, ref_up: f64, ref_down: f64) -> Band {
        Band {
            lo,
            hi,
            ref_up,
            ref_down,
            state: BandState::Unknown,
            prev: None,
            up: None,
            down: None,
        }
    }

    #[inline]
    fn cross(prev: f64, v: f64, level: f64, i: usize) -> f64 {
        let frac = if v != prev {
            (level - prev) / (v - prev)
        } else {
            1.0
        };
        i as f64 - 1.0 + frac
    }

    #[inline]
    fn step(&mut self, i: usize, v: f32) -> Option<Transition> {
        if !v.is_finite() {
            return None;
        }
        let v = f64::from(v);
        let mut out = None;
        if let Some(p) = self.prev {
            if p < self.ref_up && v >= self.ref_up {
                self.up = Some(Band::cross(p, v, self.ref_up, i));
            }
            if p > self.ref_down && v <= self.ref_down {
                self.down = Some(Band::cross(p, v, self.ref_down, i));
            }
        }
        if v > self.hi && self.state != BandState::High {
            if self.state == BandState::Low {
                if let Some(t_ref) = self.up {
                    let t_far = self
                        .prev
                        .map_or(i as f64, |p| Band::cross(p, v, self.hi, i));
                    out = Some(Transition {
                        rising: true,
                        t_ref,
                        t_far,
                    });
                }
            }
            self.state = BandState::High;
            self.down = None;
        } else if v < self.lo && self.state != BandState::Low {
            if self.state == BandState::High {
                if let Some(t_ref) = self.down {
                    let t_far = self
                        .prev
                        .map_or(i as f64, |p| Band::cross(p, v, self.lo, i));
                    out = Some(Transition {
                        rising: false,
                        t_ref,
                        t_far,
                    });
                }
            }
            self.state = BandState::Low;
            self.up = None;
        }
        self.prev = Some(v);
        out
    }

    /// Feed a whole record, calling `f` for each transition. Equivalent to
    /// calling `step` on every sample (a property test checks this), but
    /// runs of samples that cannot cause an event are skipped by a
    /// vectorised range check, so only samples near a threshold are stepped.
    fn run<F: FnMut(Transition)>(&mut self, x: &[f32], mut f: F) {
        let n = x.len();
        let mut i = 0;
        while i < n {
            // Runs that cannot change anything: in High, either staying
            // above `ref_down` or staying within [lo, ref_down] after
            // crossing it; in Low, the mirror image.
            let inf = f64::INFINITY;
            let rest = &x[i..];
            let skip = match (self.state, self.prev) {
                (BandState::High, Some(p)) if p <= self.ref_down => {
                    first_outside(rest, self.lo, self.ref_down, (true, true))
                }
                (BandState::High, _) => first_outside(rest, self.ref_down, inf, (false, true)),
                (BandState::Low, Some(p)) if p >= self.ref_up => {
                    first_outside(rest, self.ref_up, self.hi, (true, true))
                }
                (BandState::Low, _) => first_outside(rest, -inf, self.ref_up, (true, false)),
                (BandState::Unknown, _) => Some(0),
            };
            match skip {
                None => {
                    self.prev = Some(f64::from(x[n - 1]));
                    return;
                }
                Some(0) => {}
                Some(k) => {
                    i += k;
                    self.prev = Some(f64::from(x[i - 1]));
                }
            }
            if let Some(t) = self.step(i, x[i]) {
                f(t);
            }
            i += 1;
        }
    }
}

const SKIP_CHUNK: usize = 16;

/// Index of the first sample of `x` outside the interval from `lo` to `hi`
/// (`incl` says whether each end is inclusive; NaN is always outside).
/// Whole chunks are first tested against a slightly narrowed f32 interval,
/// branch-free so it vectorises; only a chunk that fails is scanned
/// exactly in f64.
fn first_outside(x: &[f32], lo: f64, hi: f64, incl: (bool, bool)) -> Option<usize> {
    let widen = |v: f32| v.abs() * f32::EPSILON + f32::MIN_POSITIVE;
    let mut lo32 = lo as f32;
    if f64::from(lo32) < lo {
        lo32 += widen(lo32);
    }
    let mut hi32 = hi as f32;
    if f64::from(hi32) > hi {
        hi32 -= widen(hi32);
    }
    let inside = |v: f32| {
        let d = f64::from(v);
        (if incl.0 { d >= lo } else { d > lo }) && (if incl.1 { d <= hi } else { d < hi })
    };
    let exact = |c: &[f32]| c.iter().position(|&v| !inside(v));
    let chunks = x.chunks_exact(SKIP_CHUNK);
    let rem_start = x.len() - chunks.remainder().len();
    for (k, c) in chunks.enumerate() {
        if !c.iter().fold(true, |a, &v| a & (v > lo32) & (v < hi32)) {
            if let Some(j) = exact(c) {
                return Some(k * SKIP_CHUNK + j);
            }
        }
    }
    exact(&x[rem_start..]).map(|j| rem_start + j)
}

/// Edge timing of a record, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Timing {
    pub period: Option<f64>,
    pub pwidth: Option<f64>,
    pub nwidth: Option<f64>,
    pub rise: Option<f64>,
    pub fall: Option<f64>,
    /// First rising mid-level crossing (seconds from record start).
    pub first_rise: Option<f64>,
}

impl Timing {
    pub fn freq(&self) -> Option<f64> {
        self.period.map(|p| 1.0 / p)
    }
    pub fn duty(&self) -> Option<f64> {
        Some(100.0 * self.pwidth? / self.period?)
    }
}

/// Relative hysteresis around the mid level, as a fraction of amplitude.
const HYSTERESIS: f64 = 0.1;

/// Smallest amplitude (relative to full span) that counts as a signal.
fn has_amplitude(lv: &Levels) -> bool {
    let a = lv.amplitude();
    a > 0.0 && a > 1e-9 * lv.max.abs().max(lv.min.abs()).max(1e-12)
}

#[derive(Default)]
struct Acc {
    sum: f64,
    n: u32,
}

impl Acc {
    fn add(&mut self, v: f64) {
        self.sum += v;
        self.n += 1;
    }
    fn mean(&self) -> Option<f64> {
        (self.n > 0).then(|| self.sum / f64::from(self.n))
    }
}

/// Period, pulse widths and edge times (two hysteresis state machines).
pub fn timing(x: &[f32], dt: f64, lv: &Levels) -> Timing {
    if !has_amplitude(lv) {
        return Timing::default();
    }
    let amp = lv.amplitude();
    let mid = lv.mid();
    let h = HYSTERESIS * amp;
    let (l10, l90) = (lv.base + 0.1 * amp, lv.base + 0.9 * amp);
    let mut mid_band = Band::new(mid - h, mid + h, mid, mid);
    let mut edge_band = Band::new(l10, l90, l10, l90);

    // Per direction: first and last crossing and count, for the period.
    let mut first = [None::<f64>; 2];
    let mut last = [0.0f64; 2];
    let mut count = [0u32; 2];
    let mut prev_edge: Option<(bool, f64)> = None;
    let (mut pw, mut nw, mut rise, mut fall) = (
        Acc::default(),
        Acc::default(),
        Acc::default(),
        Acc::default(),
    );

    mid_band.run(x, |t| {
        let d = usize::from(t.rising);
        first[d].get_or_insert(t.t_ref);
        last[d] = t.t_ref;
        count[d] += 1;
        if let Some((was_rising, tp)) = prev_edge {
            if was_rising && !t.rising {
                pw.add(t.t_ref - tp);
            } else if !was_rising && t.rising {
                nw.add(t.t_ref - tp);
            }
        }
        prev_edge = Some((t.rising, t.t_ref));
    });
    edge_band.run(x, |t| {
        if t.rising {
            rise.add(t.t_far - t.t_ref);
        } else {
            fall.add(t.t_far - t.t_ref);
        }
    });

    let mut span = 0.0;
    let mut periods = 0u32;
    for d in 0..2 {
        if let (Some(f), true) = (first[d], count[d] >= 2) {
            span += last[d] - f;
            periods += count[d] - 1;
        }
    }
    let period = (periods > 0 && span > 0.0).then(|| span / f64::from(periods) * dt);
    Timing {
        period,
        pwidth: pw.mean().map(|v| v * dt),
        nwidth: nw.mean().map(|v| v * dt),
        rise: rise.mean().map(|v| v * dt),
        fall: fall.mean().map(|v| v * dt),
        first_rise: first[1].map(|t| t * dt),
    }
}

/// Settling band around the final level, as a fraction of the amplitude.
pub const SETTLE_BAND: f64 = 0.02;

/// Step response averaged over every edge that settles before the next.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StepResponse {
    /// Seconds from the 50 % crossing until the signal stays within
    /// ±[`SETTLE_BAND`] of the final level (top after a rising edge, base
    /// after a falling one).
    pub settle: Option<f64>,
    /// Hz: from the crossings of the final level while settling. `None`
    /// when the edges do not ring (fewer than two crossings).
    pub ring_freq: Option<f64>,
}

/// Step response of every edge of `x`. An edge counts only if the signal
/// then stays settled for at least a tenth of the time to the next edge,
/// so a record that never settles reports nothing rather than a guess.
pub fn step_response(x: &[f32], dt: f64, lv: &Levels) -> StepResponse {
    if !has_amplitude(lv) {
        return StepResponse::default();
    }
    let amp = lv.amplitude();
    let mid = lv.mid();
    let h = HYSTERESIS * amp;
    let tol = SETTLE_BAND * amp;
    let (mut settle, mut ring) = (Acc::default(), Acc::default());
    let mut edge = |t: &Transition, end: usize| {
        let start = (t.t_ref.ceil().max(0.0) as usize).min(x.len());
        let stop = end.min(x.len());
        if stop < start + 8 {
            return;
        }
        let target = if t.rising { lv.top } else { lv.base };
        let seg = &x[start..stop];
        let last_out = seg
            .iter()
            .rposition(|&v| v.is_finite() && (f64::from(v) - target).abs() > tol);
        let settled = last_out.map_or(0, |i| i + 1);
        if seg.len() - settled < (seg.len() / 10).max(2) {
            return;
        }
        settle.add((start as f64 + settled as f64 - t.t_ref) * dt);
        // Ringing: crossings of the final level (half the settling band as
        // hysteresis) between the edge and the settling point.
        let hb = 0.5 * tol;
        let mut band = Band::new(target - hb, target + hb, target, target);
        let (mut first, mut last, mut n) = (0.0f64, 0.0f64, 0u32);
        band.run(&seg[..settled.min(seg.len())], |c| {
            if n == 0 {
                first = c.t_ref;
            }
            last = c.t_ref;
            n += 1;
        });
        if n >= 2 && last > first {
            let half = (last - first) / f64::from(n - 1) * dt;
            ring.add(1.0 / (2.0 * half));
        }
    };
    let mut band = Band::new(mid - h, mid + h, mid, mid);
    let mut prev: Option<Transition> = None;
    band.run(x, |t| {
        if let Some(p) = prev {
            edge(&p, t.t_ref.floor().max(0.0) as usize);
        }
        prev = Some(t);
    });
    if let Some(p) = prev {
        edge(&p, x.len());
    }
    StepResponse {
        settle: settle.mean(),
        ring_freq: ring.mean(),
    }
}

/// Single-period statistics of the rising mid-level crossings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PeriodJitter {
    pub periods: u32,
    pub mean: f64,
    /// Standard deviation of the single periods, seconds.
    pub rms: f64,
    /// Longest minus shortest period, seconds.
    pub pp: f64,
    pub min: f64,
    pub max: f64,
}

/// Call `f` with every single period of `x` (seconds, between consecutive
/// rising mid-level crossings, interpolated between samples).
pub fn each_period(x: &[f32], dt: f64, lv: &Levels, mut f: impl FnMut(f64)) {
    if !has_amplitude(lv) {
        return;
    }
    let mid = lv.mid();
    let h = HYSTERESIS * lv.amplitude();
    let mut band = Band::new(mid - h, mid + h, mid, mid);
    let mut prev: Option<f64> = None;
    band.run(x, |t| {
        if t.rising {
            if let Some(p) = prev {
                f((t.t_ref - p) * dt);
            }
            prev = Some(t.t_ref);
        }
    });
}

/// Period jitter of `x`; `None` with fewer than two complete periods.
pub fn period_jitter(x: &[f32], dt: f64, lv: &Levels) -> Option<PeriodJitter> {
    let (mut n, mut mean, mut m2) = (0u32, 0.0f64, 0.0f64);
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    each_period(x, dt, lv, |p| {
        n += 1;
        let d = p - mean;
        mean += d / f64::from(n);
        m2 += d * (p - mean);
        min = min.min(p);
        max = max.max(p);
    });
    (n >= 2).then(|| PeriodJitter {
        periods: n,
        mean,
        rms: (m2 / f64::from(n)).sqrt(),
        pp: max - min,
        min,
        max,
    })
}

/// Everything measurable on one record, computed once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Analysis {
    pub levels: Option<Levels>,
    pub timing: Timing,
    /// Only filled by [`Analysis::with_harmonics`] or [`Analysis::for_kinds`].
    pub harmonics: Option<Harmonics>,
    /// Only filled by [`Analysis::for_kinds`] when a step kind is asked for.
    pub step: Option<StepResponse>,
    /// Only filled by [`Analysis::for_kinds`] when a jitter kind is asked for.
    pub jitter: Option<PeriodJitter>,
}

impl Analysis {
    /// Analyse `x` sampled every `dt` seconds (three passes). Spectral
    /// measurements are not computed (see [`Analysis::with_harmonics`]).
    pub fn new(x: &[f32], dt: f64) -> Analysis {
        let levels = levels(x);
        let timing = levels.map(|lv| timing(x, dt, &lv)).unwrap_or_default();
        Analysis {
            levels,
            timing,
            harmonics: None,
            step: None,
            jitter: None,
        }
    }

    /// Like [`Analysis::new`], plus the extra passes the given kinds need
    /// (spectral, step response, jitter).
    pub fn for_kinds(x: &[f32], dt: f64, kinds: impl IntoIterator<Item = MeasureKind>) -> Analysis {
        let (mut spectral, mut step, mut jitter) = (false, false, false);
        for k in kinds {
            spectral |= k.is_spectral();
            step |= k.is_step();
            jitter |= k.is_jitter();
        }
        let mut a = if spectral {
            Analysis::with_harmonics(x, dt)
        } else {
            Analysis::new(x, dt)
        };
        if let Some(lv) = a.levels {
            if step {
                a.step = Some(step_response(x, dt, &lv));
            }
            if jitter {
                a.jitter = period_jitter(x, dt, &lv);
            }
        }
        a
    }

    /// Like [`Analysis::new`], plus THD/SNR/SINAD/ENOB (one FFT over the
    /// record; allocates).
    pub fn with_harmonics(x: &[f32], dt: f64) -> Analysis {
        Analysis {
            harmonics: harmonics(x, 1.0 / dt),
            ..Analysis::new(x, dt)
        }
    }

    /// The value of a single-channel measurement; `None` for the pair
    /// measurements (use `measure_pair`), for spectral ones unless built
    /// with [`Analysis::with_harmonics`], and for anything not measurable.
    pub fn get(&self, kind: MeasureKind) -> Option<f64> {
        use MeasureKind::*;
        let t = &self.timing;
        let lv = self.levels;
        let h = self.harmonics;
        match kind {
            Vpp => lv.map(|l| l.vpp()),
            Vmax => lv.map(|l| l.max),
            Vmin => lv.map(|l| l.min),
            Vmean => lv.map(|l| l.mean),
            Vrms => lv.map(|l| l.rms),
            Vamp => lv.map(|l| l.amplitude()),
            Vtop => lv.map(|l| l.top),
            Vbase => lv.map(|l| l.base),
            Freq => t.freq(),
            Period => t.period,
            Duty => t.duty(),
            Rise => t.rise,
            Fall => t.fall,
            Pwidth => t.pwidth,
            Nwidth => t.nwidth,
            Overshoot => lv.and_then(|l| overshoot(&l)),
            Preshoot => lv.and_then(|l| preshoot(&l)),
            Thd => h.map(|h| h.thd_pct),
            Snr => h.map(|h| h.snr_db),
            Sinad => h.map(|h| h.sinad_db),
            Enob => h.map(|h| h.enob),
            Settle => self.step.and_then(|s| s.settle),
            Ringfreq => self.step.and_then(|s| s.ring_freq),
            Jitter => self.jitter.map(|j| j.rms),
            Jitterpp => self.jitter.map(|j| j.pp),
            Phase | Delay | Power => None,
        }
    }
}

/// Positive overshoot, % of the amplitude.
fn overshoot(lv: &Levels) -> Option<f64> {
    has_amplitude(lv).then(|| 100.0 * (lv.max - lv.top) / lv.amplitude())
}

/// Negative overshoot (preshoot), % of the amplitude.
fn preshoot(lv: &Levels) -> Option<f64> {
    has_amplitude(lv).then(|| 100.0 * (lv.base - lv.min) / lv.amplitude())
}

/// One measurement on one record. For several kinds on the same record use
/// `Analysis::new` (or `with_harmonics`) once and `Analysis::get`.
pub fn measure(kind: MeasureKind, x: &[f32], dt: f64) -> Option<f64> {
    Analysis::for_kinds(x, dt, [kind]).get(kind)
}

/// Any measurement; phase/delay/power compare `a` against `b`, everything
/// else is measured on `a`.
pub fn measure_pair(kind: MeasureKind, a: &[f32], b: &[f32], dt: f64) -> Option<f64> {
    match kind {
        MeasureKind::Phase => phase(a, b, dt),
        MeasureKind::Delay => delay(a, b, dt),
        MeasureKind::Power => power(a, b),
        k => measure(k, a, dt),
    }
}

/// `mean(a · b)` over the common length, skipping pairs with a non-finite
/// sample; `None` if no pair is finite.
pub fn power(a: &[f32], b: &[f32]) -> Option<f64> {
    let mut lanes = [0.0f64; LANES];
    let mut n = 0u64;
    for (k, (&x, &y)) in a.iter().zip(b).enumerate() {
        let p = f64::from(x) * f64::from(y);
        let ok = p.is_finite();
        lanes[k % LANES] += if ok { p } else { 0.0 };
        n += u64::from(ok);
    }
    (n > 0).then(|| lanes.iter().sum::<f64>() / n as f64)
}

/// Delay of `b`'s rising edges after `a`'s, in seconds, in `(-T/2, T/2]`.
pub fn delay(a: &[f32], b: &[f32], dt: f64) -> Option<f64> {
    let (ph, period) = phase_rad(a, b, dt)?;
    Some(ph / std::f64::consts::TAU * period)
}

/// Phase of `b` relative to `a` in degrees, in `(-180, 180]`; positive
/// means `b` lags `a`.
pub fn phase(a: &[f32], b: &[f32], dt: f64) -> Option<f64> {
    let (ph, _) = phase_rad(a, b, dt)?;
    Some(ph.to_degrees())
}

fn phase_rad(a: &[f32], b: &[f32], dt: f64) -> Option<(f64, f64)> {
    let a_an = Analysis::new(a, dt);
    let period = a_an.timing.period?;
    let t0 = a_an.timing.first_rise?;
    let lv = levels(b)?;
    if !has_amplitude(&lv) {
        return None;
    }
    let mid = lv.mid();
    let h = HYSTERESIS * lv.amplitude();
    let mut band = Band::new(mid - h, mid + h, mid, mid);
    let (mut c, mut s, mut n) = (0.0f64, 0.0f64, 0u32);
    band.run(b, |t| {
        if t.rising {
            let theta = std::f64::consts::TAU * (t.t_ref * dt - t0) / period;
            c += theta.cos();
            s += theta.sin();
            n += 1;
        }
    });
    if n == 0 || (c * c + s * s).sqrt() < 1e-6 * f64::from(n) {
        return None;
    }
    let mut ph = s.atan2(c);
    if ph <= -std::f64::consts::PI {
        ph += std::f64::consts::TAU;
    }
    Some((ph, period))
}

/// Running statistics (Welford): count, min, max, mean, standard deviation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    count: u64,
    mean: f64,
    m2: f64,
    min: f64,
    max: f64,
}

impl Default for Stats {
    fn default() -> Self {
        Stats::new()
    }
}

impl Stats {
    pub fn new() -> Stats {
        Stats {
            count: 0,
            mean: 0.0,
            m2: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
        }
    }

    /// Add a value; non-finite values are ignored.
    pub fn push(&mut self, v: f64) {
        if !v.is_finite() {
            return;
        }
        self.count += 1;
        let d = v - self.mean;
        self.mean += d / self.count as f64;
        self.m2 += d * (v - self.mean);
        self.min = self.min.min(v);
        self.max = self.max.max(v);
    }

    pub fn reset(&mut self) {
        *self = Stats::new();
    }

    pub fn count(&self) -> u64 {
        self.count
    }
    /// `None` until at least one value was pushed (same for the others).
    pub fn mean(&self) -> Option<f64> {
        (self.count > 0).then_some(self.mean)
    }
    pub fn min(&self) -> Option<f64> {
        (self.count > 0).then_some(self.min)
    }
    pub fn max(&self) -> Option<f64> {
        (self.count > 0).then_some(self.max)
    }
    /// Population standard deviation (0 for a single value).
    pub fn std(&self) -> Option<f64> {
        (self.count > 0).then(|| (self.m2 / self.count as f64).sqrt())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {

    /// Unit step response of a second-order system (ζ < 1) at time `t`.
    fn second_order(t: f64, zeta: f64, wn: f64) -> f64 {
        if t <= 0.0 {
            return 0.0;
        }
        let wd = wn * (1.0 - zeta * zeta).sqrt();
        let phi = zeta.acos();
        1.0 - (-zeta * wn * t).exp() / (1.0 - zeta * zeta).sqrt() * (wd * t + phi).sin()
    }

    #[test]
    fn step_response_of_a_second_order_system() {
        let (zeta, fnat) = (0.2, 20e3);
        let wn = 2.0 * std::f64::consts::PI * fnat;
        let dt = 1e-7;
        let half = 1e-3; // square wave, 1 ms per level
        let x: Vec<f32> = (0..40_000)
            .map(|i| {
                let t = i as f64 * dt;
                let k = (t / half).floor();
                let since = t - k * half;
                let rising = (k as i64) % 2 == 0;
                // Each level change starts from the settled previous level.
                let y = second_order(since, zeta, wn);
                (if rising { y } else { 1.0 - y }) as f32
            })
            .collect();
        // True values from the formula: settling measured from the 50 %
        // crossing, ringing at the damped natural frequency.
        let fine = 1e-9;
        let t50 = (0..)
            .map(|i| i as f64 * fine)
            .find(|&t| second_order(t, zeta, wn) >= 0.5)
            .unwrap();
        let mut last_out = 0.0;
        let mut t = 0.0;
        while t < half {
            if (second_order(t, zeta, wn) - 1.0).abs() > SETTLE_BAND {
                last_out = t;
            }
            t += fine;
        }
        let want_settle = last_out - t50;
        let want_ring = fnat * (1.0 - zeta * zeta).sqrt();
        let lv = levels(&x).unwrap();
        let s = step_response(&x, dt, &lv);
        let settle = s.settle.unwrap();
        assert!(
            (settle - want_settle).abs() < 0.05 * want_settle,
            "{settle} vs {want_settle}"
        );
        let ring = s.ring_freq.unwrap();
        assert!(
            (ring - want_ring).abs() < 0.03 * want_ring,
            "{ring} vs {want_ring}"
        );
        // Overshoot of the same record, against exp(−πζ/√(1−ζ²)).
        let os = Analysis::new(&x, dt).get(MeasureKind::Overshoot).unwrap();
        let want_os = 100.0 * (-std::f64::consts::PI * zeta / (1.0 - zeta * zeta).sqrt()).exp();
        assert!((os - want_os).abs() < 1.0, "{os} vs {want_os}");
    }

    #[test]
    fn a_clean_square_wave_settles_at_once_and_does_not_ring() {
        let x: Vec<f32> = (0..10_000)
            .map(|i| if (i / 1000) % 2 == 0 { 1.0 } else { 0.0 })
            .collect();
        let s = step_response(&x, 1e-6, &levels(&x).unwrap());
        assert!(s.settle.unwrap() <= 1e-6);
        assert_eq!(s.ring_freq, None);
        // A sine never settles within 2 %.
        let sine: Vec<f32> = (0..10_000).map(|i| (i as f32 * 0.01).sin()).collect();
        assert_eq!(
            step_response(&sine, 1e-6, &levels(&sine).unwrap()).settle,
            None
        );
    }

    #[test]
    fn period_jitter_of_a_jittery_clock() {
        // 1 MHz clock, Gaussian period jitter σ = 2 ns, 50 ns linear edges,
        // sampled at 100 MS/s.
        let (dt, sigma, rise) = (1e-8, 2e-9, 5e-8);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut uniform = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut edges = vec![1e-6];
        let mut periods = Vec::new();
        for _ in 0..2000 {
            let g = (-2.0 * uniform().max(1e-300).ln()).sqrt()
                * (2.0 * std::f64::consts::PI * uniform()).cos();
            let p = 1e-6 + sigma * g;
            periods.push(p);
            let last = *edges.last().unwrap();
            edges.push(last + p);
        }
        let n = (edges.last().unwrap() / dt) as usize;
        let mut k = 0;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 * dt;
                while k + 1 < edges.len() && t > edges[k + 1] - rise {
                    k += 1;
                }
                let (r, p) = (edges[k], edges.get(k + 1).map_or(1e-6, |e| e - edges[k]));
                let f = r + p / 2.0;
                let ramp = |e: f64| ((t - e) / rise + 0.5).clamp(0.0, 1.0);
                let v = if t < r + p / 4.0 {
                    ramp(r)
                } else if t < f + p / 4.0 {
                    1.0 - ramp(f)
                } else {
                    ramp(edges.get(k + 1).copied().unwrap_or(f64::INFINITY))
                };
                v as f32
            })
            .collect();
        let j = period_jitter(&x, dt, &levels(&x).unwrap()).unwrap();
        let mean = periods.iter().sum::<f64>() / periods.len() as f64;
        let true_rms =
            (periods.iter().map(|p| (p - mean).powi(2)).sum::<f64>() / periods.len() as f64).sqrt();
        assert!(j.periods >= 1990, "{}", j.periods);
        assert!(
            (j.rms - true_rms).abs() < 0.1 * true_rms,
            "{} vs {true_rms}",
            j.rms
        );
        assert!(j.pp > 4.0 * true_rms);
        assert!((j.mean - 1e-6).abs() < 1e-9);
    }
    use super::*;
    use crate::testsig::{sine, through_adc};
    use proptest::prelude::*;

    const FS: f64 = 1e6;
    const DT: f64 = 1.0 / FS;

    fn rel(a: f64, b: f64) -> f64 {
        ((a - b) / b).abs()
    }

    #[test]
    fn sine_1khz_1vpp() {
        let x = through_adc(&sine(10_000, FS, 1000.0, 0.5, 0.3, 0.0));
        let an = Analysis::new(&x, DT);
        let f = an.get(MeasureKind::Freq).unwrap();
        assert!(rel(f, 1000.0) < 0.001, "freq {f}");
        assert!(rel(an.get(MeasureKind::Period).unwrap(), 1e-3) < 0.001);
        let vpp = an.get(MeasureKind::Vpp).unwrap();
        assert!(rel(vpp, 1.0) < 0.01, "vpp {vpp}");
        assert!(rel(an.get(MeasureKind::Vrms).unwrap(), 0.5 / 2f64.sqrt()) < 0.01);
        assert!(an.get(MeasureKind::Vmean).unwrap().abs() < 0.005);
        assert!(rel(an.get(MeasureKind::Vamp).unwrap(), 1.0) < 0.02);
        let duty = an.get(MeasureKind::Duty).unwrap();
        assert!((duty - 50.0).abs() < 0.5, "duty {duty}");
    }

    fn square(n: usize, period: usize, high: usize, lo: f64, hi: f64) -> Vec<f64> {
        (0..n)
            .map(|k| if k % period < high { hi } else { lo })
            .collect()
    }

    #[test]
    fn square_25_percent() {
        // 1 kHz, 25 % duty; start mid-period so the record edges are partial.
        let v: Vec<f64> = square(10_037, 1000, 250, -0.1, 0.3);
        let x = through_adc(&v[37..]);
        let an = Analysis::new(&x, DT);
        assert!((an.get(MeasureKind::Duty).unwrap() - 25.0).abs() < 0.2);
        assert!(rel(an.get(MeasureKind::Freq).unwrap(), 1000.0) < 0.001);
        assert!(rel(an.get(MeasureKind::Pwidth).unwrap(), 250e-6) < 0.005);
        assert!(rel(an.get(MeasureKind::Nwidth).unwrap(), 750e-6) < 0.005);
        assert!((an.get(MeasureKind::Vtop).unwrap() - 0.3).abs() < 0.005);
        assert!((an.get(MeasureKind::Vbase).unwrap() + 0.1).abs() < 0.005);
    }

    #[test]
    fn top_base_ignore_overshoot() {
        // Square with 20 % overshoot spikes after each rising edge.
        let mut v = square(10_000, 1000, 500, 0.0, 0.4);
        for k in (0..10_000).step_by(1000) {
            for s in &mut v[k..k + 10] {
                *s = 0.48;
            }
        }
        let x = through_adc(&v);
        let lv = levels(&x).unwrap();
        assert!((lv.top - 0.4).abs() < 0.005, "top {}", lv.top);
        assert!((lv.max - 0.48).abs() < 0.005);
        assert!(lv.base.abs() < 0.005);
    }

    #[test]
    fn triangle_falls_back_to_extremes() {
        let v: Vec<f64> = (0..10_000)
            .map(|k| {
                let p = (k % 1000) as f64 / 1000.0;
                if p < 0.5 {
                    p * 0.8 - 0.2
                } else {
                    (1.0 - p) * 0.8 - 0.2
                }
            })
            .collect();
        let lv = levels(&through_adc(&v)).unwrap();
        assert!((lv.top - lv.max).abs() < 0.01 && (lv.base - lv.min).abs() < 0.01);
    }

    /// Trapezoid: base 0 V, top 0.4 V, `ramp` samples to rise and to fall.
    fn trapezoid(n: usize, period: usize, ramp: usize) -> Vec<f64> {
        (0..n)
            .map(|k| {
                let p = k % period;
                let half = period / 2;
                let r = ramp as f64;
                if p < ramp {
                    0.4 * p as f64 / r
                } else if p < half {
                    0.4
                } else if p < half + ramp {
                    0.4 * (1.0 - (p - half) as f64 / r)
                } else {
                    0.0
                }
            })
            .collect()
    }

    #[test]
    fn rise_and_fall_of_ramp() {
        // 100-sample ramps → 10–90 % is 80 samples = 80 µs at 1 MS/s.
        let v = trapezoid(20_050, 2000, 100);
        let x = through_adc(&v[50..]);
        let an = Analysis::new(&x, DT);
        let rise = an.get(MeasureKind::Rise).unwrap();
        let fall = an.get(MeasureKind::Fall).unwrap();
        assert!(rel(rise, 80e-6) < 0.02, "rise {rise}");
        assert!(rel(fall, 80e-6) < 0.02, "fall {fall}");
    }

    #[test]
    fn phase_of_quadrature_sines() {
        let a = through_adc(&sine(10_000, FS, 1000.0, 0.4, 0.0, 0.0));
        let b = through_adc(&sine(
            10_000,
            FS,
            1000.0,
            0.3,
            -std::f64::consts::FRAC_PI_2,
            0.05,
        ));
        let ph = phase(&a, &b, DT).unwrap();
        assert!((ph - 90.0).abs() < 0.5, "phase {ph}");
        let d = delay(&a, &b, DT).unwrap();
        assert!((d - 250e-6).abs() < 2e-6, "delay {d}");
        // Swapped: b leads.
        assert!((phase(&b, &a, DT).unwrap() + 90.0).abs() < 0.5);
        assert!((measure_pair(MeasureKind::Phase, &a, &b, DT).unwrap() - ph).abs() < 1e-12);
    }

    #[test]
    fn phase_near_180_does_not_cancel() {
        let a = through_adc(&sine(10_000, FS, 1000.0, 0.4, 0.0, 0.0));
        let b = through_adc(&sine(10_000, FS, 1000.0, 0.4, std::f64::consts::PI, 0.0));
        let ph = phase(&a, &b, DT).unwrap();
        assert!((ph.abs() - 180.0).abs() < 0.5, "phase {ph}");
    }

    #[test]
    fn not_measurable() {
        let dc = vec![0.1f32; 1000];
        let an = Analysis::new(&dc, DT);
        assert_eq!(an.get(MeasureKind::Freq), None);
        assert_eq!(an.get(MeasureKind::Rise), None);
        assert!((an.get(MeasureKind::Vmean).unwrap() - 0.1).abs() < 1e-6);
        // Less than a full period.
        let half = through_adc(&sine(400, FS, 1000.0, 0.4, 0.0, 0.0));
        assert_eq!(measure(MeasureKind::Period, &half, DT), None);
        assert_eq!(Analysis::new(&[], DT).get(MeasureKind::Vpp), None);
        assert_eq!(an.get(MeasureKind::Phase), None);
    }

    #[test]
    fn noisy_sine_frequency() {
        // Deterministic pseudo-noise of ±10 % amplitude: hysteresis must hold.
        let mut seed = 12345u32;
        let v: Vec<f64> = sine(20_000, FS, 1234.0, 0.4, 1.0, 0.0)
            .into_iter()
            .map(|s| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                s + 0.04 * (f64::from(seed >> 8) / f64::from(1u32 << 24) - 0.5) * 2.0
            })
            .collect();
        let f = measure(MeasureKind::Freq, &through_adc(&v), DT).unwrap();
        assert!(rel(f, 1234.0) < 0.002, "freq {f}");
    }

    #[test]
    fn stats_welford() {
        let mut s = Stats::new();
        assert_eq!(s.mean(), None);
        for v in [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0] {
            s.push(v);
        }
        s.push(f64::NAN);
        assert_eq!(s.count(), 8);
        assert_eq!(s.mean(), Some(5.0));
        assert_eq!(s.std(), Some(2.0));
        assert_eq!((s.min(), s.max()), (Some(2.0), Some(9.0)));
        s.reset();
        assert_eq!(s.count(), 0);
    }

    #[test]
    fn kind_metadata() {
        assert_eq!(MeasureKind::Pwidth.unit(), "s");
        assert_eq!(MeasureKind::Phase.unit(), "°");
        assert!(MeasureKind::Delay.is_pair() && !MeasureKind::Vpp.is_pair());
        assert!(MeasureKind::Power.is_pair() && MeasureKind::Power.unit() == "W");
        assert_eq!(MeasureKind::Snr.unit(), "dB");
        assert_eq!(MeasureKind::Enob.unit(), "bits");
        assert_eq!(MeasureKind::Overshoot.unit(), "%");
        assert!(MeasureKind::Thd.is_spectral() && !MeasureKind::Power.is_spectral());
    }

    #[test]
    fn serde_names() {
        let names: Vec<String> = MeasureKind::ALL[17..]
            .iter()
            .map(|k| serde_json::to_string(k).unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "\"power\"",
                "\"overshoot\"",
                "\"preshoot\"",
                "\"thd\"",
                "\"snr\"",
                "\"sinad\"",
                "\"enob\"",
                "\"settle\"",
                "\"ringfreq\"",
                "\"jitter\"",
                "\"jitterpp\""
            ]
        );
        let k: MeasureKind = serde_json::from_str("\"sinad\"").unwrap();
        assert_eq!(k, MeasureKind::Sinad);
    }

    #[test]
    fn power_of_known_product() {
        // 0.4 V and 0.3 A sines 60° apart: mean power 0.4·0.3/2·cos 60°.
        let a = through_adc(&sine(10_000, FS, 1000.0, 0.4, 0.0, 0.0));
        let b = through_adc(&sine(
            10_000,
            FS,
            1000.0,
            0.3,
            -std::f64::consts::FRAC_PI_3,
            0.0,
        ));
        let want = 0.4 * 0.3 / 2.0 * 0.5;
        let p = measure_pair(MeasureKind::Power, &a, &b, DT).unwrap();
        assert!(rel(p, want) < 0.01, "power {p} want {want}");
        // DC: 0.2 V × 0.1 A.
        let p = power(&[0.2; 100], &[0.1; 50]).unwrap();
        assert!((p - 0.02).abs() < 1e-6);
        assert_eq!(power(&[f32::NAN], &[1.0]), None);
        assert_eq!(measure(MeasureKind::Power, &a, DT), None);
    }

    #[test]
    fn overshoot_and_preshoot_of_square() {
        // 0–0.4 V square; 10 % overshoot after each rising edge, 5 %
        // preshoot just before it.
        let mut v = square(10_000, 1000, 500, 0.0, 0.4);
        for k in (0..10_000).step_by(1000) {
            for s in &mut v[k..k + 8] {
                *s = 0.44;
            }
            if k >= 8 {
                for s in &mut v[k - 8..k] {
                    *s = -0.02;
                }
            }
        }
        let x = through_adc(&v);
        let an = Analysis::new(&x, DT);
        let o = an.get(MeasureKind::Overshoot).unwrap();
        let p = an.get(MeasureKind::Preshoot).unwrap();
        assert!((o - 10.0).abs() < 1.0, "overshoot {o}");
        assert!((p - 5.0).abs() < 1.0, "preshoot {p}");
        // A clean square has none.
        let clean = Analysis::new(&through_adc(&square(10_000, 1000, 500, 0.0, 0.4)), DT);
        assert!(clean.get(MeasureKind::Overshoot).unwrap().abs() < 0.5);
    }

    #[test]
    fn spectral_kinds() {
        // 1 % third harmonic.
        let a = sine(65_536, FS, 1000.0, 0.4, 0.0, 0.0);
        let h3 = sine(65_536, FS, 3000.0, 0.004, 0.0, 0.0);
        let x: Vec<f32> = a.iter().zip(&h3).map(|(p, q)| (p + q) as f32).collect();
        let thd = measure(MeasureKind::Thd, &x, DT).unwrap();
        assert!((thd - 1.0).abs() < 0.1, "thd {thd}");
        let an = Analysis::with_harmonics(&x, DT);
        assert_eq!(an.get(MeasureKind::Thd), Some(thd));
        let sinad = an.get(MeasureKind::Sinad).unwrap();
        assert!((sinad - 40.0).abs() < 0.5, "sinad {sinad}");
        let enob = an.get(MeasureKind::Enob).unwrap();
        assert!((enob - (sinad - 1.76) / 6.02).abs() < 1e-9);
        assert!(an.get(MeasureKind::Snr).unwrap() > 60.0);
        // Not computed by `new`.
        assert_eq!(Analysis::new(&x, DT).get(MeasureKind::Thd), None);
    }

    proptest! {
        #[test]
        fn sine_frequency_any(
            f in 50.0f64..50_000.0,
            peak in 0.05f64..0.5,
            ph in 0.0f64..6.0,
        ) {
            // At least 5 periods in the record.
            let n = ((5.0 * FS / f) as usize).max(2000);
            let x = through_adc(&sine(n, FS, f, peak, ph, 0.0));
            let m = measure(MeasureKind::Freq, &x, DT).unwrap();
            prop_assert!(rel(m, f) < 0.005, "f {} measured {}", f, m);
        }

        /// The skipping `run` reports exactly what per-sample `step` does.
        #[test]
        fn band_run_matches_step(
            x in proptest::collection::vec(prop_oneof![9 => -1.0f32..1.0, 1 => Just(f32::NAN)], 0..400),
            lo in -0.8f64..0.0,
            w in 0.0f64..0.8,
            edge in any::<bool>(),
        ) {
            let hi = lo + w;
            let (ru, rd) = if edge { (lo, hi) } else { (0.5 * (lo + hi), 0.5 * (lo + hi)) };
            let mut a = Band::new(lo, hi, ru, rd);
            let mut b = Band::new(lo, hi, ru, rd);
            let mut want = Vec::new();
            for (i, &v) in x.iter().enumerate() {
                if let Some(t) = a.step(i, v) {
                    want.push(t);
                }
            }
            let mut got = Vec::new();
            b.run(&x, |t| got.push(t));
            prop_assert_eq!(want, got);
        }

        #[test]
        fn level_ordering(x in proptest::collection::vec(-5.0f32..5.0, 1..500)) {
            let lv = levels(&x).unwrap();
            prop_assert!(lv.min <= lv.mean + 1e-6 && lv.mean <= lv.max + 1e-6);
            prop_assert!(lv.min <= lv.base && lv.base <= lv.top && lv.top <= lv.max);
            prop_assert!(lv.rms + 1e-6 >= lv.mean.abs());
        }
    }
}
