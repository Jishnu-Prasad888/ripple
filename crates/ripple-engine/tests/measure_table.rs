//! The measurement table: every single-channel measurement for each source
//! switched on, plus CH1→CH2 delay and phase with both channels.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_dsp::measure::MeasureKind;
use ripple_engine::render::TABLE_KINDS;
use ripple_engine::status::MeasurementValue;
use ripple_engine::{Engine, Settings, Sink, Status};
use ripple_sim::Simulator;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
struct TestSink(Arc<Mutex<Option<Status>>>);

impl Sink for TestSink {
    fn frame(&mut self, _bytes: &[u8]) {}
    fn status(&mut self, status: &Status) {
        *self.0.lock().unwrap() = Some(status.clone());
    }
}

/// The demo signals (1 kHz sine on CH1, 5 kHz square on CH2) with the
/// table set to `table`; the first status whose table has `want` entries.
fn table(table: [bool; 3], math: bool, want: usize) -> Vec<MeasurementValue> {
    let mut s = Settings {
        measure_table: table,
        ..Settings::default()
    };
    s.math.enabled = math;
    s.timebase.sec_per_div = 1e-3;
    let sink = TestSink::default();
    let engine =
        Engine::start(Box::new(Simulator::new()), s, None, Box::new(sink.clone())).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let t = loop {
        assert!(Instant::now() < end, "no table with {want} entries");
        std::thread::sleep(Duration::from_millis(50));
        let st = sink.0.lock().unwrap().clone();
        if let Some(st) = st {
            if st.measure_table.len() == want && st.measure_table.iter().any(|m| m.value.is_some())
            {
                break st.measure_table;
            }
        }
    };
    engine.shutdown();
    t
}

fn get(t: &[MeasurementValue], kind: MeasureKind, ch: u8) -> Option<f64> {
    t.iter()
        .find(|m| m.kind == kind && m.channel == ch)
        .and_then(|m| m.value)
}

#[test]
fn both_channels_and_their_delay() {
    let n = TABLE_KINDS.len();
    let t = table([true, true, false], false, 2 * n + 2);
    // Source by source, in table order, then the pair.
    for (i, m) in t[..n].iter().enumerate() {
        assert_eq!((m.channel, m.kind), (0, TABLE_KINDS[i]));
    }
    assert!(t[n..2 * n].iter().all(|m| m.channel == 1));
    assert_eq!(t[2 * n].kind, MeasureKind::Delay);
    assert_eq!(t[2 * n + 1].kind, MeasureKind::Phase);
    for (ch, hz) in [(0, 1000.0), (1, 5000.0)] {
        let f = get(&t, MeasureKind::Freq, ch).unwrap();
        assert!((f / hz - 1.0).abs() < 0.005, "CH{} {f} Hz", ch + 1);
        assert!(get(&t, MeasureKind::Vpp, ch).unwrap() > 0.5);
    }
    let duty = get(&t, MeasureKind::Duty, 1).unwrap();
    assert!((duty - 50.0).abs() < 3.0, "{duty} %");
    assert!(get(&t, MeasureKind::Phase, 0).is_some());
}

#[test]
fn one_source_and_math() {
    let n = TABLE_KINDS.len();
    let t = table([false, true, false], false, n);
    assert!(t.iter().all(|m| m.channel == 1));
    // Math in the table, but math off: rows are there, values are not.
    let t = table([true, false, true], false, 2 * n);
    assert!(t[n..].iter().all(|m| m.channel == 2 && m.value.is_none()));
    let t = table([false, false, true], true, n);
    assert!(t.iter().all(|m| m.channel == 2));
    assert!(get(&t, MeasureKind::Vpp, 2).is_some());
}
