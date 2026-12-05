//! User-facing settings, mirrored in TypeScript (`docs/IPC.md`, "Settings").

use ripple_core::hw::{CalOutput, ChannelCount, Coupling, DeviceConfig, Gain, SampleRate};
use serde::{Deserialize, Serialize};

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
    pub measurements: Vec<MeasurementSel>,
    pub measure_stats: bool,
    pub cal_output_hz: u32,
    pub theme: Theme,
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TriggerSettings {
    pub mode: TriggerMode,
    pub source: u8,
    pub edge: EdgeSel,
    pub level: f64,
    pub hysteresis: f64,
    pub position: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AcqMode {
    #[default]
    Normal,
    Average,
    Hires,
    Peak,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Acquisition {
    pub mode: AcqMode,
    pub averages: u32,
    pub sample_rate: Option<u32>,
    pub memory_depth: Option<u64>,
    pub history_budget_mb: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpolation {
    #[default]
    Sinc,
    Linear,
    Dots,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowSel {
    #[default]
    Hann,
    Hamming,
    Blackman,
    Flattop,
    Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FftScale {
    #[default]
    Db,
    Linear,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MathOp {
    #[default]
    Add,
    Sub,
    Mul,
    Div,
    Integrate,
    Differentiate,
    Lowpass,
    Highpass,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MathSettings {
    pub enabled: bool,
    pub op: MathOp,
    pub a: u8,
    pub b: u8,
    pub cutoff_hz: f64,
    pub volts_per_div: f64,
    pub offset: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeasureKind {
    Vpp,
    Vmax,
    Vmin,
    Vmean,
    Vrms,
    Vamp,
    Vtop,
    Vbase,
    Freq,
    Period,
    Duty,
    Rise,
    Fall,
    Pwidth,
    Nwidth,
    Phase,
    Delay,
}

impl MeasureKind {
    pub fn unit(self) -> &'static str {
        use MeasureKind::*;
        match self {
            Vpp | Vmax | Vmin | Vmean | Vrms | Vamp | Vtop | Vbase => "V",
            Freq => "Hz",
            Period | Rise | Fall | Pwidth | Nwidth | Delay => "s",
            Duty => "%",
            Phase => "°",
        }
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
        }
    }
}

impl Default for MathSettings {
    fn default() -> Self {
        MathSettings {
            enabled: false,
            op: MathOp::Add,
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
        let ch2 = ChannelSettings::default();
        Settings {
            channels: [ChannelSettings::default(), ch2],
            timebase: Timebase::default(),
            trigger: TriggerSettings::default(),
            acquisition: Acquisition::default(),
            display: Display::default(),
            math: MathSettings::default(),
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
            cal_output_hz: 1000,
            theme: Theme::Dark,
        }
    }
}

fn finite_or(v: f64, d: f64) -> f64 {
    if v.is_finite() { v } else { d }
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
        t.source = t.source.min(1);
        t.level = finite_or(t.level, 0.0);
        t.hysteresis = finite_or(t.hysteresis, 0.0).max(0.0);
        t.position = finite_or(t.position, 0.5).clamp(0.0, 1.0);
        let a = &mut self.acquisition;
        a.averages = a.averages.clamp(2, 256);
        a.sample_rate = a
            .sample_rate
            .and_then(|hz| SampleRate::from_hz(hz).map(|r| r.hz()));
        a.memory_depth = a.memory_depth.map(|d| d.clamp(1000, 100_000_000));
        a.history_budget_mb = a.history_budget_mb.clamp(16, 16_384);
        let d = &mut self.display;
        d.columns = d.columns.clamp(64, 8192);
        d.persistence = finite_or(d.persistence, 0.0).max(-1.0);
        d.fft.source = d.fft.source.min(2);
        d.fft.averages = d.fft.averages.clamp(1, 256);
        let m = &mut self.math;
        m.a = m.a.min(1);
        m.b = m.b.min(1);
        m.cutoff_hz = finite_or(m.cutoff_hz, 1000.0).clamp(0.01, 1e8);
        m.volts_per_div = finite_or(m.volts_per_div, 1.0).clamp(1e-6, 1e6);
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
        let math_ch2 = self.math.enabled && (self.math.a == 1 || self.math.b == 1);
        self.channels[1].enabled
            || math_ch2
            || self.display.xy
            || (self.trigger.source == 1 && !self.roll())
            || !self.channels[0].enabled
            || self.measurements.iter().any(|m| {
                m.channel == 1 || matches!(m.kind, MeasureKind::Phase | MeasureKind::Delay)
            })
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

    #[test]
    fn gain_and_zoom() {
        let mut s = Settings::default();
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
