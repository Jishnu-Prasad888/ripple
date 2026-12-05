//! Bode sweep end to end: a fake sound card drives a fake scope whose CH1
//! sees the tone and CH2 the tone through an RC low-pass (fc = 1 kHz).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::calibration::Calibration;
use ripple_core::device::{Device, DeviceError, DeviceInfo, DeviceKind};
use ripple_core::hw::DeviceConfig;
use ripple_engine::status::RunState;
use ripple_engine::{BodeParams, Engine, Settings, Sink, Status, ToneOutput};
use std::f64::consts::TAU;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FC: f64 = 1000.0;

/// The tone currently "playing": frequency and amplitude as f64 bits.
#[derive(Default)]
struct Tone {
    freq: AtomicU64,
    amp: AtomicU64,
}

struct FakeSoundCard(Arc<Tone>);

impl ToneOutput for FakeSoundCard {
    fn play(&mut self, freq_hz: f64, amplitude: f32) -> Result<(), String> {
        self.0.freq.store(freq_hz.to_bits(), Ordering::Relaxed);
        self.0
            .amp
            .store(f64::from(amplitude).to_bits(), Ordering::Relaxed);
        Ok(())
    }
    fn stop(&mut self) {
        self.0.amp.store(0f64.to_bits(), Ordering::Relaxed);
    }
}

/// A scope probing the RC filter's input (CH1) and output (CH2), paced in
/// real time. 1.0 of sound-card full scale is 1 V.
struct RcScope {
    info: DeviceInfo,
    config: DeviceConfig,
    running: bool,
    started: Instant,
    emitted: u64,
    phase: f64,
    seed: u64,
    tone: Arc<Tone>,
}

impl RcScope {
    fn new(tone: Arc<Tone>) -> RcScope {
        RcScope {
            info: DeviceInfo {
                kind: DeviceKind::Simulator,
                name: "RC test scope".into(),
                serial: None,
                firmware: None,
            },
            config: DeviceConfig::default(),
            running: false,
            started: Instant::now(),
            emitted: 0,
            phase: 0.0,
            seed: 0x1234_5678,
            tone,
        }
    }

    /// Uniform dither of ±0.5 code.
    fn dither(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5
    }

    fn code(&mut self, volts: f64, ch: usize) -> u8 {
        let per_volt = 25.0 * f64::from(self.config.gain[ch].factor());
        (128.0 + volts * per_volt + self.dither())
            .round()
            .clamp(0.0, 255.0) as u8
    }
}

impl Device for RcScope {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn configure(&mut self, config: &DeviceConfig) -> Result<(), DeviceError> {
        self.config = config.sanitized();
        self.running = false;
        Ok(())
    }
    fn config(&self) -> DeviceConfig {
        self.config
    }
    fn start(&mut self) -> Result<(), DeviceError> {
        self.running = true;
        self.started = Instant::now();
        self.emitted = 0;
        Ok(())
    }
    fn stop(&mut self) -> Result<(), DeviceError> {
        self.running = false;
        Ok(())
    }
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, DeviceError> {
        if !self.running {
            std::thread::sleep(timeout.min(Duration::from_millis(5)));
            return Ok(0);
        }
        let rate = f64::from(self.config.rate.hz());
        let ch = self.config.channels.count();
        let due = (self.started.elapsed().as_secs_f64() * rate) as u64;
        let n = (due.saturating_sub(self.emitted) as usize).min(buf.len() / ch);
        if n == 0 {
            std::thread::sleep(timeout.min(Duration::from_millis(1)));
            return Ok(0);
        }
        let f = f64::from_bits(self.tone.freq.load(Ordering::Relaxed));
        let a = f64::from_bits(self.tone.amp.load(Ordering::Relaxed));
        let x = f / FC;
        let (h, phi) = (1.0 / (1.0 + x * x).sqrt(), -x.atan());
        let step = TAU * f / rate;
        for i in 0..n {
            let v1 = a * self.phase.sin();
            let v2 = a * h * (self.phase + phi).sin();
            buf[i * ch] = self.code(v1, 0);
            if ch == 2 {
                buf[i * ch + 1] = self.code(v2, 1);
            }
            self.phase = (self.phase + step) % TAU;
        }
        self.emitted += n as u64;
        Ok(n * ch)
    }
    fn read_calibration(&mut self) -> Result<Option<Calibration>, DeviceError> {
        Ok(None)
    }
    fn write_calibration(&mut self, _: &Calibration) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported("calibration".into()))
    }
}

#[derive(Clone, Default)]
struct TestSink(Arc<Mutex<Option<Status>>>);

