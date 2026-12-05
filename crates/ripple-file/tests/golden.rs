//! Format v1 must stay readable forever (PLAN.md §12). `tests/data/golden_v1.ripple`
//! was written once by `generate_golden_v1` and is committed; `golden_v1_opens`
//! runs in every build. Never regenerate the file to make a test pass.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::{
    Calibration, ChannelCount, Coupling, DeviceConfig, DeviceInfo, DeviceKind, Gain,
    GainCalibration, SampleRate,
};
use ripple_file::{Capture, CaptureMeta, ChunkReader, WriteOptions, load, read_meta, save_with};
use std::path::PathBuf;

const N: usize = 4000;
const RATE: u32 = 100_000;

fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/golden_v1.ripple")
}

/// CH1: 1 kHz square, 0 V / 2 V at gain x1 (codes 128 / 178), high first.
fn ch1_expected(i: usize) -> u8 {
    if i % 100 < 50 { 178 } else { 128 }
}

/// CH2: 1 kHz sine, 1 V peak at gain x2 (50 codes peak).
fn ch2_expected(i: usize) -> f64 {
    128.0 + 50.0 * (i as f64 * std::f64::consts::TAU / 100.0).sin()
}

fn golden_calibration() -> Calibration {
    let mut cal = Calibration::default();
    *cal.get_mut(0, Gain::X1) = GainCalibration {
        offset: 128.5,
        offset_fast: 127.25,
        gain: 1.01,
    };
    *cal.get_mut(1, Gain::X2) = GainCalibration {
        offset: 127.75,
        offset_fast: 128.0,
        gain: 0.99,
    };
    cal
}

#[test]
#[ignore = "writes tests/data/golden_v1.ripple; run once, by hand, for format v1 only"]
fn generate_golden_v1() {
    let config = DeviceConfig {
        rate: SampleRate::from_hz(RATE).unwrap(),
        channels: ChannelCount::Two,
        gain: [Gain::X1, Gain::X2],
        coupling: [Coupling::Dc, Coupling::Ac],
        ..Default::default()
    };
    let device = DeviceInfo {
        kind: DeviceKind::Hantek,
        name: "Hantek 6022BE".into(),
        serial: Some("GOLDEN0001".into()),
        firmware: Some("2.10".into()),
    };
    let mut meta = CaptureMeta::new(device, config, golden_calibration());
    meta.created_unix_ms = 1_796_428_800_000; // 2026-12-05T00:00:00Z
    meta.channels[1].probe = 10.0;
    meta.channels[1].enabled = false;
    meta.trigger_position = Some(1000.5);
    meta.display = serde_json::json!({ "timebase": { "secPerDiv": 0.0005 } });
    meta.note = "golden v1: 1 kHz square on CH1, 1 kHz sine on CH2".into();
    meta.tags = vec!["golden".into(), "v1".into()];
    meta.app_version = "0.0.1".into();
    let ch1 = (0..N).map(ch1_expected).collect();
    let ch2 = (0..N).map(|i| ch2_expected(i).round() as u8).collect();
    let cap = Capture::new(meta, vec![ch1, ch2]).unwrap();
    let opts = WriteOptions {
        chunk_samples: 1500,
        level: 19,
    };
    std::fs::create_dir_all(golden_path().parent().unwrap()).unwrap();
    save_with(golden_path(), &cap, opts).unwrap();
}

#[test]
fn golden_v1_opens() {
    let path = golden_path();
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size < 8192, "golden file is {size} bytes");

    let cap = load(&path).unwrap();
    let m = &cap.meta;
    assert_eq!(m.format_version, 1);
    assert_eq!(m.created_unix_ms, 1_796_428_800_000);
    assert_eq!(m.device.kind, DeviceKind::Hantek);
    assert_eq!(m.device.serial.as_deref(), Some("GOLDEN0001"));
    assert_eq!(m.device.firmware.as_deref(), Some("2.10"));
    assert_eq!(m.config.rate.hz(), RATE);
    assert_eq!(m.sample_rate_hz, RATE);
    assert_eq!(m.config.channels, ChannelCount::Two);
    assert_eq!(m.config.gain, [Gain::X1, Gain::X2]);
    assert_eq!(m.config.coupling, [Coupling::Dc, Coupling::Ac]);
    assert_eq!(m.calibration, golden_calibration());
    assert_eq!(m.channels[0].probe, 1.0);
    assert!(m.channels[0].enabled);
    assert_eq!(m.channels[1].probe, 10.0);
    assert!(!m.channels[1].enabled);
    assert_eq!(m.samples_per_channel, N as u64);
    assert_eq!(m.trigger_position, Some(1000.5));
    assert_eq!(m.display["timebase"]["secPerDiv"], 0.0005);
    assert_eq!(m.tags, ["golden", "v1"]);
    assert!(m.note.starts_with("golden v1"));

    assert_eq!(cap.channels.len(), 2);
    for i in 0..N {
        assert_eq!(cap.channels[0][i], ch1_expected(i), "CH1[{i}]");
        let d = f64::from(cap.channels[1][i]) - ch2_expected(i);
        assert!(d.abs() <= 0.5 + 1e-9, "CH2[{i}] off by {d}");
    }

    // Volts through the stored calibration: CH1 high = (178 - 128.5) * 1.01 / 25.
    let v = cap.volts(0);
    assert!((v[0] - 49.5 * 1.01 / 25.0).abs() < 1e-5);

    assert_eq!(read_meta(&path).unwrap(), cap.meta);
    let mut r = ChunkReader::open(&path).unwrap();
    assert_eq!(r.format_version(), 1);
    assert!(r.is_indexed());
    let mut sizes = Vec::new();
    while let Some(c) = r.next_chunk().unwrap() {
        sizes.push(c.samples);
    }
    assert_eq!(sizes, [1500, 1500, 1000]);
}
