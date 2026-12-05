//! Turns a full-resolution `Record` into a display frame (docs/IPC.md) and
//! computes measurements. Owns every buffer it needs; after the first few
//! frames at a given size nothing allocates.

use crate::capture::Record;
use crate::settings::{
    AcqMode, ChannelSettings, CouplingSel, DIVS_X, FftScale, MeasureKind, Settings, WindowSel,
};
use crate::status::{MeasureStats, MeasurementValue};
use ripple_core::calibration::{Calibration, VoltLut};
use ripple_core::frame::{self, FrameHeader, FrameWriter, SectionKind};
use ripple_core::hw::Gain;
use ripple_dsp::decimate;
use ripple_dsp::fft::{Averaging, Spectrum};
use ripple_dsp::math::{self, FilterOrder, MathConfig, WaveformAverager};
use ripple_dsp::measure::{self, Analysis, Stats};
use ripple_dsp::xy::xy_decimate;

/// Most points sent for XY mode.
const XY_POINTS: usize = 4096;
/// Largest FFT.
const FFT_MAX: usize = 65_536;

/// A stored reference waveform.
#[derive(Debug, Clone)]
pub struct Reference {
    pub volts: Vec<f32>,
    pub rate_hz: f64,
    pub trigger_index: f64,
}

/// Visible window in record sample indices.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub start: f64,
    pub len: f64,
    pub dt: f64,
    pub trigger_index: f64,
}

impl View {
    pub fn new(settings: &Settings, rate_hz: f64, trigger_index: f64, roll: bool) -> View {
        let len = (settings.window_secs() * rate_hz).max(2.0);
        let (position, delay) = if roll {
            (1.0, 0.0)
        } else {
            (settings.trigger.position, settings.timebase.delay)
        };
        let pre = position * len - delay * rate_hz;
        View {
            start: trigger_index - pre,
            len,
            dt: 1.0 / rate_hz,
            trigger_index,
        }
    }

    /// Integer sample range of the view clamped to `0..n`.
    pub fn range(&self, n: usize) -> std::ops::Range<usize> {
        let a = self.start.floor().max(0.0) as usize;
        let b = (self.start + self.len).ceil().max(0.0) as usize;
        a.min(n)..b.min(n)
    }
}

/// Per-frame outputs other than the encoded bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameInfo {
    pub clipping: [bool; 2],
}

pub struct Renderer {
    writer: FrameWriter,
    min: [Vec<f32>; 5],
    max: [Vec<f32>; 5],
    volts: [Vec<f32>; 2],
    volts_ok: [bool; 2],
    math: Vec<f32>,
    tmp: Vec<f32>,
    samples: Vec<f32>,
    spectrum: Option<(usize, WindowSel, Spectrum)>,
    fft_out: Vec<f32>,
    averagers: [Option<WaveformAverager>; 2],
    xy: Vec<f32>,
    pub references: [Option<Reference>; 2],
    stats: Vec<Stats>,
    pub measurements: Vec<MeasurementValue>,
    seq: u64,
}

impl Default for Renderer {
    fn default() -> Self {
        Renderer::new()
    }
}

impl Renderer {
    pub fn new() -> Renderer {
        Renderer {
            writer: FrameWriter::new(),
            min: Default::default(),
            max: Default::default(),
            volts: Default::default(),
            volts_ok: [false; 2],
            math: Vec::new(),
            tmp: Vec::new(),
            samples: Vec::new(),
            spectrum: None,
            fft_out: Vec::new(),
            averagers: [None, None],
            xy: vec![0.0; XY_POINTS * 2],
            references: [None, None],
            stats: Vec::new(),
            measurements: Vec::new(),
            seq: 0,
        }
    }

    /// Forget averaging and statistics (after a settings or segment change).
    pub fn reset_accumulators(&mut self) {
        self.averagers = [None, None];
        for s in &mut self.stats {
            s.reset();
        }
        if let Some((_, _, sp)) = &mut self.spectrum {
            sp.reset();
        }
    }

    pub fn reset_stats(&mut self) {
        for s in &mut self.stats {
            s.reset();
        }
    }

