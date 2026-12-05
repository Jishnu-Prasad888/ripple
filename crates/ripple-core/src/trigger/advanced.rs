//! Pulse-width, runt, timeout and slope triggers.
//!
//! Each keeps the absolute index of the next sample (`n`) and stores event
//! times as absolute fractional indices, converting to positions relative
//! to the current call's `data[0]` only when reporting.

use super::{Edge, Polarity, Schmitt, SlopeCondition, Trigger, WidthCondition, crossing};

/// Fires on a pulse whose width meets a condition; the trigger point is the
/// pulse's ending edge. A positive pulse runs from a rising to a falling
/// transition of the Schmitt detector, a negative one the other way round.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PulseTrigger {
    pub polarity: Polarity,
    pub condition: WidthCondition,
    /// Samples.
    pub t1: f64,
    /// Samples (only for `Within` and `Outside`).
    pub t2: f64,
    schmitt: Schmitt,
    start: Option<f64>,
    n: u64,
}

impl PulseTrigger {
    pub fn new(
        polarity: Polarity,
        cond: WidthCondition,
        t1: f64,
        t2: f64,
        level: f32,
        hysteresis: f32,
    ) -> PulseTrigger {
        PulseTrigger {
            polarity,
            condition: cond,
            t1,
            t2,
            schmitt: Schmitt::new(level, hysteresis),
            start: None,
            n: 0,
        }
    }
}

impl Trigger for PulseTrigger {
    fn scan(&mut self, data: &[u8]) -> Option<(usize, f64)> {
        let base = self.n;
        let starts_rising = self.polarity == Polarity::Positive;
        for (i, &raw) in data.iter().enumerate() {
            let abs = base + i as u64;
            if let Some(t) = self.schmitt.step(abs, f32::from(raw)) {
                if t.rising == starts_rising {
                    self.start = Some(t.at);
                } else if let Some(s) = self.start.take() {
                    if self.condition.holds(t.at - s, self.t1, self.t2) {
                        self.n = abs + 1;
                        return Some((i, t.at - base as f64));
                    }
                }
            }
        }
        self.n = base + data.len() as u64;
        None
    }

    fn reset(&mut self) {
        self.schmitt.reset();
        self.start = None;
        self.n = 0;
    }
}

/// Fires on a runt: a positive runt crosses `low` upwards and returns below
/// it without reaching `high` (negative: crosses `high` downwards and
/// returns above it without reaching `low`). The trigger point is the
/// return crossing. Each crossing uses a Schmitt detector with
/// `± hysteresis` around its threshold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RuntTrigger {
    pub polarity: Polarity,
    pub low: f32,
    pub high: f32,
    schmitt: Schmitt,
    in_pulse: bool,
    reached: bool,
    n: u64,
}

impl RuntTrigger {
    pub fn new(polarity: Polarity, low: f32, high: f32, hysteresis: f32) -> RuntTrigger {
        let level = match polarity {
            Polarity::Positive => low,
            Polarity::Negative => high,
        };
        RuntTrigger {
            polarity,
            low,
            high,
            schmitt: Schmitt::new(level, hysteresis),
            in_pulse: false,
            reached: false,
            n: 0,
        }
    }
}

impl Trigger for RuntTrigger {
    fn scan(&mut self, data: &[u8]) -> Option<(usize, f64)> {
        let base = self.n;
        let positive = self.polarity == Polarity::Positive;
        for (i, &raw) in data.iter().enumerate() {
            let abs = base + i as u64;
            let s = f32::from(raw);
            let t = self.schmitt.step(abs, s);
            if let Some(t) = t {
                if t.rising == positive {
                    self.in_pulse = true;
                    self.reached = false;
                } else {
                    let fire = self.in_pulse && !self.reached;
                    self.in_pulse = false;
                    if fire {
                        self.n = abs + 1;
                        return Some((i, t.at - base as f64));
                    }
                }
            }
            if self.in_pulse && !self.reached {
                self.reached = if positive {
                    s >= self.high
                } else {
                    s <= self.low
                };
            }
        }
        self.n = base + data.len() as u64;
        None
    }

    fn reset(&mut self) {
        self.schmitt.reset();
        self.in_pulse = false;
        self.reached = false;
        self.n = 0;
    }
}

/// Fires when the signal stays high (`Positive`) or low (`Negative`) for
/// longer than `time` samples after a transition into that state. The
/// trigger point is the transition's crossing + `time`; it is reported at
/// the first sample at or after that point (and not before the transition
/// is confirmed). Fires at most once per stretch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeoutTrigger {
    pub state: Polarity,
    /// Samples.
    pub time: f64,
    schmitt: Schmitt,
    deadline: Option<f64>,
    n: u64,
}

