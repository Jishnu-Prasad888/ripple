//! Software edge trigger on raw 8-bit samples with hysteresis and sub-sample
//! interpolation. Works on one channel's contiguous samples; state carries
//! across calls so blocks can be fed as they arrive.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Edge {
    #[default]
    Rising,
    Falling,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeTrigger {
    pub edge: Edge,
    /// Level in raw ADC codes (fractional allowed).
    pub level: f32,
    /// The signal must first go this many codes past the level on the
    /// opposite side before a crossing counts (noise rejection). ≥ 0.
    pub hysteresis: f32,
    armed: bool,
    prev: Option<u8>,
}

impl EdgeTrigger {
    pub fn new(edge: Edge, level: f32, hysteresis: f32) -> EdgeTrigger {
        EdgeTrigger {
            edge,
            level,
            hysteresis: hysteresis.max(0.0),
            armed: false,
            prev: None,
        }
    }

    /// Forget history (call at a stream discontinuity).
    pub fn reset(&mut self) {
        self.armed = false;
        self.prev = None;
    }

    /// Scan `data` for the next trigger. Returns `(index, position)` where
    /// `index` is the sample that completed the crossing and `position` is
    /// the interpolated crossing point in samples relative to `data[0]`
    /// (it lies in `index-1 ..= index`, and may be in `-1..0` when the
    /// crossing started at the last sample of the previous call). To find
    /// further triggers, call again with `&data[index + 1..]`.
    pub fn scan(&mut self, data: &[u8]) -> Option<(usize, f64)> {
        // Work in "rising" space: for falling edges mirror the codes.
        let (level, arm) = match self.edge {
            Edge::Rising => (self.level, self.level - self.hysteresis),
            Edge::Falling => (255.0 - self.level, 255.0 - self.level - self.hysteresis),
        };
        let map = |s: u8| -> f32 {
            match self.edge {
                Edge::Rising => f32::from(s),
                Edge::Falling => 255.0 - f32::from(s),
            }
        };
        let mut prev = self.prev.map(map);
        let mut armed = self.armed;
        for (i, &raw) in data.iter().enumerate() {
            let s = map(raw);
            if armed {
                if let Some(p) = prev {
                    if p < level && s >= level {
                        let frac = if s > p { (level - p) / (s - p) } else { 1.0 };
                        self.armed = false;
                        self.prev = Some(raw);
                        return Some((i, i as f64 - 1.0 + f64::from(frac)));
                    }
                }
            }
            if s < arm || (self.hysteresis == 0.0 && s < level) {
                armed = true;
            }
            prev = Some(s);
        }
        self.armed = armed;
        self.prev = data.last().copied().or(self.prev);
        None
    }

    /// All trigger positions in `data`, relative to `data[0]`.
    pub fn find_all(&mut self, data: &[u8]) -> Vec<f64> {
        let mut out = Vec::new();
        let mut base = 0usize;
        while base < data.len() {
            match self.scan(&data[base..]) {
                Some((i, pos)) => {
                    out.push(base as f64 + pos);
                    base += i + 1;
                }
                None => break,
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn square_wave_rising() {
        let wave: Vec<u8> = (0..100)
            .map(|i| if (i / 10) % 2 == 0 { 50 } else { 200 })
            .collect();
        let mut t = EdgeTrigger::new(Edge::Rising, 128.0, 5.0);
        let hits = t.find_all(&wave);
        assert_eq!(hits.len(), 5);
        assert!((hits[0] - (9.0 + 78.0 / 150.0)).abs() < 1e-6);
    }

    #[test]
    fn falling_and_carry_across_blocks() {
        let mut t = EdgeTrigger::new(Edge::Falling, 128.0, 2.0);
        assert_eq!(t.scan(&[200, 200, 200]), None);
        let (i, pos) = t.scan(&[100, 100]).unwrap_or((99, 0.0));
        assert_eq!(i, 0);
        assert!(pos < 0.0 && pos > -1.0);
    }

    #[test]
    fn hysteresis_rejects_noise() {
        // Noise around the level never dips below level - hysteresis.
        let noisy = [127u8, 129, 126, 130, 127, 129, 126, 131];
        let mut t = EdgeTrigger::new(Edge::Rising, 128.0, 10.0);
        assert!(t.find_all(&noisy).is_empty());
        let mut t0 = EdgeTrigger::new(Edge::Rising, 128.0, 0.0);
        assert_eq!(t0.find_all(&noisy).len(), 4);
    }

    proptest! {
        #[test]
        fn every_trigger_is_a_real_crossing(
            data in proptest::collection::vec(any::<u8>(), 2..2000),
            level in 1.0f32..254.0,
            hyst in 0.0f32..20.0,
            falling in any::<bool>(),
        ) {
            let edge = if falling { Edge::Falling } else { Edge::Rising };
            let mut t = EdgeTrigger::new(edge, level, hyst);
            let hits = t.find_all(&data);
            let mut last_i: Option<usize> = None;
            for &pos in &hits {
                let i = pos.floor() as usize + 1;
                prop_assert!(i >= 1 && i < data.len());
                let (a, b) = (f32::from(data[i - 1]), f32::from(data[i]));
                match edge {
                    Edge::Rising => prop_assert!(a < level && b >= level),
                    Edge::Falling => prop_assert!(a > level && b <= level),
                }
                // Armed since the previous trigger: some sample past the
                // hysteresis band on the far side.
                let from = last_i.unwrap_or(0);
                let armed = data[from..i].iter().any(|&s| {
                    let s = f32::from(s);
                    match edge {
                        Edge::Rising => s < level - hyst || (hyst == 0.0 && s < level),
                        Edge::Falling => s > level + hyst || (hyst == 0.0 && s > level),
                    }
                });
                prop_assert!(armed);
                last_i = Some(i);
            }
        }
    }
}