    /// Volts-per-code table for one channel of `rec`.
    pub fn lut(rec: &Record, cal: &Calibration, ch: usize, cs: &ChannelSettings) -> VoltLut {
        let gain = rec.config.map_or(Gain::X1, |c| c.gain[ch]);
        let rate = rec.config.map_or(1_000_000, |c| c.rate.hz());
        VoltLut::new(cal.get(ch, gain), gain, rate, f32::from(cs.probe.max(1)))
    }

    fn needs_volts(settings: &Settings, ch: usize) -> bool {
        let c = &settings.channels[ch];
        c.invert
            || c.coupling == CouplingSel::Ac
            || matches!(settings.acquisition.mode, AcqMode::Average | AcqMode::Hires)
    }

    /// Convert channel `ch` of `rec` to display volts (probe, invert, software
    /// AC coupling and averaging applied) into `self.volts[ch]`.
    fn ensure_volts(&mut self, rec: &Record, cal: &Calibration, settings: &Settings, ch: usize) {
        if self.volts_ok[ch] || ch >= rec.channels {
            return;
        }
        let cs = &settings.channels[ch];
        let lut = Self::lut(rec, cal, ch, cs);
        let raw = &rec.data[ch];
        let v = &mut self.volts[ch];
        v.clear();
        v.extend(raw.iter().map(|&r| lut.volts(r)));
        let valid = &mut v[rec.valid_from.min(raw.len())..];
        if cs.coupling == CouplingSel::Ac && !valid.is_empty() {
            math::remove_dc(valid);
        }
        if cs.invert {
            for x in valid.iter_mut() {
                *x = -*x;
            }
        }
        if settings.acquisition.mode == AcqMode::Average && !rec.roll {
            let n = settings.acquisition.averages;
            let avg = self.averagers[ch].get_or_insert_with(|| WaveformAverager::new(n));
            avg.set_averages(n);
            if avg.average().len() != v.len() && avg.count() > 0 {
                avg.reset();
            }
            let out = avg.push(v);
            self.tmp.clear();
            self.tmp.extend_from_slice(out);
            v.clear();
            v.extend_from_slice(&self.tmp);
        }
        self.volts_ok[ch] = true;
    }

