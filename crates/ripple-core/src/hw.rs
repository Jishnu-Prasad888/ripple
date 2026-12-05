//! The 6022BE hardware model. Every value here is verified against the
//! firmware source; see `docs/PROTOCOL.md`.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Raw ADC code for 0 V before calibration.
pub const RAW_ZERO: u8 = 0x80;

/// Firmware sample-rate table: (rate ID for request 0xE2, samples/s per channel).
const RATES: [(u8, u32); 25] = [
    (102, 20_000),
    (103, 32_000),
    (104, 40_000),
    (105, 50_000),
    (106, 64_000),
    (110, 100_000),
    (113, 128_000),
    (120, 200_000),
    (140, 400_000),
    (150, 500_000),
    (164, 640_000),
    (1, 1_000_000),
    (2, 2_000_000),
    (3, 3_000_000),
    (4, 4_000_000),
    (5, 5_000_000),
    (6, 6_000_000),
    (8, 8_000_000),
    (10, 10_000_000),
    (12, 12_000_000),
    (15, 15_000_000),
    (16, 16_000_000),
    (24, 24_000_000),
    (30, 30_000_000),
    (48, 48_000_000),
];

/// Highest per-channel rate that streams reliably with both channels on.
pub const MAX_TWO_CHANNEL_HZ: u32 = 15_000_000;

/// A sample rate the firmware supports, per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct SampleRate(u32);

impl SampleRate {
    /// Every rate in ascending order, including the experimental 48 MS/s.
    pub fn all() -> impl Iterator<Item = SampleRate> {
        RATES.iter().map(|&(_, hz)| SampleRate(hz))
    }

    /// Rates usable in normal operation for `channels` (48 MS/s excluded).
    pub fn supported(channels: ChannelCount) -> impl Iterator<Item = SampleRate> {
        Self::all().filter(move |r| !r.is_experimental() && r.allows(channels))
    }

    /// The exact rate for `hz`, if the firmware supports it.
    pub fn from_hz(hz: u32) -> Option<SampleRate> {
        RATES
            .iter()
            .find(|&&(_, h)| h == hz)
            .map(|&(_, h)| SampleRate(h))
    }

    /// The fastest supported rate not above `hz` for `channels`, or the
    /// slowest rate if `hz` is below every rate.
    pub fn at_most(hz: f64, channels: ChannelCount) -> SampleRate {
        let mut best = SampleRate(RATES[0].1);
        for r in Self::supported(channels) {
            if f64::from(r.0) <= hz {
                best = r;
            }
        }
        best
    }

    pub fn hz(self) -> u32 {
        self.0
    }

    /// Seconds between samples.
    pub fn dt(self) -> f64 {
        1.0 / f64::from(self.0)
    }

    /// Rate ID sent with request 0xE2.
    pub fn firmware_id(self) -> u8 {
        RATES
            .iter()
            .find(|&&(_, h)| h == self.0)
            .map_or(1, |&(id, _)| id)
    }

    pub fn allows(self, channels: ChannelCount) -> bool {
        channels == ChannelCount::One || self.0 <= MAX_TWO_CHANNEL_HZ
    }

    /// 48 MS/s overruns USB even with one channel.
    pub fn is_experimental(self) -> bool {
        self.0 > 30_000_000
    }

    /// Bytes per second on the bus for `channels`.
    pub fn bytes_per_sec(self, channels: ChannelCount) -> u64 {
        u64::from(self.0) * channels.count() as u64
    }
}

impl TryFrom<u32> for SampleRate {
    type Error = String;
    fn try_from(hz: u32) -> Result<Self, Self::Error> {
        SampleRate::from_hz(hz).ok_or_else(|| format!("unsupported sample rate {hz} S/s"))
    }
}

impl From<SampleRate> for u32 {
    fn from(r: SampleRate) -> u32 {
        r.0
    }
}

impl fmt::Display for SampleRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}S/s", crate::units::si(f64::from(self.0), 3))
    }
}

/// The four real hardware gains. Every other V/div is digital zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Gain {
    X1,
    X2,
    X5,
    X10,
}

impl Gain {
    pub const ALL: [Gain; 4] = [Gain::X1, Gain::X2, Gain::X5, Gain::X10];

