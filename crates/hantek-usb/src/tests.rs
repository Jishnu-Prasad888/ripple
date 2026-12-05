//! Driver tests against the fake bus. Expected requests are written out from
//! the tables in docs/PROTOCOL.md, not derived from the driver's constants.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::fake::{Bulk, FakeConnector, Op, Scope, Shared, out};
use crate::firmware;
use crate::protocol::{FIRMWARE_CHUNK, FIRMWARE_HEX, ID_FIRMWARE, ID_NO_FIRMWARE, transfer_len};
use crate::{Hantek6022, OpenOptions, UsbError};
use ripple_core::hw::{CalOutput, ChannelCount, Coupling, Gain, SampleRate};
use ripple_core::{Calibration, Device, DeviceConfig, DeviceError, GainCalibration};
use std::time::Duration;

const T: Duration = Duration::from_millis(50);

fn fast() -> OpenOptions {
    OpenOptions {
        reenumerate_timeout: Duration::from_millis(100),
        poll_interval: Duration::from_millis(1),
    }
}

fn shared_with(f: impl FnOnce(&mut Scope)) -> Shared {
    let s = Shared::default();
    f(&mut s.lock());
    s
}

fn open(s: &Shared) -> Result<Hantek6022<FakeConnector>, DeviceError> {
    Hantek6022::open_with(FakeConnector(s.clone()), fast())
}

/// The default configuration as PROTOCOL.md §10 says it goes on the wire:
/// gain 1/1, rate ID 1 (1 MS/s), 2 channels, both DC (0x11), cal code 1 (1 kHz).
fn default_config_ops() -> Vec<Op> {
    vec![
        out(0xE0, 0, &[1]),
        out(0xE1, 0, &[1]),
        out(0xE2, 0, &[1]),
        out(0xE4, 0, &[2]),
        out(0xE5, 0, &[0x11]),
        out(0xE6, 0, &[1]),
    ]
}

fn rate(hz: u32) -> SampleRate {
    SampleRate::from_hz(hz).unwrap()
}

/// Bytes 0, 1, 2, … as seen on the wire across transfers.
fn counter(start: usize, len: usize) -> Vec<u8> {
    (start..start + len).map(|i| (i % 251) as u8).collect()
}

// ---------------------------------------------------------------- open

#[test]
fn open_with_firmware_running_skips_upload() {
    let s = Shared::default();
    let dev = open(&s).unwrap();
    let mut want = vec![Op::Open {
        id: ID_FIRMWARE,
        claim: true,
    }];
    want.extend(default_config_ops());
    assert_eq!(s.take_log(), want);
    assert!(!dev.firmware_uploaded());
    let info = dev.info();
    assert_eq!(info.name, "Hantek 6022BE");
    assert_eq!(info.firmware.as_deref(), Some("2.10"));
    assert_eq!(info.serial.as_deref(), Some("0123456789AB"));
    assert_eq!(dev.descriptor().id, ID_FIRMWARE);
    assert_eq!(dev.config(), DeviceConfig::default());
}

