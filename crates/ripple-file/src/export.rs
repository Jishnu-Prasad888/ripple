//! Exports to formats other tools read: CSV, NumPy `.npy` and WAV.
//!
//! All three write volts at the probe tip, computed with the capture's own
//! calibration, hardware gain and probe factor (`CaptureMeta::volt_lut`).
//! Columns / channels are the stored channels in order: CH1, then CH2 if it
//! was streamed.

use crate::error::{FileError, Result};
use crate::meta::Capture;
use npyz::WriterBuilder;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Time of sample `i` in seconds: relative to the trigger point when the
/// capture has one, else to the first sample.
pub fn sample_time(capture: &Capture, i: usize) -> f64 {
    let t0 = capture.meta.trigger_position.unwrap_or(0.0);
    (i as f64 - t0) / f64::from(capture.meta.sample_rate_hz.max(1))
}

/// CSV with a header row `time_s,ch1_v[,ch2_v]` and one row per sample.
pub fn export_csv(path: impl AsRef<Path>, capture: &Capture) -> Result<()> {
    let file = BufWriter::with_capacity(1 << 16, File::create(path)?);
    export_csv_to(file, capture)
}

pub fn export_csv_to<W: Write>(out: W, capture: &Capture) -> Result<()> {
    let mut w = csv::Writer::from_writer(out);
    let c = capture.channels.len();
    let mut header = vec!["time_s".to_string()];
    header.extend((1..=c).map(|k| format!("ch{k}_v")));
    w.write_record(&header)?;
    let luts: Vec<_> = (0..c).map(|k| capture.meta.volt_lut(k)).collect();
    let mut fields: Vec<String> = vec![String::new(); c + 1];
    for i in 0..capture.samples_per_channel() {
        use std::fmt::Write as _;
        for f in fields.iter_mut() {
            f.clear();
        }
        let _ = write!(fields[0], "{}", sample_time(capture, i));
        for (k, lut) in luts.iter().enumerate() {
            let _ = write!(fields[k + 1], "{}", lut.volts(capture.channels[k][i]));
        }
        w.write_record(&fields)?;
    }
    w.flush()?;
    Ok(())
}

/// NumPy `.npy`: little-endian float32, shape `(samples, channels)`, C
/// order, so `a[:, 0]` is CH1 and `a[:, 1]` is CH2. No time axis: sample
/// `i` is at `sample_time(capture, i)`.
pub fn export_npy(path: impl AsRef<Path>, capture: &Capture) -> Result<()> {
    let file = BufWriter::with_capacity(1 << 16, File::create(path)?);
    export_npy_to(file, capture)
}

// Row-major output across channels; clippy cannot see that `i` indexes rows.
#[allow(clippy::needless_range_loop)]
pub fn export_npy_to<W: Write>(out: W, capture: &Capture) -> Result<()> {
    let c = capture.channels.len();
    let n = capture.samples_per_channel();
    let mut w = npyz::WriteOptions::<f32>::new()
        .default_dtype()
        .shape(&[n as u64, c as u64])
        .writer(out)
        .begin_nd()?;
    let luts: Vec<_> = (0..c).map(|k| capture.meta.volt_lut(k)).collect();
    for i in 0..n {
        for (k, lut) in luts.iter().enumerate() {
            w.push(&lut.volts(capture.channels[k][i]))?;
        }
    }
    w.finish()?;
    Ok(())
}

/// WAV: IEEE float32, one WAV channel per stored scope channel, sample rate
/// equal to the capture's. Values are volts, not normalised to ±1, so audio
/// players will clip anything above 1 V; analysis tools get true volts.
#[allow(clippy::needless_range_loop)]
pub fn export_wav(path: impl AsRef<Path>, capture: &Capture) -> Result<()> {
    let c = capture.channels.len();
    let spec = hound::WavSpec {
        channels: u16::try_from(c).map_err(|_| FileError::Invalid("too many channels".into()))?,
        sample_rate: capture.meta.sample_rate_hz,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    let luts: Vec<_> = (0..c).map(|k| capture.meta.volt_lut(k)).collect();
    for i in 0..capture.samples_per_channel() {
        for (k, lut) in luts.iter().enumerate() {
            w.write_sample(lut.volts(capture.channels[k][i]))?;
        }
    }
    w.finalize()?;
    Ok(())
}
