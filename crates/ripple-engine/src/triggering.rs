//! Builds the recorder's `TriggerSpec` from `Settings.trigger` (docs/IPC.md:
//! trigger types, reject filter, MATH source, decode trigger).

use crate::capture::{TriggerShape, TriggerSpec};
use crate::decoding::{self, DecoderSpec};
use crate::settings::{
    EdgeSel, LogicLevel, MathOp, MathSettings, Polarity as PolSel, PulseCondition, Settings,
    TimeCondition, TriggerReject, TriggerType,
};
use ripple_core::calibration::{Calibration, VoltLut};
use ripple_core::hw::DeviceConfig;
use ripple_core::trigger::{Edge, Polarity, Reject, SlopeCondition, WidthCondition};
use ripple_dsp::formula::Formula;
use std::sync::Arc;

/// Volts ↔ raw code mapping of the trigger source.
enum Scale<'a> {
    /// A channel: its calibration table.
    Channel(&'a VoltLut),
    /// The math table's linear code scale: `code = 128 + volts / step`.
    Math { step: f32 },
}

impl Scale<'_> {
    fn raw(&self, v: f32) -> f32 {
        match self {
            Scale::Channel(l) => l.raw_for(v),
            Scale::Math { step } => 128.0 + v / step,
        }
    }

    fn lsb(&self) -> f32 {
        match self {
            Scale::Channel(l) => l.lsb().abs().max(1e-9),
            Scale::Math { step } => *step,
        }
    }
}

pub fn lut(settings: &Settings, cfg: &DeviceConfig, cal: &Calibration, ch: usize) -> VoltLut {
    VoltLut::new(
        cal.get(ch, cfg.gain[ch]),
        cfg.gain[ch],
        cfg.rate.hz(),
        f32::from(settings.channels[ch].probe.max(1)),
    )
}

/// Math operations the trigger can evaluate per sample pair. The others
/// (integrate, differentiate, filters) need history, so a MATH trigger with
/// them falls back to math input `a`.
/// The math channel is a function of the two channel values alone, so a
/// 256 × 256 table can stand in for it.
fn pointwise(m: &MathSettings) -> bool {
    match m.op {
        MathOp::Add | MathOp::Sub | MathOp::Mul | MathOp::Div => true,
        MathOp::Formula => Formula::parse(&m.formula).is_ok_and(|f| !f.uses_time()),
        _ => false,
    }
}

/// `table[a << 8 | b]`: the math channel's code for raw CH1 = a, CH2 = b.
fn math_table(settings: &Settings, luts: &[VoltLut; 2], step: f32) -> Arc<[u8]> {
    let m = &settings.math;
    let volts = |ch: usize, raw: u8| {
        let v = luts[ch].volts(raw);
        if settings.channels[ch].invert { -v } else { v }
    };
    let mut t = vec![0u8; 65_536];
    if m.op == MathOp::Formula {
        if let Ok(f) = Formula::parse(&m.formula) {
            let mut va = vec![0f32; 65_536];
            let mut vb = vec![0f32; 65_536];
            for i in 0..65_536usize {
                va[i] = volts(0, (i >> 8) as u8);
                vb[i] = volts(1, (i & 0xff) as u8);
            }
            let mut out = vec![0f32; 65_536];
            f.eval([&va, &vb], 0.0, 0.0, &mut Vec::new(), &mut out);
            for (c, v) in t.iter_mut().zip(&out) {
                let v = if v.is_finite() { *v } else { 0.0 };
                *c = (128.0 + v / step).round().clamp(0.0, 255.0) as u8;
            }
        }
        return t.into();
    }
    for a in 0..=255u8 {
        for b in 0..=255u8 {
            let raw = [a, b];
            let va = volts(usize::from(m.a.min(1)), raw[usize::from(m.a.min(1))]);
            let vb = volts(usize::from(m.b.min(1)), raw[usize::from(m.b.min(1))]);
            let v = match m.op {
                MathOp::Add => va + vb,
                MathOp::Sub => va - vb,
                MathOp::Mul => va * vb,
                MathOp::Div if vb.abs() > 1e-6 => va / vb,
                MathOp::Div => 0.0,
                _ => va,
            };
            t[(usize::from(a) << 8) | usize::from(b)] =
                (128.0 + v / step).round().clamp(0.0, 255.0) as u8;
        }
    }
    t.into()
}

