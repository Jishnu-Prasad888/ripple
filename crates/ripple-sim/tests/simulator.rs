#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::{
    ChannelCount, Device, DeviceConfig, DeviceError, DeviceKind, Gain, GainCalibration, SampleRate,
    VoltLut,
};
use ripple_sim::{CalError, Signal, SimOptions, Simulator};
use std::time::{Duration, Instant};

const T: Duration = Duration::from_millis(200);

fn config(rate: u32, channels: ChannelCount, gain: [Gain; 2]) -> DeviceConfig {
    DeviceConfig {
        rate: SampleRate::from_hz(rate).unwrap(),
        channels,
        gain,
        ..Default::default()
    }
}

fn unpaced() -> Simulator {
    Simulator::with_options(SimOptions {
        paced: false,
        ..Default::default()
    })
}

/// Read exactly `n` bytes from a started device.
fn read_n(dev: &mut impl Device, n: usize) -> Vec<u8> {
    let mut out = vec![0; n];
    let mut got = 0;
    while got < n {
        got += dev.read(&mut out[got..], T).unwrap();
    }
    out
}

fn deinterleave(data: &[u8], ch: usize, c: usize) -> Vec<u8> {
    data.iter().skip(ch).step_by(c).copied().collect()
}

#[test]
fn info() {
    let sim = Simulator::new();
    assert_eq!(sim.info().kind, DeviceKind::Simulator);
    assert_eq!(sim.info().firmware.as_deref(), Some("sim"));
}