#[test]
fn open_uploads_firmware_then_reopens() {
    let s = shared_with(|s| s.present = Some(ID_NO_FIRMWARE));
    let dev = open(&s).unwrap();
    assert!(dev.firmware_uploaded());
    let log = s.take_log();

    // Unconfigured device opened without claiming.
    assert_eq!(
        log[0],
        Op::Open {
            id: ID_NO_FIRMWARE,
            claim: false
        }
    );
    // CPUCS (0xE600) = 1 holds the 8051 in reset.
    assert_eq!(log[1], out(0xA0, 0xE600, &[1]));
    // Then RAM writes: request 0xA0, type 0x40, wValue = address, wIndex 0.
    let run = log
        .iter()
        .position(|op| *op == out(0xA0, 0xE600, &[0]))
        .expect("CPU run write");
    let mut image = vec![None; 0x4000];
    for op in &log[2..run] {
        let Op::Out {
            request_type,
            request,
            value,
            index,
            data,
        } = op
        else {
            panic!("unexpected {op:?}");
        };
        assert_eq!((*request_type, *request, *index), (0x40, 0xA0, 0));
        assert!(!data.is_empty() && data.len() <= 512);
        for (i, &b) in data.iter().enumerate() {
            let a = usize::from(*value) + i;
            assert!(image[a].is_none(), "0x{a:04X} written twice");
            image[a] = Some(b);
        }
    }
    // Every byte of the HEX file landed at its address.
    let mut count = 0;
    for line in FIRMWARE_HEX.lines() {
        let raw: Vec<u8> = (1..line.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
            .collect();
        if raw[3] != 0 {
            continue;
        }
        let addr = usize::from(raw[1]) << 8 | usize::from(raw[2]);
        for (i, &b) in raw[4..4 + raw[0] as usize].iter().enumerate() {
            assert_eq!(image[addr + i], Some(b), "byte at 0x{:04X}", addr + i);
            count += 1;
        }
    }
    assert_eq!(image.iter().flatten().count(), count);
    // Chunks are exactly the parser's output, in order.
    let chunks = firmware::parse(FIRMWARE_HEX, FIRMWARE_CHUNK).unwrap();
    assert_eq!(run - 2, chunks.len());

    // After re-enumeration: open the firmware ID, claim, configure.
    let mut rest = vec![Op::Open {
        id: ID_FIRMWARE,
        claim: true,
    }];
    rest.extend(default_config_ops());
    assert_eq!(log[run + 1..], rest[..]);
}

#[test]
fn open_retries_permission_right_after_reenumeration() {
    // udev applies the access rule a moment after the device node appears.
    let s = shared_with(|s| {
        s.present = Some(ID_NO_FIRMWARE);
        s.open_errors.extend(std::iter::repeat_n(
            (ID_FIRMWARE, UsbError::Permission("EACCES".into())),
            3,
        ));
    });
    let dev = open(&s).unwrap();
    assert!(dev.firmware_uploaded());
    let fw_opens = s
        .take_log()
        .iter()
        .filter(|op| matches!(op, Op::Open { id, .. } if *id == ID_FIRMWARE))
        .count();
    assert_eq!(fw_opens, 4);
}

#[test]
fn open_gives_up_on_permission_after_timeout() {
    let s = shared_with(|s| {
        s.present = Some(ID_NO_FIRMWARE);
        s.open_errors.extend(std::iter::repeat_n(
            (ID_FIRMWARE, UsbError::Permission("EACCES".into())),
            1000,
        ));
    });
    assert!(matches!(open(&s), Err(DeviceError::Permission(_))));
}

#[test]
fn open_reports_permission_error() {
    let s = shared_with(|s| {
        s.open_errors.push_back((
            ID_FIRMWARE,
            UsbError::Permission("Permission denied (os error 13)".into()),
        ))
    });
    match open(&s) {
        Err(DeviceError::Permission(m)) => assert!(m.contains("denied")),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("opened"),
    }
}

#[test]
fn open_reports_busy_as_usb_error() {
    let s = shared_with(|s| {
        s.open_errors
            .push_back((ID_FIRMWARE, UsbError::Busy("busy".into())))
    });
    assert!(matches!(open(&s), Err(DeviceError::Usb(m)) if m.contains("another program")));
}

#[test]
fn open_with_nothing_plugged_in_is_not_found() {
    let s = shared_with(|s| s.present = None);
    assert!(matches!(open(&s), Err(DeviceError::NotFound)));
}

#[test]
fn open_refuses_unknown_firmware_version() {
    let s = shared_with(|s| s.bcd = 0x0209);
    match open(&s) {
        Err(DeviceError::Firmware(m)) => {
            assert!(m.contains("2.09"), "{m}");
            assert!(m.contains("2.10"), "{m}");
            assert!(m.contains("replug"), "{m}");
        }
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("opened"),
    }
    // Nothing was sent to a device running foreign firmware.
    assert!(!s.take_log().iter().any(|op| matches!(op, Op::Out { .. })));
}

#[test]
fn open_times_out_if_device_never_reenumerates() {
    let s = shared_with(|s| {
        s.present = Some(ID_NO_FIRMWARE);
        s.reenumerate = false;
    });
    match open(&s) {
        Err(DeviceError::Firmware(m)) => assert!(m.contains("did not re-appear"), "{m}"),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("opened"),
    }
}

#[test]
fn upload_tolerates_error_on_cpu_run_write() {
    // The device may already be leaving the bus when the CPU starts.
    for e in [
        UsbError::Disconnected,
        UsbError::Other("I/O error".into()),
        UsbError::Timeout,
    ] {
        let s = shared_with(|s| {
            s.present = Some(ID_NO_FIRMWARE);
            s.run_write_error = Some(e);
        });
        let dev = open(&s).unwrap();
        assert!(dev.firmware_uploaded());
    }
}

#[test]
fn upload_fails_cleanly_if_ram_writes_fail() {
    use crate::transport::Connector;
    let chunks = firmware::parse(FIRMWARE_HEX, FIRMWARE_CHUNK).unwrap();
    for (e, disconnected) in [(UsbError::Disconnected, true), (UsbError::Stall, false)] {
        let s = shared_with(|s| {
            s.present = Some(ID_NO_FIRMWARE);
            s.fail_out = Some((0xA0, e));
        });
        let mut boot = FakeConnector(s.clone())
            .open(ID_NO_FIRMWARE, false)
            .unwrap();
        match firmware::upload(&mut boot, &chunks) {
            Err(DeviceError::Disconnected) => assert!(disconnected),
            Err(DeviceError::Firmware(m)) => {
                assert!(!disconnected);
                assert!(m.contains("CPU reset"), "{m}");
            }
            r => panic!("{r:?}"),
        }
        // Stopped at the first failure.
        assert_eq!(s.take_log().len(), 2);
    }
}

// ---------------------------------------------------------------- configure

#[test]
fn configure_sends_every_request_in_order() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    s.take_log();
    let cfg = DeviceConfig {
        rate: rate(640_000),
        channels: ChannelCount::One,
        gain: [Gain::X2, Gain::X10],
        coupling: [Coupling::Ac, Coupling::Dc],
        cal_output: CalOutput::nearest(1500).unwrap(),
    };
    dev.configure(&cfg).unwrap();
    assert_eq!(
        s.take_log(),
        vec![
            out(0xE0, 0, &[2]),
            out(0xE1, 0, &[10]),
            out(0xE2, 0, &[164]),
            out(0xE4, 0, &[1]),
            out(0xE5, 0, &[0x10]),
            out(0xE6, 0, &[215]),
        ]
    );
    assert_eq!(dev.config(), cfg);
}

