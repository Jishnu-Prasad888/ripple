//! Bode plot (M11): the sound card plays a tone into the device under test
//! and CH1; its output goes to CH2. At each log-spaced frequency the engine
//! fits the tone on both channels and records CH2's gain and phase relative
//! to CH1, so the sound card's own level and latency cancel.

use ripple_core::hw::{ChannelCount, Gain, SampleRate};

/// Plays test tones. Implemented by the app with the sound card (`cpal`)
/// and by tests with a simulated generator. Called from the processing
/// thread: `play` must return quickly (hand the work to an audio thread).
pub trait ToneOutput: Send {
    /// Start (or retune to) a sine at `freq_hz`, `amplitude` 0–1 of full
    /// scale. Replaces any tone already playing.
    fn play(&mut self, freq_hz: f64, amplitude: f32) -> Result<(), String>;
    /// Silence the output.
    fn stop(&mut self);
}

/// A sweep request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodeParams {
    pub start_hz: f64,
    pub stop_hz: f64,
    /// Number of log-spaced frequencies, 2..=500.
    pub points: usize,
    /// 0–1 of the sound card's full scale.
    pub amplitude: f32,
    /// Seconds to wait after retuning before sampling (sound-card latency
    /// plus the device's settling).
    pub settle_secs: f64,
}

impl Default for BodeParams {
    fn default() -> Self {
        BodeParams {
            start_hz: 20.0,
            stop_hz: 20_000.0,
            points: 31,
            amplitude: 0.5,
            settle_secs: 0.25,
        }
    }
}

/// Fewest periods fitted per point.
pub const MIN_PERIODS: f64 = 10.0;
/// Fewest samples fitted per point.
pub const MIN_SAMPLES: usize = 20_000;
/// Most samples fitted per point.
pub const MAX_SAMPLES: usize = 1 << 21;
/// Re-measurements of one frequency after a gain change.
pub const MAX_RETRIES: u8 = 3;

impl BodeParams {
    /// Clamp to a valid sweep.
    pub fn normalized(mut self) -> Result<BodeParams, String> {
        let ok = |f: f64| f.is_finite() && f > 0.0;
        if !ok(self.start_hz) || !ok(self.stop_hz) {
            return Err("frequencies must be positive".into());
        }
        if self.stop_hz < self.start_hz {
            std::mem::swap(&mut self.start_hz, &mut self.stop_hz);
        }
        self.start_hz = self.start_hz.max(1.0);
        self.stop_hz = self.stop_hz.min(5e6);
        self.points = self.points.clamp(2, 500);
        if !self.amplitude.is_finite() {
            self.amplitude = 0.5;
        }
        self.amplitude = self.amplitude.clamp(0.0, 1.0);
        self.settle_secs = if self.settle_secs.is_finite() {
            self.settle_secs.clamp(0.0, 5.0)
        } else {
            0.25
        };
        Ok(self)
    }

    /// The log-spaced frequencies of the sweep.
    pub fn frequencies(&self) -> Vec<f64> {
        let n = self.points.max(2);
        let ratio = self.stop_hz / self.start_hz;
        (0..n)
            .map(|i| self.start_hz * ratio.powf(i as f64 / (n - 1) as f64))
            .collect()
    }
}

/// Sample rate and record length for fitting a tone at `freq_hz`: at least
/// ~250 samples per period (up to 1 MS/s), at least [`MIN_PERIODS`].
pub fn capture_plan(freq_hz: f64) -> (SampleRate, usize) {
    let rate = SampleRate::at_most((freq_hz * 250.0).clamp(100e3, 1e6), ChannelCount::Two);
    let hz = f64::from(rate.hz());
    let need = ((MIN_PERIODS * hz / freq_hz).ceil() as usize).clamp(MIN_SAMPLES, MAX_SAMPLES);
    (rate, need)
}

/// Better gain for a channel whose raw codes span `lo..=hi`, or `None` if
/// the current one is fine: less sensitive when clipping, more sensitive
/// when the signal uses under a fifth of the range and would still fit.
pub fn better_gain(gain: Gain, lo: u8, hi: u8) -> Option<Gain> {
    let i = gain.index();
    if (lo == 0 || hi == 255) && i > 0 {
        return Some(Gain::ALL[i - 1]);
    }
    let span = f32::from(hi - lo);
    for &g in Gain::ALL[i + 1..].iter().rev() {
        let grown = span * f32::from(g.factor()) / f32::from(gain.factor());
        if span < 51.0 && grown < 200.0 {
            return Some(g);
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn log_spacing() {
        let p = BodeParams {
            start_hz: 20.0,
            stop_hz: 20_000.0,
            points: 4,
            ..Default::default()
        };
        let f = p.frequencies();
        for (a, b) in f.iter().zip([20.0, 200.0, 2000.0, 20_000.0]) {
            assert!((a - b).abs() / b < 1e-9, "{a} {b}");
        }
        let swapped = BodeParams {
            start_hz: 1000.0,
            stop_hz: 10.0,
            points: 1,
            ..Default::default()
        }
        .normalized()
        .unwrap();
        assert_eq!((swapped.start_hz, swapped.points), (10.0, 2));
        assert!(
            BodeParams {
                start_hz: -1.0,
                ..Default::default()
            }
            .normalized()
            .is_err()
        );
    }

    #[test]
    fn plans_cover_enough_periods() {
        for f in [20.0, 100.0, 1000.0, 19_200.0] {
            let (rate, n) = capture_plan(f);
            let hz = f64::from(rate.hz());
            assert!(n as f64 * f / hz >= MIN_PERIODS, "{f}");
            assert!(hz / f >= 50.0, "{f}: {hz}");
        }
    }

    #[test]
    fn gain_steps() {
        assert_eq!(better_gain(Gain::X2, 0, 200), Some(Gain::X1));
        assert_eq!(better_gain(Gain::X1, 0, 255), None);
        assert_eq!(better_gain(Gain::X1, 118, 138), Some(Gain::X5));
        assert_eq!(better_gain(Gain::X1, 126, 130), Some(Gain::X10));
        assert_eq!(better_gain(Gain::X1, 60, 200), None);
        assert_eq!(better_gain(Gain::X10, 126, 130), None);
    }
}
