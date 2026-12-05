//! End-to-end (engine threads + simulator) for the v2 features wired into
//! the engine: trigger types, trigger on MATH, decoders and decode trigger,
//! histogram, eye diagram, mask testing and ETS (docs/DECISIONS.md D13).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::frame::{self, SectionKind};
use ripple_engine::settings::{
    DecodeMatch, DecoderKind, MathOp, PulseCondition, TriggerMode, TriggerType,
};
use ripple_engine::status::RunState;
use ripple_engine::{Engine, Settings, Sink, Status};
use ripple_sim::{Signal, Simulator};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Shared {
    frame: Option<Vec<u8>>,
    /// Newest frame that had each section kind, by kind.
    by_kind: [Option<Vec<u8>>; 9],
    status: Option<Status>,
}

#[derive(Clone, Default)]
struct TestSink(Arc<Mutex<Shared>>);

impl Sink for TestSink {
    fn frame(&mut self, bytes: &[u8]) {
        let mut s = self.0.lock().unwrap();
        if let Some((_, secs)) = frame::decode(bytes) {
            for sec in secs {
                if let Some(slot) = s.by_kind.get_mut(usize::from(sec.kind)) {
                    *slot = Some(bytes.to_vec());
                }
            }
        }
        s.frame = Some(bytes.to_vec());
    }
    fn status(&mut self, status: &Status) {
        self.0.lock().unwrap().status = Some(status.clone());
    }
}

impl TestSink {
    fn wait<F: Fn(&Shared) -> bool>(&self, secs: f64, f: F) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            if f(&self.0.lock().unwrap()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
    fn status(&self) -> Status {
        self.0.lock().unwrap().status.clone().unwrap()
    }
    fn sections(&self, kind: SectionKind) -> Vec<frame::Section> {
        let s = self.0.lock().unwrap();
        let Some(bytes) = &s.by_kind[kind as usize] else {
            return Vec::new();
        };
        frame::decode(bytes)
            .map(|(_, secs)| secs.into_iter().filter(|x| x.kind == kind as u8).collect())
            .unwrap_or_default()
    }
}

fn base() -> Settings {
    let mut s = Settings::default();
    s.acquisition.sample_rate = Some(1_000_000);
    s.channels[0].volts_per_div = 0.5;
    s.channels[0].offset = 0.0;
    s.channels[1].enabled = false;
    s.measurements.clear();
    s
}

fn start(sim: Simulator, s: Settings) -> (Engine, TestSink) {
    let sink = TestSink::default();
    let engine = Engine::start(Box::new(sim), s, None, Box::new(sink.clone())).unwrap();
    (engine, sink)
}

fn triggered(sh: &Shared) -> bool {
    sh.status
        .as_ref()
        .is_some_and(|s| s.state == RunState::Triggered)
}

#[test]
fn pulse_width_trigger_qualifies_pulses() {
    // 1 kHz, 30 % duty: positive pulses are 300 µs wide.
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::square(1000.0, 1.0, 0.3));
    let mut s = base();
    s.timebase.sec_per_div = 500e-6;
    s.trigger.mode = TriggerMode::Normal;
    s.trigger.kind = TriggerType::Pulse;
    s.trigger.pulse.condition = PulseCondition::Gt;
    s.trigger.pulse.t1 = 200e-6;
    let (engine, sink) = start(sim, s.clone());
    assert!(sink.wait(5.0, triggered), "pulse > 200 µs should trigger");
    // No pulse is shorter than 200 µs: never triggers.
    s.trigger.pulse.condition = PulseCondition::Lt;
    engine.apply_settings(s).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(sink.status().state, RunState::Waiting);
    engine.shutdown();
}

#[test]
fn trigger_on_math_channel() {
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::sine(1000.0, 1.0));
    sim.set_signal(1, Signal::dc(0.5));
    let mut s = base();
    s.timebase.sec_per_div = 500e-6;
    s.channels[1].enabled = true;
    s.math.enabled = true;
    s.math.op = MathOp::Add;
    s.math.a = 0;
    s.math.b = 1;
    s.math.volts_per_div = 0.5;
    s.trigger.mode = TriggerMode::Normal;
    s.trigger.source = 2;
    // CH1 + 0.5 V crosses 1.2 V; CH1 alone (peak 1 V) never would.
    s.trigger.level = 1.2;
    let (engine, sink) = start(sim, s);
    assert!(sink.wait(5.0, triggered), "{:?}", sink.status().state);
    engine.shutdown();
}