impl TimeoutTrigger {
    pub fn new(state: Polarity, level: f32, hysteresis: f32, time: f64) -> TimeoutTrigger {
        TimeoutTrigger {
            state,
            time: time.max(0.0),
            schmitt: Schmitt::new(level, hysteresis),
            deadline: None,
            n: 0,
        }
    }
}

impl Trigger for TimeoutTrigger {
    fn scan(&mut self, data: &[u8]) -> Option<(usize, f64)> {
        let base = self.n;
        let want_high = self.state == Polarity::Positive;
        for (i, &raw) in data.iter().enumerate() {
            let abs = base + i as u64;
            if let Some(t) = self.schmitt.step(abs, f32::from(raw)) {
                self.deadline = (t.rising == want_high).then_some(t.at + self.time);
            }
            if let Some(d) = self.deadline {
                if abs as f64 >= d {
                    self.deadline = None;
                    self.n = abs + 1;
                    return Some((i, d - base as f64));
                }
            }
        }
        self.n = base + data.len() as u64;
        None
    }

    fn reset(&mut self) {
        self.schmitt.reset();
        self.deadline = None;
        self.n = 0;
    }
}

/// Fires when a transition from below `low` to above `high` (rising; or
/// the reverse for falling) takes less (`Lt`) or more (`Gt`) than `time`
/// samples. The transition time runs from the last crossing of the first
/// threshold to the crossing of the second; the trigger point is the
/// crossing of the second threshold. The two thresholds act as the
/// hysteresis: after a transition the signal must return past the first
/// threshold before the next one counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlopeTrigger {
    pub edge: Edge,
    pub low: f32,
    pub high: f32,
    pub condition: SlopeCondition,
    /// Samples.
    pub time: f64,
    armed: bool,
    first: Option<f64>,
    prev: Option<u8>,
    n: u64,
}

impl SlopeTrigger {
    pub fn new(edge: Edge, low: f32, high: f32, cond: SlopeCondition, time: f64) -> SlopeTrigger {
        let (low, high) = if low <= high {
            (low, high)
        } else {
            (high, low)
        };
        SlopeTrigger {
            edge,
            low,
            high,
            condition: cond,
            time,
            armed: false,
            first: None,
            prev: None,
            n: 0,
        }
    }
}

impl Trigger for SlopeTrigger {
    fn scan(&mut self, data: &[u8]) -> Option<(usize, f64)> {
        let base = self.n;
        let rising = self.edge == Edge::Rising;
        // First and second threshold in the direction of travel.
        let (first, second) = if rising {
            (self.low, self.high)
        } else {
            (self.high, self.low)
        };
        // Crossings are `p < t ≤ s` (up) and `p ≥ t > s` (down), as in the
        // Schmitt detector.
        let crosses = |p: f32, s: f32, t: f32| {
            if rising {
                p < t && s >= t
            } else {
                p >= t && s < t
            }
        };
        let mut prev = self.prev.map(f32::from);
        for (i, &raw) in data.iter().enumerate() {
            let abs = base + i as u64;
            let s = f32::from(raw);
            if let (Some(p), true) = (prev, self.armed) {
                if crosses(p, s, first) {
                    self.first = Some(crossing(p, s, first, abs));
                }
                if crosses(p, s, second) {
                    self.armed = false;
                    if let Some(t0) = self.first.take() {
                        let t1 = crossing(p, s, second, abs);
                        let ok = match self.condition {
                            SlopeCondition::Lt => t1 - t0 < self.time,
                            SlopeCondition::Gt => t1 - t0 > self.time,
                        };
                        if ok {
                            self.prev = Some(raw);
                            self.n = abs + 1;
                            return Some((i, t1 - base as f64));
                        }
                    }
                }
            }
            // Before the first threshold: (re-)arm.
            if (rising && s < first) || (!rising && s > first) {
                self.armed = true;
                self.first = None;
            }
            prev = Some(s);
        }
        self.prev = data.last().copied().or(self.prev);
        self.n = base + data.len() as u64;
        None
    }

