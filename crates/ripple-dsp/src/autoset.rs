//! Auto-set and the 1-2-5 scale helpers.
//!
//! [`autoset`] is a pure function from one raw capture per channel to a
//! recommended V/div, offset, s/div and trigger. It is not on the hot path
//! (it runs once per button press) and converts the records to volts in a
//! temporary buffer.
//!
//! # What the engine should capture
//!
//! 1. Both channels DC-coupled at gain ×1 (±5.12 V at the input, the widest
//!    range), so nothing clips.
//! 2. A fast pass: the highest rate for the active channel count (15 MS/s
//!    for two channels, 30 MS/s for one) with at least 64 k samples per
//!    channel. This resolves 5 MHz (6 samples per period at 30 MS/s) up to
//!    roughly 1 kHz.
//! 3. If the result has `retry_rate` set, capture again at that rate (at
//!    least 64 k samples) and call `autoset` again. A slow signal (e.g.
//!    50 Hz) asks for a slower rate; 100 kS/s × 64 k samples covers 0.64 s,
//!    i.e. 32 periods at 50 Hz. A signal sampled too coarsely asks for a
//!    faster one. Two passes are enough from 50 Hz to 5 MHz.
//! 4. Optionally, once the V/div is known, switch to the hardware gain it
//!    implies and run once more for a more precise amplitude.

use crate::measure::{Analysis, MeasureKind};
use ripple_core::VoltLut;

const MANTISSAS: [f64; 3] = [1.0, 2.0, 5.0];
const REL_EPS: f64 = 1e-9;

/// The `i`-th value of the 1-2-5 sequence: `i = 3·decade + j`, so `0` → 1,
/// `1` → 2, `2` → 5, `3` → 10, `-1` → 0.5, …
fn step_value(i: i64) -> f64 {
    let d = i.div_euclid(3);
    let j = i.rem_euclid(3) as usize;
    MANTISSAS[j] * 10f64.powi(d as i32)
}

/// Largest index whose value is ≤ `v` (with a small relative tolerance).
fn floor_index(v: f64) -> i64 {
    let d = v.log10().floor() as i64;
    let mut i = 3 * (d - 1);
    while step_value(i + 1) <= v * (1.0 + REL_EPS) {
        i += 1;
    }
    while step_value(i) > v * (1.0 + REL_EPS) {
        i -= 1;
    }
    i
}

/// Smallest 1-2-5 value ≥ `v`. Non-positive or non-finite input gives `v`.
pub fn at_least(v: f64) -> f64 {
    if !(v.is_finite() && v > 0.0) {
        return v;
    }
    let i = floor_index(v);
    if step_value(i) >= v * (1.0 - REL_EPS) {
        step_value(i)
    } else {
        step_value(i + 1)
    }
}

/// The next 1-2-5 value strictly above `v` (e.g. 0.2 → 0.5, 0.3 → 0.5).
pub fn step_up(v: f64) -> f64 {
    if !(v.is_finite() && v > 0.0) {
        return v;
    }
    step_value(floor_index(v) + 1)
}

/// The next 1-2-5 value strictly below `v` (e.g. 0.5 → 0.2, 0.3 → 0.2).
pub fn step_down(v: f64) -> f64 {
    if !(v.is_finite() && v > 0.0) {
        return v;
    }
    let i = floor_index(v);
    if step_value(i) >= v * (1.0 - REL_EPS) {
        step_value(i - 1)
    } else {
        step_value(i)
    }
}

/// The 1-2-5 value nearest to `v` on a log scale.
pub fn nearest(v: f64) -> f64 {
    if !(v.is_finite() && v > 0.0) {
        return v;
    }
    let i = floor_index(v);
    let (lo, hi) = (step_value(i), step_value(i + 1));
    if (v / lo).ln() <= (hi / v).ln() {
        lo
    } else {
        hi
    }
}

/// One channel's capture for auto-set.
#[derive(Debug, Clone, Copy)]
pub struct ChannelCapture<'a> {
    pub raw: &'a [u8],
    /// Volts at the probe tip for the gain and probe the capture used.
    pub lut: &'a VoltLut,
}

/// Bounds for the recommendation (probe factor included).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutosetLimits {
    pub min_volts_per_div: f64,
    pub max_volts_per_div: f64,
    pub min_sec_per_div: f64,
    pub max_sec_per_div: f64,
}

