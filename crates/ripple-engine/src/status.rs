//! Engine status for the UI, mirrored in TypeScript (`docs/IPC.md`, "Status").

use crate::settings::MeasureKind;
use ripple_core::device::{DeviceInfo, DeviceKind};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunState {
    #[default]
    Stopped,
    Running,
    Waiting,
    Triggered,
    Auto,
    Roll,
    Paused,
    SingleArmed,
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Hantek,
    Simulator,
    File,
    #[default]
    None,
}

impl From<DeviceKind> for SourceKind {
    fn from(k: DeviceKind) -> Self {
        match k {
            DeviceKind::Hantek => SourceKind::Hantek,
            DeviceKind::Simulator => SourceKind::Simulator,
            DeviceKind::File => SourceKind::File,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub kind: SourceKind,
    pub name: String,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    pub connected: bool,
    pub file: Option<String>,
}

impl Source {
    pub fn from_info(info: &DeviceInfo, connected: bool, file: Option<String>) -> Source {
        Source {
            kind: info.kind.into(),
            name: info.name.clone(),
            serial: info.serial.clone(),
            firmware: info.firmware.clone(),
            connected,
            file,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MeasureStats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub std: f64,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasurementValue {
    pub kind: MeasureKind,
    pub channel: u8,
    pub value: Option<f64>,
    pub unit: &'static str,
    pub stats: Option<MeasureStats>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub count: usize,
    pub index: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Perf {
    pub buffer_fill: f32,
    pub lost_blocks: u64,
    pub lost_bytes: u64,
    pub processing_ms: f32,
    pub engine_fps: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BadgeLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Badge {
    pub level: BadgeLevel,
    pub code: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: RunState,
    pub source: Source,
    pub sample_rate: f64,
    pub record_length: u64,
    pub active_channels: u8,
    pub hardware_gain: [u8; 2],
    pub digital_zoom: [bool; 2],
    pub clipping: [bool; 2],
    pub calibrated: bool,
    pub measurements: Vec<MeasurementValue>,
    pub history: History,
    pub perf: Perf,
    pub messages: Vec<Badge>,
}

impl Default for Status {
    fn default() -> Self {
        Status {
            state: RunState::Stopped,
            source: Source::default(),
            sample_rate: 0.0,
            record_length: 0,
            active_channels: 2,
            hardware_gain: [1, 1],
            digital_zoom: [false; 2],
            clipping: [false; 2],
            calibrated: false,
            measurements: Vec::new(),
            history: History::default(),
            perf: Perf::default(),
            messages: Vec::new(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn json_shape_matches_ipc() {
        let s = Status {
            state: RunState::SingleArmed,
            ..Status::default()
        };
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"state\":\"single-armed\""));
        assert!(j.contains("\"sampleRate\""));
        assert!(j.contains("\"hardwareGain\""));
        assert!(j.contains("\"kind\":\"none\""));
        assert!(j.contains("\"lostBlocks\""));
    }
}
