//! Component-tester circuits for the simulator: a drive, a series resistor
//! and a part to ground. CH1 sees the part, CH2 the drive (see
//! `ripple_dsp::curve` for the wiring). The circuit is solved for one
//! period in steady state and played back as two phase-locked tables.

use crate::signal::{Signal, TABLE_LEN};

/// What drives the series resistor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drive {
    /// The scope's own calibration output: a 0–2 V square.
    Calibration { hz: u32 },
    /// A sine, e.g. a sound card or a generator: `peak` volts around 0.
    Sine { hz: f64, peak: f32 },
}

/// The part under test.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Component {
    Open,
    Short,
    Resistor {
        ohms: f64,
    },
    /// Shockley diode: saturation current (A) and ideality factor.
    /// `reversed` = cathode to the resistor.
    Diode {
        saturation: f64,
        ideality: f64,
        reversed: bool,
    },
    Capacitor {
        farads: f64,
    },
}

impl Component {
    /// A small-signal silicon diode (1N4148-like), anode to the resistor.
    pub const SILICON_DIODE: Component = Component::Diode {
        saturation: 4e-9,
        ideality: 1.9,
        reversed: false,
    };

    /// The same part fitted the other way round (diodes only).
    #[must_use]
    pub fn reversed(self) -> Component {
        match self {
            Component::Diode {
                saturation,
                ideality,
                reversed,
            } => Component::Diode {
                saturation,
                ideality,
                reversed: !reversed,
            },
            c => c,
        }
    }
}

const THERMAL_VOLTAGE: f64 = 0.025_85;

impl Drive {
    fn hz(self) -> f64 {
        match self {
            Drive::Calibration { hz } => f64::from(hz),
            Drive::Sine { hz, .. } => hz,
        }
    }

    /// Drive volts at phase `x` (0..1).
    fn at(self, x: f64) -> f64 {
        match self {
            Drive::Calibration { .. } => {
                if x < 0.5 {
                    2.0
                } else {
                    0.0
                }
            }
            Drive::Sine { peak, .. } => f64::from(peak) * (std::f64::consts::TAU * x).sin(),
        }
    }
}

/// Volts across a diode in series with `r` from a source at `s`.
fn diode(s: f64, r: f64, is: f64, nvt: f64) -> f64 {
    let (mut lo, mut hi) = (s.min(0.0), s.max(0.0));
    for _ in 0..60 {
        let v = 0.5 * (lo + hi);
        let f = (s - v) / r - is * ((v / nvt).exp() - 1.0);
        if f > 0.0 {
            lo = v;
        } else {
            hi = v;
        }
    }
    0.5 * (lo + hi)
}

/// One period of (part volts, drive volts) at [`TABLE_LEN`] points.
pub fn solve(drive: Drive, series_ohms: f64, part: Component) -> (Vec<f32>, Vec<f32>) {
    let r = series_ohms.max(1.0);
    let s: Vec<f64> = (0..TABLE_LEN)
        .map(|k| drive.at(k as f64 / TABLE_LEN as f64))
        .collect();
    let v: Vec<f64> = match part {
        Component::Open => s.clone(),
        Component::Short => vec![0.0; TABLE_LEN],
        Component::Resistor { ohms } => s.iter().map(|x| x * ohms / (ohms + r)).collect(),
        Component::Diode {
            saturation,
            ideality,
            reversed,
        } => {
            let sign = if reversed { -1.0 } else { 1.0 };
            s.iter()
                .map(|&x| sign * diode(sign * x, r, saturation, ideality * THERMAL_VOLTAGE))
                .collect()
        }
        Component::Capacitor { farads } => {
            // Exact for a drive constant over each step. One period maps
            // v0 to a·v0 + b; its fixed point is the steady state.
            let dt = 1.0 / (drive.hz().max(1e-3) * TABLE_LEN as f64);
            let k = (-dt / (r * farads.max(1e-15))).exp();
            let step = |v: f64, x: f64| x + (v - x) * k;
            let b = s.iter().fold(0.0, |v, &x| step(v, x));
            let a = k.powi(TABLE_LEN as i32);
            let mut v = if a < 1.0 { b / (1.0 - a) } else { 0.0 };
            s.iter()
                .map(|&x| {
                    let out = v;
                    v = step(v, x);
                    out
                })
                .collect()
        }
    };
    (
        v.iter().map(|&x| x as f32).collect(),
        s.iter().map(|&x| x as f32).collect(),
    )
}

/// The two channels of a component tester: `[CH1 (part), CH2 (drive)]`.
/// Set them together so they stay in phase.
pub fn curve_tracer(drive: Drive, series_ohms: f64, part: Component) -> [Signal; 2] {
    let (v, s) = solve(drive, series_ohms, part);
    [Signal::table(drive.hz(), &v), Signal::table(drive.hz(), &s)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resistor_divides() {
        let (v, s) = solve(
            Drive::Calibration { hz: 1000 },
            1000.0,
            Component::Resistor { ohms: 1000.0 },
        );
        assert_eq!(s[0], 2.0);
        assert_eq!(v[0], 1.0);
        assert_eq!(v[TABLE_LEN - 1], 0.0);
    }

    #[test]
    fn diode_clamps_near_its_knee() {
        let (v, _) = solve(
            Drive::Sine {
                hz: 100.0,
                peak: 3.0,
            },
            1000.0,
            Component::SILICON_DIODE,
        );
        let max = v.iter().copied().fold(f32::MIN, f32::max);
        let min = v.iter().copied().fold(f32::MAX, f32::min);
        assert!((0.6..0.9).contains(&max), "{max}");
        assert!((min + 3.0).abs() < 1e-3, "reverse: all of the drive, {min}");
    }

    #[test]
    fn capacitor_is_in_steady_state() {
        let (v, _) = solve(
            Drive::Calibration { hz: 1000 },
            1000.0,
            Component::Capacitor { farads: 100e-9 },
        );
        // τ = 100 µs, half period 500 µs: charges to ~2 V, discharges to ~0.
        let end_high = v[TABLE_LEN / 2 - 1];
        let end_low = v[TABLE_LEN - 1];
        assert!(end_high > 1.98 && end_low < 0.02, "{end_high} {end_low}");
        // The period wraps without a jump.
        assert!((v[0] - end_low).abs() < 0.01);
    }
}
