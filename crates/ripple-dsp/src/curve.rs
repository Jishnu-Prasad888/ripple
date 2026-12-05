//! Component tester: what the I–V trace of a part behind a series resistor
//! says about it.
//!
//! Wiring: the drive feeds the series resistor `R`; CH2 measures the drive
//! side of `R`, CH1 the node between `R` and the part, whose other end is
//! at ground. The part's voltage is CH1 and its current `(CH2 − CH1) / R`.

/// What the trace looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// No current flows.
    Open,
    /// No voltage across the part.
    Short,
    /// A straight line through the origin.
    Resistor,
    /// Current proportional to the rate of change of the voltage.
    Capacitor,
    /// No current below a knee, then a steep rise (either polarity).
    Diode,
    /// None of these.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveFit {
    pub part: Part,
    /// Ohms (resistor), farads (capacitor) or the forward voltage (diode),
    /// in volts, negative when the diode conducts the other way round.
    pub value: Option<f64>,
    /// Diode: the current at that forward voltage, amperes.
    pub at: Option<f64>,
    /// Peak-to-peak voltage across the part and current through it.
    pub v_pp: f64,
    pub i_pp: f64,
}

/// Less than this fraction of the drive across the resistor (or the part)
/// counts as nothing.
const NOTHING: f64 = 0.03;
/// Coefficient of determination that makes a fit believable.
const GOOD_FIT: f64 = 0.97;

fn range(x: impl Iterator<Item = f64>) -> (f64, f64) {
    x.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        (lo.min(v), hi.max(v))
    })
}