#[test]
fn configure_byte_values_for_all_gains_and_rates() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    for (gain, byte) in [(Gain::X1, 1), (Gain::X2, 2), (Gain::X5, 5), (Gain::X10, 10)] {
        s.take_log();
        let cfg = DeviceConfig {
            gain: [gain, Gain::X1],
            ..Default::default()
        };
        dev.configure(&cfg).unwrap();
        assert_eq!(s.take_log()[0], out(0xE0, 0, &[byte]));
    }
    // Rate IDs from PROTOCOL.md §4.
    for (hz, id) in [
        (20_000, 102),
        (32_000, 103),
        (50_000, 105),
        (100_000, 110),
        (128_000, 113),
        (500_000, 150),
        (1_000_000, 1),
        (8_000_000, 8),
        (15_000_000, 15),
    ] {
        s.take_log();
        let cfg = DeviceConfig {
            rate: rate(hz),
            ..Default::default()
        };
        dev.configure(&cfg).unwrap();
        assert_eq!(s.take_log()[2], out(0xE2, 0, &[id]), "{hz}");
    }
    for (hz, id) in [(24_000_000, 24), (30_000_000, 30), (48_000_000, 48)] {
        s.take_log();
        let cfg = DeviceConfig {
            rate: rate(hz),
            channels: ChannelCount::One,
            ..Default::default()
        };
        dev.configure(&cfg).unwrap();
        assert_eq!(s.take_log()[2], out(0xE2, 0, &[id]), "{hz}");
    }
}