/// The trigger for `settings` on configuration `cfg`. `recent` holds recent
/// raw samples per channel (for automatic decoder thresholds).
pub fn spec(
    settings: &Settings,
    cfg: &DeviceConfig,
    cal: &Calibration,
    recent: [&[u8]; 2],
) -> TriggerSpec {
    let t = &settings.trigger;
    let rate = f64::from(cfg.rate.hz());
    let channels = cfg.channels.count();
    let luts = [lut(settings, cfg, cal, 0), lut(settings, cfg, cal, 1)];
    let reject = match t.reject {
        TriggerReject::Off => Reject::None,
        TriggerReject::Hf => Reject::Hf,
        TriggerReject::Lf => Reject::Lf,
    };

    // Source and its scale.
    let math_ok = t.source == 2 && settings.math.enabled && pointwise(&settings.math);
    let (source, scale, invert, math) = if math_ok {
        let step = (settings.math.volts_per_div as f32 * 8.0 / 250.0).max(1e-9);
        let table = math_table(settings, &luts, step);
        (2, Scale::Math { step }, false, Some(table))
    } else {
        let ch = if t.source == 2 {
            settings.math.a
        } else {
            t.source
        };
        let ch = usize::from(ch).min(channels - 1);
        (
            ch,
            Scale::Channel(&luts[ch]),
            settings.channels[ch].invert,
            None,
        )
    };

    // Inversion: a displayed level v is raw level -v with the shape mirrored.
    let sv = |v: f64| if invert { -v as f32 } else { v as f32 };
    let raw = |v: f64| scale.raw(sv(v));
    let hyst = (t.hysteresis as f32 / scale.lsb()).max(0.0);
    let flip_edge = |e: Edge| match (e, invert) {
        (Edge::Rising, true) => Edge::Falling,
        (Edge::Falling, true) => Edge::Rising,
        (e, false) => e,
    };
    let flip_pol = |p: Polarity| match (p, invert) {
        (Polarity::Positive, true) => Polarity::Negative,
        (Polarity::Negative, true) => Polarity::Positive,
        (p, false) => p,
    };
    // Threshold pair (low, high) in raw codes, ordered after mirroring.
    let pair = |lo: f64, hi: f64| {
        let (a, b) = (raw(lo), raw(hi));
        (a.min(b), a.max(b))
    };
    let pol = |p: PolSel| match p {
        PolSel::Positive => Polarity::Positive,
        PolSel::Negative => Polarity::Negative,
    };
    let edge = |e: EdgeSel| match e {
        EdgeSel::Rising => Edge::Rising,
        EdgeSel::Falling => Edge::Falling,
    };

    let shape = match t.kind {
        TriggerType::Edge => TriggerShape::Edge {
            edge: flip_edge(edge(t.edge)),
            level: raw(t.level),
            hysteresis: hyst,
        },
        TriggerType::Pulse => TriggerShape::Pulse {
            polarity: flip_pol(pol(t.pulse.polarity)),
            cond: match t.pulse.condition {
                PulseCondition::Lt => WidthCondition::Lt,
                PulseCondition::Gt => WidthCondition::Gt,
                PulseCondition::Within => WidthCondition::Within,
                PulseCondition::Outside => WidthCondition::Outside,
            },
            t1: t.pulse.t1 * rate,
            t2: t.pulse.t2 * rate,
            level: raw(t.level),
            hysteresis: hyst,
        },
        TriggerType::Runt => {
            let (low, high) = pair(t.runt.low, t.runt.high);
            TriggerShape::Runt {
                polarity: flip_pol(pol(t.runt.polarity)),
                low,
                high,
                hysteresis: hyst,
            }
        }
        TriggerType::Timeout => TriggerShape::Timeout {
            state: flip_pol(match t.timeout.polarity {
                LogicLevel::High => Polarity::Positive,
                LogicLevel::Low => Polarity::Negative,
            }),
            level: raw(t.level),
            hysteresis: hyst,
            time: t.timeout.time * rate,
        },
        TriggerType::Slope => {
            let (low, high) = pair(t.slope.low, t.slope.high);
            TriggerShape::Slope {
                edge: flip_edge(edge(t.slope.edge)),
                low,
                high,
                cond: match t.slope.condition {
                    TimeCondition::Lt => SlopeCondition::Lt,
                    TimeCondition::Gt => SlopeCondition::Gt,
                },
                time: t.slope.time * rate,
            }
        }
        TriggerType::Decode => {
            let lane = &settings.decoders[usize::from(t.decode.lane.min(1))];
            let th = [0, 1].map(|ch| {
                decoding::threshold(lane.threshold[ch], recent[ch], |v| luts[ch].raw_for(v))
            });
            TriggerShape::Decode {
                decoder: DecoderSpec::new(lane, rate, th),
                matcher: t.decode.match_,
                value: t.decode.value,
            }
        }
    };
    let source = if matches!(shape, TriggerShape::Decode { .. }) {
        0
    } else {
        source
    };
    TriggerSpec {
        source,
        shape,
        reject,
        sample_rate_hz: rate,
        math_table: math,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ripple_core::hw::{ChannelCount, SampleRate};

    fn cfg() -> DeviceConfig {
        DeviceConfig {
            rate: SampleRate::from_hz(1_000_000).unwrap(),
            channels: ChannelCount::Two,
            ..Default::default()
        }
    }

    #[test]
    fn pulse_times_become_samples() {
        let mut s = Settings::default();
        s.trigger.kind = TriggerType::Pulse;
        s.trigger.pulse.t1 = 2e-6;
        let sp = spec(&s, &cfg(), &Calibration::default(), [&[], &[]]);
        let TriggerShape::Pulse { t1, .. } = sp.shape else {
            panic!("pulse");
        };
        assert!((t1 - 2.0).abs() < 1e-9);
    }

    #[test]
    fn inverted_runt_is_mirrored() {
        let mut s = Settings::default();
        s.trigger.kind = TriggerType::Runt;
        s.trigger.runt.low = 0.5;
        s.trigger.runt.high = 1.5;
        s.channels[0].invert = true;
        let sp = spec(&s, &cfg(), &Calibration::default(), [&[], &[]]);
        let TriggerShape::Runt {
            polarity,
            low,
            high,
            ..
        } = sp.shape
        else {
            panic!("runt");
        };
        assert_eq!(polarity, Polarity::Negative);
        assert!(low < 128.0 && high < 128.0 && low < high);
    }

    #[test]
    fn math_table_follows_a_formula() {
        let mut s = Settings::default();
        s.math.enabled = true;
        s.math.op = MathOp::Formula;
        s.math.formula = "(CH1-CH2)*2".into();
        s.math.volts_per_div = 1.0;
        s.trigger.source = 2;
        let c = cfg();
        let sp = spec(&s, &c, &Calibration::default(), [&[], &[]]);
        let t = sp.math_table.unwrap();
        let l = lut(&s, &c, &Calibration::default(), 0);
        let (a, b) = (l.raw_for(1.0).round() as u8, l.raw_for(0.5).round() as u8);
        let v = (f32::from(t[(usize::from(a) << 8) | usize::from(b)]) - 128.0) * (8.0 / 250.0);
        let want = (l.volts(a) - l.volts(b)) * 2.0;
        assert!((v - want).abs() <= 8.0 / 250.0, "{v} vs {want}");
        // A formula of time cannot be tabulated: CH-A stands in.
        s.math.formula = "CH1*t".into();
        assert!(
            spec(&s, &c, &Calibration::default(), [&[], &[]])
                .math_table
                .is_none()
        );
    }

    #[test]
    fn math_table_adds_channels() {
        let mut s = Settings::default();
        s.math.enabled = true;
        s.math.op = MathOp::Add;
        s.math.volts_per_div = 1.0;
        s.trigger.source = 2;
        let c = cfg();
        let sp = spec(&s, &c, &Calibration::default(), [&[], &[]]);
        let t = sp.math_table.unwrap();
        let l = lut(&s, &c, &Calibration::default(), 0);
        let (a, b) = (l.raw_for(1.0).round() as u8, l.raw_for(0.5).round() as u8);
        let code = f32::from(t[(usize::from(a) << 8) | usize::from(b)]);
        let step = 8.0 / 250.0;
        let v = (code - 128.0) * step;
        let want = l.volts(a) + l.volts(b);
        assert!((v - want).abs() <= step, "{v} vs {want}");
        assert_eq!(sp.source, 2);
    }
}
