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
//!
//! No allocation: every function is a fixed number of passes over the slice
//! with stack-only state. Non-finite samples are skipped.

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
}

impl MeasureKind {
    pub const ALL: [MeasureKind; 17] = [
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
    ];

    /// Unit string as used in `MeasurementValue.unit`.
    pub fn unit(self) -> &'static str {
        use MeasureKind::*;
        match self {
            Vpp | Vmax | Vmin | Vmean | Vrms | Vamp | Vtop | Vbase => "V",
            Freq => "Hz",
            Period | Rise | Fall | Pwidth | Nwidth | Delay => "s",
            Duty => "%",
            Phase => "°",
        }
    }

    /// True for measurements between two channels.
    pub fn is_pair(self) -> bool {
        matches!(self, MeasureKind::Phase | MeasureKind::Delay)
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

/// Min, max, mean, RMS, top and base. `None` if no finite sample.
pub fn levels(x: &[f32]) -> Option<Levels> {
    let mut n = 0usize;
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    let mut sum = 0.0f64;
    let mut sum2 = 0.0f64;
    for &v in x {
        if v.is_finite() {
            n += 1;
            min = min.min(v);
            max = max.max(v);
            let d = f64::from(v);
            sum += d;
            sum2 += d * d;
        }
    }
    if n == 0 {
        return None;
    }
    let (min, max) = (f64::from(min), f64::from(max));
    let (top, base) = top_base(x, min, max);
    Some(Levels {
        min,
        max,
        mean: sum / n as f64,
        rms: (sum2 / n as f64).sqrt(),
        top,
        base,
    })
}

/// Histogram mode method: the most common level in the upper half is the
/// top, in the lower half the base. The mode is accepted only when it
/// clearly stands out: it holds at least 5 % of its half's samples and at
/// least 1.5× the average count of the occupied bins in that half.
/// Otherwise (e.g. a triangle, whose histogram is flat) the extreme
/// (max/min) is used.
fn top_base(x: &[f32], min: f64, max: f64) -> (f64, f64) {
    let span = max - min;
    if span <= f64::EPSILON * max.abs().max(1.0) {
        return (max, min);
    }
    let mut count = [0u32; HIST_BINS];
    let mut sum = [0.0f64; HIST_BINS];
    let scale = (HIST_BINS as f64 - 1e-6) / span;
    for &v in x {
        if v.is_finite() {
            let d = f64::from(v);
            let b = (((d - min) * scale) as usize).min(HIST_BINS - 1);
            count[b] += 1;
            sum[b] += d;
        }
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
    let top = mode(&mut (half..HIST_BINS).rev()).map_or(max, |k| sum[k] / f64::from(count[k]));
    let base = mode(&mut (0..half)).map_or(min, |k| sum[k] / f64::from(count[k]));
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

/// Period, pulse widths and edge times in one pass (two state machines).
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

    for (i, &v) in x.iter().enumerate() {
        if let Some(t) = mid_band.step(i, v) {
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
        }
        if let Some(t) = edge_band.step(i, v) {
            if t.rising {
                rise.add(t.t_far - t.t_ref);
            } else {
                fall.add(t.t_far - t.t_ref);
            }
        }
    }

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

/// Everything measurable on one record, computed once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Analysis {
    pub levels: Option<Levels>,
    pub timing: Timing,
}

impl Analysis {
    /// Analyse `x` sampled every `dt` seconds (three passes).
    pub fn new(x: &[f32], dt: f64) -> Analysis {
        let levels = levels(x);
        let timing = levels.map(|lv| timing(x, dt, &lv)).unwrap_or_default();
        Analysis { levels, timing }
    }

    /// The value of a single-channel measurement; `None` for phase/delay
    /// (use `phase`/`delay`) and for anything not measurable.
    pub fn get(&self, kind: MeasureKind) -> Option<f64> {
        use MeasureKind::*;
        let t = &self.timing;
        let lv = self.levels;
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
            Phase | Delay => None,
        }
    }
}

/// One measurement on one record. For several kinds on the same record use
/// `Analysis::new` once and `Analysis::get`.
pub fn measure(kind: MeasureKind, x: &[f32], dt: f64) -> Option<f64> {
    Analysis::new(x, dt).get(kind)
}

/// Any measurement; phase/delay compare `a` against `b`, everything else
/// is measured on `a`.
pub fn measure_pair(kind: MeasureKind, a: &[f32], b: &[f32], dt: f64) -> Option<f64> {
    match kind {
        MeasureKind::Phase => phase(a, b, dt),
        MeasureKind::Delay => delay(a, b, dt),
        k => measure(k, a, dt),
    }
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
    for (i, &v) in b.iter().enumerate() {
        if let Some(t) = band.step(i, v) {
            if t.rising {
                let theta = std::f64::consts::TAU * (t.t_ref * dt - t0) / period;
                c += theta.cos();
                s += theta.sin();
                n += 1;
            }
        }
    }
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

        #[test]
        fn level_ordering(x in proptest::collection::vec(-5.0f32..5.0, 1..500)) {
            let lv = levels(&x).unwrap();
            prop_assert!(lv.min <= lv.mean + 1e-6 && lv.mean <= lv.max + 1e-6);
            prop_assert!(lv.min <= lv.base && lv.base <= lv.top && lv.top <= lv.max);
            prop_assert!(lv.rms + 1e-6 >= lv.mean.abs());
        }
    }
}