#[test]
fn configure_rejects_too_fast_for_two_channels() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    s.take_log();
    let cfg = DeviceConfig {
        rate: rate(30_000_000),
        channels: ChannelCount::Two,
        ..Default::default()
    };
    assert!(matches!(
        dev.configure(&cfg),
        Err(DeviceError::Unsupported(_))
    ));
    assert!(s.take_log().is_empty());
    assert_eq!(dev.config(), DeviceConfig::default());
}

#[test]
fn configure_maps_stall_to_usb_error_and_keeps_old_config() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    s.lock().fail_out = Some((0xE2, UsbError::Stall));
    let cfg = DeviceConfig {
        rate: rate(2_000_000),
        ..Default::default()
    };
    assert!(matches!(dev.configure(&cfg), Err(DeviceError::Usb(_))));
    assert_eq!(dev.config(), DeviceConfig::default());
}

#[test]
fn configure_while_streaming_stops_transfers_first() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.take_log();
    dev.configure(&DeviceConfig::default()).unwrap();
    let log = s.take_log();
    assert_eq!(log[0], Op::BulkStop);
    assert_eq!(log[1..], default_config_ops()[..]);
    assert!(!dev.is_streaming());
    assert!(matches!(
        dev.read(&mut [0; 64], T),
        Err(DeviceError::NotStreaming)
    ));
}

// ---------------------------------------------------------------- streaming

#[test]
fn start_submits_transfers_then_starts_and_stop_reverses() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    let cfg = DeviceConfig {
        rate: rate(10_000_000),
        ..Default::default()
    };
    dev.configure(&cfg).unwrap();
    s.take_log();
    dev.start().unwrap();
    let len = transfer_len(cfg.rate, cfg.channels);
    assert_eq!(len, 200_192); // 20 MB/s × 10 ms = 200 000 B → 391 packets
    assert_eq!(dev.preferred_read_size(), len);
    assert_eq!(
        s.take_log(),
        vec![
            Op::BulkStart {
                transfer_len: len,
                transfers: 8
            },
            out(0xE3, 0, &[1]),
        ]
    );
    dev.stop().unwrap();
    assert_eq!(s.take_log(), vec![out(0xE3, 0, &[0]), Op::BulkStop]);
    // Stop when already stopped still tells the device.
    dev.stop().unwrap();
    assert_eq!(s.take_log(), vec![out(0xE3, 0, &[0])]);
}

#[test]
fn transfer_count_and_size_follow_rate() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    for (hz, ch, len) in [
        (20_000, ChannelCount::One, 512),
        (20_000, ChannelCount::Two, 512),
        (1_000_000, ChannelCount::Two, 20_480),
        (15_000_000, ChannelCount::Two, 262_144),
        (30_000_000, ChannelCount::One, 262_144),
    ] {
        dev.configure(&DeviceConfig {
            rate: rate(hz),
            channels: ch,
            ..Default::default()
        })
        .unwrap();
        s.take_log();
        dev.start().unwrap();
        assert_eq!(
            s.take_log()[0],
            Op::BulkStart {
                transfer_len: len,
                transfers: 8
            },
            "{hz} {ch:?}"
        );
        dev.stop().unwrap();
    }
}

#[test]
fn junk_after_start_is_discarded() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    // 20 480-byte transfers at 1 MS/s × 2: junk spans the first transfer
    // partly (8192 of 6000 + 6000 bytes).
    s.push_bulk(Bulk::Data(counter(0, 6000)));
    s.push_bulk(Bulk::Data(counter(6000, 6000)));
    let mut buf = vec![0u8; 65536];
    let n = dev.read(&mut buf, T).unwrap();
    assert_eq!(n, 12000 - 8192);
    assert_eq!(&buf[..n], &counter(8192, n)[..]);
}

#[test]
fn junk_is_discarded_again_after_restart() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 10_000)));
    let mut buf = vec![0u8; 65536];
    assert_eq!(dev.read(&mut buf, T).unwrap(), 10_000 - 8192);
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 9000)));
    let n = dev.read(&mut buf, T).unwrap();
    assert_eq!(n, 808);
    assert_eq!(&buf[..n], &counter(8192, 808)[..]);
}