    fn reset(&mut self) {
        self.armed = false;
        self.first = None;
        self.prev = None;
        self.n = 0;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::trigger::State;
    use proptest::prelude::*;

    /// Feed `data` in blocks ending at the sorted `cuts`, re-scanning after
    /// each hit like the engine does. Absolute trigger positions.
    fn run_split(t: &mut dyn Trigger, data: &[u8], cuts: &[usize]) -> Vec<f64> {
        let mut out = Vec::new();
        let mut start = 0usize;
        let mut bounds: Vec<usize> = cuts.iter().map(|&c| c.min(data.len())).collect();
        bounds.sort_unstable();
        bounds.push(data.len());
        for end in bounds {
            if end < start {
                continue;
            }
            let block = &data[start..end];
            let mut off = 0usize;
            while off < block.len() {
                match t.scan(&block[off..]) {
                    Some((i, pos)) => {
                        assert!(pos <= i as f64 + 1e-9);
                        out.push(start as f64 + off as f64 + pos);
                        off += i + 1;
                    }
                    None => break,
                }
            }
            start = end;
        }
        out
    }

    /// Crossing of `level` in `data[from..to]` in the given direction, as
    /// the triggers interpolate it (exactly one expected).
    fn find_crossing(data: &[u8], from: usize, to: usize, level: f32, rising: bool) -> f64 {
        for i in from.max(1)..to.min(data.len()) {
            let (p, s) = (f32::from(data[i - 1]), f32::from(data[i]));
            let hit = if rising {
                p < level && s >= level
            } else {
                p >= level && s < level
            };
            if hit {
                return crossing(p, s, level, i as u64);
            }
        }
        panic!("no crossing of {level} in {from}..{to}");
    }

    /// A random two-level signal. Each `seg` is (flat length, edge ramp
    /// length, level); flats get ±`noise` codes, ramps are noiseless and
    /// linear. Returns the codes and, per edge, the sample range spanning
    /// the ramp (with one flat sample either side).
    fn build(segs: &[(usize, usize, u8)], noise: u8, seed: u64) -> (Vec<u8>, Vec<(usize, usize)>) {
        let mut rng = seed | 1;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let mut data = Vec::new();
        let mut edges = Vec::new();
        let mut prev_level: Option<u8> = None;
        for &(flat, ramp, level) in segs {
            if let Some(pl) = prev_level {
                let from = data.len().saturating_sub(1);
                for k in 1..=ramp {
                    let f = k as f32 / (ramp + 1) as f32;
                    let v = f32::from(pl) + (f32::from(level) - f32::from(pl)) * f;
                    data.push(v.round() as u8);
                }
                edges.push((from, data.len() + 1));
            }
            for _ in 0..flat.max(1) {
                let span = u64::from(noise) * 2 + 1;
                let d = (next() % span) as i16 - i16::from(noise);
                data.push((i16::from(level) + d).clamp(0, 255) as u8);
            }
            prev_level = Some(level);
        }
        (data, edges)
    }

    fn same(got: &[f64], want: &[f64]) -> bool {
        got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    fn cuts_strategy() -> impl Strategy<Value = Vec<usize>> {
        proptest::collection::vec(0usize..3000, 0..12)
    }

    #[test]
    fn pulse_basic() {
        // Positive pulses of 5 and 20 samples.
        let mut d = vec![50u8; 10];
        d.extend([200; 5]);
        d.extend([50; 10]);
        d.extend([200; 20]);
        d.extend([50; 10]);
        let mut t = PulseTrigger::new(
            Polarity::Positive,
            WidthCondition::Lt,
            10.0,
            0.0,
            128.0,
            5.0,
        );
        let hits = t.find_all(&d);
        assert_eq!(hits.len(), 1);
        assert!((hits[0] - (14.0 + 72.0 / 150.0)).abs() < 1e-6, "{hits:?}");
        let mut t = PulseTrigger::new(
            Polarity::Positive,
            WidthCondition::Gt,
            10.0,
            0.0,
            128.0,
            5.0,
        );
        assert_eq!(t.find_all(&d).len(), 1);
        let mut t = PulseTrigger::new(
            Polarity::Negative,
            WidthCondition::Within,
            9.0,
            11.0,
            128.0,
            5.0,
        );
        // Negative pulses: the 10-sample gap between the two (the leading
        // low run has no start edge).
        assert_eq!(t.find_all(&d).len(), 1);
        assert_eq!(t.schmitt.state, State::Low);
    }

    #[test]
    fn timeout_and_runt_basic() {
        let mut d = vec![50u8; 10];
        d.extend([200; 30]);
        d.extend([50; 10]);
        d.extend([100; 5]); // runt
        d.extend([50; 10]);
        let mut t = TimeoutTrigger::new(Polarity::Positive, 128.0, 5.0, 20.0);
        let hits = t.find_all(&d);
        assert_eq!(hits.len(), 1);
        assert!((hits[0] - (9.0 + 78.0 / 150.0 + 20.0)).abs() < 1e-6);
        let mut r = RuntTrigger::new(Polarity::Positive, 80.0, 180.0, 5.0);
        let hits = r.find_all(&d);
        assert_eq!(hits.len(), 1);
        assert!((hits[0] - (54.0 + 0.4)).abs() < 1e-6, "{hits:?}");
    }

    #[test]
    fn slope_basic() {
        // Rising ramps: 10 codes/sample (fast) and 2 codes/sample (slow).
        let mut d = vec![20u8; 5];
        d.extend((1..=20).map(|k| (20 + 10 * k) as u8));
        d.extend([230u8; 5]);
        d.extend([20u8; 5]);
        d.extend((1..=100).map(|k| (20 + 2 * k) as u8));
        d.extend([230u8; 5]);
        let mut fast = SlopeTrigger::new(Edge::Rising, 50.0, 200.0, SlopeCondition::Lt, 20.0);
        assert_eq!(fast.find_all(&d).len(), 1);
        let mut slow = SlopeTrigger::new(Edge::Rising, 50.0, 200.0, SlopeCondition::Gt, 20.0);
        let h = slow.find_all(&d);
        assert_eq!(h.len(), 1);
        // 2 codes/sample from 20 at index 34: 200 is reached at k = 90.
        assert!((h[0] - (34.0 + 90.0)).abs() < 1e-6, "{h:?}");
        let mut none = SlopeTrigger::new(Edge::Falling, 50.0, 200.0, SlopeCondition::Lt, 100.0);
        assert_eq!(none.find_all(&d).len(), 1); // the one fast fall
    }

    fn two_level_segs() -> impl Strategy<Value = Vec<(usize, usize, bool)>> {
        proptest::collection::vec((1usize..60, 0usize..4, any::<bool>()), 2..40)
    }

    /// Alternate high/low regardless of the random bool (pulses).
    fn alternate(
        segs: &[(usize, usize, bool)],
        lo: u8,
        hi: u8,
        first_high: bool,
    ) -> Vec<(usize, usize, u8)> {
        segs.iter()
            .enumerate()
            .map(|(k, &(f, r, _))| (f, r, if (k % 2 == 0) == first_high { hi } else { lo }))
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        /// Exactly the qualifying pulses fire, at their ending edge, for
        /// any block split.
        #[test]
        fn pulse_width_exact(
            segs in two_level_segs(),
            lo in 20u8..90, hi in 166u8..240,
            hyst in 0.0f32..20.0, noise in 0u8..6,
            positive in any::<bool>(), cond in 0u8..4,
            t1 in 1.0f64..50.0, dt in 0.0f64..30.0,
            first_high in any::<bool>(),
            cuts in cuts_strategy(), seed in any::<u64>(),
        ) {
            let level = 128.0f32;
            let (data, edges) = build(&alternate(&segs, lo, hi, first_high), noise, seed);
            // Edge k goes high→low if the first segment is high and k even.
            let times: Vec<(bool, f64)> = edges.iter().enumerate().map(|(k, &(a, b))| {
                let rising = (k % 2 == 0) != first_high;
                (rising, find_crossing(&data, a, b, level, rising))
            }).collect();
            let polarity = if positive { Polarity::Positive } else { Polarity::Negative };
            let cond = [WidthCondition::Lt, WidthCondition::Gt, WidthCondition::Within, WidthCondition::Outside][cond as usize];
            let t2 = t1 + dt;
            let mut want = Vec::new();
            for w in times.windows(2) {
                if w[0].0 == positive && cond.holds(w[1].1 - w[0].1, t1, t2) {
                    want.push(w[1].1);
                }
            }
            let mut t = PulseTrigger::new(polarity, cond, t1, t2, level, hyst);
            let got = run_split(&mut t, &data, &cuts);
            prop_assert!(same(&got, &want), "got {:?} want {:?}", got, want);
        }

        /// Positive and negative runts: exactly the pulses that miss the far
        /// threshold fire, at their return crossing.
        #[test]
        fn runt_exact(
            pulses in proptest::collection::vec((1usize..40, 1usize..40, 0usize..4, any::<bool>()), 1..30),
            base in 20u8..50, full in 200u8..250, runt in 100u8..160,
            hyst in 0.0f32..10.0, noise in 0u8..4,
            negative in any::<bool>(),
            cuts in cuts_strategy(), seed in any::<u64>(),
        ) {
            let (low, high) = (80.0f32, 180.0f32);
            let mut segs = vec![(10usize, 0usize, base)];
            for &(gap, width, ramp, is_runt) in &pulses {
                segs.push((width, ramp, if is_runt { runt } else { full }));
                segs.push((gap, ramp, base));
            }
            let (mut data, edges) = build(&segs, noise, seed);
            let (trig, level) = if negative {
                for v in &mut data {
                    *v = 255 - *v;
                }
                (RuntTrigger::new(Polarity::Negative, 255.0 - high, 255.0 - low, hyst), 255.0 - low)
            } else {
                (RuntTrigger::new(Polarity::Positive, low, high, hyst), low)
            };
            let mut want = Vec::new();
            for (k, p) in pulses.iter().enumerate() {
                if p.3 {
                    let (a, b) = edges[2 * k + 1];
                    want.push(find_crossing(&data, a, b, level, negative));
                }
            }
            let mut t = trig;
            let got = run_split(&mut t, &data, &cuts);
            prop_assert!(same(&got, &want), "got {:?} want {:?}", got, want);
        }

        /// Timeout fires once per stretch longer than `time` (stretches
        /// within 5 samples of `time` are not checked: confirmation and
        /// sampling make the boundary fuzzy by a couple of samples).
        #[test]
        fn timeout_exact(
            segs in two_level_segs(),
            lo in 20u8..90, hi in 166u8..240,
            hyst in 0.0f32..20.0, noise in 0u8..6,
            high in any::<bool>(), time in 0.5f64..50.0,
            first_high in any::<bool>(),
            cuts in cuts_strategy(), seed in any::<u64>(),
        ) {
            let level = 128.0f32;
            let (data, edges) = build(&alternate(&segs, lo, hi, first_high), noise, seed);
            let times: Vec<(bool, f64)> = edges.iter().enumerate().map(|(k, &(a, b))| {
                let rising = (k % 2 == 0) != first_high;
                (rising, find_crossing(&data, a, b, level, rising))
            }).collect();
            let state = if high { Polarity::Positive } else { Polarity::Negative };
            let mut t = TimeoutTrigger::new(state, level, hyst, time);
            let got = run_split(&mut t, &data, &cuts);
            let end = (data.len() - 1) as f64;
            let mut want = Vec::new();
            let mut fuzzy = Vec::new();
            for (k, &(rising, c)) in times.iter().enumerate() {
                if rising != high {
                    continue;
                }
                let stop = times.get(k + 1).map_or(end + 1.0, |x| x.1);
                let w = stop - c;
                if (w - time).abs() < 5.0 || (stop > end && (end - c - time).abs() < 5.0) {
                    fuzzy.push(c + time);
                } else if w > time && c + time <= end {
                    want.push(c + time);
                }
            }
            let got_strict: Vec<f64> = got.iter().copied()
                .filter(|g| !fuzzy.iter().any(|f| (f - g).abs() < 1e-6)).collect();
            prop_assert!(same(&got_strict, &want), "got {:?} want {:?} fuzzy {:?}", got, want, fuzzy);
        }

        /// Slope: exactly the transitions faster/slower than `time` fire,
        /// at the crossing of the second threshold.
        #[test]
        fn slope_exact(
            segs in proptest::collection::vec((1usize..30, 0usize..40), 2..30),
            lo_level in 20u8..45, hi_level in 210u8..240, noise in 0u8..4,
            falling in any::<bool>(), gt in any::<bool>(), time in 0.5f64..30.0,
            cuts in cuts_strategy(), seed in any::<u64>(),
        ) {
            let (low, high) = (60.0f32, 190.0f32);
            let s: Vec<(usize, usize, u8)> = segs.iter().enumerate()
                .map(|(k, &(f, r))| (f, r, if k % 2 == 0 { lo_level } else { hi_level }))
                .collect();
            let (data, edges) = build(&s, noise, seed);
            let edge = if falling { Edge::Falling } else { Edge::Rising };
            let cond = if gt { SlopeCondition::Gt } else { SlopeCondition::Lt };
            let mut want = Vec::new();
            for (k, &(a, b)) in edges.iter().enumerate() {
                let rising = k % 2 == 0;
                if rising == falling {
                    continue;
                }
                let (first, second) = if rising { (low, high) } else { (high, low) };
                let t0 = find_crossing(&data, a, b, first, rising);
                let t1 = find_crossing(&data, a, b, second, rising);
                let ok = if gt { t1 - t0 > time } else { t1 - t0 < time };
                if ok {
                    want.push(t1);
                }
            }
            let mut t = SlopeTrigger::new(edge, low, high, cond, time);
            let got = run_split(&mut t, &data, &cuts);
            prop_assert!(same(&got, &want), "got {:?} want {:?}", got, want);
        }
    }
}