impl Sink for TestSink {
    fn frame(&mut self, _bytes: &[u8]) {}
    fn status(&mut self, status: &Status) {
        *self.0.lock().unwrap() = Some(status.clone());
    }
}

impl TestSink {
    fn wait<F: Fn(&Status) -> bool>(&self, secs: f64, f: F) -> Status {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        loop {
            let s = self.0.lock().unwrap().clone().unwrap_or_default();
            if f(&s) || Instant::now() > end {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn setup() -> (Engine, TestSink, Arc<Tone>, Settings) {
    let tone = Arc::new(Tone::default());
    let mut s = Settings::default();
    s.acquisition.sample_rate = Some(1_000_000);
    s.timebase.sec_per_div = 1e-3;
    s.measurements.clear();
    for ch in &mut s.channels {
        // ±0.4 V on screen: hardware gain ×10.
        ch.volts_per_div = 0.1;
        ch.offset = 0.0;
    }
    let sink = TestSink::default();
    let engine = Engine::start(
        Box::new(RcScope::new(tone.clone())),
        s.clone(),
        None,
        Box::new(sink.clone()),
    )
    .unwrap();
    sink.wait(3.0, |st| st.sample_rate == 1e6);
    (engine, sink, tone, s)
}

#[test]
fn rc_low_pass_within_half_a_db_and_five_degrees() {
    let (engine, sink, tone, _) = setup();
    let params = BodeParams {
        start_hz: 20.0,
        stop_hz: 20_000.0,
        points: 7,
        amplitude: 0.4,
        settle_secs: 0.02,
    };
    engine
        .bode_start(params, Box::new(FakeSoundCard(tone.clone())))
        .unwrap();
    assert!(
        engine
            .bode_start(params, Box::new(FakeSoundCard(tone.clone())))
            .is_err(),
        "one sweep at a time"
    );
    let st = sink.wait(9.0, |s| s.bode.as_ref().is_some_and(|b| !b.running));
    let bode = st.bode.clone().expect("bode status");
    assert!(!bode.running, "sweep did not finish: {bode:?}");
    assert_eq!(bode.error, None);
    assert_eq!(bode.progress, 1.0);
    assert_eq!(bode.points.len(), 7, "{bode:?}");
    let (mut worst_db, mut worst_deg) = (0.0f64, 0.0f64);
    for p in &bode.points {
        let x = p.freq / FC;
        let gain = -10.0 * (1.0 + x * x).log10();
        let phase = -x.atan().to_degrees();
        worst_db = worst_db.max((p.gain_db - gain).abs());
        worst_deg = worst_deg.max((p.phase_deg - phase).abs());
        assert!(
            (p.gain_db - gain).abs() < 0.5,
            "{} Hz: {} dB vs {gain}",
            p.freq,
            p.gain_db
        );
        assert!(
            (p.phase_deg - phase).abs() < 5.0,
            "{} Hz: {}° vs {phase}",
            p.freq,
            p.phase_deg
        );
    }
    eprintln!("worst error: {worst_db:.4} dB, {worst_deg:.4}°");
    assert_eq!(
        f64::from_bits(tone.amp.load(Ordering::Relaxed)),
        0.0,
        "silenced"
    );
    // The previous configuration and run state come back.
    let st = sink.wait(3.0, |s| {
        s.sample_rate == 1e6 && matches!(s.state, RunState::Auto | RunState::Triggered)
    });
    assert_eq!(st.sample_rate, 1e6);
    assert!(
        matches!(st.state, RunState::Auto | RunState::Triggered),
        "{st:?}"
    );
    engine.shutdown();
}

#[test]
fn stop_keeps_the_points_so_far() {
    let (engine, sink, tone, _) = setup();
    let params = BodeParams {
        start_hz: 200.0,
        stop_hz: 20_000.0,
        points: 100,
        amplitude: 0.4,
        settle_secs: 0.02,
    };
    engine
        .bode_start(params, Box::new(FakeSoundCard(tone.clone())))
        .unwrap();
    let st = sink.wait(5.0, |s| {
        s.bode.as_ref().is_some_and(|b| b.points.len() >= 2)
    });
    assert!(st.bode.as_ref().unwrap().running);
    engine.bode_stop().unwrap();
    let st = sink.wait(3.0, |s| s.bode.as_ref().is_some_and(|b| !b.running));
    let b = st.bode.unwrap();
    assert!(!b.running && b.error.is_none());
    assert!(b.points.len() >= 2 && b.points.len() < 100);
    assert!(b.progress < 1.0);
    assert_eq!(f64::from_bits(tone.amp.load(Ordering::Relaxed)), 0.0);
    engine.shutdown();
}