#[test]
fn delivers_real_time_byte_rate() {
    let mut sim = Simulator::new();
    sim.configure(&config(10_000_000, ChannelCount::Two, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    let mut buf = vec![0u8; sim.preferred_read_size()];
    // Time from the first read's return to the last, so start-up latency
    // and the final partial transfer do not skew the measurement.
    sim.read(&mut buf, T).unwrap();
    let t0 = Instant::now();
    let mut bytes = 0u64;
    let mut reads = 0;
    while t0.elapsed() < Duration::from_secs(1) {
        let n = sim.read(&mut buf, T).unwrap();
        assert_eq!(n % 2, 0, "whole samples only");
        bytes += n as u64;
        reads += 1;
    }
    let secs = t0.elapsed().as_secs_f64();
    let rate = bytes as f64 / secs;
    println!("{reads} reads, {:.3} MB/s (expected 20.000)", rate / 1e6);
    // Pacing must never run ahead of real time.
    assert!(rate < 20e6 * 1.01, "faster than real time: {rate}");
    // Keeping up is a throughput property: unoptimised builds on small CI
    // runners cannot generate 20 MB/s, so the exact check is release-only.
    if cfg!(debug_assertions) {
        assert!(rate > 20e6 * 0.25, "rate {rate}");
    } else {
        assert!((rate / 20e6 - 1.0).abs() < 0.01, "rate {rate}");
    }
}

#[test]
fn samples_decode_to_configured_signal() {
    let mut sim = unpaced();
    sim.set_signal(0, Signal::sine(1000.0, 1.5));
    sim.set_signal(1, Signal::square(2000.0, 0.4, 0.5));
    let cfg = config(1_000_000, ChannelCount::Two, [Gain::X1, Gain::X5]);
    sim.configure(&cfg).unwrap();
    sim.start().unwrap();
    let data = read_n(&mut sim, 2 * 100_000);
    let cal = GainCalibration::default();
    let lut1 = VoltLut::new(&cal, Gain::X1, 1_000_000, 1.0);
    let lut2 = VoltLut::new(&cal, Gain::X5, 1_000_000, 1.0);
    let v1: Vec<f32> = deinterleave(&data, 0, 2)
        .iter()
        .map(|&r| lut1.volts(r))
        .collect();
    let v2: Vec<f32> = deinterleave(&data, 1, 2)
        .iter()
        .map(|&r| lut2.volts(r))
        .collect();

    let (min, max) = v1
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    assert!((max - 1.5).abs() <= lut1.lsb() && (min + 1.5).abs() <= lut1.lsb());
    let rising = v1.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    assert!(
        (99..=101).contains(&rising),
        "{rising} rising edges in 0.1 s"
    );

    assert!(v2.iter().all(|&v| (v.abs() - 0.4).abs() < 1e-6));
    let edges = v2.windows(2).filter(|w| w[0] < 0.0 && w[1] > 0.0).count();
    assert!((199..=201).contains(&edges), "{edges}");
}

#[test]
fn interleaves_two_channels_and_streams_one() {
    let mut sim = unpaced();
    sim.set_signal(0, Signal::dc(1.0));
    sim.set_signal(1, Signal::dc(-1.0));
    sim.configure(&config(1_000_000, ChannelCount::Two, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    let mut buf = vec![0u8; 1001];
    let n = sim.read(&mut buf, T).unwrap();
    assert_eq!(n, 1000, "rounded down to whole samples");
    for pair in buf[..n].chunks_exact(2) {
        assert_eq!(pair, [153, 103]);
    }

    sim.configure(&config(24_000_000, ChannelCount::One, [Gain::X2; 2]))
        .unwrap();
    assert!(matches!(
        sim.read(&mut buf, T),
        Err(DeviceError::NotStreaming)
    ));
    sim.start().unwrap();
    let n = sim.read(&mut buf, T).unwrap();
    assert_eq!(n, 1001);
    assert!(buf.iter().all(|&b| b == 178));
}

#[test]
fn two_channel_rate_is_capped() {
    let mut sim = unpaced();
    sim.configure(&config(30_000_000, ChannelCount::Two, [Gain::X1; 2]))
        .unwrap();
    assert_eq!(sim.config().rate.hz(), 15_000_000);
}

#[test]
fn overrange_clips() {
    let mut sim = unpaced();
    sim.set_signal(0, Signal::sine(1000.0, 10.0));
    sim.set_signal(1, Signal::sine(1000.0, 1.0));
    sim.configure(&config(1_000_000, ChannelCount::Two, [Gain::X1, Gain::X10]))
        .unwrap();
    sim.start().unwrap();
    let data = read_n(&mut sim, 2 * 10_000);
    for ch in 0..2 {
        let s = deinterleave(&data, ch, 2);
        let top = s.iter().filter(|&&v| v == 255).count();
        let bottom = s.iter().filter(|&&v| v == 0).count();
        // 10 V and 1 V peaks both exceed full scale (5.12 V, 0.512 V).
        assert!(top > 1000 && bottom > 1000, "ch{ch}: {top} / {bottom}");
    }
}

#[test]
fn calibration_error_and_ideal_calibration() {
    let mut sim = unpaced();
    sim.set_signal(0, Signal::dc(1.0));
    sim.set_cal_error(0, CalError::uniform(3.0, 1.05));
    sim.configure(&config(1_000_000, ChannelCount::One, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    let data = read_n(&mut sim, 100);
    // 128 + 3 + 25 × 1.05 = 157.25
    assert!(data.iter().all(|&b| b == 157));
    let cal = sim.ideal_calibration();
    let lut = VoltLut::new(cal.get(0, Gain::X1), Gain::X1, 1_000_000, 1.0);
    assert!((lut.volts(157) - 1.0).abs() < lut.lsb());

    assert_eq!(sim.read_calibration().unwrap(), None);
    sim.write_calibration(&cal).unwrap();
    assert_eq!(sim.read_calibration().unwrap(), Some(cal));
}

#[test]
fn probe_on_calibration_output() {
    let mut sim = unpaced();
    let mut cfg = config(100_000, ChannelCount::One, [Gain::X1; 2]);
    cfg.cal_output = ripple_core::CalOutput::nearest(2000).unwrap();
    sim.configure(&cfg).unwrap();
    sim.set_probe_on_cal_output(0, true);
    sim.start().unwrap();
    let data = read_n(&mut sim, 1000);
    // 0–2 V at x1 gain: codes 128 and 178, 25 samples each per 50-sample period.
    assert_eq!(data.iter().filter(|&&b| b == 178).count(), 500);
    assert_eq!(data.iter().filter(|&&b| b == 128).count(), 500);
    assert_eq!(&data[..26], &[[178; 25].as_slice(), &[128]].concat()[..]);

    sim.set_probe_on_cal_output(0, false);
    let data = read_n(&mut sim, 1000);
    assert!(
        data.iter().any(|&b| b != 128 && b != 178),
        "back to the sine"
    );
}

#[test]
fn remote_commands_apply_from_another_thread() {
    let mut sim = unpaced();
    let remote = sim.handle();
    sim.configure(&config(1_000_000, ChannelCount::One, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    std::thread::spawn(move || remote.set_signal(0, Signal::dc(-2.0)))
        .join()
        .unwrap();
    let data = read_n(&mut sim, 100);
    assert!(data.iter().all(|&b| b == 78));
}

#[test]
fn injected_disconnect_until_reconnect() {
    let mut sim = unpaced();
    let remote = sim.handle();
    sim.configure(&config(1_000_000, ChannelCount::Two, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    read_n(&mut sim, 100);
    remote.disconnect();
    let mut buf = [0u8; 64];
    for _ in 0..3 {
        assert!(matches!(
            sim.read(&mut buf, T),
            Err(DeviceError::Disconnected)
        ));
    }
    assert!(matches!(sim.start(), Err(DeviceError::Disconnected)));
    sim.reconnect(Duration::from_secs(1)).unwrap();
    assert_eq!(sim.config().rate.hz(), 1_000_000, "config kept");
    assert!(matches!(
        sim.read(&mut buf, T),
        Err(DeviceError::NotStreaming)
    ));
    sim.start().unwrap();
    assert!(sim.read(&mut buf, T).unwrap() > 0);
}

#[test]
fn injected_overrun_skips_samples() {
    let make = || {
        let mut s = unpaced();
        s.set_signal(0, Signal::sawtooth(1234.0, 2.0));
        s.set_signal(1, Signal::sine(777.0, 1.0));
        s.configure(&config(1_000_000, ChannelCount::Two, [Gain::X1; 2]))
            .unwrap();
        s.start().unwrap();
        s
    };
    let mut reference = make();
    let expected = read_n(&mut reference, 6000);

    let mut sim = make();
    let remote = sim.handle();
    let first = read_n(&mut sim, 2000);
    remote.overrun(1000);
    let mut buf = [0u8; 16];
    assert!(matches!(
        sim.read(&mut buf, T),
        Err(DeviceError::Overrun { bytes: 1000 })
    ));
    let after = read_n(&mut sim, 3000);
    assert_eq!(first, expected[..2000]);
    assert_eq!(after, expected[3000..6000], "lost bytes really skipped");
}

#[test]
fn falling_behind_reports_overrun() {
    let mut sim = Simulator::new();
    sim.configure(&config(1_000_000, ChannelCount::One, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    let mut buf = vec![0u8; 1 << 16];
    sim.read(&mut buf, T).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    match sim.read(&mut buf, T) {
        Err(DeviceError::Overrun { bytes }) => {
            assert!(bytes > 250_000 && bytes < 600_000, "{bytes}")
        }
        other => panic!("expected overrun, got {other:?}"),
    }
    assert!(sim.read(&mut buf, T).is_ok(), "stream continues");
}

#[test]
fn zero_timeout_with_nothing_due_returns_zero() {
    let mut sim = Simulator::new();
    sim.configure(&config(20_000, ChannelCount::One, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    let mut buf = vec![0u8; 4096];
    assert_eq!(sim.read(&mut buf, Duration::ZERO).unwrap(), 0);
    // At 20 kS/s a 10 ms transfer is 200 bytes.
    let n = sim.read(&mut buf, T).unwrap();
    assert!((200..400).contains(&n), "{n}");
}

#[test]
fn preferred_read_size_is_whole_samples() {
    let mut sim = Simulator::new();
    for rate in SampleRate::all() {
        for ch in [ChannelCount::One, ChannelCount::Two] {
            sim.configure(&config(rate.hz(), ch, [Gain::X1; 2]))
                .unwrap();
            let n = sim.preferred_read_size();
            assert!(n >= 4096 && n % 2 == 0, "{rate} {n}");
        }
    }
}

/// Generation alone must far exceed the 30 MB/s the real scope can deliver.
/// Run with `cargo test --release -p ripple-sim -- --ignored --nocapture`.
#[test]
#[ignore = "throughput; run in release mode"]
fn generation_throughput() {
    let signals = [
        ("sine+noise", Signal::sine(1000.0, 1.0).with_noise(0.01)),
        ("square", Signal::square(1000.0, 1.0, 0.5)),
        ("uart", Signal::uart(115_200, 3.3, "Hello, Ripple!\r\n")),
        ("pulse", Signal::pulse_train(1e5, 3.3, 0.2, 7, 11)),
        ("am", Signal::am_sine(1e5, 1.0, 1e3, 0.5).with_noise(0.01)),
    ];
    let mut slowest = f64::MAX;
    for (name, signal) in signals {
        let mut sim = unpaced();
        sim.set_signal(0, signal.clone());
        sim.set_signal(1, signal);
        sim.configure(&config(15_000_000, ChannelCount::Two, [Gain::X1; 2]))
            .unwrap();
        sim.start().unwrap();
        let mut buf = vec![0u8; 1 << 18];
        let t = Instant::now();
        let mut bytes = 0u64;
        while t.elapsed() < Duration::from_millis(500) {
            bytes += sim.read(&mut buf, T).unwrap() as u64;
        }
        let mbps = bytes as f64 / t.elapsed().as_secs_f64() / 1e6;
        println!("{name:>12}: {mbps:.0} MB/s");
        slowest = slowest.min(mbps);
    }
    assert!(slowest > 100.0, "slowest {slowest:.0} MB/s");
}

#[test]
fn bus_traffic_pairs_stay_locked() {
    // I²C on both channels, set through the remote handle in one batch.
    let mut sim = unpaced();
    let remote = sim.handle();
    let [scl, sda] = Signal::i2c(100_000.0, 1.0, 0x21, &[0x81]);
    remote.set_signal(0, scl);
    remote.set_signal(1, sda);
    sim.configure(&config(1_000_000, ChannelCount::Two, [Gain::X1; 2]))
        .unwrap();
    sim.start().unwrap();
    let raw = read_n(&mut sim, 2 * 3000);
    let (c, d): (Vec<bool>, Vec<bool>) = raw
        .chunks_exact(2)
        .map(|p| (p[0] > 140, p[1] > 140))
        .unzip();
    // Bytes clocked on SCL rising edges between a start and a stop.
    let (mut bytes, mut byte, mut bits, mut active) = (Vec::new(), 0u32, 0, false);
    for k in 1..c.len() {
        if c[k] && c[k - 1] && d[k] != d[k - 1] {
            active = !d[k];
            bits = 0;
            byte = 0;
        } else if active && c[k] && !c[k - 1] {
            if bits == 8 {
                bytes.push(byte);
                bits = 0;
                byte = 0;
            } else {
                byte = (byte << 1) | u32::from(d[k]);
                bits += 1;
            }
        }
    }
    assert_eq!(&bytes[..4], &[0x42, 0x81, 0x43, 0x7E]);
}