#[test]
fn uart_decoder_lane_and_decode_trigger() {
    let text = "Hello, Ripple!\n";
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::uart(9600, 1.0, text));
    let mut s = base();
    s.timebase.sec_per_div = 2e-3; // 20 ms ≈ 19 characters
    s.decoders[0].enabled = true;
    s.decoders[0].kind = DecoderKind::Uart;
    s.decoders[0].uart.channel = 0;
    s.decoders[0].uart.baud = 9600.0;
    s.trigger.mode = TriggerMode::Normal;
    s.trigger.kind = TriggerType::Decode;
    s.trigger.decode.lane = 0;
    s.trigger.decode.match_ = DecodeMatch::Value;
    s.trigger.decode.value = u32::from(b'R');
    let (engine, sink) = start(sim, s);
    assert!(
        sink.wait(6.0, |sh| triggered(sh) && sh.by_kind[5].is_some()),
        "{:?}",
        sink.status().state
    );
    let lane = sink
        .sections(SectionKind::Annotations)
        .into_iter()
        .find(|x| x.channel == 0)
        .unwrap();
    let items: Vec<[f32; 4]> = lane
        .values
        .chunks_exact(4)
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect();
    let bytes: String = items
        .iter()
        .filter(|a| a[2] == 0.0)
        .map(|a| char::from(a[3] as u8))
        .collect();
    assert!(bytes.contains("Ripple"), "decoded {bytes:?}");
    assert!(items.iter().all(|a| a[2] == 0.0), "no error items");
    // The trigger point (t = 0) is the start of an 'R'.
    let bit = 1.0 / 9600.0;
    assert!(
        items
            .iter()
            .any(|a| a[3] == f32::from(b'R') && f64::from(a[0]).abs() < bit),
        "an 'R' starts at the trigger"
    );
    engine.shutdown();
}

#[test]
fn histogram_and_eye_sections() {
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::uart(9600, 1.0, "U*U*\u{0}\u{ff}"));
    let mut s = base();
    s.timebase.sec_per_div = 2e-3;
    s.analysis.histogram.enabled = true;
    s.analysis.histogram.source = 0;
    s.analysis.histogram.bins = 128;
    s.analysis.eye.enabled = true;
    s.analysis.eye.source = 0;
    let (engine, sink) = start(sim, s);
    assert!(sink.wait(6.0, |sh| sh.by_kind[6].is_some() && sh.by_kind[7].is_some()));
    let h = &sink.sections(SectionKind::Histogram)[0].values;
    assert_eq!(h.len(), 2 + 128);
    let total: f32 = h[2..].iter().sum();
    assert!(total > 1000.0, "histogram counts {total}");
    let d = &sink.sections(SectionKind::Density)[0].values;
    let (w, hh) = (d[0] as usize, d[1] as usize);
    assert_eq!(d.len(), 6 + w * hh);
    assert!(sink.wait(3.0, |sh| {
        sh.status
            .as_ref()
            .and_then(|s| s.eye)
            .is_some_and(|e| (e.bit_rate / 9600.0 - 1.0).abs() < 0.02)
    }));
    engine.shutdown();
}

#[test]
fn mask_passes_then_fails() {
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::sine(1000.0, 1.0));
    let handle = sim.handle();
    let mut s = base();
    s.timebase.sec_per_div = 500e-6;
    let (engine, sink) = start(sim, s.clone());
    assert!(sink.wait(5.0, triggered));
    engine.set_reference(0, Some(0)).unwrap();
    s.analysis.mask.enabled = true;
    s.analysis.mask.source = 0;
    s.analysis.mask.reference = 0;
    s.analysis.mask.tolerance_x = 0.2;
    s.analysis.mask.tolerance_y = 0.3;
    engine.apply_settings(s).unwrap();
    assert!(sink.wait(4.0, |sh| {
        sh.status
            .as_ref()
            .and_then(|s| s.mask)
            .is_some_and(|m| m.tested > 20)
    }));
    let m = sink.status().mask.unwrap();
    assert_eq!(m.failed, 0, "{m:?}");
    assert!(
        sink.sections(SectionKind::Trace)
            .iter()
            .any(|x| x.channel == frame::channel::MASK)
    );
    // Twice the amplitude leaves the envelope.
    handle.set_signal(0, Signal::sine(1000.0, 2.0));
    assert!(sink.wait(4.0, |sh| {
        sh.status.as_ref().is_some_and(|s| {
            s.mask.is_some_and(|m| m.failed > 5) && s.messages.iter().any(|b| b.code == "mask-fail")
        })
    }));
    engine.shutdown();
}

#[test]
fn ets_raises_effective_rate() {
    let mut sim = Simulator::new();
    // Not a divisor of the sample rate, so trigger phases spread out.
    sim.set_signal(0, Signal::sine(97_300.0, 1.0));
    let mut s = base();
    s.timebase.sec_per_div = 2e-6; // 20 µs window = 20 real samples
    s.acquisition.mode = ripple_engine::settings::AcqMode::Ets;
    s.acquisition.ets_factor = 10;
    let (engine, sink) = start(sim, s);
    let ok = sink.wait(8.0, |sh| {
        sh.frame
            .as_ref()
            .and_then(|f| frame::decode(f))
            .is_some_and(|(h, _)| (h.sample_rate - 1e7).abs() < 1.0)
    });
    assert!(ok, "{:?}", sink.status().messages);
    assert!(sink.status().messages.iter().any(|b| b.code == "ets"));
    engine.shutdown();
}