/// Analyse one record: `part` is CH1, `drive` CH2 (volts), `ohms` the
/// series resistor, `dt` the sample period.
pub fn analyze(part: &[f32], drive: &[f32], ohms: f64, dt: f64) -> CurveFit {
    let n = part.len().min(drive.len());
    let pairs: Vec<(f64, f64)> = (0..n)
        .map(|k| (f64::from(part[k]), f64::from(drive[k])))
        .filter(|(v, s)| v.is_finite() && s.is_finite())
        .map(|(v, s)| (v, (s - v) / ohms))
        .collect();
    let (s_lo, s_hi) = range(
        (0..n)
            .map(|k| f64::from(drive[k]))
            .filter(|x| x.is_finite()),
    );
    let (v_lo, v_hi) = range(pairs.iter().map(|p| p.0));
    let (i_lo, i_hi) = range(pairs.iter().map(|p| p.1));
    let mut fit = CurveFit {
        part: Part::Unknown,
        value: None,
        at: None,
        v_pp: (v_hi - v_lo).max(0.0),
        i_pp: (i_hi - i_lo).max(0.0),
    };
    let s_pp = s_hi - s_lo;
    // (NaN when the drive had no finite sample.)
    if pairs.len() < 16 || s_pp.is_nan() || s_pp <= 0.05 {
        return fit;
    }
    // Volts across the resistor and across the part, against the drive.
    if fit.i_pp * ohms < NOTHING * s_pp {
        fit.part = Part::Open;
        return fit;
    }
    if fit.v_pp < NOTHING * s_pp {
        fit.part = Part::Short;
        return fit;
    }

    // Resistor: v = R·i through the origin.
    let (svi, sii) = pairs
        .iter()
        .fold((0.0, 0.0), |(a, b), (v, i)| (a + v * i, b + i * i));
    let r = svi / sii;
    let v_mean = pairs.iter().map(|p| p.0).sum::<f64>() / pairs.len() as f64;
    let ss_tot: f64 = pairs.iter().map(|(v, _)| (v - v_mean).powi(2)).sum();
    let ss_res: f64 = pairs.iter().map(|(v, i)| (v - r * i).powi(2)).sum();
    // A flat line (DC drive) leaves nothing to fit.
    if ss_tot > 0.0 && r > 0.0 && 1.0 - ss_res / ss_tot > GOOD_FIT {
        fit.part = Part::Resistor;
        fit.value = Some(r);
        return fit;
    }

    // Capacitor: v = q/C + b with q = ∫(i − ī)dt. The integral averages
    // the ADC's quantisation where a derivative would amplify it; removing
    // the mean current keeps a small offset error from ramping q.
    let i_mean = pairs.iter().map(|p| p.1).sum::<f64>() / pairs.len() as f64;
    let mut q = 0.0;
    let charge: Vec<f64> = pairs
        .iter()
        .map(|p| {
            let out = q;
            q += (p.1 - i_mean) * dt;
            out
        })
        .collect();
    let q_mean = charge.iter().sum::<f64>() / charge.len() as f64;
    let (mut sqv, mut sqq) = (0.0, 0.0);
    for (qk, (v, _)) in charge.iter().zip(&pairs) {
        sqv += (qk - q_mean) * (v - v_mean);
        sqq += (qk - q_mean).powi(2);
    }
    if sqq > 0.0 && ss_tot > 0.0 {
        let slope = sqv / sqq;
        let r2 = sqv * sqv / (sqq * ss_tot);
        if slope > 0.0 && r2 > GOOD_FIT {
            fit.part = Part::Capacitor;
            fit.value = Some(1.0 / slope);
            return fit;
        }
    }

    // Diode: current flows one way only, after a knee. Mirror a part that
    // conducts on negative voltages.
    let flip = -i_lo > i_hi;
    let sign = if flip { -1.0 } else { 1.0 };
    let pts: Vec<(f64, f64)> = pairs.iter().map(|&(v, i)| (sign * v, sign * i)).collect();
    let i_max = if flip { -i_lo } else { i_hi };
    let back = if flip { i_hi } else { -i_lo };
    // Little reverse current, and none below half of where it conducts.
    let on: Vec<f64> = pts
        .iter()
        .filter(|p| p.1 > 0.5 * i_max)
        .map(|p| p.0)
        .collect();
    let v_on = on.iter().copied().fold(f64::INFINITY, f64::min);
    let below = pts
        .iter()
        .filter(|p| p.0 < 0.5 * v_on)
        .map(|p| p.1)
        .fold(f64::NEG_INFINITY, f64::max);
    if back < 0.1 * i_max && v_on.is_finite() && v_on > 0.1 && below < 0.1 * i_max {
        // Forward voltage at the peak current: mean of the top 2 %.
        let mut top: Vec<(f64, f64)> = pts.iter().copied().filter(|p| p.1 > 0.98 * i_max).collect();
        if top.is_empty() {
            top.push((v_on, i_max));
        }
        let vf = top.iter().map(|p| p.0).sum::<f64>() / top.len() as f64;
        let at = top.iter().map(|p| p.1).sum::<f64>() / top.len() as f64;
        fit.part = Part::Diode;
        fit.value = Some(sign * vf);
        fit.at = Some(at);
    }
    fit
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const R: f64 = 1000.0;
    const N: usize = 20_000;
    const DT: f64 = 1e-6; // 1 MS/s, 20 ms: two periods of 100 Hz

    fn sine(t: f64) -> f64 {
        2.0 * (TAU * 100.0 * t).sin()
    }

    fn run(dut: impl Fn(f64, f64) -> f64) -> CurveFit {
        // `dut(t, drive) → volts across the part`.
        let drive: Vec<f32> = (0..N).map(|k| sine(k as f64 * DT) as f32).collect();
        let part: Vec<f32> = (0..N)
            .map(|k| dut(k as f64 * DT, sine(k as f64 * DT)) as f32)
            .collect();
        analyze(&part, &drive, R, DT)
    }

    fn diode_v(s: f64, is: f64, nvt: f64) -> f64 {
        // Solve (s − v)/R = Is(e^(v/nVt) − 1) by bisection.
        let (mut lo, mut hi) = (s.min(0.0), s.max(0.0));
        for _ in 0..80 {
            let v = 0.5 * (lo + hi);
            let f = (s - v) / R - is * ((v / nvt).exp() - 1.0);
            if f > 0.0 { lo = v } else { hi = v }
        }
        0.5 * (lo + hi)
    }

    #[test]
    fn resistor() {
        let f = run(|_, s| s * 2200.0 / (R + 2200.0));
        assert_eq!(f.part, Part::Resistor);
        assert!((f.value.unwrap() - 2200.0).abs() < 2.0, "{f:?}");
    }

    #[test]
    fn open_and_short() {
        assert_eq!(run(|_, s| s).part, Part::Open);
        assert_eq!(run(|_, _| 0.0).part, Part::Short);
    }

    #[test]
    fn capacitor_with_sine_drive() {
        // 1 µF at 100 Hz behind 1 kΩ: steady state of the RC low-pass.
        let c = 1e-6;
        let w = TAU * 100.0;
        let x = 1.0 / (w * R * c);
        let gain = x / (1.0 + x * x).sqrt();
        let phase = -(1.0 / x).atan();
        let f = run(|t, _| 2.0 * gain * (w * t + phase).sin());
        assert_eq!(f.part, Part::Capacitor, "{f:?}");
        assert!((f.value.unwrap() / c - 1.0).abs() < 0.05, "{f:?}");
    }

    #[test]
    fn diode_either_way_round() {
        let f = run(|_, s| diode_v(s, 4e-9, 1.8 * 0.02585));
        assert_eq!(f.part, Part::Diode, "{f:?}");
        let vf = f.value.unwrap();
        assert!((0.55..0.85).contains(&vf), "{vf}");
        assert!(f.at.unwrap() > 0.5e-3);
        let g = run(|_, s| -diode_v(-s, 4e-9, 1.8 * 0.02585));
        assert_eq!(g.part, Part::Diode);
        assert!(g.value.unwrap() < -0.55);
    }
}