    /// Render `rec` into a frame. Returns the encoded bytes and frame info.
    pub fn render(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        flags: u16,
        measure_now: bool,
    ) -> (&[u8], FrameInfo) {
        self.volts_ok = [false; 2];
        let columns = settings.display.columns as usize;
        let rate = rec.rate_hz();
        let view = View::new(settings, rate, rec.trigger_index, rec.roll);
        let mut info = FrameInfo::default();
        self.seq += 1;
        let header = FrameHeader {
            flags,
            seq: self.seq,
            t_start: (view.start - view.trigger_index + 0.5 * view.len / columns as f64) * view.dt,
            t_step: view.len / columns as f64 * view.dt,
            columns: columns as u32,
            sample_rate: rate,
            record_len: (rec.len() - rec.valid_from) as u64,
        };
        let samples_per_column = view.len / columns as f64;
        for buf in self.min.iter_mut().chain(self.max.iter_mut()) {
            buf.resize(columns, f32::NAN);
        }
        self.writer.begin(&header);
        if rec.is_empty() || rec.config.is_none() {
            return (self.writer.finish(), info);
        }
        let vf = rec.valid_from;
        let interp = settings.display.interpolation;

        // Clipping over the visible part of each channel.
        for ch in 0..rec.channels {
            let r = view.range(rec.len());
            let r = r.start.max(vf)..r.end.max(vf);
            if !r.is_empty() {
                let (lo, hi) = decimate::raw_minmax(&rec.data[ch][r]);
                info.clipping[ch] = lo == 0 || hi == 255;
            }
        }

        // Channel traces.
        for ch in 0..rec.channels {
            if !settings.channels[ch].enabled {
                continue;
            }
            let interpolated;
            if Self::needs_volts(settings, ch) {
                self.ensure_volts(rec, cal, settings, ch);
                let v = &self.volts[ch][vf..];
                interpolated =
                    if settings.acquisition.mode == AcqMode::Hires && samples_per_column >= 2.0 {
                        let k = (samples_per_column.floor() as usize).clamp(2, 256);
                        self.tmp.resize(v.len() / k + 1, 0.0);
                        let n = math::hires_f32(v, k, &mut self.tmp);
                        let k = k as f64;
                        decimate::trace_f32(
                            &self.tmp[..n],
                            (view.start - vf as f64) / k,
                            view.len / k,
                            interp,
                            &mut self.min[ch],
                            &mut self.max[ch],
                        )
                    } else {
                        decimate::trace_f32(
                            v,
                            view.start - vf as f64,
                            view.len,
                            interp,
                            &mut self.min[ch],
                            &mut self.max[ch],
                        )
                    };
                if interpolated {
                    decimate::samples_f32(
                        v,
                        view.start - vf as f64,
                        view.len,
                        (vf as f64 - view.trigger_index) * view.dt,
                        view.dt,
                        &mut self.samples,
                    );
                }
            } else {
                let lut = Self::lut(rec, cal, ch, &settings.channels[ch]);
                let raw = &rec.data[ch][vf..];
                interpolated = decimate::trace_u8(
                    raw,
                    &lut,
                    view.start - vf as f64,
                    view.len,
                    interp,
                    &mut self.min[ch],
                    &mut self.max[ch],
                );
                if interpolated {
                    decimate::samples_u8(
                        raw,
                        &lut,
                        view.start - vf as f64,
                        view.len,
                        (vf as f64 - view.trigger_index) * view.dt,
                        view.dt,
                        &mut self.samples,
                    );
                }
            }
            self.writer.section(
                SectionKind::Trace,
                ch as u8,
                0,
                &[&self.min[ch], &self.max[ch]],
            );
            if interpolated && !self.samples.is_empty() {
                self.writer
                    .section(SectionKind::Samples, ch as u8, 0, &[&self.samples]);
            }
        }

        // Math channel.
        let m = settings.math;
        if m.enabled {
            let (a, b) = (m.a as usize, m.b as usize);
            if a < rec.channels && b < rec.channels {
                self.ensure_volts(rec, cal, settings, a);
                self.ensure_volts(rec, cal, settings, b);
                let n = self.volts[a].len();
                self.math.resize(n, 0.0);
                let cfg = MathConfig {
                    op: m.op,
                    cutoff_hz: m.cutoff_hz,
                    order: FilterOrder::default(),
                };
                math::compute(
                    &cfg,
                    &self.volts[a],
                    &self.volts[b],
                    view.dt,
                    &mut self.math,
                );
                decimate::trace_f32(
                    &self.math[vf..],
                    view.start - vf as f64,
                    view.len,
                    interp,
                    &mut self.min[2],
                    &mut self.max[2],
                );
                self.writer.section(
                    SectionKind::Trace,
                    frame::channel::MATH,
                    0,
                    &[&self.min[2], &self.max[2]],
                );
            }
        }

        // References, drawn on the current time base.
        for slot in 0..2 {
            if let Some(r) = &self.references[slot] {
                let rv = View::new(settings, r.rate_hz, r.trigger_index, false);
                let k = 3 + slot;
                decimate::trace_f32(
                    &r.volts,
                    rv.start,
                    rv.len,
                    interp,
                    &mut self.min[k],
                    &mut self.max[k],
                );
                self.writer.section(
                    SectionKind::Trace,
                    frame::channel::REF_BASE + slot as u8,
                    0,
                    &[&self.min[k], &self.max[k]],
                );
            }
        }

        // XY.
        if settings.display.xy && rec.channels == 2 {
            self.ensure_volts(rec, cal, settings, 0);
            self.ensure_volts(rec, cal, settings, 1);
            let r = view.range(rec.len());
            let r = r.start.max(vf)..r.end.max(vf);
            let n = xy_decimate(&self.volts[0][r.clone()], &self.volts[1][r], &mut self.xy);
            self.writer
                .section(SectionKind::Xy, 0, 0, &[&self.xy[..n * 2]]);
        }

        // Spectrum.
        let fs = settings.display.fft;
        if fs.enabled {
            let src = fs.source as usize;
            let have = if src == 2 {
                m.enabled && !self.math.is_empty()
            } else {
                src < rec.channels
            };
            if have {
                if src < 2 {
                    self.ensure_volts(rec, cal, settings, src);
                }
                let r = view.range(rec.len());
                let r = r.start.max(vf)..r.end.max(vf);
                let avail = r.len();
                if avail >= 64 {
                    // Largest power of two that fits in the visible samples.
                    let lim = avail.min(FFT_MAX);
                    let n = 1usize << (usize::BITS - 1 - lim.leading_zeros());
                    let rebuild = !matches!(&self.spectrum, Some((sn, sw, _)) if *sn == n && *sw == fs.window);
                    if rebuild {
                        self.spectrum = Some((n, fs.window, Spectrum::new(n, fs.window)));
                    }
                    if let Some((_, _, sp)) = &mut self.spectrum {
                        sp.set_scale(fs.scale);
                        sp.set_averaging(if fs.averages > 1 {
                            Averaging::Exponential(fs.averages)
                        } else {
                            Averaging::None
                        });
                        let data = if src == 2 {
                            &self.math[r]
                        } else {
                            &self.volts[src][r]
                        };
                        let df = (rate / n as f64) as f32;
                        let mags = sp.process(data, rate);
                        self.fft_out.clear();
                        self.fft_out.push(0.0);
                        self.fft_out.push(df);
                        self.fft_out.extend_from_slice(mags);
                        let flag = if fs.scale == FftScale::Db {
                            frame::SPECTRUM_DB
                        } else {
                            0
                        };
                        self.writer.section(
                            SectionKind::Spectrum,
                            fs.source,
                            flag,
                            &[&self.fft_out],
                        );
                    }
                }
            }
        }

        if measure_now {
            self.measure(rec, cal, settings, &view);
        }
        (self.writer.finish(), info)
    }

