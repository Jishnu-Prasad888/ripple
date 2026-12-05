//! End-to-end: real engine threads against the simulator.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::frame;
use ripple_engine::settings::{MeasureKind, MeasurementSel, TriggerMode};
use ripple_engine::status::RunState;
use ripple_engine::{Engine, RunAction, Settings, Sink, Status};
use ripple_sim::{Signal, Simulator};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Shared {
    frames: Vec<Vec<u8>>,
    statuses: Vec<Status>,
}

#[derive(Clone, Default)]
struct TestSink(Arc<Mutex<Shared>>);

impl Sink for TestSink {
    fn frame(&mut self, bytes: &[u8]) {
        let mut s = self.0.lock().unwrap();
        if s.frames.len() > 400 {
            s.frames.remove(0);
        }
        s.frames.push(bytes.to_vec());
    }
    fn status(&mut self, status: &Status) {
        let mut s = self.0.lock().unwrap();
        if s.statuses.len() > 400 {
            s.statuses.remove(0);
        }
        s.statuses.push(status.clone());
    }
}

impl TestSink {
    fn last_status(&self) -> Option<Status> {
        self.0.lock().unwrap().statuses.last().cloned()
    }
    fn frame_count(&self) -> usize {
        self.0.lock().unwrap().frames.len()
    }
    fn wait<F: Fn(&Status) -> bool>(&self, secs: f64, f: F) -> Option<Status> {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            if let Some(s) = self.last_status() {
                if f(&s) {
                    return Some(s);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.last_status()
    }
}

fn measurement(s: &Status, kind: MeasureKind, ch: u8) -> Option<f64> {
    s.measurements
        .iter()
        .find(|m| m.kind == kind && m.channel == ch)
        .and_then(|m| m.value)
}

fn settings() -> Settings {
    let mut s = Settings::default();
    s.timebase.sec_per_div = 500e-6; // 5 ms window: 5 periods of 1 kHz
    // 1 MS/s keeps these functional tests independent of runner speed (an
    // unoptimised simulator cannot generate 30 MB/s on a small CI machine);
    // full-rate streaming is covered by the release-mode soak test.
    s.acquisition.sample_rate = Some(1_000_000);
    s.channels[0].volts_per_div = 0.5;
    s.measurements = vec![
        MeasurementSel {
            kind: MeasureKind::Freq,
            channel: 0,
        },
        MeasurementSel {
            kind: MeasureKind::Vpp,
            channel: 0,
        },
        MeasurementSel {
            kind: MeasureKind::Freq,
            channel: 1,
        },
    ];
    s
}

fn demo() -> Box<Simulator> {
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::sine(1000.0, 1.0));
    Box::new(sim)
}

#[test]
fn live_triggered_frames_and_measurements() {
    let sink = TestSink::default();
    let engine = Engine::start(demo(), settings(), None, Box::new(sink.clone())).unwrap();
    let st = sink
        .wait(5.0, |s| {
            s.state == RunState::Triggered && measurement(s, MeasureKind::Freq, 0).is_some()
        })
        .unwrap();
    assert_eq!(st.state, RunState::Triggered, "{st:?}");
    let f = measurement(&st, MeasureKind::Freq, 0).unwrap();
    assert!((f - 1000.0).abs() < 5.0, "freq {f}");
    let vpp = measurement(&st, MeasureKind::Vpp, 0).unwrap();
    assert!((vpp - 2.0).abs() < 0.15, "vpp {vpp}");
    assert_eq!(st.perf.lost_blocks, 0);
    // Frames decode and are triggered.
    let frames = sink.0.lock().unwrap().frames.clone();
    let (h, sections) = frame::decode(frames.last().unwrap()).unwrap();
    assert!(h.flags & frame::flags::TRIGGERED != 0);
    assert!(sections.iter().any(|s| s.kind == 1 && s.channel == 0));
    engine.shutdown();
}

#[test]
fn single_then_pause_save_and_reopen_identical() {
    let sink = TestSink::default();
    let mut s = settings();
    s.trigger.mode = TriggerMode::Single;
    let engine = Engine::start(demo(), s.clone(), None, Box::new(sink.clone())).unwrap();
    let st = sink.wait(5.0, |st| st.state == RunState::Paused).unwrap();
    assert_eq!(st.state, RunState::Paused, "single should end paused");
    // Let a measurement pass run on the paused record.
    std::thread::sleep(Duration::from_millis(300));
    engine.apply_settings(s.clone()).unwrap();
    let before = sink
        .wait(2.0, |st| measurement(st, MeasureKind::Freq, 0).is_some())
        .unwrap();
    let f_before = measurement(&before, MeasureKind::Freq, 0).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.ripple");
    let cap = engine
        .capture("note", &["t".into()])
        .unwrap()
        .expect("record");
    ripple_file::save(&path, &cap).unwrap();
    let loaded = ripple_file::load(&path).unwrap();
    assert_eq!(loaded.channels, cap.channels);
    engine.show_capture(&loaded).unwrap();
    engine.apply_settings(s).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let after = sink
        .wait(2.0, |st| measurement(st, MeasureKind::Freq, 0).is_some())
        .unwrap();
    let f_after = measurement(&after, MeasureKind::Freq, 0).unwrap();
    assert!((f_before - f_after).abs() < 1e-9, "{f_before} vs {f_after}");
    engine.shutdown();
}

#[test]
fn pause_freezes_and_resume_continues() {
    let sink = TestSink::default();
    let engine = Engine::start(demo(), settings(), None, Box::new(sink.clone())).unwrap();
    sink.wait(5.0, |s| s.state == RunState::Triggered);
    engine.run_control(RunAction::TogglePause).unwrap();
    sink.wait(2.0, |s| s.state == RunState::Paused);
    std::thread::sleep(Duration::from_millis(100));
    let n = sink.frame_count();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        sink.frame_count() <= n + 1,
        "frames kept coming while paused"
    );
    engine.history_step(-1).unwrap();
    let st = sink.wait(1.0, |s| s.history.index.is_some()).unwrap();
    assert!(st.history.count > 0, "{st:?}");
    engine.run_control(RunAction::TogglePause).unwrap();
    let st = sink.wait(3.0, |s| s.state == RunState::Triggered).unwrap();
    assert_eq!(st.state, RunState::Triggered);
    engine.shutdown();
}

