//! The data logger against the simulator: every sample lands in the file.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_engine::status::RunState;
use ripple_engine::{Engine, RunAction, Settings, Sink, Status, StopReason};
use ripple_sim::{Signal, Simulator};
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

impl TestSink {
    fn last(&self) -> Status {
        self.0.lock().unwrap().clone().unwrap_or_default()
    }
    fn wait<F: Fn(&Status) -> bool>(&self, secs: f64, f: F) -> Status {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            let s = self.last();
            if f(&s) {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.last()
    }
}

const RATE: u32 = 1_000_000;

fn settings() -> Settings {
    let mut s = Settings::default();
    s.timebase.sec_per_div = 1e-3;
    s.acquisition.sample_rate = Some(RATE);
    s.measurements.clear();
    s
}

fn engine(sink: &TestSink) -> Engine {
    let mut sim = Simulator::new();
    sim.set_signal(0, Signal::sine(1000.0, 1.0));
    sim.set_signal(1, Signal::sine(250.0, 0.5));
    let e = Engine::start(Box::new(sim), settings(), None, Box::new(sink.clone())).unwrap();
    let st = sink.wait(5.0, |s| {
        matches!(s.state, RunState::Triggered | RunState::Auto) && s.sample_rate == f64::from(RATE)
    });
    assert!(
        matches!(st.state, RunState::Triggered | RunState::Auto),
        "{st:?}"
    );
    e
}

/// Rising crossings of the mid level, with hysteresis, as sample indices.
fn rising_crossings(x: &[u8]) -> Vec<usize> {
    let lo = *x.iter().min().unwrap() as f64;
    let hi = *x.iter().max().unwrap() as f64;
    let (mid, h) = ((lo + hi) / 2.0, (hi - lo) / 8.0);
    let mut armed = false;
    let mut out = Vec::new();
    for (i, &v) in x.iter().enumerate() {
        let v = f64::from(v);
        if v < mid - h {
            armed = true;
        } else if armed && v > mid {
            out.push(i);
            armed = false;
        }
    }
    out
}

/// Every period of a sine at `period` samples is present: no gap anywhere.
fn assert_continuous(x: &[u8], period: f64) {
    let c = rising_crossings(x);
    assert!(c.len() > 10);
    for w in c.windows(2) {
        let d = (w[1] - w[0]) as f64;
        assert!(
            (d - period).abs() <= 3.0,
            "gap: crossings {} → {}",
            w[0],
            w[1]
        );
    }
    let expected = x.len() as f64 / period;
    assert!((c.len() as f64 - expected).abs() <= 2.0);
}

#[test]
fn logs_every_sample_and_reopens() {
    let sink = TestSink::default();
    let engine = engine(&sink);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.ripple");
    engine.logger_start(&path, None).unwrap();
    assert!(
        engine.logger_start(&path, None).is_err(),
        "already recording"
    );
    std::thread::sleep(Duration::from_millis(2500));
    // Pausing the display does not pause the recording.
    engine.run_control(RunAction::TogglePause).unwrap();
    let mid = sink.wait(2.0, |s| s.state == RunState::Paused);
    assert_eq!(mid.state, RunState::Paused);
    let l1 = mid.logger.clone().expect("logger status");
    std::thread::sleep(Duration::from_millis(2500));
    let st = sink.last();
    let l2 = st.logger.clone().expect("logger status");
    assert!(
        l2.samples > l1.samples + 1_000_000,
        "{l1:?} → {l2:?} while paused"
    );
    assert!(st.messages.iter().any(|b| b.code == "logger"));
    let summary = engine.logger_stop().unwrap();
    assert_eq!(summary.reason, StopReason::Requested);
    assert!(summary.seconds > 4.5, "{summary:?}");
    assert!(engine.logger_stop().is_err(), "not recording any more");
    let st = sink.wait(2.0, |s| s.logger.is_none());
    assert!(st.logger.is_none());
    assert_eq!(st.perf.lost_blocks, 0);

    let cap = ripple_file::load(&path).unwrap();
    assert_eq!(cap.meta.sample_rate_hz, RATE);
    assert_eq!(cap.channels.len(), 2);
    assert_eq!(cap.samples_per_channel() as u64, summary.samples);
    assert_eq!(cap.meta.samples_per_channel, summary.samples);
    assert_continuous(&cap.channels[0], 1000.0);
    assert_continuous(&cap.channels[1], 4000.0);
    let meta = ripple_file::read_meta(&path).unwrap();
    let thumbs = meta.thumbnail.expect("thumbnail written on stop");
    assert_eq!(thumbs.len(), 2);
    assert_eq!(thumbs[0], ripple_file::Thumbnail::of(&cap.channels[0]));

    // A file cut off mid-write (a crash) opens up to its last whole chunk.
    let bytes = std::fs::read(&path).unwrap();
    let cut = dir.path().join("cut.ripple");
    std::fs::write(&cut, &bytes[..bytes.len() * 3 / 5]).unwrap();
    let part = ripple_file::load(&cut).unwrap();
    let n = part.samples_per_channel();
    assert!(n > 0 && n < cap.samples_per_channel());
    assert_eq!(n % 250_000, 0, "whole chunks of 0.25 s");
    assert_eq!(part.channels[0][..], cap.channels[0][..n]);
    assert_eq!(part.channels[1][..], cap.channels[1][..n]);
    engine.shutdown();
}

#[test]
fn stops_by_itself_at_the_size_limit() {
    let sink = TestSink::default();
    let engine = engine(&sink);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cap.ripple");
    engine.logger_start(&path, Some(100_000)).unwrap();
    let st = sink.wait(8.0, |s| {
        s.logger.is_none() && s.messages.iter().any(|b| b.code == "logger")
    });
    assert!(st.logger.is_none(), "{st:?}");
    assert!(engine.logger_stop().is_err());
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size >= 100_000, "{size}");
    let cap = ripple_file::load(&path).unwrap();
    assert!(cap.samples_per_channel() >= 250_000);
    assert_continuous(&cap.channels[0], 1000.0);
    // The display kept running.
    let st = sink.wait(2.0, |s| {
        matches!(s.state, RunState::Triggered | RunState::Auto)
    });
    assert!(matches!(st.state, RunState::Triggered | RunState::Auto));
    engine.shutdown();
}

#[test]
fn starts_from_a_stopped_display_and_fails_cleanly() {
    let sink = TestSink::default();
    let engine = engine(&sink);
    engine.run_control(RunAction::Stop).unwrap();
    sink.wait(2.0, |s| s.state == RunState::Stopped);
    // A file that cannot be written: start fails, nothing else changes.
    if std::path::Path::new("/dev/full").exists() {
        assert!(engine.logger_start("/dev/full", None).is_err());
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.ripple");
    engine.logger_start(&path, None).unwrap();
    let st = sink.wait(3.0, |s| {
        s.logger.as_ref().is_some_and(|l| l.samples > 500_000)
    });
    assert!(st.logger.is_some(), "{st:?}");
    assert_eq!(st.state, RunState::Stopped, "display stays stopped");
    // Auto-set would reconfigure the device mid-recording.
    assert!(engine.autoset().is_err());
    let summary = engine.logger_stop().unwrap();
    let cap = ripple_file::load(&path).unwrap();
    assert_eq!(cap.samples_per_channel() as u64, summary.samples);
    assert_continuous(&cap.channels[0], 1000.0);
    engine.shutdown();
}
