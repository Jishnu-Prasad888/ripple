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
            DeviceKind::None => SourceKind::None,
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

/// Badge codes (`docs/IPC.md`). v1: `clip-ch1`, `clip-ch2`, `zoom-ch1`,
/// `zoom-ch2`, `lost-samples`, `disconnected`, `no-device`, `uncalibrated`,
/// `file-replay`, `rate-limited`; v2 adds the constants below.
pub mod codes {
    /// Equivalent-time sampling is active.
    pub const ETS: &str = "ets";
    /// The last record failed the mask test.
    pub const MASK_FAIL: &str = "mask-fail";
    /// The data logger is recording, or stopped with an error.
    pub const LOGGER: &str = "logger";
    /// A protocol decoder reported errors in the last record.
    pub const DECODE_ERROR: &str = "decode-error";
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Badge {
    pub level: BadgeLevel,
    pub code: &'static str,
    pub text: String,
}

/// Mask-test counters (v2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskStatus {
    pub tested: u64,
    pub failed: u64,
}

/// Recovered bit clock of the eye diagram (v2).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EyeStatus {
    pub bit_rate: f64,
    /// Unit interval, seconds.
    pub ui: f64,
}

/// Component tester result (v3): see `ripple_dsp::curve`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurveStatus {
    pub part: ripple_dsp::curve::Part,
    /// Ohms, farads, or the diode's forward voltage (negative when it
    /// conducts the other way round).
    pub value: Option<f64>,
    /// Diode: current at that voltage, amperes.
    pub at: Option<f64>,
    pub v_pp: f64,
    pub i_pp: f64,
}

/// Data logger progress (v2).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoggerStatus {
    pub path: String,
    /// Bytes written to the file so far.
    pub bytes: u64,
    /// Samples per channel recorded so far.
    pub samples: u64,
    pub seconds: f64,
}

/// One point of a Bode plot (v2).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BodePoint {
    pub freq: f64,
    pub gain_db: f64,
    pub phase_deg: f64,
}

/// Bode sweep progress and results (v2).
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BodeStatus {
    pub running: bool,
    /// 0..1.
    pub progress: f64,
    pub points: Vec<BodePoint>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: RunState,
    pub source: Source,
    pub sample_rate: f64,
    pub record_length: u64,
    /// v3: sequence number of the record on screen; changes whenever a
    /// new record (or another history entry) is shown.
    pub record_seq: u64,
    pub active_channels: u8,
    pub hardware_gain: [u8; 2],
    pub digital_zoom: [bool; 2],
    pub clipping: [bool; 2],
    pub calibrated: bool,
    pub measurements: Vec<MeasurementValue>,
    /// v3: the measurement table, source by source in `TABLE_KINDS` order;
    /// with both channels in the table, CH1→CH2 delay and phase follow on
    /// channel 0. Empty when no source is in the table.
    pub measure_table: Vec<MeasurementValue>,
    pub history: History,
    pub perf: Perf,
    pub messages: Vec<Badge>,
    /// v2: null unless mask testing.
    pub mask: Option<MaskStatus>,
    /// v2: null unless the eye diagram is on.
    pub eye: Option<EyeStatus>,
    /// v2: null unless the logger is recording.
    pub logger: Option<LoggerStatus>,
    /// v2: null until a Bode sweep has been started.
    pub bode: Option<BodeStatus>,
    /// v3: null unless the component tester is on.
    pub curve: Option<CurveStatus>,
}

impl Default for Status {
    fn default() -> Self {
        Status {
            state: RunState::Stopped,
            source: Source::default(),
            sample_rate: 0.0,
            record_length: 0,
            record_seq: 0,
            active_channels: 2,
            hardware_gain: [1, 1],
            digital_zoom: [false; 2],
            clipping: [false; 2],
            calibrated: false,
            measurements: Vec::new(),
            measure_table: Vec::new(),
            history: History::default(),
            perf: Perf::default(),
            messages: Vec::new(),
            mask: None,
            eye: None,
            curve: None,
            logger: None,
            bode: None,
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
        for k in [
            "\"mask\":null",
            "\"eye\":null",
            "\"logger\":null",
            "\"bode\":null",
        ] {
            assert!(j.contains(k), "{k}");
        }
    }

    #[test]
    fn v2_status_json() {
        let s = Status {
            mask: Some(MaskStatus {
                tested: 3,
                failed: 1,
            }),
            eye: Some(EyeStatus {
                bit_rate: 9600.0,
                ui: 1.0 / 9600.0,
            }),
            logger: Some(LoggerStatus {
                path: "/x.ripple".into(),
                bytes: 10,
                samples: 5,
                seconds: 0.5,
            }),
            bode: Some(BodeStatus {
                running: true,
                progress: 0.5,
                points: vec![BodePoint {
                    freq: 100.0,
                    gain_db: -3.0,
                    phase_deg: -45.0,
                }],
                error: None,
            }),
            ..Status::default()
        };
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"mask\":{\"tested\":3,\"failed\":1}"), "{j}");
        assert!(j.contains("\"eye\":{\"bitRate\":9600.0,\"ui\":"), "{j}");
        assert!(
            j.contains(
                "\"logger\":{\"path\":\"/x.ripple\",\"bytes\":10,\"samples\":5,\"seconds\":0.5}"
            ),
            "{j}"
        );
        assert!(j.contains("\"bode\":{\"running\":true,\"progress\":0.5,\"points\":[{\"freq\":100.0,\"gainDb\":-3.0,\"phaseDeg\":-45.0}],\"error\":null}"), "{j}");
    }
}
