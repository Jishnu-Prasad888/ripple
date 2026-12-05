//! Software triggers on raw 8-bit samples.
//!
//! Every trigger works on one channel's contiguous samples, with levels in
//! raw ADC codes (fractional allowed) and times in samples. State carries
//! across calls, so blocks can be fed as they arrive and an event may span
//! any number of blocks. The calling protocol is the one of [`Trigger`].
//!
//! - [`EdgeTrigger`]: a crossing of `level` in one direction, armed by a
//!   prior excursion past `level ∓ hysteresis`.
//! - [`PulseTrigger`], [`RuntTrigger`], [`TimeoutTrigger`]: built on a
//!   Schmitt detector with the band `level ± hysteresis`. A transition is
//!   *confirmed* when the signal leaves the band on the far side; its time
//!   is the last crossing of `level` before that (interpolated), so it is
//!   not biased by the hysteresis.
//! - [`SlopeTrigger`]: transition time between two thresholds.
//! - [`TriggerFilter`]: HF/LF reject on the trigger path only.
//!
//! Trigger points follow the table in `docs/IPC.md` ("v2 additions").

mod advanced;
mod edge;
mod filter;

pub use advanced::{PulseTrigger, RuntTrigger, SlopeTrigger, TimeoutTrigger};
pub use edge::EdgeTrigger;
pub use filter::TriggerFilter;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Edge {
    #[default]
    Rising,
    Falling,
}

/// Pulse polarity. For [`TimeoutTrigger`], `Positive` means "stays high"
/// and `Negative` "stays low" (hence the `high`/`low` aliases).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Polarity {
    #[default]
    #[serde(alias = "high")]
    Positive,
    #[serde(alias = "low")]
    Negative,
}

/// Pulse-width condition on the width `w` (samples).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WidthCondition {
    /// `w < t1`
    #[default]
    Lt,
    /// `w > t1`
    Gt,
    /// `t1 ≤ w ≤ t2`
    Within,
    /// `w < t1` or `w > t2`
    Outside,
}

impl WidthCondition {
    pub fn holds(self, w: f64, t1: f64, t2: f64) -> bool {
        match self {
            WidthCondition::Lt => w < t1,
            WidthCondition::Gt => w > t1,
            WidthCondition::Within => t1 <= w && w <= t2,
            WidthCondition::Outside => w < t1 || w > t2,
        }
    }
}

/// Slope condition on the transition time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlopeCondition {
    /// Faster than `time`.
    #[default]
    Lt,
    /// Slower than `time`.
    Gt,
}

/// Trigger-path filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reject {
    #[default]
    None,
    /// Low-pass: reject high frequencies.
    Hf,
    /// High-pass: reject low frequencies.
    Lf,
}

/// A software trigger fed with consecutive blocks of one channel's samples.
pub trait Trigger: Send {
    /// Scan `data` for the next trigger event. Returns `(index, position)`:
    /// `index` is the sample at which the event was recognised and
    /// `position` the trigger point (see `docs/IPC.md`) in samples relative
    /// to `data[0]`. `position ≤ index`; it is negative when the trigger
    /// point lies in an earlier call's data. To find further triggers, call
    /// again with `&data[index + 1..]`; samples up to and including `index`
    /// have been consumed. Returns `None` once all of `data` is consumed.
    fn scan(&mut self, data: &[u8]) -> Option<(usize, f64)>;

    /// Forget history (call at a stream discontinuity).
    fn reset(&mut self);

    /// All trigger positions in `data`, relative to `data[0]` (allocates;
    /// for tests and tools, not the hot path).
    fn find_all(&mut self, data: &[u8]) -> Vec<f64> {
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

/// Interpolated crossing of `level` between `p` (sample `i - 1`) and `s`
/// (sample `i`), as an absolute fractional index.
#[inline]
pub(crate) fn crossing(p: f32, s: f32, level: f32, i: u64) -> f64 {
    let frac = if s != p { (level - p) / (s - p) } else { 1.0 };
    i as f64 - 1.0 + f64::from(frac)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Unknown,
    Low,
    High,
}

/// A confirmed transition: direction and interpolated time of the last
/// crossing of the level before it was confirmed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Transition {
    pub rising: bool,
    pub at: f64,
}

/// Schmitt detector: band `level ± hysteresis` (with zero hysteresis,
/// `≥ level` is high and `< level` is low). Crossings are `p < level ≤ s`
/// (up) and `p ≥ level > s` (down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Schmitt {
    level: f32,
    hysteresis: f32,
    pub state: State,
    prev: Option<f32>,
    /// Last crossing of the level towards the opposite state.
    cross: f64,
}

impl Schmitt {
    pub fn new(level: f32, hysteresis: f32) -> Schmitt {
        Schmitt {
            level,
            hysteresis: hysteresis.max(0.0),
            state: State::Unknown,
            prev: None,
            cross: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.state = State::Unknown;
        self.prev = None;
    }

    #[inline]
    fn is_high(&self, s: f32) -> bool {
        if self.hysteresis > 0.0 {
            s > self.level + self.hysteresis
        } else {
            s >= self.level
        }
    }

    #[inline]
    fn is_low(&self, s: f32) -> bool {
        if self.hysteresis > 0.0 {
            s < self.level - self.hysteresis
        } else {
            s < self.level
        }
    }

    /// Feed sample `s` at absolute index `i`.
    #[inline]
    pub fn step(&mut self, i: u64, s: f32) -> Option<Transition> {
        let level = self.level;
        let mut out = None;
        match self.state {
            State::Low => {
                if let Some(p) = self.prev {
                    if p < level && s >= level {
                        self.cross = crossing(p, s, level, i);
                    }
                }
                if self.is_high(s) {
                    self.state = State::High;
                    out = Some(Transition {
                        rising: true,
                        at: self.cross,
                    });
                }
            }
            State::High => {
                if let Some(p) = self.prev {
                    if p >= level && s < level {
                        self.cross = crossing(p, s, level, i);
                    }
                }
                if self.is_low(s) {
                    self.state = State::Low;
                    out = Some(Transition {
                        rising: false,
                        at: self.cross,
                    });
                }
            }
            State::Unknown => {
                if self.is_high(s) {
                    self.state = State::High;
                } else if self.is_low(s) {
                    self.state = State::Low;
                }
            }
        }
        self.prev = Some(s);
        out
    }
}
