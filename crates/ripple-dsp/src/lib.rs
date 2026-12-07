//! Signal processing for Ripple: min/max decimation and interpolation to
//! screen width, measurements, FFT, math channels, filters, acquisition-mode
//! helpers (averaging, high resolution, peak detect), auto-set and XY.
//!
//! Pure math: depends only on `ripple-core` and numeric crates, never on
//! USB, UI or GPU crates. Hot-path functions take caller-owned output
//! buffers or reusable state structs and do not allocate per call.

pub mod analysis;
pub mod autoset;
pub mod curve;
pub mod decimate;
pub mod decode;
pub mod fft;
pub mod formula;
pub mod math;
pub mod measure;
pub mod search;
pub mod tone;
pub mod xy;

/// Synthetic signals for tests, optionally quantised through the 8-bit ADC.
#[cfg(test)]
pub(crate) mod testsig {
    use ripple_core::{Gain, GainCalibration, VoltLut};
    use std::f64::consts::TAU;

    /// Default calibration at gain ×10 (250 codes per volt, ±0.512 V).
    pub fn lut_x10() -> VoltLut {
        VoltLut::new(&GainCalibration::default(), Gain::X10, 1_000_000, 1.0)
    }

    pub fn sine(n: usize, fs: f64, f: f64, peak: f64, phase: f64, offset: f64) -> Vec<f64> {
        (0..n)
            .map(|k| offset + peak * (TAU * f * k as f64 / fs + phase).sin())
            .collect()
    }

    /// Volts → raw codes (rounded, clamped) as the ADC would produce.
    pub fn quantise(v: &[f64], lut: &VoltLut) -> Vec<u8> {
        v.iter()
            .map(|&x| lut.raw_for(x as f32).round().clamp(0.0, 255.0) as u8)
            .collect()
    }

    pub fn to_volts(raw: &[u8], lut: &VoltLut) -> Vec<f32> {
        raw.iter().map(|&r| lut.volts(r)).collect()
    }

    /// Volts quantised through the ADC (gain ×10) and back.
    pub fn through_adc(v: &[f64]) -> Vec<f32> {
        let lut = lut_x10();
        to_volts(&quantise(v, &lut), &lut)
    }
}
