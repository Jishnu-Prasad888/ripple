#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::{
    Calibration, ChannelCount, DeviceConfig, DeviceInfo, DeviceKind, Gain, GainCalibration,
    SampleRate,
};
use ripple_file::{
    Capture, CaptureMeta, ChunkReader, ChunkWriter, FileError, WriteOptions, export_csv,
    export_npy, export_wav, load, read_meta, save, save_with,
};
use std::time::Instant;

fn device() -> DeviceInfo {
    DeviceInfo {
        kind: DeviceKind::Hantek,
        name: "Hantek 6022BE".into(),
        serial: Some("0123456789".into()),
        firmware: Some("2.10".into()),
    }
}

fn meta(channels: ChannelCount, rate_hz: u32) -> CaptureMeta {
    let config = DeviceConfig {
        rate: SampleRate::from_hz(rate_hz).unwrap(),
        channels,
        gain: [Gain::X1, Gain::X5],
        ..Default::default()
    };
    let mut cal = Calibration::default();
    *cal.get_mut(0, Gain::X1) = GainCalibration {
        offset: 130.0,
        offset_fast: 129.0,
        gain: 1.02,
    };
    let mut m = CaptureMeta::new(device(), config, cal);
    m.channels[1].probe = 10.0;
    m.trigger_position = Some(123.25);
    m.display = serde_json::json!({ "vdiv": [0.5, 1.0], "timebase": 1e-3 });
    m.note = "unit test".into();
    m.tags = vec!["a".into(), "b".into()];
    m.app_version = "0.0.1-test".into();
    m
}

/// Sine plus noise, like a real capture (so compression is realistic).
fn signal(n: usize, period: f64, seed: u64) -> Vec<u8> {
    let mut s = seed | 1;
    (0..n)
        .map(|i| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let noise = (s % 5) as f64 - 2.0;
            let v = 128.0 + 90.0 * (i as f64 * std::f64::consts::TAU / period).sin() + noise;
            v.clamp(0.0, 255.0) as u8
        })
        .collect()
}

fn capture(n: usize) -> Capture {
    Capture::new(
        meta(ChannelCount::Two, 1_000_000),
        vec![signal(n, 100.0, 1), signal(n, 37.5, 2)],
    )
    .unwrap()
}

#[test]
fn roundtrip_identical() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.ripple");
    let cap = capture(50_000);
    save(&path, &cap).unwrap();
    let back = load(&path).unwrap();
    assert_eq!(back, cap);
    assert_eq!(read_meta(&path).unwrap(), cap.meta);
}

#[test]
fn roundtrip_one_channel_many_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.ripple");
    let mut m = meta(ChannelCount::One, 24_000_000);
    m.trigger_position = None;
    let cap = Capture::new(m, vec![signal(10_001, 13.0, 3)]).unwrap();
    let opts = WriteOptions {
        chunk_samples: 1000,
        ..Default::default()
    };
    save_with(&path, &cap, opts).unwrap();
    assert_eq!(load(&path).unwrap(), cap);
    let mut r = ChunkReader::open(&path).unwrap();
    assert!(r.is_indexed());
    let mut chunks = 0;
    while let Some(c) = r.next_chunk().unwrap() {
        assert_eq!(c.first_sample, chunks * 1000);
        chunks += 1;
    }
    assert_eq!(chunks, 11);
}

#[test]
fn empty_capture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("e.ripple");
    let cap = Capture::new(meta(ChannelCount::Two, 1_000_000), vec![vec![], vec![]]).unwrap();
    save(&path, &cap).unwrap();
    assert_eq!(load(&path).unwrap(), cap);
}

#[test]
fn chunk_writer_interleaved_and_final_meta() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.ripple");
    let cap = capture(25_000);
    let inter = cap.interleaved();
    let mut m = cap.meta.clone();
    m.samples_per_channel = 0;
    m.note = "recording".into();
    let opts = WriteOptions {
        chunk_samples: 4096,
        ..Default::default()
    };
    let mut w = ChunkWriter::create_with(&path, &m, opts).unwrap();
    // Odd block sizes, including ones spanning chunk boundaries.
    for block in inter.chunks(2 * 3001) {
        w.append_interleaved(block).unwrap();
    }
    assert!(w.append_interleaved(&[1, 2, 3]).is_err(), "half a sample");
    w.meta_mut().note = cap.meta.note.clone();
    let fin = w.finish().unwrap();
    assert_eq!(fin.samples_per_channel, 25_000);
    assert_eq!(load(&path).unwrap(), cap);
    assert_eq!(read_meta(&path).unwrap(), cap.meta);
}

