//! Calibration: per channel, per hardware gain, the raw code that reads 0 V
//! and a gain correction. Includes the EEPROM encoding used by the firmware
//! tools (see `docs/PROTOCOL.md` section 7).

use crate::hw::{Gain, RAW_ZERO};
use serde::{Deserialize, Serialize};

/// EEPROM address of the first calibration byte.
pub const EEPROM_CAL_ADDR: u16 = 8;
/// Bytes of calibration data from `EEPROM_CAL_ADDR` (five 16-byte blocks).
pub const EEPROM_CAL_LEN: usize = 80;

/// The eight Hantek V/div ranges (20 mV … 5 V) and the gain each one uses.
const RANGE_GAINS: [Gain; 8] = [
    Gain::X10,
    Gain::X10,
    Gain::X10,
    Gain::X5,
    Gain::X2,
    Gain::X1,
    Gain::X1,
    Gain::X1,
];

/// Representative range index read for each gain (X1, X2, X5, X10).
const GAIN_RANGE: [usize; 4] = [7, 4, 3, 0];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GainCalibration {
    /// Raw ADC code that corresponds to 0 V, for rates below 30 MS/s.
    pub offset: f32,
    /// Raw ADC code for 0 V at 30 MS/s and above.
    pub offset_fast: f32,
    /// Multiplicative correction applied to nominal volts (1.0 = none).
    pub gain: f32,
}

impl Default for GainCalibration {
    fn default() -> Self {
        GainCalibration {
            offset: f32::from(RAW_ZERO),
            offset_fast: f32::from(RAW_ZERO),
            gain: 1.0,
        }
    }
}

impl GainCalibration {
    pub fn offset_for(&self, rate_hz: u32) -> f32 {
        if rate_hz >= 30_000_000 {
            self.offset_fast
        } else {
            self.offset
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ChannelCalibration {
    /// Indexed by `Gain::index()`.
    pub gains: [GainCalibration; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Calibration {
    pub channels: [ChannelCalibration; 2],
}

impl Calibration {
    pub fn get(&self, channel: usize, gain: Gain) -> &GainCalibration {
        &self.channels[channel.min(1)].gains[gain.index()]
    }

    pub fn get_mut(&mut self, channel: usize, gain: Gain) -> &mut GainCalibration {
        &mut self.channels[channel.min(1)].gains[gain.index()]
    }

    /// Decode the 80 bytes read from EEPROM address 8.
    ///
    /// Blocks: 0 coarse offset (<30 MS/s), 1 coarse offset (≥30 MS/s), 2 gain,
    /// 3 fractional offset (<30 MS/s), 4 fractional offset (≥30 MS/s). Each
    /// block is 8 ranges × (CH1, CH2). 0x00 and 0xFF mean "not set".
    pub fn from_eeprom(bytes: &[u8]) -> Calibration {
        let byte = |block: usize, range: usize, ch: usize| -> Option<u8> {
            bytes
                .get(block * 16 + range * 2 + ch)
                .copied()
                .filter(|&b| b != 0x00 && b != 0xFF)
        };
        let mut cal = Calibration::default();
        for ch in 0..2 {
            for gain in Gain::ALL {
                let r = GAIN_RANGE[gain.index()];
                let offset = |coarse: usize, frac: usize| {
                    let base = byte(coarse, r, ch).map_or(f32::from(RAW_ZERO), f32::from);
                    let fine = byte(frac, r, ch).map_or(0.0, |b| (f32::from(b) - 128.0) / 250.0);
                    base + fine
                };
                let g = cal.get_mut(ch, gain);
                g.offset = offset(0, 3);
                g.offset_fast = offset(1, 4);
                g.gain = byte(2, r, ch).map_or(1.0, |b| 1.0 + (f32::from(b) - 128.0) / 500.0);
            }
        }
        cal
    }

    /// Encode for writing to EEPROM address 8. Values outside the encodable
    /// range are clamped; ranges sharing a gain get the same bytes.
    pub fn to_eeprom(&self) -> [u8; EEPROM_CAL_LEN] {
        let mut out = [0u8; EEPROM_CAL_LEN];
        let clamp = |v: f32| v.round().clamp(1.0, 254.0) as u8;
        for ch in 0..2 {
            for (r, &gain) in RANGE_GAINS.iter().enumerate() {
                let g = self.get(ch, gain);
                let split = |off: f32| {
                    let coarse = clamp(off);
                    let frac = clamp(128.0 + (off - f32::from(coarse)) * 250.0);
                    (coarse, frac)
                };
                let (c0, f0) = split(g.offset);
                let (c1, f1) = split(g.offset_fast);
                let i = r * 2 + ch;
                out[i] = c0;
                out[16 + i] = c1;
                out[32 + i] = clamp(128.0 + (g.gain - 1.0) * 500.0);
                out[48 + i] = f0;
                out[64 + i] = f1;
            }
        }
        out
    }
}

/// Raw code → volts at the probe tip, for one channel at one gain.
#[derive(Debug, Clone)]
pub struct VoltLut {
    table: [f32; 256],
}

impl VoltLut {
    pub fn new(cal: &GainCalibration, gain: Gain, rate_hz: u32, probe: f32) -> VoltLut {
        let offset = cal.offset_for(rate_hz);
        let k = cal.gain * probe / gain.counts_per_volt();
        let mut table = [0.0; 256];
        for (raw, v) in table.iter_mut().enumerate() {
            *v = (raw as f32 - offset) * k;
        }
        VoltLut { table }
    }

    #[inline]
    pub fn volts(&self, raw: u8) -> f32 {
        self.table[raw as usize]
    }

    /// Volts per raw code (the step size).
    pub fn lsb(&self) -> f32 {
        self.table[129] - self.table[128]
    }

    /// Fractional raw code for `volts`, the inverse of `volts`.
    pub fn raw_for(&self, volts: f32) -> f32 {
        let lsb = self.lsb();
        if lsb == 0.0 {
            return 128.0;
        }
        128.0 + (volts - self.table[128]) / lsb
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn factory_blank_eeprom_is_identity() {
        let cal = Calibration::from_eeprom(&[0xFF; EEPROM_CAL_LEN]);
        assert_eq!(cal, Calibration::default());
    }

    #[test]
    fn eeprom_roundtrip() {
        let mut cal = Calibration::default();
        *cal.get_mut(0, Gain::X10) = GainCalibration {
            offset: 131.25,
            offset_fast: 125.5,
            gain: 1.04,
        };
        *cal.get_mut(1, Gain::X2) = GainCalibration {
            offset: 127.0,
            offset_fast: 128.0,
            gain: 0.98,
        };
        let back = Calibration::from_eeprom(&cal.to_eeprom());
        for ch in 0..2 {
            for g in Gain::ALL {
                let (a, b) = (cal.get(ch, g), back.get(ch, g));
                assert!((a.offset - b.offset).abs() < 0.01, "{ch} {g:?}");
                assert!((a.offset_fast - b.offset_fast).abs() < 0.01);
                assert!((a.gain - b.gain).abs() < 0.002);
            }
        }
    }

    #[test]
    fn lut_scales() {
        let lut = VoltLut::new(&GainCalibration::default(), Gain::X1, 1_000_000, 1.0);
        assert_eq!(lut.volts(128), 0.0);
        assert!((lut.volts(153) - 1.0).abs() < 1e-6);
        let x10 = VoltLut::new(&GainCalibration::default(), Gain::X1, 1_000_000, 10.0);
        assert!((x10.volts(153) - 10.0).abs() < 1e-5);
        assert!((lut.raw_for(1.0) - 153.0).abs() < 1e-4);
    }
}
