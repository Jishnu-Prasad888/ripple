//! The component tester end to end: the simulator plays a drive, a series
//! resistor and a part to ground; the engine plots the I–V curve in XY and
//! recognises the part (docs/DECISIONS.md D15, M18).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::frame::{self, SectionKind};
use ripple_dsp::curve::Part;
use ripple_engine::status::CurveStatus;
use ripple_engine::{Engine, Settings, Sink, Status};
use ripple_sim::Simulator;
use ripple_sim::curve::{Component, Drive, curve_tracer};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SERIES: f64 = 1000.0;

#[derive(Default)]
struct Shared {
    xy: Option<Vec<f32>>,
    status: Option<Status>,
}

#[derive(Clone, Default)]
struct TestSink(Arc<Mutex<Shared>>);

impl Sink for TestSink {
    fn frame(&mut self, bytes: &[u8]) {
        if let Some((_, secs)) = frame::decode(bytes) {
            for sec in secs {
                if sec.kind == SectionKind::Xy as u8 {
                    self.0.lock().unwrap().xy = Some(sec.values.clone());
                }
            }
        }
    }
    fn status(&mut self, status: &Status) {
        self.0.lock().unwrap().status = Some(status.clone());
    }
}

/// Run the tester on `part` until two results agree; the last result and
/// the XY points (part volts, resistor volts).
fn trace(drive: Drive, part: Component) -> (CurveStatus, Vec<(f32, f32)>) {
    let mut sim = Simulator::new();
    sim.set_signals(curve_tracer(drive, SERIES, part));
    let mut s = Settings::default();
    s.acquisition.sample_rate = Some(1_000_000);
    for c in &mut s.channels {
        c.enabled = true;
        c.volts_per_div = 1.0;
        c.offset = 0.0;
    }
    // Two periods on screen.
    let hz = match drive {
        Drive::Calibration { hz } => f64::from(hz),
        Drive::Sine { hz, .. } => hz,
    };
    s.timebase.sec_per_div = 2.0 / hz / 10.0;
    s.trigger.source = 1;
    s.trigger.level = 0.5;
    s.display.xy = true;
    s.analysis.curve.enabled = true;
    s.analysis.curve.ohms = SERIES;
    s.measurements.clear();
    let sink = TestSink::default();
    let engine = Engine::start(Box::new(sim), s, None, Box::new(sink.clone())).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let mut seen: Vec<CurveStatus> = Vec::new();
    let result = loop {
        assert!(Instant::now() < end, "no stable result: {seen:?}");
        std::thread::sleep(Duration::from_millis(50));
        let c = sink.0.lock().unwrap().status.as_ref().and_then(|s| s.curve);
        if let Some(c) = c {
            if seen.last().is_some_and(|l| l.part == c.part) && sink.0.lock().unwrap().xy.is_some()
            {
                break c;
            }
            seen.push(c);
        }
    };
    let xy = sink.0.lock().unwrap().xy.clone().unwrap();
    engine.shutdown();
    (result, xy.chunks_exact(2).map(|p| (p[0], p[1])).collect())
}

const SINE: Drive = Drive::Sine {
    hz: 100.0,
    peak: 2.0,
};
const CAL: Drive = Drive::Calibration { hz: 1000 };

#[test]
fn resistor_is_a_line_through_the_origin() {
    for drive in [SINE, CAL] {
        let (c, xy) = trace(drive, Component::Resistor { ohms: 2200.0 });
        assert_eq!(c.part, Part::Resistor, "{drive:?}");
        let r = c.value.unwrap();
        assert!((r / 2200.0 - 1.0).abs() < 0.05, "{drive:?}: {r} Ω");
        // Every point on v = R·i, i = (resistor volts)/SERIES.
        for (v, vr) in xy {
            let want = f64::from(vr) / SERIES * 2200.0;
            assert!((f64::from(v) - want).abs() < 0.12, "({v}, {vr})");
        }
    }
}

#[test]
fn diode_has_a_knee_and_blocks_backwards() {
    let (c, xy) = trace(SINE, Component::SILICON_DIODE);
    assert_eq!(c.part, Part::Diode);
    let vf = c.value.unwrap();
    assert!((0.55..0.9).contains(&vf), "{vf} V");
    // Reverse: no current. Forward below 0.3 V: next to none.
    for (v, vr) in &xy {
        if *v < -0.2 || (*v > 0.0 && *v < 0.3) {
            assert!(vr.abs() < 0.1, "({v}, {vr})");
        }
    }
    // The voltage never passes the knee, however large the current.
    let vmax = xy.iter().map(|p| p.0).fold(f32::MIN, f32::max);
    assert!(vmax < 0.95, "{vmax}");
    // And the other way round.
    let (c, _) = trace(SINE, Component::SILICON_DIODE.reversed());
    assert_eq!(c.part, Part::Diode);
    assert!(c.value.unwrap() < -0.55);
}

#[test]
fn capacitor_is_an_ellipse_with_a_sine_drive() {
    let (c, xy) = trace(SINE, Component::Capacitor { farads: 1e-6 });
    assert_eq!(c.part, Part::Capacitor);
    let f = c.value.unwrap();
    assert!((f / 1e-6 - 1.0).abs() < 0.1, "{f} F");
    // An ellipse centred on the origin: the current peaks where the
    // voltage crosses zero.
    let near_zero_v: Vec<f32> = xy
        .iter()
        .filter(|p| p.0.abs() < 0.1)
        .map(|p| p.1.abs())
        .collect();
    let peak_i = xy.iter().map(|p| p.1.abs()).fold(0.0, f32::max);
    assert!(!near_zero_v.is_empty());
    assert!(
        near_zero_v.iter().all(|&i| i > 0.8 * peak_i),
        "{near_zero_v:?} vs {peak_i}"
    );
    // With the calibration output's square it charges and discharges.
    let (c, _) = trace(CAL, Component::Capacitor { farads: 100e-9 });
    assert_eq!(c.part, Part::Capacitor);
    assert!((c.value.unwrap() / 100e-9 - 1.0).abs() < 0.15, "{c:?}");
}

#[test]
fn open_and_short() {
    assert_eq!(trace(SINE, Component::Open).0.part, Part::Open);
    assert_eq!(trace(SINE, Component::Short).0.part, Part::Short);
}