#[test]
fn truncated_file_loads_up_to_last_full_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crash.ripple");
    let cap = capture(10_000);
    let mut m = cap.meta.clone();
    m.samples_per_channel = 0;
    let opts = WriteOptions {
        chunk_samples: 1000,
        ..Default::default()
    };
    let mut w = ChunkWriter::create_with(&path, &m, opts).unwrap();
    let refs: Vec<&[u8]> = cap.channels.iter().map(Vec::as_slice).collect();
    w.append_channels(&refs).unwrap();
    w.flush().unwrap();
    // Simulate a crash: no finish(), so no index or tail.
    drop(w);
    let full = std::fs::read(&path).unwrap();

    let crashed = load(&path).unwrap();
    assert_eq!(crashed.channels, cap.channels);
    assert_eq!(read_meta(&path).unwrap().samples_per_channel, 10_000);

    // Cut in the middle of the last chunk, and inside a record header.
    for cut in [full.len() - 10, full.len() - 300] {
        std::fs::write(&path, &full[..cut]).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.samples_per_channel(), 9_000, "cut at {cut}");
        assert_eq!(back.channels[0], cap.channels[0][..9_000]);
        assert_eq!(back.channels[1], cap.channels[1][..9_000]);
        assert_eq!(back.meta.samples_per_channel, 9_000);
        assert_eq!(read_meta(&path).unwrap().samples_per_channel, 9_000);
        let mut r = ChunkReader::open(&path).unwrap();
        while r.next_chunk().unwrap().is_some() {}
        assert!(r.was_truncated());
    }

    // A finished file cut anywhere also loads its complete prefix.
    save_with(&path, &cap, opts).unwrap();
    let full = std::fs::read(&path).unwrap();
    std::fs::write(&path, &full[..full.len() * 2 / 3]).unwrap();
    let back = load(&path).unwrap();
    let n = back.samples_per_channel();
    assert!(n > 0 && n < 10_000 && n % 1000 == 0);
    assert_eq!(back.channels[0], cap.channels[0][..n]);

    // Only the metadata survived.
    std::fs::write(&path, &full[..200]).unwrap();
    let r = load(&path);
    assert!(matches!(r, Err(FileError::NoMeta)) || r.unwrap().samples_per_channel() == 0);
}

#[test]
fn corrupt_middle_chunk_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.ripple");
    let cap = capture(5_000);
    let opts = WriteOptions {
        chunk_samples: 1000,
        ..Default::default()
    };
    save_with(&path, &cap, opts).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(load(&path), Err(FileError::Corrupt { .. })));
}

#[test]
fn rejects_non_ripple_and_future_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.ripple");
    std::fs::write(&path, b"hello world, not a capture").unwrap();
    assert!(matches!(load(&path), Err(FileError::NotRipple)));
    let cap = capture(10);
    save(&path, &cap).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[10] = 99; // min_reader_version
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        load(&path),
        Err(FileError::UnsupportedVersion { found: 1, .. })
    ));
}

#[test]
fn mismatched_capture_rejected() {
    let m = meta(ChannelCount::Two, 1_000_000);
    assert!(Capture::new(m.clone(), vec![vec![1, 2]]).is_err());
    assert!(Capture::new(m.clone(), vec![vec![1, 2], vec![1]]).is_err());
    assert!(Capture::from_interleaved(m, &[1, 2, 3]).is_err());
}

#[test]
fn interleave_roundtrip() {
    let cap = capture(1000);
    let back = Capture::from_interleaved(cap.meta.clone(), &cap.interleaved()).unwrap();
    assert_eq!(back, cap);
}

fn expected_volts(cap: &Capture) -> Vec<Vec<f32>> {
    (0..cap.channels.len()).map(|k| cap.volts(k)).collect()
}

#[test]
fn csv_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.csv");
    let cap = capture(2_000);
    export_csv(&path, &cap).unwrap();
    let mut r = csv::Reader::from_path(&path).unwrap();
    assert_eq!(
        r.headers().unwrap().iter().collect::<Vec<_>>(),
        ["time_s", "ch1_v", "ch2_v"]
    );
    let v = expected_volts(&cap);
    // CH1 calibration: (raw - 130) * 1.02 / 25; CH2 x5 gain, x10 probe.
    assert!((v[0][0] - (f32::from(cap.channels[0][0]) - 130.0) * 1.02 / 25.0).abs() < 1e-5);
    assert!((v[1][0] - (f32::from(cap.channels[1][0]) - 128.0) * 10.0 / 125.0).abs() < 1e-5);
    let mut rows = 0;
    for (i, rec) in r.records().enumerate() {
        let rec = rec.unwrap();
        let t: f64 = rec[0].parse().unwrap();
        assert!((t - (i as f64 - 123.25) * 1e-6).abs() < 1e-12);
        assert_eq!(rec[1].parse::<f32>().unwrap(), v[0][i]);
        assert_eq!(rec[2].parse::<f32>().unwrap(), v[1][i]);
        rows += 1;
    }
    assert_eq!(rows, 2_000);
}