    /// Value sent with requests 0xE0 / 0xE1.
    pub fn factor(self) -> u8 {
        match self {
            Gain::X1 => 1,
            Gain::X2 => 2,
            Gain::X5 => 5,
            Gain::X10 => 10,
        }
    }

    pub fn from_factor(f: u8) -> Option<Gain> {
        Gain::ALL.into_iter().find(|g| g.factor() == f)
    }

    /// Index 0..4 in ascending gain order.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Nominal ADC counts per volt at the input (25 × gain).
    pub fn counts_per_volt(self) -> f32 {
        25.0 * f32::from(self.factor())
    }

    /// Nominal full-scale input, ± volts (5.12 V / gain).
    pub fn full_scale(self) -> f32 {
        128.0 / self.counts_per_volt()
    }

    /// The most sensitive gain whose range still covers ±`volts` at the input.
    pub fn best_for(volts: f32) -> Gain {
        [Gain::X10, Gain::X5, Gain::X2]
            .into_iter()
            .find(|g| g.full_scale() * 0.98 >= volts)
            .unwrap_or(Gain::X1)
    }

    /// Hardware gain used for a displayed V/div (at the input, after probe
    /// scaling is removed). The screen shows 8 divisions vertically, i.e.
    /// ±4 div; the most sensitive gain that covers that span is chosen.
    pub fn for_volts_per_div(v_div_at_input: f32) -> Gain {
        Gain::best_for(4.0 * v_div_at_input)
    }

    /// True if `v_div_at_input` is drawn without digital zoom: the ±4
    /// divisions on screen use at least 70 % of this gain's ADC range, so
    /// less than about half a bit of resolution is lost. With this rule the
    /// usual 100 mV, 200 mV, 500 mV and 1 V/div settings land on the four
    /// real gains (each at 78 % of range), while 20 and 50 mV/div are zoom.
    pub fn is_native_volts_per_div(self, v_div_at_input: f32) -> bool {
        4.0 * v_div_at_input >= 0.7 * self.full_scale()
    }
}

/// Input coupling. AC needs the hardware mod; the firmware accepts it either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Coupling {
    #[default]
    Dc,
    Ac,
}

/// Number of channels streamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ChannelCount {
    One,
    #[default]
    Two,
}

impl ChannelCount {
    pub fn count(self) -> usize {
        match self {
            ChannelCount::One => 1,
            ChannelCount::Two => 2,
        }
    }
}

/// Calibration square-wave output frequency (32 Hz – 100 kHz).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct CalOutput(u32);

impl CalOutput {
    pub const DEFAULT: CalOutput = CalOutput(1000);

    /// The nearest representable frequency, or `None` outside 32 Hz – 100 kHz.
    pub fn nearest(hz: u32) -> Option<CalOutput> {
        if !(32..=100_000).contains(&hz) {
            return None;
        }
        Some(CalOutput(Self::decode(Self::encode_hz(hz))?))
    }

    pub fn hz(self) -> u32 {
        self.0
    }

    /// Byte sent with request 0xE6.
    pub fn firmware_code(self) -> u8 {
        Self::encode_hz(self.0)
    }

    fn encode_hz(hz: u32) -> u8 {
        let code = match hz {
            0..=35 => 103,
            36..=999 => 100 + (hz + 5) / 10,
            1000..=5499 if hz % 1000 != 0 => 200 + (hz + 50) / 100,
            _ => (hz + 500) / 1000,
        };
        code.min(255) as u8
    }

    /// Frequency the firmware produces for `code`, per its decoder.
    pub fn decode(code: u8) -> Option<u32> {
        let hz = match code {
            0 => 100,
            1..=100 => u32::from(code) * 1000,
            103 => 32,
            104..=200 => (u32::from(code) - 100) * 10,
            201..=255 => (u32::from(code) - 200) * 100,
            _ => return None,
        };
        Some(hz)
    }
}

impl TryFrom<u32> for CalOutput {
    type Error = String;
    fn try_from(hz: u32) -> Result<Self, Self::Error> {
        CalOutput::nearest(hz).ok_or_else(|| format!("calibration output {hz} Hz out of range"))
    }
}

impl From<CalOutput> for u32 {
    fn from(c: CalOutput) -> u32 {
        c.0
    }
}

