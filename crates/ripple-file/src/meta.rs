//! Capture metadata and the in-memory `Capture`.

use crate::error::{FileError, Result};
use crate::format::FORMAT_VERSION;
use crate::thumbnail::Thumbnail;
use ripple_core::{Calibration, DeviceConfig, DeviceInfo, VoltLut};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// Per-channel settings that are not part of the hardware configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChannelMeta {
    /// Whether the channel was shown when the capture was taken. Display
    /// only: the samples of every streamed channel are stored either way.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Probe attenuation (1.0 for x1, 10.0 for x10).
    #[serde(default = "default_probe")]
    pub probe: f32,
}

fn default_true() -> bool {
    true
}

fn default_probe() -> f32 {
    1.0
}

impl Default for ChannelMeta {
    fn default() -> Self {
        ChannelMeta {
            enabled: true,
            probe: 1.0,
        }
    }
}

/// The JSON metadata block of a `.ripple` file. See `docs/FILE_FORMAT.md`.
///
/// Compatibility rule: fields added after format v1 must carry
/// `#[serde(default)]` so older files still parse; unknown fields are
/// ignored so older builds can read the metadata of newer files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureMeta {
    /// Format version of the writer (also in the file header).
    pub format_version: u16,
    /// When the capture was taken, Unix time in milliseconds (UTC).
    pub created_unix_ms: i64,
    pub device: DeviceInfo,
    /// Hardware configuration during the capture. `config.channels` is the
    /// number of stored channels; `config.gain` selects the calibration.
    pub config: DeviceConfig,
    /// Calibration in use when the capture was taken, so volts can always
    /// be recomputed from the raw codes.
    pub calibration: Calibration,
    /// CH1, CH2. Present even when only CH1 was streamed.
    #[serde(default)]
    pub channels: [ChannelMeta; 2],
    /// Samples per second per channel of the stored data. Mirrors
    /// `config.rate` (kept at top level for non-Rust readers).
    pub sample_rate_hz: u32,
    /// Samples per channel. Writers that do not know it up front write 0 and
    /// a corrected metadata block at the end; readers recount from the data.
    #[serde(default)]
    pub samples_per_channel: u64,
    /// Trigger point as a fractional sample index, if the record was triggered.
    #[serde(default)]
    pub trigger_position: Option<f64>,
    /// Opaque UI settings (V/div, positions, ...) restored when reopening.
    #[serde(default)]
    pub display: serde_json::Value,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Version of the Ripple build that wrote the file.
    #[serde(default)]
    pub app_version: String,
    /// Preview per stored channel (added in M9; absent in older files and
    /// in a logger file whose writer did not finish).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<Vec<Thumbnail>>,
}

impl CaptureMeta {
    /// Metadata for a capture taken now with `config`; the rest defaulted.
    pub fn new(device: DeviceInfo, config: DeviceConfig, calibration: Calibration) -> CaptureMeta {
        CaptureMeta {
            format_version: FORMAT_VERSION,
            created_unix_ms: now_unix_ms(),
            device,
            config,
            calibration,
            channels: [ChannelMeta::default(); 2],
            sample_rate_hz: config.rate.hz(),
            samples_per_channel: 0,
            trigger_position: None,
            display: serde_json::Value::Null,
            note: String::new(),
            tags: Vec::new(),
            app_version: String::new(),
            thumbnail: None,
        }
    }

    /// Number of stored channels (1 or 2).
    pub fn channel_count(&self) -> usize {
        self.config.channels.count()
    }

    /// Raw code → volts at the probe tip for stored channel `ch`, from the
    /// stored calibration, gain and probe factor.
    pub fn volt_lut(&self, ch: usize) -> VoltLut {
        let ch = ch.min(1);
        let gain = self.config.gain[ch];
        VoltLut::new(
            self.calibration.get(ch, gain),
            gain,
            self.config.rate.hz(),
            self.channels[ch].probe,
        )
    }

    /// Duration of the record in seconds.
    pub fn duration_secs(&self) -> f64 {
        self.samples_per_channel as f64 / f64::from(self.sample_rate_hz.max(1))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.sample_rate_hz != self.config.rate.hz() {
            return Err(FileError::Invalid(format!(
                "sample_rate_hz {} differs from config.rate {}",
                self.sample_rate_hz,
                self.config.rate.hz()
            )));
        }
        Ok(())
    }
}

/// Current wall-clock time as Unix milliseconds (0 if the clock is before 1970).
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// A whole capture in memory: metadata plus the raw codes of each stored
/// channel (de-interleaved, all the same length).
#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub meta: CaptureMeta,
    /// One `Vec` per stored channel (`meta.channel_count()` of them).
    pub channels: Vec<Vec<u8>>,
}

impl Capture {
    /// Build a capture, checking the channel count and lengths against
    /// `meta`. `meta.samples_per_channel` is set from the data, and
    /// `meta.thumbnail` computed from it unless already present.
    pub fn new(meta: CaptureMeta, channels: Vec<Vec<u8>>) -> Result<Capture> {
        let mut c = Capture::checked(meta, channels)?;
        let m = &mut c.meta;
        if m.thumbnail
            .as_ref()
            .is_none_or(|t| t.len() != c.channels.len())
        {
            m.thumbnail = Some(c.channels.iter().map(|x| Thumbnail::of(x)).collect());
        }
        Ok(c)
    }

    /// `new` without touching the thumbnail.
    pub(crate) fn checked(mut meta: CaptureMeta, channels: Vec<Vec<u8>>) -> Result<Capture> {
        if channels.len() != meta.channel_count() {
            return Err(FileError::Invalid(format!(
                "{} channel buffers for a {}-channel configuration",
                channels.len(),
                meta.channel_count()
            )));
        }
        let n = channels.first().map_or(0, Vec::len);
        if channels.iter().any(|c| c.len() != n) {
            return Err(FileError::Invalid("channel lengths differ".into()));
        }
        meta.samples_per_channel = n as u64;
        Ok(Capture { meta, channels })
    }

    /// Build a capture from device-order bytes (CH1, CH2, CH1, ... when two
    /// channels are on).
    pub fn from_interleaved(meta: CaptureMeta, data: &[u8]) -> Result<Capture> {
        let c = meta.channel_count();
        if data.len() % c != 0 {
            return Err(FileError::Invalid(format!(
                "{} bytes is not a whole number of {c}-channel samples",
                data.len()
            )));
        }
        let mut channels = vec![Vec::with_capacity(data.len() / c); c];
        for frame in data.chunks_exact(c) {
            for (ch, &b) in channels.iter_mut().zip(frame) {
                ch.push(b);
            }
        }
        Capture::new(meta, channels)
    }

    /// Samples in device order (interleaved when two channels are stored).
    pub fn interleaved(&self) -> Vec<u8> {
        let n = self.samples_per_channel();
        let c = self.channels.len();
        let mut out = vec![0u8; n * c];
        for (k, ch) in self.channels.iter().enumerate() {
            for (dst, &src) in out.iter_mut().skip(k).step_by(c.max(1)).zip(ch) {
                *dst = src;
            }
        }
        out
    }

    pub fn samples_per_channel(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    /// Volts at the probe tip for stored channel `ch`.
    pub fn volts(&self, ch: usize) -> Vec<f32> {
        let lut = self.meta.volt_lut(ch);
        self.channels
            .get(ch)
            .map(|c| c.iter().map(|&r| lut.volts(r)).collect())
            .unwrap_or_default()
    }
}