    fn measure(&mut self, rec: &Record, cal: &Calibration, settings: &Settings, view: &View) {
        let sel = &settings.measurements;
        if self.stats.len() != sel.len() {
            self.stats = (0..sel.len()).map(|_| Stats::new()).collect();
        }
        self.measurements.clear();
        let vf = rec.valid_from;
        let r = view.range(rec.len());
        let r = r.start.max(vf)..r.end.max(vf);
        let mut analysis: [Option<Analysis>; 3] = [None, None, None];
        for (i, s) in sel.iter().enumerate() {
            let ch = s.channel as usize;
            let unavailable = (ch < 2 && ch >= rec.channels)
                || (ch == 2 && (!settings.math.enabled || self.math.len() < r.end));
            let value = if unavailable {
                None
            } else if s.kind.is_pair() {
                let other = 1 - ch.min(1);
                if ch < 2 && other < rec.channels {
                    self.ensure_volts(rec, cal, settings, ch);
                    self.ensure_volts(rec, cal, settings, other);
                    let (a, b) = (&self.volts[ch][r.clone()], &self.volts[other][r.clone()]);
                    measure::measure_pair(s.kind, a, b, view.dt)
                } else {
                    None
                }
            } else {
                if analysis[ch].is_none() {
                    if ch < 2 {
                        self.ensure_volts(rec, cal, settings, ch);
                    }
                    let data = if ch == 2 {
                        &self.math[r.clone()]
                    } else {
                        &self.volts[ch][r.clone()]
                    };
                    analysis[ch] = Some(Analysis::new(data, view.dt));
                }
                analysis[ch].as_ref().and_then(|a| a.get(s.kind))
            };
            let stats = &mut self.stats[i];
            if let Some(v) = value {
                stats.push(v);
            }
            let st = if settings.measure_stats && stats.count() > 0 {
                Some(MeasureStats {
                    min: stats.min().unwrap_or(f64::NAN),
                    max: stats.max().unwrap_or(f64::NAN),
                    mean: stats.mean().unwrap_or(f64::NAN),
                    std: stats.std().unwrap_or(0.0),
                    count: stats.count(),
                })
            } else {
                None
            };
            self.measurements.push(MeasurementValue {
                kind: s.kind,
                channel: s.channel,
                value: value.filter(|v| v.is_finite()),
                unit: MeasureKind::unit(s.kind),
                stats: st,
            });
        }
    }

