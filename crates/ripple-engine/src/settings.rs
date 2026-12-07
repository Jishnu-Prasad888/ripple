//! User-facing settings, mirrored in TypeScript (`docs/IPC.md`, "Settings").

use ripple_core::hw::{CalOutput, ChannelCount, Coupling, DeviceConfig, Gain, SampleRate};
use serde::{Deserialize, Serialize};

pub use ripple_dsp::decimate::Interpolation;
pub use ripple_dsp::fft::{Scale as FftScale, Window as WindowSel};
pub use ripple_dsp::math::MathOp;
pub use ripple_dsp::measure::MeasureKind;

pub const DIVS_X: f64 = 10.0;
pub const DIVS_Y: f64 = 8.0;
pub const MAX_MEASUREMENTS: usize = 8;
/// Default number of samples per channel the automatic rate aims for.
pub const DEFAULT_TARGET_SAMPLES: f64 = 1_000_000.0;
/// Time bases at or above this many seconds per division use roll mode.
pub const ROLL_THRESHOLD: f64 = 0.1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub channels: [ChannelSettings; 2],
    pub timebase: Timebase,
    pub trigger: TriggerSettings,
    pub acquisition: Acquisition,
    pub display: Display,
    pub math: MathSettings,
    /// Two protocol-decoder lanes (v2).
    pub decoders: [DecoderSettings; 2],
    /// Histogram, eye diagram and mask test (v2).
    pub analysis: AnalysisSettings,
    pub measurements: Vec<MeasurementSel>,
    pub measure_stats: bool,
    /// Measurement table (v3): every single-channel measurement for each
    /// source switched on here (CH1, CH2, Math), in `Status.measureTable`.
    pub measure_table: [bool; 3],
    /// Which part of the record measurements use (v3).
    pub measure_gate: MeasureGate,
    /// Event search over the whole record (v3).
    pub search: SearchSettings,
    pub cal_output_hz: u32,
    pub theme: Theme,
}