#[test]
fn read_returns_whole_samples_and_carries_the_rest() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 8192)));
    s.push_bulk(Bulk::Data(counter(8192, 7)));
    s.push_bulk(Bulk::Data(counter(8199, 3)));
    let mut buf = vec![0u8; 1024];
    // First transfer was all junk; second gives 7 bytes = 3 samples + 1.
    assert_eq!(dev.read(&mut buf, T).unwrap(), 6);
    assert_eq!(&buf[..6], &counter(8192, 6)[..]);
    // The odd byte pairs up with the next transfer.
    assert_eq!(dev.read(&mut buf, T).unwrap(), 4);
    assert_eq!(&buf[..4], &counter(8198, 4)[..]);
    // Nothing more: timeout.
    assert_eq!(dev.read(&mut buf, T).unwrap(), 0);
}

#[test]
fn read_into_small_buffer_drains_carry_without_waiting() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 8192 + 10)));
    let mut small = [0u8; 5];
    let mut got = Vec::new();
    for want in [4, 4, 2] {
        let n = dev.read(&mut small, T).unwrap();
        assert_eq!(n, want);
        got.extend_from_slice(&small[..n]);
    }
    assert_eq!(got, counter(8192, 10));
    assert!(s.lock().bulk.is_empty());
    assert!(matches!(
        dev.read(&mut [0u8; 1], T),
        Err(DeviceError::Unsupported(_))
    ));
}

#[test]
fn one_channel_reads_any_byte_count() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.configure(&DeviceConfig {
        channels: ChannelCount::One,
        ..Default::default()
    })
    .unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 8192 + 7)));
    let mut buf = [0u8; 100];
    assert_eq!(dev.read(&mut buf, T).unwrap(), 7);
}

#[test]
fn long_stream_is_gap_free() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    let len = dev.preferred_read_size();
    let mut pos = 0;
    for i in 0..50 {
        // Vary sizes, including odd ones, as short transfers would.
        let n = len - (i * 37) % 1001;
        s.push_bulk(Bulk::Data(counter(pos, n)));
        pos += n;
    }
    let mut buf = vec![0u8; 3000];
    let mut expect = 8192;
    loop {
        let n = dev.read(&mut buf, T).unwrap();
        if n == 0 {
            break;
        }
        assert_eq!(n % 2, 0);
        assert_eq!(&buf[..n], &counter(expect, n)[..]);
        expect += n;
    }
    assert_eq!(expect, pos - (pos - 8192) % 2);
}

#[test]
fn read_times_out_with_zero() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Timeout);
    assert_eq!(dev.read(&mut [0u8; 64], T).unwrap(), 0);
}

#[test]
fn read_before_start_is_not_streaming() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    assert!(matches!(
        dev.read(&mut [0u8; 64], T),
        Err(DeviceError::NotStreaming)
    ));
}

#[test]
fn failed_transfer_reports_overrun_after_earlier_data() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    let len = dev.preferred_read_size();
    s.push_bulk(Bulk::Data(counter(0, 8192 + 100)));
    s.push_bulk(Bulk::Fail);
    s.push_bulk(Bulk::Data(counter(0, 50)));
    let mut buf = vec![0u8; 65536];
    assert_eq!(dev.read(&mut buf, T).unwrap(), 100);
    match dev.read(&mut buf, T) {
        Err(DeviceError::Overrun { bytes }) => assert_eq!(bytes, len as u64),
        r => panic!("{r:?}"),
    }
    // The stream continues.
    assert_eq!(dev.read(&mut buf, T).unwrap(), 50);
    assert!(dev.is_streaming());
}

#[test]
fn carried_data_comes_before_overrun() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 8192 + 9)));
    s.push_bulk(Bulk::Fail);
    let mut buf = [0u8; 4];
    assert_eq!(dev.read(&mut buf, T).unwrap(), 4);
    assert_eq!(dev.read(&mut buf, T).unwrap(), 4);
    // One dangling byte remains; the failure is reported next.
    assert!(matches!(
        dev.read(&mut buf, T),
        Err(DeviceError::Overrun { .. })
    ));
}

