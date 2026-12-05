#![allow(clippy::unwrap_used, clippy::expect_used)]

use ripple_core::{
    Calibration, ChannelCount, Coupling, Device, DeviceConfig, DeviceError, DeviceKind, Gain,
    GainCalibration, SampleRate,
};
use ripple_file::{Capture, CaptureMeta, ChunkWriter, WriteOptions, save_with};
use ripple_sim::{FileReplay, ReplayOptions, SimOptions, Simulator};
use std::time::{Duration, Instant};

const T: Duration = Duration::from_millis(200);

fn config(rate: u32, channels: ChannelCount) -> DeviceConfig {
    DeviceConfig {
        rate: SampleRate::from_hz(rate).unwrap(),
        channels,
        gain: [Gain::X2, Gain::X5],
        ..Default::default()
    }
}

fn calibration() -> Calibration {
    let mut cal = Calibration::default();
    *cal.get_mut(1, Gain::X5) = GainCalibration {
        offset: 126.5,
        offset_fast: 127.0,
        gain: 1.03,
    };
    cal
}

/// A capture recorded from the simulator.
fn recorded(config: DeviceConfig, samples: usize) -> Capture {
    let mut sim = Simulator::with_options(SimOptions {
        paced: false,
        ..Default::default()
    });
    sim.configure(&config).unwrap();
    sim.start().unwrap();
    let mut data = vec![0u8; samples * config.channels.count()];
    let mut got = 0;
    while got < data.len() {
        got += sim.read(&mut data[got..], T).unwrap();
    }
    let meta = CaptureMeta::new(sim.info().clone(), config, calibration());
    Capture::from_interleaved(meta, &data).unwrap()
}

fn unpaced() -> ReplayOptions {
    ReplayOptions {
        paced: false,
        looping: false,
    }
}