impl Default for AutosetLimits {
    /// 10 mV … 5 V/div (×1 probe) and 10 ns … 10 s/div.
    fn default() -> Self {
        AutosetLimits {
            min_volts_per_div: 0.01,
            max_volts_per_div: 5.0,
            min_sec_per_div: 10e-9,
            max_sec_per_div: 10.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AutosetInput<'a> {
    /// `None` for a disabled channel.
    pub channels: [Option<ChannelCapture<'a>>; 2],
    /// Samples per second per channel.
    pub sample_rate: f64,
    pub limits: AutosetLimits,
}

/// What auto-set found on one channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelEstimate {
    pub vmin: f64,
    pub vmax: f64,
    pub top: f64,
    pub base: f64,
    /// Peak-to-peak in ADC codes (signal-to-quantisation figure).
    pub span_codes: f64,
    pub freq: Option<f64>,
    /// Raw 0 or 255 seen: the amplitude is a lower bound.
    pub clipped: bool,
    /// Recommended V/div (1-2-5) so the signal spans about 3–7 divisions.
    pub volts_per_div: f64,
    /// Recommended vertical offset (volts added before display) to centre
    /// the signal; 0 when there is no signal.
    pub offset: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Autoset {
    pub channels: [Option<ChannelEstimate>; 2],
    /// Recommended s/div (1-2-5), about 2–4 periods across 10 divisions.
    pub sec_per_div: f64,
    pub trigger_source: usize,
    /// Volts at the probe tip: the source's mid level `(top + base) / 2`.
    pub trigger_level: f64,
    /// When set, capture again at about this rate and re-run (see the
    /// module docs); the current recommendation is a best effort.
    pub retry_rate: Option<f64>,
}

/// Smallest span (codes) treated as a signal rather than noise.
const MIN_SIGNAL_CODES: f64 = 6.0;
/// Target fill: the smallest 1-2-5 V/div with `vpp / vdiv ≤ MAX_FILL`.
const MAX_FILL: f64 = 7.0;
/// Target periods across the 10 horizontal divisions.
const TARGET_PERIODS: f64 = 3.0;
/// Fewer samples per period than this asks for a faster capture.
const MIN_SAMPLES_PER_PERIOD: f64 = 5.0;
/// Rate requested for a faster pass, in samples per period.
const WANT_SAMPLES_PER_PERIOD: f64 = 50.0;
const MIN_RATE: f64 = 20_000.0;
const MAX_RATE: f64 = 30_000_000.0;

fn estimate(cap: &ChannelCapture, dt: f64, limits: &AutosetLimits) -> Option<ChannelEstimate> {
    if cap.raw.is_empty() {
        return None;
    }
    let volts: Vec<f32> = cap.raw.iter().map(|&r| cap.lut.volts(r)).collect();
    let an = Analysis::new(&volts, dt);
    let lv = an.levels?;
    let lsb = f64::from(cap.lut.lsb()).abs().max(f64::MIN_POSITIVE);
    let span_codes = lv.vpp() / lsb;
    let has_signal = span_codes >= MIN_SIGNAL_CODES;
    let freq = if has_signal {
        an.get(MeasureKind::Freq)
    } else {
        None
    };
    let clipped = cap.raw.iter().any(|&r| r == 0 || r == 255);

    let vdiv_lo = at_least(limits.min_volts_per_div);
    let vdiv_hi = limits.max_volts_per_div;
    let (volts_per_div, offset) = if has_signal {
        let v = at_least(lv.vpp() / MAX_FILL).clamp(vdiv_lo, vdiv_hi);
        (v, -0.5 * (lv.max + lv.min))
    } else {
        // No signal: keep ground centred, scale so the DC level is visible.
        let v = at_least(lv.max.abs().max(lv.min.abs()) / 3.0).clamp(vdiv_lo, vdiv_hi);
        (v, 0.0)
    };
    Some(ChannelEstimate {
        vmin: lv.min,
        vmax: lv.max,
        top: lv.top,
        base: lv.base,
        span_codes,
        freq,
        clipped,
        volts_per_div,
        offset,
    })
}

/// Recommend scales and a trigger from one capture per channel. `None` if
/// no channel has samples.
pub fn autoset(input: &AutosetInput) -> Option<Autoset> {
    let fs = input.sample_rate;
    if !(fs.is_finite() && fs > 0.0) {
        return None;
    }
    let dt = 1.0 / fs;
    let lim = &input.limits;
    let mut channels = [None, None];
    let mut record_len = 0usize;
    for (est, cap) in channels.iter_mut().zip(&input.channels) {
        if let Some(cap) = cap {
            record_len = record_len.max(cap.raw.len());
            *est = estimate(cap, dt, lim);
        }
    }
    if channels.iter().all(Option::is_none) {
        return None;
    }

    // Source: the periodic channel with the largest span in codes, else the
    // channel with the largest span.
    let score = |e: &Option<ChannelEstimate>, periodic: bool| -> f64 {
        e.as_ref()
            .filter(|e| !periodic || e.freq.is_some())
            .map_or(-1.0, |e| e.span_codes)
    };
    let pick = |periodic: bool| -> Option<usize> {
        let (s0, s1) = (score(&channels[0], periodic), score(&channels[1], periodic));
        if s0 < 0.0 && s1 < 0.0 {
            None
        } else if s1 > s0 {
            Some(1)
        } else {
            Some(0)
        }
    };
    let source = pick(true).or_else(|| pick(false)).unwrap_or(0);
    let src = channels[source].or(channels[1 - source])?;

    let duration = record_len as f64 * dt;
    let has_signal = src.span_codes >= MIN_SIGNAL_CODES;
    let (sec_per_div, retry_rate) = match src.freq {
        Some(f) => {
            let spp = fs / f;
            let retry = (spp < MIN_SAMPLES_PER_PERIOD && fs < MAX_RATE)
                .then(|| (f * WANT_SAMPLES_PER_PERIOD).clamp(MIN_RATE, MAX_RATE));
            (nearest(TARGET_PERIODS / f / 10.0), retry)
        }
        None => {
            // No complete periods: slower if there is a signal to find.
            let retry = (has_signal && fs > MIN_RATE).then(|| (fs / 100.0).max(MIN_RATE));
            (nearest((duration / 10.0).max(lim.min_sec_per_div)), retry)
        }
    };
    let sec_per_div = sec_per_div.clamp(at_least(lim.min_sec_per_div), lim.max_sec_per_div);

    Some(Autoset {
        channels,
        sec_per_div,
        trigger_source: source,
        trigger_level: 0.5 * (src.top + src.base),
        retry_rate,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::testsig::{quantise, sine};
    use proptest::prelude::*;
    use ripple_core::{Gain, GainCalibration};

    fn lut_x1() -> VoltLut {
        VoltLut::new(&GainCalibration::default(), Gain::X1, 1_000_000, 1.0)
    }

    fn run(raws: [Option<&[u8]>; 2], fs: f64) -> Autoset {
        let lut = lut_x1();
        let caps = raws.map(|r| r.map(|raw| ChannelCapture { raw, lut: &lut }));
        autoset(&AutosetInput {
            channels: caps,
            sample_rate: fs,
            limits: AutosetLimits::default(),
        })
        .unwrap()
    }

    fn periods_on_screen(a: &Autoset, f: f64) -> f64 {
        10.0 * a.sec_per_div * f
    }

    #[test]
    fn steps() {
        assert_eq!(step_up(0.2), 0.5);
        assert_eq!(step_up(0.5), 1.0);
        assert_eq!(step_up(0.3), 0.5);
        assert_eq!(step_down(0.5), 0.2);
        assert_eq!(step_down(1.0), 0.5);
        assert_eq!(step_down(0.3), 0.2);
        assert!((step_down(1e-3) - 5e-4).abs() < 1e-15);
        assert_eq!(nearest(0.3), 0.2);
        assert_eq!(nearest(0.35), 0.5);
        assert_eq!(nearest(7.0), 5.0);
        assert_eq!(nearest(8.0), 10.0);
        assert_eq!(at_least(0.21), 0.5);
        assert_eq!(at_least(0.2), 0.2);
        assert!((at_least(3e-8) - 5e-8).abs() < 1e-20);
    }

    #[test]
    fn sine_1khz_2vpp() {
        let fs = 1e6;
        let raw = quantise(&sine(65_536, fs, 1000.0, 1.0, 0.0, 0.0), &lut_x1());
        let a = run([Some(&raw), None], fs);
        let ch = a.channels[0].unwrap();
        assert!((ch.freq.unwrap() - 1000.0).abs() < 2.0);
        assert_eq!(ch.volts_per_div, 0.5); // 2 Vpp → 4 div
        assert!(ch.offset.abs() < 0.05);
        assert_eq!(a.sec_per_div, 0.2e-3);
        assert_eq!(a.trigger_source, 0);
        assert!(a.trigger_level.abs() < 0.05);
        assert_eq!(a.retry_rate, None);
    }

    #[test]
    fn offset_square_is_centred() {
        let fs = 1e6;
        let v: Vec<f64> = (0..65_536)
            .map(|k| if (k / 500) % 2 == 0 { 3.3 } else { 0.0 })
            .collect();
        let raw = quantise(&v, &lut_x1());
        let a = run([Some(&raw), None], fs);
        let ch = a.channels[0].unwrap();
        assert_eq!(ch.volts_per_div, 0.5); // 3.3 V → 6.6 div
        assert!((ch.offset + 1.65).abs() < 0.05);
        assert!((a.trigger_level - 1.65).abs() < 0.05);
        let p = periods_on_screen(&a, 1000.0);
        assert!((2.0..=4.0).contains(&p), "{p}");
    }

    #[test]
    fn locks_from_50hz_to_5mhz() {
        // (frequency, sample rate a two-pass auto-set would end up at)
        for (f, fs) in [
            (50.0, 100e3),
            (1e3, 1e6),
            (100e3, 15e6),
            (1e6, 30e6),
            (5e6, 30e6),
        ] {
            let raw = quantise(&sine(65_536, fs, f, 1.5, 0.7, 0.2), &lut_x1());
            let a = run([Some(&raw), None], fs);
            let ch = a.channels[0].unwrap();
            let fm = ch.freq.unwrap();
            assert!((fm - f).abs() / f < 0.01, "{f}: {fm}");
            let p = periods_on_screen(&a, f);
            assert!((1.9..=5.0).contains(&p), "{f}: {p} periods");
            assert_eq!(ch.volts_per_div, 0.5, "{f}");
            assert!((a.trigger_level - 0.2).abs() < 0.08, "{f}");
            assert_eq!(a.retry_rate, None, "{f}");
        }
    }

    #[test]
    fn slow_signal_asks_for_slower_rate() {
        // 50 Hz at 15 MS/s × 64 k samples is 4.4 ms: no complete period.
        let fs = 15e6;
        let raw = quantise(&sine(65_536, fs, 50.0, 1.5, 0.0, 0.0), &lut_x1());
        let a = run([Some(&raw), None], fs);
        assert_eq!(a.channels[0].unwrap().freq, None);
        let r = a.retry_rate.unwrap();
        assert!(r < fs && r >= MIN_RATE);
    }

    #[test]
    fn coarse_signal_asks_for_faster_rate() {
        let fs = 1e6;
        let raw = quantise(&sine(65_536, fs, 330e3, 1.5, 0.0, 0.0), &lut_x1());
        let a = run([Some(&raw), None], fs);
        // 3 samples per period: aliasing risk, ask for ~50× the estimate.
        assert!(a.retry_rate.unwrap() > fs);
    }

    #[test]
    fn picks_periodic_channel() {
        let fs = 1e6;
        let lut = lut_x1();
        let flat = quantise(&vec![0.5; 65_536], &lut);
        let sig = quantise(&sine(65_536, fs, 2000.0, 0.4, 0.0, 0.0), &lut);
        let a = run([Some(&flat), Some(&sig)], fs);
        assert_eq!(a.trigger_source, 1);
        let ch1 = a.channels[0].unwrap();
        assert_eq!(ch1.freq, None);
        assert_eq!(ch1.offset, 0.0);
        assert_eq!(a.channels[1].unwrap().volts_per_div, 0.2);
        assert!(!ch1.clipped);
        let clip = quantise(&sine(65_536, fs, 2000.0, 9.0, 0.0, 0.0), &lut);
        assert!(run([Some(&clip), None], fs).channels[0].unwrap().clipped);
    }

    #[test]
    fn nothing_to_do() {
        let lut = lut_x1();
        let r = autoset(&AutosetInput {
            channels: [
                None,
                Some(ChannelCapture {
                    raw: &[],
                    lut: &lut,
                }),
            ],
            sample_rate: 1e6,
            limits: AutosetLimits::default(),
        });
        assert!(r.is_none());
    }

    proptest! {
        #[test]
        fn step_sequence_roundtrip(i in -30i64..30) {
            let v = step_value(i);
            prop_assert_eq!(step_up(v), step_value(i + 1));
            prop_assert_eq!(step_down(v), step_value(i - 1));
            prop_assert_eq!(nearest(v), v);
            prop_assert_eq!(at_least(v), v);
        }

        #[test]
        fn nearest_is_close(v in 1e-9f64..1e3) {
            let n = nearest(v);
            prop_assert!(n / v <= 1.6 && v / n <= 1.6);
            prop_assert!(at_least(v) >= v * (1.0 - 1e-9));
            prop_assert!(step_up(v) > v && step_down(v) < v);
        }
    }
}