#[test]
fn failure_during_junk_is_not_an_overrun() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Fail);
    s.push_bulk(Bulk::Data(counter(0, 100)));
    // 20 480 bytes lost covers all 8192 junk bytes; the next data is good.
    assert_eq!(dev.read(&mut [0u8; 256], T).unwrap(), 100);
}

#[test]
fn persistent_failures_end_the_stream() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 8192)));
    for _ in 0..30 {
        s.push_bulk(Bulk::Fail);
    }
    let mut buf = [0u8; 64];
    let mut overruns = 0;
    let err = loop {
        match dev.read(&mut buf, T) {
            Err(DeviceError::Overrun { .. }) => overruns += 1,
            Err(e) => break e,
            Ok(n) => assert_eq!(n, 0),
        }
    };
    assert!(matches!(err, DeviceError::Usb(_)), "{err:?}");
    assert!(overruns >= 1);
    assert!(!dev.is_streaming());
}

#[test]
fn unplug_while_streaming_is_disconnected_never_panics() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Data(counter(0, 9000)));
    s.push_bulk(Bulk::Disconnect);
    let mut buf = vec![0u8; 65536];
    assert_eq!(dev.read(&mut buf, T).unwrap(), 808);
    assert!(matches!(
        dev.read(&mut buf, T),
        Err(DeviceError::Disconnected)
    ));
    assert!(s.take_log().contains(&Op::BulkStop));
    // Everything afterwards reports Disconnected; stop is harmless.
    assert!(matches!(
        dev.read(&mut buf, T),
        Err(DeviceError::Disconnected)
    ));
    assert!(matches!(dev.start(), Err(DeviceError::Disconnected)));
    assert!(matches!(
        dev.configure(&DeviceConfig::default()),
        Err(DeviceError::Disconnected)
    ));
    assert!(matches!(
        dev.read_calibration(),
        Err(DeviceError::Disconnected)
    ));
    dev.stop().unwrap();
}

#[test]
fn unplug_while_idle_is_detected_by_control_request() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    s.lock().present = None;
    assert!(matches!(
        dev.configure(&DeviceConfig::default()),
        Err(DeviceError::Disconnected)
    ));
    assert!(matches!(dev.start(), Err(DeviceError::Disconnected)));
}

#[test]
fn reconnect_reuploads_firmware_and_reapplies_config() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    let cfg = DeviceConfig {
        rate: rate(4_000_000),
        gain: [Gain::X5, Gain::X2],
        ..Default::default()
    };
    dev.configure(&cfg).unwrap();
    dev.start().unwrap();
    s.push_bulk(Bulk::Disconnect);
    assert!(matches!(
        dev.read(&mut [0u8; 64], T),
        Err(DeviceError::Disconnected)
    ));
    // Replugged: RAM firmware is gone, so it is back as 04b4:6022.
    s.lock().present = Some(ID_NO_FIRMWARE);
    s.take_log();
    dev.reconnect(Duration::from_secs(1)).unwrap();
    assert!(dev.firmware_uploaded());
    let log = s.take_log();
    assert_eq!(
        log[0],
        Op::Open {
            id: ID_NO_FIRMWARE,
            claim: false
        }
    );
    assert_eq!(log[1], out(0xA0, 0xE600, &[1]));
    let tail = &log[log.len() - 7..];
    assert_eq!(
        tail,
        &[
            Op::Open {
                id: ID_FIRMWARE,
                claim: true
            },
            out(0xE0, 0, &[5]),
            out(0xE1, 0, &[2]),
            out(0xE2, 0, &[4]),
            out(0xE4, 0, &[2]),
            out(0xE5, 0, &[0x11]),
            out(0xE6, 0, &[1]),
        ]
    );
    assert_eq!(dev.config(), cfg);
    // Streaming is left stopped.
    assert!(matches!(
        dev.read(&mut [0u8; 64], T),
        Err(DeviceError::NotStreaming)
    ));
    dev.start().unwrap();
}