/// Read until `EndOfStream`, with an awkward odd buffer size.
fn read_all(dev: &mut impl Device) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; 777];
    loop {
        match dev.read(&mut buf, T) {
            Ok(n) => {
                assert_eq!(n % dev.config().channels.count(), 0);
                out.extend_from_slice(&buf[..n]);
            }
            Err(DeviceError::EndOfStream) => return out,
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn replays_exactly_the_saved_bytes_then_ends() {
    let dir = tempfile::tempdir().unwrap();
    for channels in [ChannelCount::Two, ChannelCount::One] {
        let path = dir.path().join("cap.ripple");
        let cap = recorded(config(1_000_000, channels), 12_345);
        let opts = WriteOptions {
            chunk_samples: 1000,
            ..Default::default()
        };
        save_with(&path, &cap, opts).unwrap();
        let mut replay = FileReplay::open(&path, unpaced()).unwrap();
        assert_eq!(replay.len(), 12_345);
        replay.start().unwrap();
        assert_eq!(read_all(&mut replay), cap.interleaved());
        assert!(matches!(
            replay.read(&mut [0u8; 64], T),
            Err(DeviceError::EndOfStream)
        ));
    }
}

#[test]
fn info_config_and_calibration_come_from_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("my capture.ripple");
    let cap = recorded(config(1_000_000, ChannelCount::Two), 100);
    save_with(&path, &cap, WriteOptions::default()).unwrap();
    let mut replay = FileReplay::open(&path, unpaced()).unwrap();
    assert_eq!(replay.info().kind, DeviceKind::File);
    assert_eq!(replay.info().name, "my capture.ripple");
    assert_eq!(replay.config(), cap.meta.config);
    assert_eq!(replay.read_calibration().unwrap(), Some(calibration()));
    assert!(replay.write_calibration(&Calibration::default()).is_err());
}

#[test]
fn configure_keeps_recorded_settings() {
    let cap = recorded(config(1_000_000, ChannelCount::Two), 100);
    let mut replay = FileReplay::from_capture(cap.clone(), "mem", unpaced());
    let rec = cap.meta.config;
    replay.configure(&rec).unwrap();

    let mut harmless = rec;
    harmless.coupling = [Coupling::Ac; 2];
    harmless.cal_output = ripple_core::CalOutput::nearest(5000).unwrap();
    replay.configure(&harmless).unwrap();
    assert_eq!(replay.config(), harmless);

    for bad in [
        DeviceConfig {
            rate: SampleRate::from_hz(2_000_000).unwrap(),
            ..rec
        },
        DeviceConfig {
            channels: ChannelCount::One,
            ..rec
        },
        DeviceConfig {
            gain: [Gain::X1, Gain::X5],
            ..rec
        },
    ] {
        assert!(matches!(
            replay.configure(&bad),
            Err(DeviceError::Unsupported(_))
        ));
    }
    assert_eq!(replay.config(), harmless, "rejected configs change nothing");
}

#[test]
fn looping_and_seek() {
    let cap = recorded(config(1_000_000, ChannelCount::Two), 1000);
    let inter = cap.interleaved();
    let mut replay = FileReplay::from_capture(
        cap,
        "mem",
        ReplayOptions {
            paced: false,
            looping: true,
        },
    );
    replay.start().unwrap();
    let mut out = vec![0u8; 5000];
    let mut got = 0;
    while got < out.len() {
        got += replay.read(&mut out[got..], T).unwrap();
    }
    assert_eq!(&out[..2000], &inter[..]);
    assert_eq!(&out[2000..4000], &inter[..]);
    assert_eq!(&out[4000..], &inter[..1000]);

    replay.seek(900).unwrap();
    assert_eq!(replay.position(), 900);
    let mut buf = [0u8; 10];
    assert_eq!(replay.read(&mut buf, T).unwrap(), 10);
    assert_eq!(&buf, &inter[1800..1810]);
}

#[test]
fn seek_across_file_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.ripple");
    let cap = recorded(config(1_000_000, ChannelCount::One), 5000);
    let opts = WriteOptions {
        chunk_samples: 1000,
        ..Default::default()
    };
    save_with(&path, &cap, opts).unwrap();
    let mut replay = FileReplay::open(&path, unpaced()).unwrap();
    replay.seek(3500).unwrap();
    replay.start().unwrap();
    assert_eq!(read_all(&mut replay), cap.channels[0][3500..]);
}

#[test]
fn empty_capture_ends_even_when_looping() {
    let cap = Capture::new(
        CaptureMeta::new(
            Simulator::new().info().clone(),
            config(1_000_000, ChannelCount::Two),
            Calibration::default(),
        ),
        vec![vec![], vec![]],
    )
    .unwrap();
    let mut replay = FileReplay::from_capture(
        cap,
        "empty",
        ReplayOptions {
            paced: false,
            looping: true,
        },
    );
    replay.start().unwrap();
    assert!(matches!(
        replay.read(&mut [0u8; 64], T),
        Err(DeviceError::EndOfStream)
    ));
}

#[test]
fn replays_crashed_logger_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log.ripple");
    let cap = recorded(config(1_000_000, ChannelCount::Two), 3000);
    let opts = WriteOptions {
        chunk_samples: 1000,
        ..Default::default()
    };
    let mut w = ChunkWriter::create_with(&path, &cap.meta, opts).unwrap();
    w.append_interleaved(&cap.interleaved()).unwrap();
    drop(w); // never finished
    let mut replay = FileReplay::open(&path, unpaced()).unwrap();
    assert_eq!(replay.len(), 3000);
    replay.start().unwrap();
    assert_eq!(read_all(&mut replay), cap.interleaved());
}

#[test]
fn paced_replay_takes_recorded_time() {
    // 20 000 samples at 100 kS/s = 0.2 s.
    let cap = recorded(config(100_000, ChannelCount::One), 20_000);
    let mut replay = FileReplay::from_capture(cap.clone(), "mem", ReplayOptions::default());
    replay.start().unwrap();
    let t = Instant::now();
    let data = read_all(&mut replay);
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(data, cap.channels[0]);
    assert!((0.18..0.3).contains(&secs), "{secs} s");
}