/// Complete hardware configuration. Applying any part of it stops sampling
/// (every vendor request does), so it is always applied as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceConfig {
    pub rate: SampleRate,
    pub channels: ChannelCount,
    pub gain: [Gain; 2],
    pub coupling: [Coupling; 2],
    pub cal_output: CalOutput,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        DeviceConfig {
            rate: SampleRate(1_000_000),
            channels: ChannelCount::Two,
            gain: [Gain::X1; 2],
            coupling: [Coupling::Dc; 2],
            cal_output: CalOutput::DEFAULT,
        }
    }
}

impl DeviceConfig {
    /// Fix combinations the hardware cannot stream (too fast for two channels).
    pub fn sanitized(mut self) -> Self {
        if !self.rate.allows(self.channels) {
            self.rate = SampleRate::at_most(f64::from(MAX_TWO_CHANNEL_HZ), self.channels);
        }
        self
    }

    /// Coupling bitmask for request 0xE5: bit 0 = CH1, bit 4 = CH2, 1 = DC.
    pub fn coupling_mask(&self) -> u8 {
        let bit = |c: Coupling, b: u8| if c == Coupling::Dc { 1 << b } else { 0 };
        bit(self.coupling[0], 0) | bit(self.coupling[1], 4)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rate_ids_match_firmware_table() {
        assert_eq!(SampleRate::from_hz(640_000).unwrap().firmware_id(), 164);
        assert_eq!(SampleRate::from_hz(20_000).unwrap().firmware_id(), 102);
        assert_eq!(SampleRate::from_hz(30_000_000).unwrap().firmware_id(), 30);
        assert!(SampleRate::from_hz(7_000_000).is_none());
    }

    #[test]
    fn two_channel_limit() {
        let r16 = SampleRate::from_hz(16_000_000).unwrap();
        assert!(!r16.allows(ChannelCount::Two));
        assert!(r16.allows(ChannelCount::One));
        assert!(SampleRate::supported(ChannelCount::One).all(|r| r.hz() <= 30_000_000));
        let cfg = DeviceConfig {
            rate: r16,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(cfg.rate.hz(), 15_000_000);
    }

    #[test]
    fn gains() {
        assert_eq!(Gain::X10.full_scale(), 0.512);
        assert_eq!(Gain::best_for(0.4), Gain::X10);
        assert_eq!(Gain::best_for(0.6), Gain::X5);
        assert_eq!(Gain::best_for(9.0), Gain::X1);
        assert_eq!(Gain::for_volts_per_div(1.0), Gain::X1);
        assert_eq!(Gain::for_volts_per_div(0.1), Gain::X10);
        assert!(!Gain::X10.is_native_volts_per_div(0.02));
        assert!(!Gain::X10.is_native_volts_per_div(0.05));
        for (g, vdiv) in [
            (Gain::X10, 0.1),
            (Gain::X5, 0.2),
            (Gain::X2, 0.5),
            (Gain::X1, 1.0),
        ] {
            assert_eq!(Gain::for_volts_per_div(vdiv), g);
            assert!(g.is_native_volts_per_div(vdiv), "{g:?} {vdiv}");
        }
    }

    #[test]
    fn cal_output_codes_roundtrip() {
        for (hz, code) in [
            (32, 103),
            (100, 110),
            (1000, 1),
            (1500, 215),
            (50_000, 50),
            (100_000, 100),
        ] {
            let c = CalOutput::nearest(hz).unwrap();
            assert_eq!(c.firmware_code(), code, "{hz} Hz");
            assert_eq!(CalOutput::decode(code), Some(c.hz()));
        }
        assert!(CalOutput::nearest(20).is_none());
        assert!(CalOutput::nearest(200_000).is_none());
    }

    #[test]
    fn coupling_mask() {
        let mut c = DeviceConfig::default();
        assert_eq!(c.coupling_mask(), 0x11);
        c.coupling[0] = Coupling::Ac;
        assert_eq!(c.coupling_mask(), 0x10);
    }

    #[test]
    fn config_serde_roundtrip() {
        let c = DeviceConfig::default();
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<DeviceConfig>(&s).unwrap(), c);
        assert!(serde_json::from_str::<SampleRate>("7000000").is_err());
    }
}