#[test]
fn reconnect_waits_for_the_device() {
    let s = shared_with(|_| {});
    let mut dev = open(&s).unwrap();
    s.lock().present = None;
    let s2 = s.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        s2.lock().present = Some(ID_FIRMWARE);
    });
    dev.reconnect(Duration::from_secs(2)).unwrap();
    t.join().unwrap();
    assert!(!dev.firmware_uploaded());
}

#[test]
fn reconnect_times_out_not_found() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    s.lock().present = None;
    assert!(matches!(
        dev.reconnect(Duration::from_millis(30)),
        Err(DeviceError::NotFound)
    ));
}

#[test]
fn reconnect_refuses_foreign_firmware() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    s.lock().bcd = 0x0300;
    assert!(matches!(
        dev.reconnect(Duration::from_millis(30)),
        Err(DeviceError::Firmware(_))
    ));
}

// ---------------------------------------------------------------- EEPROM

fn sample_calibration() -> Calibration {
    let mut cal = Calibration::default();
    *cal.get_mut(0, Gain::X10) = GainCalibration {
        offset: 131.25,
        offset_fast: 125.5,
        gain: 1.04,
    };
    *cal.get_mut(1, Gain::X1) = GainCalibration {
        offset: 126.0,
        offset_fast: 127.0,
        gain: 0.98,
    };
    cal
}

#[test]
fn read_calibration_reads_80_bytes_at_8() {
    let s = Shared::default();
    let bytes = sample_calibration().to_eeprom();
    s.lock().eeprom[8..88].copy_from_slice(&bytes);
    let mut dev = open(&s).unwrap();
    s.take_log();
    let cal = dev.read_calibration().unwrap().unwrap();
    assert_eq!(cal, Calibration::from_eeprom(&bytes));
    assert_eq!(
        s.take_log(),
        vec![Op::In {
            request_type: 0xC0,
            request: 0xA2,
            value: 8,
            index: 0,
            length: 80
        }]
    );
}

#[test]
fn blank_eeprom_has_no_calibration() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    assert_eq!(dev.read_calibration().unwrap(), None);
}

#[test]
fn write_calibration_writes_at_8_verifies_and_keeps_boot_record() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    let boot = s.lock().eeprom[..8].to_vec();
    s.take_log();
    let cal = sample_calibration();
    dev.write_calibration(&cal).unwrap();
    let bytes = cal.to_eeprom().to_vec();
    assert_eq!(
        s.take_log(),
        vec![
            Op::Out {
                request_type: 0x40,
                request: 0xA2,
                value: 8,
                index: 0,
                data: bytes.clone()
            },
            Op::In {
                request_type: 0xC0,
                request: 0xA2,
                value: 8,
                index: 0,
                length: 80
            },
        ]
    );
    let e = s.lock().eeprom;
    assert_eq!(&e[..8], &boot[..]);
    assert_eq!(&e[8..88], &bytes[..]);
    assert!(e[88..].iter().all(|&b| b == 0xFF));
    // Round trip through the device.
    let back = dev.read_calibration().unwrap().unwrap();
    assert_eq!(back, Calibration::from_eeprom(&bytes));
}

#[test]
fn eeprom_read_while_streaming_stops_the_stream() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.take_log();
    let mut raw = [0u8; 8];
    dev.read_eeprom(0, &mut raw).unwrap();
    assert_eq!(raw, [0xC0, 0xB4, 0x04, 0x22, 0x60, 0, 0, 0]);
    assert_eq!(s.take_log()[0], Op::BulkStop);
    assert!(!dev.is_streaming());
    assert!(matches!(
        dev.read_eeprom(250, &mut [0u8; 8]),
        Err(DeviceError::Unsupported(_))
    ));
}

#[test]
fn drop_stops_the_device() {
    let s = Shared::default();
    let mut dev = open(&s).unwrap();
    dev.start().unwrap();
    s.take_log();
    drop(dev);
    assert_eq!(s.take_log(), vec![out(0xE3, 0, &[0]), Op::BulkStop]);
}