/// Event search (v3): edges, runts or glitches on one source.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchSettings {
    pub enabled: bool,
    pub kind: SearchKind,
    /// 0 = CH1, 1 = CH2, 2 = MATH.
    pub source: u8,
    pub edge: SearchEdge,
    /// Volts: the edge/glitch level, or the runt's lower threshold.
    pub level: f64,
    /// Volts: the runt's upper threshold.
    pub level2: f64,
    /// Seconds: glitches are pulses narrower than this.
    pub width: f64,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings {
            enabled: false,
            kind: SearchKind::Edge,
            source: 0,
            edge: SearchEdge::Rising,
            level: 0.0,
            level2: 1.0,
            width: 1e-6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchEdge {
    #[default]
    Rising,
    Falling,
    Either,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchKind {
    #[default]
    Edge,
    Runt,
    Glitch,
}

/// Where measurements look (v3): the whole screen, between the time
/// cursors (`t0`, `t1`, seconds from the trigger) or the zoom window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MeasureGate {
    pub mode: GateMode,
    pub t0: f64,
    pub t1: f64,
}

impl Default for MeasureGate {
    fn default() -> Self {
        MeasureGate {
            mode: GateMode::Screen,
            t0: -1e-4,
            t1: 1e-4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GateMode {
    #[default]
    Screen,
    Cursors,
    Zoom,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelSettings {
    pub enabled: bool,
    pub volts_per_div: f64,
    pub offset: f64,
    pub coupling: CouplingSel,
    pub probe: u8,
    pub invert: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CouplingSel {
    #[default]
    Dc,
    Ac,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Timebase {
    pub sec_per_div: f64,
    pub delay: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerMode {
    #[default]
    Auto,
    Normal,
    Single,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeSel {
    #[default]
    Rising,
    Falling,
}

/// Trigger type (v2). Every type except `decode` uses `level` and
/// `hysteresis` for its crossings unless it has its own thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerType {
    #[default]
    Edge,
    Pulse,
    Runt,
    Timeout,
    Slope,
    Decode,
}

/// Filter on the trigger path only (50 kHz).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerReject {
    #[default]
    #[serde(rename = "none")]
    Off,
    /// High-frequency reject: low-pass the trigger source.
    Hf,
    /// Low-frequency reject: high-pass the trigger source.
    Lf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Polarity {
    #[default]
    Positive,
    Negative,
}

/// Pulse-width condition: `lt` w < t1, `gt` w > t1, `within` t1 ≤ w ≤ t2,
/// `outside` w < t1 or w > t2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PulseCondition {
    Lt,
    #[default]
    Gt,
    Within,
    Outside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimeCondition {
    Lt,
    #[default]
    Gt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogicLevel {
    #[default]
    High,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecodeMatch {
    #[default]
    Any,
    Value,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PulseTrigger {
    pub polarity: Polarity,
    pub condition: PulseCondition,
    /// Seconds.
    pub t1: f64,
    /// Seconds (`within` / `outside` only).
    pub t2: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RuntTrigger {
    pub polarity: Polarity,
    /// Volts at the probe tip.
    pub low: f64,
    pub high: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TimeoutTrigger {
    pub polarity: LogicLevel,
    /// Seconds.
    pub time: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SlopeTrigger {
    pub edge: EdgeSel,
    pub low: f64,
    pub high: f64,
    pub condition: TimeCondition,
    pub time: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DecodeTrigger {
    pub lane: u8,
    #[serde(rename = "match")]
    pub match_: DecodeMatch,
    pub value: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TriggerSettings {
    pub mode: TriggerMode,
    /// 0 = CH1, 1 = CH2, 2 = MATH (v2).
    pub source: u8,
    pub edge: EdgeSel,
    pub level: f64,
    pub hysteresis: f64,
    pub position: f64,
    // v2 additions.
    #[serde(rename = "type")]
    pub kind: TriggerType,
    pub reject: TriggerReject,
    pub pulse: PulseTrigger,
    pub runt: RuntTrigger,
    pub timeout: TimeoutTrigger,
    pub slope: SlopeTrigger,
    pub decode: DecodeTrigger,
}

// ----- decoders (v2) ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecoderKind {
    #[default]
    Uart,
    I2c,
    Spi,
    /// v3
    Onewire,
    Ws2812,
    Nec,
    Pwm,
    Can,
    /// A sigrok decoder run by libsigrokdecode (v3); decoded on request.
    Sigrok,
}

/// A sigrok option value: the decoder's default fixes its type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SigrokValue {
    Int(i64),
    Float(f64),
    Str(String),
}

impl SigrokValue {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            SigrokValue::Int(v) => Some(*v),
            SigrokValue::Float(v) if v.is_finite() => Some(v.round() as i64),
            SigrokValue::Str(s) => s.trim().parse().ok(),
            SigrokValue::Float(_) => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            SigrokValue::Int(v) => Some(*v as f64),
            SigrokValue::Float(v) => v.is_finite().then_some(*v),
            SigrokValue::Str(s) => s.trim().parse().ok(),
        }
    }
}

impl std::fmt::Display for SigrokValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SigrokValue::Int(v) => write!(f, "{v}"),
            SigrokValue::Float(v) => write!(f, "{v}"),
            SigrokValue::Str(s) => f.write_str(s),
        }
    }
}

/// A lane running a sigrok decoder (v3).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SigrokSettings {
    /// Decoder id, e.g. "uart"; empty = none chosen.
    pub decoder: String,
    /// Decoder channel id → scope channel (0 or 1). Unmapped optional
    /// channels are left out.
    pub channels: std::collections::BTreeMap<String, u8>,
    /// Option id → value; missing options keep the decoder's default.
    pub options: std::collections::BTreeMap<String, SigrokValue>,
    /// A decoder stacked on the first (e.g. "eeprom24xx" on "i2c"); empty = none.
    pub stack: String,
    pub stack_options: std::collections::BTreeMap<String, SigrokValue>,
    /// Annotation row the lane shows (frontend only); empty = the first.
    pub row: String,
}

impl SigrokSettings {
    const MAX_ENTRIES: usize = 64;
    const MAX_TEXT: usize = 256;

    fn normalize(&mut self) {
        let text = |s: &mut String| {
            if s.len() > Self::MAX_TEXT {
                let mut n = Self::MAX_TEXT;
                while !s.is_char_boundary(n) {
                    n -= 1;
                }
                s.truncate(n);
            }
        };
        text(&mut self.decoder);
        text(&mut self.stack);
        text(&mut self.row);
        for c in self.channels.values_mut() {
            *c = (*c).min(1);
        }
        while self.channels.len() > Self::MAX_ENTRIES {
            self.channels.pop_last();
        }
        for m in [&mut self.options, &mut self.stack_options] {
            while m.len() > Self::MAX_ENTRIES {
                m.pop_last();
            }
            for v in m.values_mut() {
                if let SigrokValue::Str(s) = v {
                    text(s);
                }
                if matches!(v, SigrokValue::Float(f) if !f.is_finite()) {
                    *v = SigrokValue::Float(0.0);
                }
            }
        }
    }
}

/// Single-line decoders that need only the input channel (1-Wire, WS2812).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LineDecoderSettings {
    pub channel: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NecSettings {
    pub channel: u8,
    /// Marks are low (an IR receiver module's output).
    pub active_low: bool,
}

impl Default for NecSettings {
    fn default() -> Self {
        NecSettings {
            channel: 0,
            active_low: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PwmSettings {
    pub channel: u8,
    pub active_low: bool,
    /// Show pulse widths in µs (hobby servos) rather than duty and frequency
    /// (frontend only).
    pub servo: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CanSettings {
    pub channel: u8,
    /// Bits per second.
    pub bitrate: f64,
    /// Dominant is high (a line probed before an inverting stage).
    pub invert: bool,
}

impl Default for CanSettings {
    fn default() -> Self {
        CanSettings {
            channel: 0,
            bitrate: 500_000.0,
            invert: false,
        }
    }
}

/// How the frontend prints decoded values (frontend only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecodeFormat {
    #[default]
    Hex,
    Dec,
    Ascii,
    Bin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UartSettings {
    pub channel: u8,
    pub baud: f64,
    pub data_bits: u8,
    pub parity: Parity,
    /// 1, 1.5 or 2.
    pub stop_bits: f64,
    pub idle_low: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct I2cSettings {
    pub scl: u8,
    pub sda: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SpiSettings {
    pub clk: u8,
    pub data: u8,
    pub cpol: u8,
    pub cpha: u8,
    pub bits: u8,
    pub msb_first: bool,
    /// Idle gap that frames a word, seconds (no chip select on two channels).
    pub gap: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DecoderSettings {
    pub enabled: bool,
    pub kind: DecoderKind,
    /// Volts per channel; `None` = auto (midway between the levels).
    #[serde(with = "opt_pair")]
    pub threshold: [Option<f64>; 2],
    pub format: DecodeFormat,
    pub uart: UartSettings,
    pub i2c: I2cSettings,
    pub spi: SpiSettings,
    pub onewire: LineDecoderSettings,
    pub ws2812: LineDecoderSettings,
    pub nec: NecSettings,
    pub pwm: PwmSettings,
    pub can: CanSettings,
    pub sigrok: SigrokSettings,
}

impl DecoderSettings {
    /// The channels this lane reads.
    pub fn uses_channel(&self, ch: u8) -> bool {
        match self.kind {
            DecoderKind::Uart => self.uart.channel == ch,
            DecoderKind::I2c => self.i2c.scl == ch || self.i2c.sda == ch,
            DecoderKind::Spi => self.spi.clk == ch || self.spi.data == ch,
            DecoderKind::Onewire => self.onewire.channel == ch,
            DecoderKind::Ws2812 => self.ws2812.channel == ch,
            DecoderKind::Nec => self.nec.channel == ch,
            DecoderKind::Pwm => self.pwm.channel == ch,
            DecoderKind::Can => self.can.channel == ch,
            DecoderKind::Sigrok => self.sigrok.channels.values().any(|&c| c == ch),
        }
    }
}

/// `[Option<f64>; 2]` as `[number | null, number | null]` in JSON and
/// `[number | nan, …]` in TOML, whose arrays cannot hold a missing value.
mod opt_pair {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[Option<f64>; 2], s: S) -> Result<S::Ok, S::Error> {
        // serde_json writes a non-finite number as null; TOML writes nan.
        let a = [v[0].unwrap_or(f64::NAN), v[1].unwrap_or(f64::NAN)];
        serde::Serialize::serialize(&a, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[Option<f64>; 2], D::Error> {
        let v: [Option<f64>; 2] = Deserialize::deserialize(d)?;
        Ok(v.map(|x| x.filter(|f| f.is_finite())))
    }
}

// ----- analysis (v2) ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HistogramSettings {
    pub enabled: bool,
    /// 0 = CH1, 1 = CH2, 2 = MATH.
    pub source: u8,
    /// 16..=1024.
    pub bins: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EyeSettings {
    pub enabled: bool,
    pub source: u8,
    /// Bits per second; `None` = recovered automatically.
    pub bit_rate: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MaskSettings {
    pub enabled: bool,
    pub source: u8,
    /// Reference slot the mask is built from.
    pub reference: u8,
    /// Divisions.
    pub tolerance_x: f64,
    /// Divisions.
    pub tolerance_y: f64,
    pub stop_on_fail: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AnalysisSettings {
    pub histogram: HistogramSettings,
    /// Timing histogram of single periods (v3); `bins` 16..=1024.
    pub jitter: HistogramSettings,
    pub eye: EyeSettings,
    pub mask: MaskSettings,
    /// Component tester (v3).
    pub curve: CurveSettings,
}

/// What drives the component tester's series resistor (v3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CurveDrive {
    /// The scope's calibration output (0–2 V square at `calOutputHz`).
    #[default]
    Calibration,
    /// A sine from the sound card, started by the app.
    Sound,
    /// Anything else the user connects.
    External,
}

/// Component tester (v3): the part's I–V curve in XY. CH1 is across the
/// part, CH2 on the drive side of the series resistor `ohms`; the XY view
/// plots CH1 against CH2 − CH1 (the resistor's voltage, ∝ current).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CurveSettings {
    pub enabled: bool,
    /// Series resistor, 1 Ω – 10 MΩ.
    pub ohms: f64,
    pub drive: CurveDrive,
    /// Sound-card drive: 20 Hz – 20 kHz.
    pub tone_hz: f64,
    /// Sound-card drive: 0–1 of full scale.
    pub tone_level: f64,
}

impl Default for CurveSettings {
    fn default() -> Self {
        CurveSettings {
            enabled: false,
            ohms: 1000.0,
            drive: CurveDrive::Calibration,
            tone_hz: 100.0,
            tone_level: 0.5,
        }
    }
}

/// Zoom window (v2).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ZoomSettings {
    pub enabled: bool,
    /// Seconds from the trigger.
    pub center: f64,
    /// 2..=1000.
    pub factor: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcqMode {
    #[default]
    Normal,
    Average,
    Hires,
    Peak,
    /// Equivalent-time sampling (v2).
    Ets,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Acquisition {
    pub mode: AcqMode,
    pub averages: u32,
    pub sample_rate: Option<u32>,
    pub memory_depth: Option<u64>,
    pub history_budget_mb: u32,
    /// ETS interleave factor, 2..=64 (v2).
    pub ets_factor: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FftSettings {
    pub enabled: bool,
    pub source: u8,
    pub window: WindowSel,
    pub scale: FftScale,
    pub averages: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Display {
    pub columns: u32,
    pub interpolation: Interpolation,
    pub persistence: f64,
    pub xy: bool,
    pub fft: FftSettings,
    /// Zoom window (v2).
    pub zoom: ZoomSettings,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MathSettings {
    pub enabled: bool,
    pub op: MathOp,
    /// Used when `op` is `formula` (v3), e.g. `(CH1-CH2)*10`.
    pub formula: String,
    pub a: u8,
    pub b: u8,
    pub cutoff_hz: f64,
    pub volts_per_div: f64,
    pub offset: f64,
}

impl MathSettings {
    /// True if the math channel reads channel `ch` (0 or 1).
    pub fn uses(&self, ch: u8) -> bool {
        if self.op == MathOp::Formula {
            let name = if ch == 0 { "ch1" } else { "ch2" };
            return self.formula.to_ascii_lowercase().contains(name);
        }
        self.a == ch || (self.op.is_binary() && self.b == ch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasurementSel {
    pub kind: MeasureKind,
    pub channel: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

impl Default for ChannelSettings {
    fn default() -> Self {
        ChannelSettings {
            enabled: true,
            volts_per_div: 1.0,
            offset: 0.0,
            coupling: CouplingSel::Dc,
            probe: 1,
            invert: false,
        }
    }
}

impl Default for Timebase {
    fn default() -> Self {
        Timebase {
            sec_per_div: 1e-3,
            delay: 0.0,
        }
    }
}

impl Default for TriggerSettings {
    fn default() -> Self {
        TriggerSettings {
            mode: TriggerMode::Auto,
            source: 0,
            edge: EdgeSel::Rising,
            level: 0.0,
            hysteresis: 0.05,
            position: 0.5,
            kind: TriggerType::Edge,
            reject: TriggerReject::Off,
            pulse: PulseTrigger::default(),
            runt: RuntTrigger::default(),
            timeout: TimeoutTrigger::default(),
            slope: SlopeTrigger::default(),
            decode: DecodeTrigger::default(),
        }
    }
}

impl Default for PulseTrigger {
    fn default() -> Self {
        PulseTrigger {
            polarity: Polarity::Positive,
            condition: PulseCondition::Gt,
            t1: 1e-6,
            t2: 2e-6,
        }
    }
}

impl Default for RuntTrigger {
    fn default() -> Self {
        RuntTrigger {
            polarity: Polarity::Positive,
            low: 0.5,
            high: 2.5,
        }
    }
}

impl Default for TimeoutTrigger {
    fn default() -> Self {
        TimeoutTrigger {
            polarity: LogicLevel::High,
            time: 1e-3,
        }
    }
}

impl Default for SlopeTrigger {
    fn default() -> Self {
        SlopeTrigger {
            edge: EdgeSel::Rising,
            low: 0.5,
            high: 2.5,
            condition: TimeCondition::Gt,
            time: 1e-6,
        }
    }
}

impl Default for DecodeTrigger {
    fn default() -> Self {
        DecodeTrigger {
            lane: 0,
            match_: DecodeMatch::Any,
            value: 0,
        }
    }
}

impl Default for UartSettings {
    fn default() -> Self {
        UartSettings {
            channel: 0,
            baud: 9600.0,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1.0,
            idle_low: false,
        }
    }
}

impl Default for I2cSettings {
    fn default() -> Self {
        I2cSettings { scl: 0, sda: 1 }
    }
}

impl Default for SpiSettings {
    fn default() -> Self {
        SpiSettings {
            clk: 0,
            data: 1,
            cpol: 0,
            cpha: 0,
            bits: 8,
            msb_first: true,
            gap: 10e-6,
        }
    }
}

impl Default for DecoderSettings {
    fn default() -> Self {
        DecoderSettings {
            enabled: false,
            kind: DecoderKind::Uart,
            threshold: [None, None],
            format: DecodeFormat::Hex,
            uart: UartSettings::default(),
            i2c: I2cSettings::default(),
            spi: SpiSettings::default(),
            onewire: LineDecoderSettings::default(),
            ws2812: LineDecoderSettings::default(),
            nec: NecSettings::default(),
            pwm: PwmSettings::default(),
            can: CanSettings::default(),
            sigrok: SigrokSettings::default(),
        }
    }
}

impl Default for HistogramSettings {
    fn default() -> Self {
        HistogramSettings {
            enabled: false,
            source: 0,
            bins: 256,
        }
    }
}

impl Default for MaskSettings {
    fn default() -> Self {
        MaskSettings {
            enabled: false,
            source: 0,
            reference: 0,
            tolerance_x: 0.2,
            tolerance_y: 0.4,
            stop_on_fail: false,
        }
    }
}

impl Default for ZoomSettings {
    fn default() -> Self {
        ZoomSettings {
            enabled: false,
            center: 0.0,
            factor: 10.0,
        }
    }
}

impl Default for Acquisition {
    fn default() -> Self {
        Acquisition {
            mode: AcqMode::Normal,
            averages: 16,
            sample_rate: None,
            memory_depth: None,
            history_budget_mb: 256,
            ets_factor: 10,
        }
    }
}

impl Default for FftSettings {
    fn default() -> Self {
        FftSettings {
            enabled: false,
            source: 0,
            window: WindowSel::Hann,
            scale: FftScale::Db,
            averages: 1,
        }
    }
}

impl Default for Display {
    fn default() -> Self {
        Display {
            columns: 1600,
            interpolation: Interpolation::Sinc,
            persistence: 0.0,
            xy: false,
            fft: FftSettings::default(),
            zoom: ZoomSettings::default(),
        }
    }
}

impl Default for MathSettings {
    fn default() -> Self {
        MathSettings {
            enabled: false,
            op: MathOp::Add,
            formula: "(CH1-CH2)*10".to_string(),
            a: 0,
            b: 1,
            cutoff_hz: 1000.0,
            volts_per_div: 1.0,
            offset: 0.0,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        // Both channels start on a native range (1 V/div on x1), CH1 above
        // and CH2 below the centre line.
        let ch1 = ChannelSettings {
            offset: 2.0,
            ..ChannelSettings::default()
        };
        let ch2 = ChannelSettings {
            offset: -2.0,
            ..ChannelSettings::default()
        };
        Settings {
            channels: [ch1, ch2],
            timebase: Timebase::default(),
            trigger: TriggerSettings::default(),
            acquisition: Acquisition::default(),
            display: Display::default(),
            math: MathSettings::default(),
            decoders: std::array::from_fn(|_| DecoderSettings::default()),
            analysis: AnalysisSettings::default(),
            measure_table: [false; 3],
            measurements: vec![
                MeasurementSel {
                    kind: MeasureKind::Freq,
                    channel: 0,
                },
                MeasurementSel {
                    kind: MeasureKind::Vpp,
                    channel: 0,
                },
                MeasurementSel {
                    kind: MeasureKind::Vrms,
                    channel: 0,
                },
                MeasurementSel {
                    kind: MeasureKind::Freq,
                    channel: 1,
                },
                MeasurementSel {
                    kind: MeasureKind::Vpp,
                    channel: 1,
                },
            ],
            measure_stats: false,
            measure_gate: MeasureGate::default(),
            search: SearchSettings::default(),
            cal_output_hz: 1000,
            theme: Theme::Dark,
        }
    }
}

fn finite_or(v: f64, d: f64) -> f64 {
    if v.is_finite() { v } else { d }
}

/// Two finite thresholds, low first.
fn ordered(a: f64, b: f64) -> (f64, f64) {
    let (a, b) = (finite_or(a, 0.0), finite_or(b, 0.0));
    if a <= b { (a, b) } else { (b, a) }
}

impl Settings {
    /// Clamp every field to a valid range. Idempotent.
    pub fn normalized(mut self) -> Settings {
        for ch in &mut self.channels {
            ch.volts_per_div = finite_or(ch.volts_per_div, 1.0).clamp(1e-3, 100.0);
            ch.offset = finite_or(ch.offset, 0.0).clamp(-1000.0, 1000.0);
            ch.probe = if ch.probe >= 10 { 10 } else { 1 };
        }
        let tb = &mut self.timebase;
        tb.sec_per_div = finite_or(tb.sec_per_div, 1e-3).clamp(1e-8, 100.0);
        tb.delay = finite_or(tb.delay, 0.0).clamp(-1000.0, 1000.0);
        let t = &mut self.trigger;
        t.source = t.source.min(2);
        t.level = finite_or(t.level, 0.0);
        t.hysteresis = finite_or(t.hysteresis, 0.0).max(0.0);
        t.position = finite_or(t.position, 0.5).clamp(0.0, 1.0);
        let time = |v: f64, d: f64| finite_or(v, d).clamp(1e-9, 1000.0);
        t.pulse.t1 = time(t.pulse.t1, 1e-6);
        t.pulse.t2 = time(t.pulse.t2, 2e-6);
        if t.pulse.t2 < t.pulse.t1 {
            std::mem::swap(&mut t.pulse.t1, &mut t.pulse.t2);
        }
        (t.runt.low, t.runt.high) = ordered(t.runt.low, t.runt.high);
        t.timeout.time = time(t.timeout.time, 1e-3);
        (t.slope.low, t.slope.high) = ordered(t.slope.low, t.slope.high);
        t.slope.time = time(t.slope.time, 1e-6);
        t.decode.lane = t.decode.lane.min(1);
        for d in &mut self.decoders {
            d.threshold = d.threshold.map(|x| {
                x.filter(|v| v.is_finite())
                    .map(|v| v.clamp(-1000.0, 1000.0))
            });
            let u = &mut d.uart;
            u.channel = u.channel.min(1);
            u.baud = finite_or(u.baud, 9600.0).clamp(1.0, 50e6);
            u.data_bits = u.data_bits.clamp(5, 9);
            let sb = finite_or(u.stop_bits, 1.0);
            u.stop_bits = if sb < 1.25 {
                1.0
            } else if sb < 1.75 {
                1.5
            } else {
                2.0
            };
            d.i2c.scl = d.i2c.scl.min(1);
            d.i2c.sda = d.i2c.sda.min(1);
            d.onewire.channel = d.onewire.channel.min(1);
            d.ws2812.channel = d.ws2812.channel.min(1);
            d.nec.channel = d.nec.channel.min(1);
            d.pwm.channel = d.pwm.channel.min(1);
            d.can.channel = d.can.channel.min(1);
            d.can.bitrate = finite_or(d.can.bitrate, 500_000.0).clamp(1_000.0, 1e6);
            d.sigrok.normalize();
            let p = &mut d.spi;
            p.clk = p.clk.min(1);
            p.data = p.data.min(1);
            p.cpol = p.cpol.min(1);
            p.cpha = p.cpha.min(1);
            p.bits = p.bits.clamp(4, 32);
            p.gap = finite_or(p.gap, 10e-6).clamp(1e-9, 10.0);
        }
        let an = &mut self.analysis;
        an.histogram.source = an.histogram.source.min(2);
        an.histogram.bins = an.histogram.bins.clamp(16, 1024);
        an.jitter.bins = an.jitter.bins.clamp(16, 1024);
        an.jitter.source = an.jitter.source.min(2);
        an.eye.source = an.eye.source.min(1);
        an.eye.bit_rate = an
            .eye
            .bit_rate
            .filter(|r| r.is_finite() && *r > 0.0)
            .map(|r| r.clamp(1e-3, 1e9));
        an.mask.source = an.mask.source.min(1);
        an.mask.reference = an.mask.reference.min(3);
        an.mask.tolerance_x = finite_or(an.mask.tolerance_x, 0.2).clamp(0.0, 10.0);
        an.mask.tolerance_y = finite_or(an.mask.tolerance_y, 0.4).clamp(0.0, 8.0);
        an.curve.ohms = finite_or(an.curve.ohms, 1000.0).clamp(1.0, 10e6);
        an.curve.tone_hz = finite_or(an.curve.tone_hz, 100.0).clamp(20.0, 20_000.0);
        an.curve.tone_level = finite_or(an.curve.tone_level, 0.5).clamp(0.0, 1.0);
        let a = &mut self.acquisition;
        a.averages = a.averages.clamp(2, 256);
        a.sample_rate = a
            .sample_rate
            .and_then(|hz| SampleRate::from_hz(hz).map(|r| r.hz()));
        a.memory_depth = a.memory_depth.map(|d| d.clamp(1000, 100_000_000));
        a.history_budget_mb = a.history_budget_mb.clamp(16, 16_384);
        a.ets_factor = a.ets_factor.clamp(2, 64);
        let d = &mut self.display;
        d.columns = d.columns.clamp(64, 8192);
        d.persistence = finite_or(d.persistence, 0.0).max(-1.0);
        d.fft.source = d.fft.source.min(2);
        d.fft.averages = d.fft.averages.clamp(1, 256);
        d.zoom.center = finite_or(d.zoom.center, 0.0).clamp(-1000.0, 1000.0);
        d.zoom.factor = finite_or(d.zoom.factor, 10.0).clamp(2.0, 1000.0);
        let g = &mut self.measure_gate;
        let (t0, t1) = ordered(finite_or(g.t0, -1e-4), finite_or(g.t1, 1e-4));
        (g.t0, g.t1) = (t0.clamp(-1e4, 1e4), t1.clamp(-1e4, 1e4));
        let q = &mut self.search;
        q.source = q.source.min(2);
        q.level = finite_or(q.level, 0.0).clamp(-1e4, 1e4);
        q.level2 = finite_or(q.level2, 1.0).clamp(-1e4, 1e4);
        q.width = finite_or(q.width, 1e-6).clamp(1e-9, 1e3);
        let m = &mut self.math;
        m.a = m.a.min(1);
        m.b = m.b.min(1);
        m.cutoff_hz = finite_or(m.cutoff_hz, 1000.0).clamp(0.01, 1e8);
        m.volts_per_div = finite_or(m.volts_per_div, 1.0).clamp(1e-6, 1e6);
        if m.formula.len() > ripple_dsp::formula::MAX_LEN {
            let mut end = ripple_dsp::formula::MAX_LEN;
            while !m.formula.is_char_boundary(end) {
                end -= 1;
            }
            m.formula.truncate(end);
        }
        self.measurements.truncate(MAX_MEASUREMENTS);
        for s in &mut self.measurements {
            s.channel = s.channel.min(2);
        }
        self.cal_output_hz =
            CalOutput::nearest(self.cal_output_hz.clamp(32, 100_000)).map_or(1000, |c| c.hz());
        self
    }

    pub fn window_secs(&self) -> f64 {
        self.timebase.sec_per_div * DIVS_X
    }

    /// Roll mode: slow time base and not a single acquisition.
    pub fn roll(&self) -> bool {
        self.timebase.sec_per_div >= ROLL_THRESHOLD && self.trigger.mode != TriggerMode::Single
    }

    /// Whether CH2 has to be streamed.
    pub fn needs_ch2(&self) -> bool {
        let math_ch2 = self.math.enabled && self.math.uses(1);
        let an = &self.analysis;
        self.channels[1].enabled
            || math_ch2
            || self.display.xy
            || (self.trigger.source == 1 && !self.roll())
            || (self.trigger.source == 2 && math_ch2 && !self.roll())
            || self.decoders.iter().any(|d| d.enabled && d.uses_channel(1))
            || (an.histogram.enabled && an.histogram.source == 1)
            || (an.jitter.enabled && an.jitter.source == 1)
            || (self.search.enabled && self.search.source == 1)
            || (an.eye.enabled && an.eye.source == 1)
            || (an.mask.enabled && an.mask.source == 1)
            || !self.channels[0].enabled
            || self
                .measurements
                .iter()
                .any(|m| m.channel == 1 || m.kind.is_pair())
    }

    /// The hardware gain for a channel: the most sensitive gain whose range
    /// covers everything that can be on screen at this V/div and position.
    pub fn gain_for(&self, ch: usize) -> Gain {
        let c = &self.channels[ch];
        let probe = f64::from(c.probe.max(1));
        let half_span = DIVS_Y / 2.0 * c.volts_per_div + c.offset.abs();
        Gain::best_for((half_span / probe) as f32)
    }

    /// True when the channel's V/div is digital zoom, not a native range.
    pub fn digital_zoom(&self, ch: usize) -> bool {
        let c = &self.channels[ch];
        let v_div_input = (c.volts_per_div / f64::from(c.probe.max(1))) as f32;
        !self.gain_for(ch).is_native_volts_per_div(v_div_input)
    }

    /// The device configuration these settings need.
    pub fn device_config(&self) -> DeviceConfig {
        let channels = if self.needs_ch2() {
            ChannelCount::Two
        } else {
            ChannelCount::One
        };
        let rate = match self.acquisition.sample_rate.and_then(SampleRate::from_hz) {
            Some(r) if r.allows(channels) && !r.is_experimental() => r,
            Some(r) => SampleRate::at_most(f64::from(r.hz()), channels),
            None => {
                let target = self
                    .acquisition
                    .memory_depth
                    .map_or(DEFAULT_TARGET_SAMPLES, |d| d as f64);
                SampleRate::at_most(target / self.window_secs(), channels)
            }
        };
        let coupling = |c: &ChannelSettings| match c.coupling {
            CouplingSel::Dc => Coupling::Dc,
            CouplingSel::Ac => Coupling::Ac,
        };
        DeviceConfig {
            rate,
            channels,
            gain: [self.gain_for(0), self.gain_for(1)],
            coupling: [coupling(&self.channels[0]), coupling(&self.channels[1])],
            cal_output: CalOutput::nearest(self.cal_output_hz).unwrap_or(CalOutput::DEFAULT),
        }
        .sanitized()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn json_is_camel_case_and_roundtrips() {
        let s = Settings::default();
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"voltsPerDiv\""));
        assert!(j.contains("\"secPerDiv\""));
        assert!(j.contains("\"mode\":\"auto\""));
        assert_eq!(serde_json::from_str::<Settings>(&j).unwrap(), s);
        // Missing fields fall back to defaults (older settings files).
        let partial: Settings = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(partial.theme, Theme::Light);
        assert_eq!(partial.timebase, Timebase::default());
    }

    #[test]
    fn normalize_is_idempotent_and_clamps() {
        let mut s = Settings::default();
        s.channels[0].volts_per_div = f64::NAN;
        s.trigger.position = 4.0;
        s.cal_output_hz = 5;
        let n = s.normalized();
        assert_eq!(n.channels[0].volts_per_div, 1.0);
        assert_eq!(n.trigger.position, 1.0);
        assert_eq!(n.cal_output_hz, 32);
        assert_eq!(n.clone().normalized(), n);
    }

    /// A settings file written by v1 (before M7–M11) loads with v2 defaults.
    #[test]
    fn v1_json_loads_with_v2_defaults() {
        let v1 = r#"{
          "channels": [
            {"enabled": true, "voltsPerDiv": 0.5, "offset": 1.0, "coupling": "dc", "probe": 10, "invert": false},
            {"enabled": false, "voltsPerDiv": 1.0, "offset": -2.0, "coupling": "ac", "probe": 1, "invert": true}
          ],
          "timebase": {"secPerDiv": 0.0005, "delay": 0.0},
          "trigger": {"mode": "normal", "source": 1, "edge": "falling", "level": 0.3, "hysteresis": 0.05, "position": 0.25},
          "acquisition": {"mode": "average", "averages": 8, "sampleRate": null, "memoryDepth": 100000, "historyBudgetMb": 128},
          "display": {"columns": 1200, "interpolation": "linear", "persistence": 0.5, "xy": false,
                      "fft": {"enabled": true, "source": 2, "window": "hann", "scale": "db", "averages": 4}},
          "math": {"enabled": false, "op": "sub", "a": 0, "b": 1, "cutoffHz": 1000.0, "voltsPerDiv": 1.0, "offset": 0.0},
          "measurements": [{"kind": "freq", "channel": 0}],
          "measureStats": true,
          "calOutputHz": 1000,
          "theme": "light"
        }"#;
        let s: Settings = serde_json::from_str(v1).unwrap();
        assert_eq!(s.channels[0].probe, 10);
        assert_eq!(s.trigger.mode, TriggerMode::Normal);
        assert_eq!(s.trigger.position, 0.25);
        assert_eq!(s.trigger.kind, TriggerType::Edge);
        assert_eq!(s.trigger.reject, TriggerReject::Off);
        assert_eq!(s.trigger.pulse, PulseTrigger::default());
        assert_eq!(s.decoders, Settings::default().decoders);
        assert_eq!(s.analysis, AnalysisSettings::default());
        assert_eq!(s.display.zoom, ZoomSettings::default());
        assert_eq!(s.acquisition.ets_factor, 10);
        assert_eq!(s.acquisition.memory_depth, Some(100_000));
        assert_eq!(s.clone().normalized().normalized(), s.clone().normalized());
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn v2_json_names_match_ipc() {
        let mut s = Settings::default();
        s.decoders[1].threshold = [Some(1.5), None];
        s.acquisition.mode = AcqMode::Ets;
        let j = serde_json::to_string(&s).unwrap();
        for key in [
            "\"type\":\"edge\"",
            "\"reject\":\"none\"",
            "\"pulse\":{\"polarity\":\"positive\",\"condition\":\"gt\",\"t1\":",
            "\"runt\":{\"polarity\":\"positive\",\"low\":",
            "\"timeout\":{\"polarity\":\"high\",\"time\":",
            "\"slope\":{\"edge\":\"rising\",\"low\":",
            "\"decode\":{\"lane\":0,\"match\":\"any\",\"value\":0}",
            "\"threshold\":[1.5,null]",
            "\"dataBits\":8",
            "\"stopBits\":1.0",
            "\"idleLow\":false",
            "\"i2c\":{\"scl\":0,\"sda\":1}",
            "\"msbFirst\":true",
            "\"histogram\":{\"enabled\":false,\"source\":0,\"bins\":256}",
            "\"bitRate\":null",
            "\"toleranceX\":",
            "\"stopOnFail\":false",
            "\"zoom\":{\"enabled\":false,\"center\":0.0,\"factor\":10.0}",
            "\"mode\":\"ets\"",
            "\"etsFactor\":10",
            "\"format\":\"hex\"",
            "\"kind\":\"uart\"",
        ] {
            assert!(j.contains(key), "missing {key} in {j}");
        }
        assert_eq!(serde_json::from_str::<Settings>(&j).unwrap(), s);
    }

    #[test]
    fn normalize_clamps_v2_ranges() {
        let mut s = Settings::default();
        s.trigger.source = 7;
        s.trigger.pulse.t1 = 5e-6;
        s.trigger.pulse.t2 = 1e-6;
        s.trigger.runt.low = 3.0;
        s.trigger.runt.high = 1.0;
        s.trigger.timeout.time = -1.0;
        s.trigger.decode.lane = 9;
        s.decoders[0].uart.data_bits = 12;
        s.decoders[0].uart.stop_bits = 1.6;
        s.decoders[0].spi.bits = 1;
        s.decoders[0].threshold = [Some(f64::INFINITY), Some(2.0)];
        s.analysis.histogram.bins = 5000;
        s.analysis.eye.bit_rate = Some(-3.0);
        s.analysis.mask.reference = 9;
        s.analysis.mask.tolerance_y = 100.0;
        s.display.zoom.factor = 1.0;
        s.acquisition.ets_factor = 1000;
        let n = s.normalized();
        assert_eq!(n.trigger.source, 2);
        assert_eq!((n.trigger.pulse.t1, n.trigger.pulse.t2), (1e-6, 5e-6));
        assert_eq!((n.trigger.runt.low, n.trigger.runt.high), (1.0, 3.0));
        assert_eq!(n.trigger.timeout.time, 1e-9);
        assert_eq!(n.trigger.decode.lane, 1);
        assert_eq!(n.decoders[0].uart.data_bits, 9);
        assert_eq!(n.decoders[0].uart.stop_bits, 1.5);
        assert_eq!(n.decoders[0].spi.bits, 4);
        assert_eq!(n.decoders[0].threshold, [None, Some(2.0)]);
        assert_eq!(n.analysis.histogram.bins, 1024);
        assert_eq!(n.analysis.eye.bit_rate, None);
        assert_eq!(n.analysis.mask.reference, 3);
        assert_eq!(n.analysis.mask.tolerance_y, 8.0);
        assert_eq!(n.display.zoom.factor, 2.0);
        assert_eq!(n.acquisition.ets_factor, 64);
        assert_eq!(n.clone().normalized(), n);
    }

    #[test]
    fn decoder_on_ch2_streams_ch2() {
        let mut s = Settings::default();
        s.channels[1].enabled = false;
        s.measurements.clear();
        assert!(!s.needs_ch2());
        s.decoders[0].enabled = true;
        s.decoders[0].kind = DecoderKind::I2c;
        assert!(s.needs_ch2());
    }

    #[test]
    fn defaults_are_native_ranges() {
        let s = Settings::default();
        assert!(!s.digital_zoom(0) && !s.digital_zoom(1));
    }

    #[test]
    fn gain_and_zoom() {
        let mut s = Settings::default();
        s.channels[0].offset = 0.0;
        s.channels[0].volts_per_div = 1.0; // ±4 V → x1 (±5.12)
        assert_eq!(s.gain_for(0), Gain::X1);
        s.channels[0].volts_per_div = 0.1; // ±0.4 V → x10
        assert_eq!(s.gain_for(0), Gain::X10);
        assert!(!s.digital_zoom(0)); // ±0.4 of ±0.512: native
        s.channels[0].volts_per_div = 0.02;
        assert!(s.digital_zoom(0)); // ±0.08 of ±0.512: zoom
        s.channels[0].probe = 10;
        s.channels[0].volts_per_div = 1.0; // 0.1 V/div at input
        assert_eq!(s.gain_for(0), Gain::X10);
    }

    #[test]
    fn single_channel_unlocks_fast_rates() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-6;
        s.measurements.clear();
        assert_eq!(s.device_config().rate.hz(), 15_000_000);
        s.channels[1].enabled = false;
        assert_eq!(s.device_config().channels, ChannelCount::One);
        assert_eq!(s.device_config().rate.hz(), 30_000_000);
    }

    #[test]
    fn auto_rate_tracks_timebase() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3; // 10 ms window → 1M samples → 100 MS/s capped
        assert_eq!(s.device_config().rate.hz(), 15_000_000);
        s.timebase.sec_per_div = 1.0; // 10 s window → 100 kS/s
        assert_eq!(s.device_config().rate.hz(), 100_000);
    }
}
