//! Protocol constants for the 6022BE running the open-source firmware 2.10.
//! Every value is documented, with its source, in `docs/PROTOCOL.md`.

use ripple_core::hw::{ChannelCount, SampleRate};
use std::time::Duration;

/// A USB vendor/product ID pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UsbId {
    pub vendor: u16,
    pub product: u16,
}

impl std::fmt::Display for UsbId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04x}:{:04x}", self.vendor, self.product)
    }
}

/// The scope as plugged in, before firmware is loaded (PROTOCOL.md §1).
pub const ID_NO_FIRMWARE: UsbId = UsbId {
    vendor: 0x04b4,
    product: 0x6022,
};

/// The scope with the custom firmware running (PROTOCOL.md §1).
pub const ID_FIRMWARE: UsbId = UsbId {
    vendor: 0x04b5,
    product: 0x6022,
};

/// The only firmware version accepted: bcdDevice of the embedded 2.10 build.
pub const FIRMWARE_BCD: u16 = 0x0210;

/// The embedded firmware image (`firmware/dso6022be-firmware.hex`).
pub const FIRMWARE_HEX: &str = include_str!("../../../firmware/dso6022be-firmware.hex");

/// bmRequestType for vendor requests to the device, host to device.
pub const REQUEST_TYPE_OUT: u8 = 0x40;
/// bmRequestType for vendor requests to the device, device to host.
pub const REQUEST_TYPE_IN: u8 = 0xC0;

/// FX2 RAM write (implemented in silicon, works without firmware).
pub const REQ_RAM: u8 = 0xA0;
/// EEPROM read/write; wValue = EEPROM byte address.
pub const REQ_EEPROM: u8 = 0xA2;
pub const REQ_GAIN_CH1: u8 = 0xE0;
pub const REQ_GAIN_CH2: u8 = 0xE1;
pub const REQ_SAMPLE_RATE: u8 = 0xE2;
/// Data 1 = start; anything else (Ripple sends 0) = stop.
pub const REQ_START: u8 = 0xE3;
pub const REQ_CHANNELS: u8 = 0xE4;
pub const REQ_COUPLING: u8 = 0xE5;
pub const REQ_CAL_OUTPUT: u8 = 0xE6;

/// FX2 CPU control/status register: write 1 to hold the 8051 in reset, 0 to run.
pub const CPUCS: u16 = 0xE600;

/// Interface claimed for streaming (alt 0 = bulk).
pub const INTERFACE: u8 = 0;
/// Bulk IN endpoint carrying samples.
pub const EP_SAMPLES: u8 = 0x86;
/// High-speed bulk packet size; transfers are multiples of it.
pub const PACKET: usize = 512;

/// Bytes dropped after every start (PROTOCOL.md §10, docs/decisions/usb.md).
pub const JUNK_BYTES: usize = 8192;

/// Bulk transfers kept in flight while streaming.
pub const TRANSFERS_IN_FLIGHT: usize = 8;
/// Data one transfer should cover at the current byte rate.
pub const TRANSFER_TARGET: Duration = Duration::from_millis(10);
pub const TRANSFER_MIN: usize = PACKET;
pub const TRANSFER_MAX: usize = 256 * 1024;

/// Merged firmware records are sent in control transfers of at most this size.
pub const FIRMWARE_CHUNK: usize = 512;

pub const CONTROL_TIMEOUT: Duration = Duration::from_millis(1000);
/// The firmware writes EEPROM byte by byte over I²C, which is slow.
pub const EEPROM_WRITE_TIMEOUT: Duration = Duration::from_millis(5000);

/// Bulk transfer length for `rate` and `channels`: a multiple of 512 bytes
/// covering about `TRANSFER_TARGET`, clamped to 512 B … 256 KiB.
pub fn transfer_len(rate: SampleRate, channels: ChannelCount) -> usize {
    let bytes_per_sec = rate.bytes_per_sec(channels);
    let target = bytes_per_sec * TRANSFER_TARGET.as_micros() as u64 / 1_000_000;
    let packets = (target as usize).div_ceil(PACKET).max(1);
    (packets * PACKET).clamp(TRANSFER_MIN, TRANSFER_MAX)
}

/// "major.minor" from a BCD bcdDevice, e.g. 0x0210 → "2.10".
pub fn version_string(bcd: u16) -> String {
    format!("{:x}.{:02x}", bcd >> 8, bcd & 0xff)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn rate(hz: u32) -> SampleRate {
        SampleRate::from_hz(hz).unwrap()
    }

    #[test]
    fn version_strings() {
        assert_eq!(version_string(0x0210), "2.10");
        assert_eq!(version_string(0x0209), "2.09");
        assert_eq!(version_string(0x1203), "12.03");
    }

    #[test]
    fn transfer_len_is_packet_multiple_in_range() {
        for ch in [ChannelCount::One, ChannelCount::Two] {
            for r in SampleRate::all() {
                let n = transfer_len(r, ch);
                assert_eq!(n % PACKET, 0, "{r} {ch:?}");
                assert!((TRANSFER_MIN..=TRANSFER_MAX).contains(&n), "{r} {ch:?}");
            }
        }
    }

    #[test]
    fn transfer_len_tracks_rate() {
        // 20 kS/s × 1 ch = 20 kB/s: 10 ms is 200 B, rounded up to one packet.
        assert_eq!(transfer_len(rate(20_000), ChannelCount::One), 512);
        // 1 MS/s × 2 ch = 2 MB/s: 10 ms = 20000 B → 40 packets.
        assert_eq!(transfer_len(rate(1_000_000), ChannelCount::Two), 20_480);
        // 15 MS/s × 2 ch = 30 MB/s: 300 kB, clamped.
        assert_eq!(
            transfer_len(rate(15_000_000), ChannelCount::Two),
            256 * 1024
        );
        // Every transfer covers at most 26 ms (the 512 B floor at 20 kB/s)
        // and at least 5 ms, for every combination the hardware allows.
        for ch in [ChannelCount::One, ChannelCount::Two] {
            for r in SampleRate::all().filter(|r| r.allows(ch)) {
                let secs = transfer_len(r, ch) as f64 / r.bytes_per_sec(ch) as f64;
                assert!(secs <= 0.026, "{r} {ch:?} {secs}");
                assert!(secs >= 0.005, "{r} {ch:?} {secs}");
            }
        }
    }

    #[test]
    fn embedded_firmware_present() {
        assert!(FIRMWARE_HEX.starts_with(':'));
        assert!(FIRMWARE_HEX.trim_end().ends_with(":00000001FF"));
    }
}