    /// Store channel `ch` of `rec` (display volts) as reference `slot`.
    pub fn set_reference(
        &mut self,
        slot: usize,
        rec: Option<(&Record, &Calibration, &Settings, usize)>,
    ) {
        if slot >= self.references.len() {
            return;
        }
        self.references[slot] = rec.and_then(|(rec, cal, settings, ch)| {
            self.volts_ok = [false; 2];
            let volts = if ch == 2 {
                self.math.clone()
            } else if ch < rec.channels {
                self.ensure_volts(rec, cal, settings, ch);
                self.volts[ch].clone()
            } else {
                return None;
            };
            Some(Reference {
                volts,
                rate_hz: rec.rate_hz(),
                trigger_index: rec.trigger_index,
            })
        });
    }

    /// Window width in seconds for convenience.
    pub fn window_secs(settings: &Settings) -> f64 {
        settings.timebase.sec_per_div * DIVS_X
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::capture::MARGIN;
    use ripple_core::hw::{ChannelCount, DeviceConfig, SampleRate};

    fn sine_record(freq: f64, vpp: f64, rate: u32, n: usize) -> Record {
        let cfg = DeviceConfig {
            rate: SampleRate::from_hz(rate).unwrap(),
            channels: ChannelCount::Two,
            ..Default::default()
        };
        let code = |v: f64| (128.0 + v * 25.0).round().clamp(0.0, 255.0) as u8;
        let ch1: Vec<u8> = (0..n)
            .map(|i| {
                code(
                    vpp / 2.0
                        * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(rate)).sin(),
                )
            })
            .collect();
        let ch2 = vec![128u8; n];
        Record {
            data: [ch1, ch2],
            channels: 2,
            config: Some(cfg),
            trigger_index: n as f64 / 2.0,
            triggered: true,
            ..Default::default()
        }
    }

    #[test]
    fn frame_has_traces_and_measurements() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3; // 10 ms window
        s.display.columns = 1000;
        s.display.fft.enabled = true;
        let rec = sine_record(1000.0, 4.0, 1_000_000, 10_000 + 2 * MARGIN + 1);
        let mut r = Renderer::new();
        let (bytes, info) = r.render(
            &rec,
            &Calibration::default(),
            &s,
            frame::flags::TRIGGERED,
            true,
        );
        let (h, sections) = frame::decode(bytes).unwrap();
        assert_eq!(h.columns, 1000);
        assert!((h.t_step - 1e-5).abs() < 1e-9);
        assert!(
            sections
                .iter()
                .any(|x| x.kind == SectionKind::Trace as u8 && x.channel == 0)
        );
        assert!(
            sections
                .iter()
                .any(|x| x.kind == SectionKind::Spectrum as u8)
        );
        assert!(!info.clipping[0]);
        let freq = r
            .measurements
            .iter()
            .find(|m| m.kind == MeasureKind::Freq && m.channel == 0)
            .unwrap();
        assert!(
            (freq.value.unwrap() - 1000.0).abs() < 2.0,
            "{:?}",
            freq.value
        );
        let vpp = r
            .measurements
            .iter()
            .find(|m| m.kind == MeasureKind::Vpp && m.channel == 0)
            .unwrap();
        assert!((vpp.value.unwrap() - 4.0).abs() < 0.1);
    }

    #[test]
    fn clipping_detected() {
        let s = Settings::default();
        let rec = sine_record(1000.0, 20.0, 1_000_000, 10_033);
        let mut r = Renderer::new();
        let (_, info) = r.render(&rec, &Calibration::default(), &s, 0, false);
        assert!(info.clipping[0]);
    }

    #[test]
    fn zoomed_in_sends_samples() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-6; // 10 µs at 1 MS/s = 10 samples
        let rec = sine_record(50_000.0, 2.0, 1_000_000, 1000);
        let mut r = Renderer::new();
        let (bytes, _) = r.render(&rec, &Calibration::default(), &s, 0, false);
        let (_, sections) = frame::decode(bytes).unwrap();
        assert!(
            sections
                .iter()
                .any(|x| x.kind == SectionKind::Samples as u8)
        );
    }
}