#[test]
fn disconnect_recovers() {
    let sink = TestSink::default();
    let sim = demo();
    let handle = sim.handle();
    let engine = Engine::start(sim, settings(), None, Box::new(sink.clone())).unwrap();
    sink.wait(5.0, |s| s.state == RunState::Triggered);
    handle.disconnect();
    let st = sink
        .wait(3.0, |s| s.state == RunState::Disconnected)
        .unwrap();
    assert_eq!(st.state, RunState::Disconnected);
    let st = sink.wait(5.0, |s| s.state == RunState::Triggered).unwrap();
    assert_eq!(st.state, RunState::Triggered, "did not recover: {st:?}");
    engine.shutdown();
}

#[test]
fn autoset_finds_signal() {
    let sink = TestSink::default();
    let mut s = settings();
    s.timebase.sec_per_div = 1.0;
    s.channels[0].volts_per_div = 5.0;
    let engine = Engine::start(demo(), s, None, Box::new(sink.clone())).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let out = engine.autoset().unwrap();
    assert!(
        out.timebase.sec_per_div <= 1e-3 && out.timebase.sec_per_div >= 100e-6,
        "{:?}",
        out.timebase
    );
    assert!(
        out.channels[0].volts_per_div <= 0.5,
        "{:?}",
        out.channels[0]
    );
    engine.shutdown();
}

/// M2 soak: CH1 only at 30 MS/s through the whole pipeline, no losses and
/// steady memory. `RIPPLE_SOAK_SECS` sets the length (default 30 s; the M2
/// acceptance run uses 600).
#[test]
#[ignore]
fn soak_30msps() {
    let secs: f64 = std::env::var("RIPPLE_SOAK_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30.0);
    let sink = TestSink::default();
    let mut s = settings();
    s.channels[1].enabled = false;
    s.measurements = vec![MeasurementSel {
        kind: MeasureKind::Freq,
        channel: 0,
    }];
    s.timebase.sec_per_div = 100e-6;
    // A small history budget so the test sees memory level off.
    s.acquisition.history_budget_mb = 32;
    let engine = Engine::start(demo(), s, None, Box::new(sink.clone())).unwrap();
    let rss = || -> u64 {
        std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|t| {
                t.split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse::<u64>().ok())
            })
            .unwrap_or(0)
            * 4096
    };
    std::thread::sleep(Duration::from_secs(3));
    let start_rss = rss();
    let t0 = Instant::now();
    let mut worst_fill: f32 = 0.0;
    while t0.elapsed().as_secs_f64() < secs {
        std::thread::sleep(Duration::from_millis(500));
        if let Some(st) = sink.last_status() {
            worst_fill = worst_fill.max(st.perf.buffer_fill);
            assert_eq!(st.sample_rate, 30e6);
            assert_eq!(
                st.perf.lost_blocks,
                0,
                "lost samples after {:.1}s",
                t0.elapsed().as_secs_f64()
            );
        }
    }
    let st = sink.last_status().unwrap();
    let grown = rss() as i64 - start_rss as i64;
    eprintln!(
        "soak {secs}s: lost={} worst_fill={worst_fill:.3} engine_fps={:.1} proc_ms={:.2} rss_growth={} KiB",
        st.perf.lost_blocks,
        st.perf.engine_fps,
        st.perf.processing_ms,
        grown / 1024
    );
    assert!(
        grown < 48 << 20,
        "memory grew by {grown} bytes (budget 32 MiB)"
    );
    engine.shutdown();
}