#[test]
fn npy_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.npy");
    let cap = capture(2_000);
    export_npy(&path, &cap).unwrap();
    let npy = npyz::NpyFile::new(std::fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(npy.shape(), &[2_000, 2]);
    assert_eq!(npy.order(), npyz::Order::C);
    let data: Vec<f32> = npy.into_vec().unwrap();
    let v = expected_volts(&cap);
    for i in 0..2_000 {
        assert_eq!(data[2 * i], v[0][i]);
        assert_eq!(data[2 * i + 1], v[1][i]);
    }
}

#[test]
fn wav_export() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.wav");
    let cap = capture(2_000);
    export_wav(&path, &cap).unwrap();
    let mut r = hound::WavReader::open(&path).unwrap();
    let spec = r.spec();
    assert_eq!(spec.channels, 2);
    assert_eq!(spec.sample_rate, 1_000_000);
    assert_eq!(spec.bits_per_sample, 32);
    assert_eq!(spec.sample_format, hound::SampleFormat::Float);
    let data: Vec<f32> = r.samples::<f32>().map(Result::unwrap).collect();
    let v = expected_volts(&cap);
    assert_eq!(data.len(), 4_000);
    for i in 0..2_000 {
        assert_eq!(data[2 * i], v[0][i]);
        assert_eq!(data[2 * i + 1], v[1][i]);
    }
}

/// PLAN.md §12: a 1 M-sample record saves in under 0.5 s.
/// Run with `cargo test --release -p ripple-file -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run in release mode"]
fn save_1m_two_channels_under_half_a_second() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.ripple");
    let cap = capture(1_000_000);
    let t = Instant::now();
    save(&path, &cap).unwrap();
    let secs = t.elapsed().as_secs_f64();
    let size = std::fs::metadata(&path).unwrap().len();
    let t = Instant::now();
    let back = load(&path).unwrap();
    let load_secs = t.elapsed().as_secs_f64();
    println!(
        "save 1M x 2ch: {:.1} ms, {size} bytes ({:.2}:1); load {:.1} ms",
        secs * 1e3,
        2e6 / size as f64,
        load_secs * 1e3
    );
    assert_eq!(back, cap);
    assert!(secs < 0.5, "save took {secs:.3} s");
}

mod prop {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]
        #[test]
        fn any_data_roundtrips(
            two in any::<bool>(),
            data in proptest::collection::vec(any::<u8>(), 0..5000),
            chunk in 1usize..3000,
        ) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("p.ripple");
            let channels = if two { ChannelCount::Two } else { ChannelCount::One };
            let m = meta(channels, 1_000_000);
            let c = channels.count();
            let data = &data[..data.len() / c * c];
            let cap = Capture::from_interleaved(m, data).unwrap();
            save_with(&path, &cap, WriteOptions { chunk_samples: chunk, level: 1 }).unwrap();
            prop_assert_eq!(load(&path).unwrap(), cap);
        }
    }
}

#[test]
fn thumbnails_in_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.ripple");
    let cap = capture(50_000);
    save(&path, &cap).unwrap();
    let m = read_meta(&path).unwrap();
    let t = m.thumbnail.expect("thumbnail");
    assert_eq!(t.len(), 2);
    assert_eq!(t[0], ripple_file::Thumbnail::of(&cap.channels[0]));
    assert_eq!(t[1].min.len(), ripple_file::THUMBNAIL_COLUMNS);

    // A streaming writer that started without one adds it on finish.
    let path = dir.path().join("log.ripple");
    let mut m = cap.meta.clone();
    m.thumbnail = None;
    let mut w = ChunkWriter::create_with(
        &path,
        &m,
        WriteOptions {
            chunk_samples: 3000,
            ..Default::default()
        },
    )
    .unwrap();
    for block in cap.interleaved().chunks(2 * 777) {
        w.append_interleaved(block).unwrap();
    }
    w.finish().unwrap();
    let t = read_meta(&path).unwrap().thumbnail.expect("thumbnail");
    assert_eq!(t[1], ripple_file::Thumbnail::of(&cap.channels[1]));

    // Metadata without one (an older writer) still parses.
    let json = serde_json::to_string(&cap.meta).unwrap();
    assert!(json.contains("\"thumbnail\""));
    let mut old = cap.meta.clone();
    old.thumbnail = None;
    let json = serde_json::to_string(&old).unwrap();
    assert!(!json.contains("thumbnail"));
    let back: CaptureMeta = serde_json::from_str(&json).unwrap();
    assert_eq!(back.thumbnail, None);
}
