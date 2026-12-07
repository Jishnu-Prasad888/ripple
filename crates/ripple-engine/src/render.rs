//! Turns a full-resolution `Record` into a display frame (docs/IPC.md) and
//! computes measurements. Owns every buffer it needs; after the first few
//! frames at a given size nothing allocates.

use crate::capture::Record;
use crate::decoding::{self, DecoderSpec, Lane};
use crate::settings::{
    AcqMode, ChannelSettings, CouplingSel, DIVS_X, FftScale, GateMode, MeasureKind, SearchEdge,
    SearchKind, Settings, WindowSel,
};
use crate::status::{MeasureStats, MeasurementValue};
use ripple_core::calibration::{Calibration, VoltLut};
use ripple_core::frame::{self, FrameHeader, FrameWriter, SectionKind};
use ripple_core::hw::Gain;
use ripple_dsp::analysis::{self, Ets, EyeDiagram, mask};
use ripple_dsp::decimate;
use ripple_dsp::decode::Annotation;
use ripple_dsp::fft::{Averaging, Spectrum};
use ripple_dsp::formula::Formula;
use ripple_dsp::math::{self, FilterOrder, MathConfig, MathOp, WaveformAverager};
use ripple_dsp::measure::{self, Analysis, Stats};
use ripple_dsp::search;
use ripple_dsp::xy::xy_decimate;

/// Most points sent for XY mode.
const XY_POINTS: usize = 4096;
/// Largest FFT.
const FFT_MAX: usize = 65_536;
/// Most decoded items sent per lane per frame.
const MAX_ANNOTATIONS: usize = 8192;
/// Eye diagram size (columns are capped to keep the 10 Hz density small).
const EYE_MAX_W: usize = 512;
const EYE_H: usize = 256;
/// Eye persistence: weight kept per update.
const EYE_DECAY: f32 = 0.9;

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
    /// A decoder reported an error item in this frame.
    pub decode_error: bool,
    /// Mask testing: (tested, failed) records so far.
    pub mask: Option<(u64, u64)>,
    /// This frame's record failed the mask.
    pub mask_failed: bool,
    /// Eye diagram: recovered (or set) bit rate.
    pub eye_bit_rate: Option<f64>,
    /// ETS: fraction of phase bins filled (None when ETS is off).
    pub ets_coverage: Option<f32>,
    /// ETS: the frame shows the interleaved record at this factor.
    pub ets_factor: Option<usize>,
    /// Component tester: what the trace on screen looks like.
    pub curve: Option<ripple_dsp::curve::CurveFit>,
}

/// Most samples the component tester analyses per frame.
const CURVE_SAMPLES: usize = 1 << 16;

/// Most search hits sent per frame (section 10).
pub const MAX_SEARCH_HITS: usize = 2000;

/// What the measurement table shows for each source: every measurement of
/// one channel's waveform, in display order.
pub const TABLE_KINDS: &[MeasureKind] = &[
    MeasureKind::Vpp,
    MeasureKind::Vmax,
    MeasureKind::Vmin,
    MeasureKind::Vmean,
    MeasureKind::Vrms,
    MeasureKind::Vamp,
    MeasureKind::Vtop,
    MeasureKind::Vbase,
    MeasureKind::Freq,
    MeasureKind::Period,
    MeasureKind::Duty,
    MeasureKind::Pwidth,
    MeasureKind::Nwidth,
    MeasureKind::Rise,
    MeasureKind::Fall,
    MeasureKind::Overshoot,
    MeasureKind::Preshoot,
];

pub struct Renderer {
    writer: FrameWriter,
    min: [Vec<f32>; 5],
    max: [Vec<f32>; 5],
    /// Zoom-window traces for CH1, CH2, MATH.
    zmin: [Vec<f32>; 3],
    zmax: [Vec<f32>; 3],
    volts: [Vec<f32>; 2],
    volts_ok: [bool; 2],
    math: Vec<f32>,
    /// The last formula text and its compiled form (None if it failed).
    formula: Option<(String, Option<Formula>)>,
    formula_stack: Vec<Vec<f32>>,
    tmp: Vec<f32>,
    samples: Vec<f32>,
    spectrum: Option<(usize, WindowSel, Spectrum)>,
    fft_out: Vec<f32>,
    averagers: [Option<WaveformAverager>; 2],
    xy: Vec<f32>,
    /// Component tester: CH2 − CH1, and decimated copies for the fit.
    curve_y: Vec<f32>,
    curve_part: Vec<f32>,
    curve_drive: Vec<f32>,
    pub references: [Option<Reference>; 2],
    stats: Vec<Stats>,
    pub measurements: Vec<MeasurementValue>,
    /// The measurement table (see `Settings::measure_table`).
    pub table: Vec<MeasurementValue>,
    seq: u64,
    lanes: [Lane; 2],
    annotations: Vec<Annotation>,
    ann_out: Vec<f32>,
    hist: Vec<u32>,
    hist_out: Vec<f32>,
    periods: Vec<f64>,
    hits: Vec<search::Hit>,
    eye: Option<((usize, u8, u32, u32), EyeDiagram)>,
    eye_out: Vec<f32>,
    eye_bit_rate: Option<f64>,
    mask_lo: Vec<f32>,
    mask_hi: Vec<f32>,
    mask_counts: (u64, u64),
    mask_seq: u64,
    ets: [Option<Ets>; 2],
    ets_out: [Vec<f32>; 2],
    ets_ready: [bool; 2],
    ets_seq: u64,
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
            zmin: Default::default(),
            zmax: Default::default(),
            volts: Default::default(),
            volts_ok: [false; 2],
            math: Vec::new(),
            formula: None,
            formula_stack: Vec::new(),
            tmp: Vec::new(),
            samples: Vec::new(),
            spectrum: None,
            fft_out: Vec::new(),
            averagers: [None, None],
            xy: vec![0.0; XY_POINTS * 2],
            curve_y: Vec::new(),
            curve_part: Vec::new(),
            curve_drive: Vec::new(),
            references: [None, None],
            stats: Vec::new(),
            measurements: Vec::new(),
            table: Vec::new(),
            seq: 0,
            lanes: Default::default(),
            annotations: Vec::new(),
            ann_out: Vec::new(),
            hist: Vec::new(),
            hist_out: Vec::new(),
            periods: Vec::new(),
            hits: Vec::new(),
            eye: None,
            eye_out: Vec::new(),
            eye_bit_rate: None,
            mask_lo: Vec::new(),
            mask_hi: Vec::new(),
            mask_counts: (0, 0),
            mask_seq: u64::MAX,
            ets: [None, None],
            ets_out: Default::default(),
            ets_ready: [false; 2],
            ets_seq: u64::MAX,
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
        if let Some((_, e)) = &mut self.eye {
            e.clear();
        }
        self.ets = [None, None];
        self.ets_ready = [false; 2];
        self.mask_counts = (0, 0);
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
    /// Fill `self.math` for this record. False (and `math` emptied) when
    /// a source channel is missing or the formula does not compile.
    fn compute_math(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        view: &View,
    ) -> bool {
        let m = &settings.math;
        if m.op == MathOp::Formula {
            if self
                .formula
                .as_ref()
                .is_none_or(|(src, _)| *src != m.formula)
            {
                self.formula = Some((m.formula.clone(), Formula::parse(&m.formula).ok()));
            }
            let uses = match &self.formula {
                Some((_, Some(f))) => [f.uses(0), f.uses(1)],
                _ => {
                    self.math.clear();
                    return false;
                }
            };
            if (uses[1] && rec.channels < 2) || rec.channels == 0 {
                self.math.clear();
                return false;
            }
            for (ch, used) in uses.into_iter().enumerate() {
                if used {
                    self.ensure_volts(rec, cal, settings, ch);
                }
            }
            let Some((_, Some(f))) = &self.formula else {
                return false;
            };
            let n = rec.len();
            self.math.resize(n, 0.0);
            let empty: &[f32] = &[];
            let pick = |ch: usize| if uses[ch] { &self.volts[ch][..] } else { empty };
            let chans = [pick(0), pick(1)];
            let t0 = -view.trigger_index * view.dt;
            f.eval(chans, t0, view.dt, &mut self.formula_stack, &mut self.math);
            return true;
        }
        let (a, b) = (m.a as usize, m.b as usize);
        if a >= rec.channels || b >= rec.channels {
            self.math.clear();
            return false;
        }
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
        true
    }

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
        let ets_factor = self.update_ets(rec, cal, settings, &view, &mut info);
        let header = FrameHeader {
            flags,
            seq: self.seq,
            t_start: (view.start - view.trigger_index + 0.5 * view.len / columns as f64) * view.dt,
            t_step: view.len / columns as f64 * view.dt,
            columns: columns as u32,
            sample_rate: rate * ets_factor.map_or(1.0, |f| f as f64),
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
            if let (Some(f), true) = (ets_factor, self.ets_ready[ch]) {
                // ETS: the interleaved record, in fine sample units.
                let f = f as f64;
                let pre_int = (view.trigger_index - view.start).ceil();
                decimate::trace_f32(
                    &self.ets_out[ch],
                    (view.start - view.trigger_index + pre_int) * f,
                    view.len * f,
                    interp,
                    &mut self.min[ch],
                    &mut self.max[ch],
                );
                interpolated = false;
            } else if Self::needs_volts(settings, ch) {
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
        if settings.math.enabled && self.compute_math(rec, cal, settings, &view) {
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

        // Zoom window: the same decimation over a narrower span, so far in
        // it shows the real samples (interpolated per the display setting).
        if settings.display.zoom.enabled {
            self.render_zoom(rec, cal, settings, &view, columns);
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

        // XY; with the component tester, Y is CH2 − CH1.
        let curve = settings.analysis.curve;
        if (settings.display.xy || curve.enabled) && rec.channels == 2 {
            self.ensure_volts(rec, cal, settings, 0);
            self.ensure_volts(rec, cal, settings, 1);
            let r = view.range(rec.len());
            let r = r.start.max(vf)..r.end.max(vf);
            let (a, b) = (&self.volts[0][r.clone()], &self.volts[1][r]);
            if curve.enabled {
                self.curve_y.clear();
                self.curve_y.extend(a.iter().zip(b).map(|(v, s)| s - v));
                // Every k-th sample, so long records stay cheap.
                let k = a.len().div_ceil(CURVE_SAMPLES).max(1);
                self.curve_part.clear();
                self.curve_part.extend(a.iter().step_by(k));
                self.curve_drive.clear();
                self.curve_drive.extend(b.iter().step_by(k));
                info.curve = Some(ripple_dsp::curve::analyze(
                    &self.curve_part,
                    &self.curve_drive,
                    curve.ohms,
                    k as f64 / rate,
                ));
            }
            if settings.display.xy {
                let y = if curve.enabled { &self.curve_y[..] } else { b };
                let n = xy_decimate(a, y, &mut self.xy);
                self.writer
                    .section(SectionKind::Xy, 0, 0, &[&self.xy[..n * 2]]);
            }
        }

        // Spectrum.
        let fs = settings.display.fft;
        if fs.enabled {
            let src = fs.source as usize;
            let have = if src == 2 {
                settings.math.enabled && !self.math.is_empty()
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

        self.render_decoders(rec, cal, settings, &view, &mut info);
        if measure_now {
            self.render_histogram(rec, cal, settings, &view);
            self.render_period_histogram(rec, cal, settings, &view);
            self.render_search(rec, cal, settings, &view);
            self.render_eye(rec, cal, settings, &view, columns);
        }
        if !settings.analysis.eye.enabled {
            self.eye = None;
            self.eye_bit_rate = None;
        }
        info.eye_bit_rate = self.eye_bit_rate;
        self.render_mask(rec, settings, columns, &mut info);

        if measure_now {
            self.measure(rec, cal, settings, &view);
            self.measure_table(rec, cal, settings, &view);
        }
        (self.writer.finish(), info)
    }

    /// Add one `ZoomTrace` section per visible channel and math.
    fn render_zoom(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        view: &View,
        columns: usize,
    ) {
        let z = settings.display.zoom;
        let rate = 1.0 / view.dt;
        // Samples in the zoom span (at least two, so there is a line).
        let len = (view.len / z.factor.max(1.0)).max(2.0);
        let start = view.trigger_index + z.center * rate - len / 2.0;
        let t_start = (start - view.trigger_index + 0.5 * len / columns as f64) * view.dt;
        let t_step = len / columns as f64 * view.dt;
        let head = [t_start as f32, t_step as f32];
        let vf = rec.valid_from;
        let interp = settings.display.interpolation;
        for buf in self.zmin.iter_mut().chain(self.zmax.iter_mut()) {
            buf.resize(columns, f32::NAN);
        }
        for ch in 0..rec.channels {
            if !settings.channels[ch].enabled {
                continue;
            }
            if Self::needs_volts(settings, ch) {
                self.ensure_volts(rec, cal, settings, ch);
                decimate::trace_f32(
                    &self.volts[ch][vf..],
                    start - vf as f64,
                    len,
                    interp,
                    &mut self.zmin[ch],
                    &mut self.zmax[ch],
                );
            } else {
                let lut = Self::lut(rec, cal, ch, &settings.channels[ch]);
                decimate::trace_u8(
                    &rec.data[ch][vf..],
                    &lut,
                    start - vf as f64,
                    len,
                    interp,
                    &mut self.zmin[ch],
                    &mut self.zmax[ch],
                );
            }
            self.writer.section(
                SectionKind::ZoomTrace,
                ch as u8,
                0,
                &[&head, &self.zmin[ch], &self.zmax[ch]],
            );
        }
        let math_ok = settings.math.enabled && self.math.len() == rec.len() && self.math.len() > vf;
        if math_ok {
            decimate::trace_f32(
                &self.math[vf..],
                start - vf as f64,
                len,
                interp,
                &mut self.zmin[2],
                &mut self.zmax[2],
            );
            self.writer.section(
                SectionKind::ZoomTrace,
                frame::channel::MATH,
                0,
                &[&head, &self.zmin[2], &self.zmax[2]],
            );
        }
    }

    /// Display scale (volts per division, offset) of source 0, 1 or 2 (math).
    fn scale_of(settings: &Settings, src: usize) -> (f64, f64) {
        if src >= 2 {
            (settings.math.volts_per_div, settings.math.offset)
        } else {
            let c = &settings.channels[src];
            (c.volts_per_div, c.offset)
        }
    }

    /// ETS: interleave triggered records by their sub-sample trigger phase.
    /// Returns the factor when at least one channel's output is ready.
    fn update_ets(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        view: &View,
        info: &mut FrameInfo,
    ) -> Option<usize> {
        let on = settings.acquisition.mode == AcqMode::Ets
            && !rec.roll
            && rec.config.is_some()
            && !rec.is_empty();
        if !on {
            if self.ets.iter().any(Option::is_some) {
                self.ets = [None, None];
                self.ets_ready = [false; 2];
            }
            return None;
        }
        let factor = (settings.acquisition.ets_factor as usize).clamp(2, 64);
        let pre_int = (view.trigger_index - view.start).ceil();
        let len = view.len.ceil() as usize + 1;
        let floor_t = view.trigger_index.floor();
        let phase = view.trigger_index - floor_t;
        let s0 = floor_t - pre_int;
        let fresh = rec.seq != self.ets_seq && rec.triggered;
        self.ets_seq = rec.seq;
        let mut coverage: f32 = 0.0;
        for ch in 0..2 {
            self.ets_ready[ch] = false;
            if ch >= rec.channels || !settings.channels[ch].enabled {
                continue;
            }
            if s0 < rec.valid_from as f64 || s0 as usize + len + 1 > rec.len() {
                continue;
            }
            let s0 = s0 as usize;
            let rebuild = !matches!(&self.ets[ch], Some(e) if e.factor() == factor && e.output_len() == len * factor);
            if rebuild {
                self.ets[ch] = Some(Ets::new(factor, len));
            }
            if fresh {
                self.ensure_volts(rec, cal, settings, ch);
                if let Some(e) = &mut self.ets[ch] {
                    e.add(&self.volts[ch][s0..s0 + len + 1], phase);
                }
            }
            if let Some(e) = &self.ets[ch] {
                coverage = coverage.max(e.coverage());
                self.ets_out[ch].resize(e.output_len(), 0.0);
                self.ets_ready[ch] = e.output(&mut self.ets_out[ch]);
            }
        }
        info.ets_coverage = Some(coverage);
        let ready = self.ets_ready.iter().any(|&r| r);
        if ready {
            info.ets_factor = Some(factor);
        }
        ready.then_some(factor)
    }

    /// Annotation lanes for the enabled decoders.
    fn render_decoders(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        view: &View,
        info: &mut FrameInfo,
    ) {
        let vf = rec.valid_from;
        for lane in 0..2 {
            let d = &settings.decoders[lane];
            if !d.enabled
                || (0..2u8).any(|ch| d.uses_channel(ch) && usize::from(ch) >= rec.channels)
            {
                continue;
            }
            let th = [0usize, 1].map(|ch| {
                if ch < rec.channels {
                    let lut = Self::lut(rec, cal, ch, &settings.channels[ch]);
                    decoding::threshold(d.threshold[ch], &rec.data[ch][vf..], |v| lut.raw_for(v))
                } else {
                    128.0
                }
            });
            let Some(spec) = DecoderSpec::new(d, rec.rate_hz(), th) else {
                continue;
            };
            let b: &[u8] = if rec.channels == 2 {
                &rec.data[1][vf..]
            } else {
                &[]
            };
            self.annotations.clear();
            self.lanes[lane].decode(spec, [&rec.data[0][vf..], b], &mut self.annotations);
            self.ann_out.clear();
            let base = vf as f64 - view.trigger_index;
            for a in self.annotations.iter().take(MAX_ANNOTATIONS) {
                let code = u32::from(a.code);
                if frame::annotation::is_error(code) {
                    info.decode_error = true;
                }
                self.ann_out.extend_from_slice(&[
                    ((a.start as f64 + base) * view.dt) as f32,
                    ((a.end as f64 + 1.0 + base) * view.dt) as f32,
                    code as f32,
                    a.value as f32,
                ]);
            }
            self.writer
                .section(SectionKind::Annotations, lane as u8, 0, &[&self.ann_out]);
        }
    }

    /// Voltage histogram of the visible part of the source, ±4 div.
    fn render_histogram(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        view: &View,
    ) {
        let h = settings.analysis.histogram;
        if !h.enabled {
            return;
        }
        let src = usize::from(h.source.min(2));
        let r = view.range(rec.len());
        let r = r.start.max(rec.valid_from)..r.end.max(rec.valid_from);
        let data: &[f32] = if src == 2 {
            if !settings.math.enabled || self.math.len() < r.end {
                return;
            }
            &self.math[r]
        } else {
            if src >= rec.channels {
                return;
            }
            self.ensure_volts(rec, cal, settings, src);
            &self.volts[src][r]
        };
        let (vpd, off) = Self::scale_of(settings, src);
        let bins = (h.bins as usize).clamp(16, 1024);
        let v0 = (-4.0 * vpd - off) as f32;
        let dv = (8.0 * vpd / bins as f64) as f32;
        self.hist.resize(bins, 0);
        analysis::histogram(data, v0, dv, &mut self.hist);
        self.hist_out.clear();
        self.hist_out.extend_from_slice(&[v0, dv]);
        self.hist_out.extend(self.hist.iter().map(|&c| c as f32));
        self.writer
            .section(SectionKind::Histogram, src as u8, 0, &[&self.hist_out]);
    }

    /// Timing histogram of the single periods of the source, over the
    /// measurement gate. Bins span mean ± max(4·rms, half the spread).
    fn render_period_histogram(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        view: &View,
    ) {
        let h = settings.analysis.jitter;
        if !h.enabled {
            return;
        }
        let src = usize::from(h.source.min(2));
        let r = Self::gate_range(settings, view, rec.len());
        let r = r.start.max(rec.valid_from)..r.end.max(rec.valid_from);
        let data: &[f32] = if src == 2 {
            if !settings.math.enabled || self.math.len() < r.end {
                return;
            }
            &self.math[r]
        } else {
            if src >= rec.channels {
                return;
            }
            self.ensure_volts(rec, cal, settings, src);
            &self.volts[src][r]
        };
        self.periods.clear();
        if let Some(lv) = measure::levels(data) {
            let periods = &mut self.periods;
            measure::each_period(data, view.dt, &lv, |p| periods.push(p));
        }
        let n = self.periods.len();
        if n < 2 {
            return;
        }
        let mean = self.periods.iter().sum::<f64>() / n as f64;
        let rms = (self.periods.iter().map(|p| (p - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
        let (lo, hi) = self
            .periods
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &p| {
                (a.min(p), b.max(p))
            });
        // At least ±1 % of the period, so a clean clock is one bar in the middle.
        let half = (4.0 * rms).max(0.5 * (hi - lo) * 1.05).max(0.01 * mean);
        let bins = (h.bins as usize).clamp(16, 1024);
        let p0 = mean - half;
        let dp = 2.0 * half / bins as f64;
        self.hist.clear();
        self.hist.resize(bins, 0);
        for &p in &self.periods {
            let k = ((p - p0) / dp).floor();
            if k >= 0.0 && (k as usize) < bins {
                self.hist[k as usize] += 1;
            }
        }
        self.hist_out.clear();
        self.hist_out
            .extend_from_slice(&[p0 as f32, dp as f32, mean as f32, rms as f32]);
        self.hist_out.extend(self.hist.iter().map(|&c| c as f32));
        self.writer.section(
            SectionKind::PeriodHistogram,
            src as u8,
            0,
            &[&self.hist_out],
        );
    }

    /// Search the whole valid record and send the hits (section 10).
    fn render_search(&mut self, rec: &Record, cal: &Calibration, settings: &Settings, view: &View) {
        let q = settings.search;
        if !q.enabled {
            return;
        }
        let src = usize::from(q.source.min(2));
        let vf = rec.valid_from;
        let data: &[f32] = if src == 2 {
            if !settings.math.enabled || self.math.len() != rec.len() {
                return;
            }
            &self.math[vf.min(rec.len())..]
        } else {
            if src >= rec.channels {
                return;
            }
            self.ensure_volts(rec, cal, settings, src);
            &self.volts[src][vf.min(rec.len())..]
        };
        let (vpd, _) = Self::scale_of(settings, src);
        let hyst = (0.1 * vpd) as f32;
        let query = match q.kind {
            SearchKind::Edge => search::Query::Edge {
                level: q.level as f32,
                hyst,
                rising: q.edge != SearchEdge::Falling,
                falling: q.edge != SearchEdge::Rising,
            },
            SearchKind::Runt => search::Query::Runt {
                lo: q.level as f32,
                hi: q.level2 as f32,
            },
            SearchKind::Glitch => search::Query::Glitch {
                level: q.level as f32,
                hyst,
                width: q.width / view.dt,
            },
        };
        let more = search::search(data, query, MAX_SEARCH_HITS, &mut self.hits);
        self.hist_out.clear();
        for h in &self.hits {
            let t = (h.at + vf as f64 - view.trigger_index) * view.dt;
            self.hist_out.extend_from_slice(&[
                t as f32,
                (h.width * view.dt) as f32,
                f32::from(u8::from(h.rising)),
            ]);
        }
        self.writer.section(
            SectionKind::SearchHits,
            src as u8,
            u16::from(more),
            &[&self.hist_out],
        );
    }

    /// Eye diagram folded on the (recovered) bit clock.
    fn render_eye(
        &mut self,
        rec: &Record,
        cal: &Calibration,
        settings: &Settings,
        view: &View,
        columns: usize,
    ) {
        let e = settings.analysis.eye;
        let src = usize::from(e.source.min(1));
        if !e.enabled || src >= rec.channels {
            return;
        }
        self.ensure_volts(rec, cal, settings, src);
        let r = view.range(rec.len());
        let r = r.start.max(rec.valid_from)..r.end.max(rec.valid_from);
        let x = &self.volts[src][r];
        if x.len() < 16 {
            return;
        }
        let (vpd, off) = Self::scale_of(settings, src);
        let (v0, v1) = ((-4.0 * vpd - off) as f32, (4.0 * vpd - off) as f32);
        let w = columns.clamp(16, EYE_MAX_W);
        let key = (w, src as u8, v0.to_bits(), v1.to_bits());
        if !matches!(&self.eye, Some((k, _)) if *k == key) {
            self.eye = Some((key, EyeDiagram::new(w, EYE_H, v0, v1)));
        }
        let (lo, hi) = x
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
        let bit_rate = e
            .bit_rate
            .filter(|b| *b > 0.0)
            .or_else(|| analysis::recover_bit_rate(x, view.dt, 0.5 * (lo + hi)));
        self.eye_bit_rate = bit_rate;
        let (Some(br), Some((_, eye))) = (bit_rate, &mut self.eye) else {
            return;
        };
        eye.decay(EYE_DECAY);
        eye.add(x, view.dt, br);
        self.eye_out.clear();
        self.eye_out.extend_from_slice(&[
            w as f32,
            EYE_H as f32,
            (-1.0 / br) as f32,
            (2.0 / (br * w as f64)) as f32,
            v0,
            (v1 - v0) / EYE_H as f32,
        ]);
        self.eye_out.extend_from_slice(eye.counts());
        self.writer
            .section(SectionKind::Density, src as u8, 0, &[&self.eye_out]);
    }

    /// Mask test against a reference ± tolerance; counts each new record once.
    fn render_mask(
        &mut self,
        rec: &Record,
        settings: &Settings,
        columns: usize,
        info: &mut FrameInfo,
    ) {
        let mk = settings.analysis.mask;
        if !mk.enabled {
            self.mask_counts = (0, 0);
            return;
        }
        let slot = usize::from(mk.reference.min(1));
        let src = usize::from(mk.source.min(1));
        if self.references[slot].is_none() || src >= rec.channels || !settings.channels[src].enabled
        {
            info.mask = Some(self.mask_counts);
            return;
        }
        let k = 3 + slot;
        let tol_cols = (mk.tolerance_x * columns as f64 / DIVS_X).round().max(0.0) as usize;
        let tol_v = (mk.tolerance_y * settings.channels[src].volts_per_div) as f32;
        self.mask_lo.resize(columns, f32::NAN);
        self.mask_hi.resize(columns, f32::NAN);
        mask::envelope(
            &self.min[k],
            &self.max[k],
            tol_cols,
            tol_v,
            &mut self.mask_lo,
            &mut self.mask_hi,
        );
        self.writer.section(
            SectionKind::Trace,
            frame::channel::MASK,
            0,
            &[&self.mask_lo, &self.mask_hi],
        );
        if rec.seq != self.mask_seq {
            self.mask_seq = rec.seq;
            self.mask_counts.0 += 1;
            if mask::violations(&self.min[src], &self.max[src], &self.mask_lo, &self.mask_hi) > 0 {
                self.mask_counts.1 += 1;
                info.mask_failed = true;
            }
        }
        info.mask = Some(self.mask_counts);
    }

    fn measure(&mut self, rec: &Record, cal: &Calibration, settings: &Settings, view: &View) {
        let sel = &settings.measurements;
        if self.stats.len() != sel.len() {
            self.stats = (0..sel.len()).map(|_| Stats::new()).collect();
        }
        self.measurements.clear();
        let vf = rec.valid_from;
        let r = Self::gate_range(settings, view, rec.len());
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
                    let kinds = sel
                        .iter()
                        .filter(|x| usize::from(x.channel) == ch)
                        .map(|x| x.kind);
                    analysis[ch] = Some(Analysis::for_kinds(data, view.dt, kinds));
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

    /// Every `TABLE_KINDS` measurement for each source in the table, over
    /// the same gate as the slots; then CH1→CH2 delay and phase when both
    /// channels are in it.
    fn measure_table(&mut self, rec: &Record, cal: &Calibration, settings: &Settings, view: &View) {
        self.table.clear();
        let on = settings.measure_table;
        if !on.contains(&true) {
            return;
        }
        let vf = rec.valid_from;
        let r = Self::gate_range(settings, view, rec.len());
        let r = r.start.max(vf)..r.end.max(vf);
        let mut out = Vec::with_capacity(3 * TABLE_KINDS.len() + 2);
        for ch in 0..3 {
            if !on[ch] {
                continue;
            }
            let unavailable = (ch < 2 && ch >= rec.channels)
                || (ch == 2 && (!settings.math.enabled || self.math.len() < r.end));
            if ch < 2 && !unavailable {
                self.ensure_volts(rec, cal, settings, ch);
            }
            let analysis = (!unavailable).then(|| {
                let data = if ch == 2 {
                    &self.math[r.clone()]
                } else {
                    &self.volts[ch][r.clone()]
                };
                Analysis::for_kinds(data, view.dt, TABLE_KINDS.iter().copied())
            });
            for &kind in TABLE_KINDS {
                out.push(MeasurementValue {
                    kind,
                    channel: ch as u8,
                    value: analysis
                        .as_ref()
                        .and_then(|a| a.get(kind))
                        .filter(|v| v.is_finite()),
                    unit: MeasureKind::unit(kind),
                    stats: None,
                });
            }
        }
        if on[0] && on[1] && rec.channels == 2 {
            self.ensure_volts(rec, cal, settings, 0);
            self.ensure_volts(rec, cal, settings, 1);
            for kind in [MeasureKind::Delay, MeasureKind::Phase] {
                let (a, b) = (&self.volts[0][r.clone()], &self.volts[1][r.clone()]);
                out.push(MeasurementValue {
                    kind,
                    channel: 0,
                    value: measure::measure_pair(kind, a, b, view.dt).filter(|v| v.is_finite()),
                    unit: MeasureKind::unit(kind),
                    stats: None,
                });
            }
        }
        self.table = out;
    }

    /// Sample range measurements use: the screen, the span between the
    /// time cursors, or the zoom window (`Settings.measure_gate`).
    pub fn gate_range(settings: &Settings, view: &View, n: usize) -> std::ops::Range<usize> {
        let rate = 1.0 / view.dt;
        let (a, b) = match settings.measure_gate.mode {
            GateMode::Screen => return view.range(n),
            GateMode::Cursors => {
                let g = settings.measure_gate;
                (
                    view.trigger_index + g.t0.min(g.t1) * rate,
                    view.trigger_index + g.t0.max(g.t1) * rate,
                )
            }
            GateMode::Zoom => {
                let z = settings.display.zoom;
                if !z.enabled {
                    return view.range(n);
                }
                let len = (view.len / z.factor.max(1.0)).max(2.0);
                let start = view.trigger_index + z.center * rate - len / 2.0;
                (start, start + len)
            }
        };
        let a = a.floor().max(0.0) as usize;
        let b = b.ceil().max(0.0) as usize;
        a.min(n)..b.min(n)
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
    fn gated_measurements() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3;
        s.display.columns = 1000;
        s.measure_gate.mode = GateMode::Cursors;
        s.measure_gate.t0 = -1e-3;
        s.measure_gate.t1 = 1.5e-3; // two and a half periods
        let rec = sine_record(1000.0, 4.0, 1_000_000, 10_000 + 2 * MARGIN + 1);
        let mut r = Renderer::new();
        let cal = Calibration::default();
        r.render(&rec, &cal, &s, frame::flags::TRIGGERED, true);
        let freq = |r: &Renderer| {
            r.measurements
                .iter()
                .find(|m| m.kind == MeasureKind::Freq && m.channel == 0)
                .and_then(|m| m.value)
        };
        let f = freq(&r).unwrap();
        assert!((f - 1000.0).abs() < 5.0, "{f}");
        // Less than one period: no frequency rather than a wrong one.
        s.measure_gate.t1 = -0.6e-3;
        r.render(&rec, &cal, &s, frame::flags::TRIGGERED, true);
        assert_eq!(freq(&r), None);
    }

    #[test]
    fn period_histogram_section() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3;
        s.display.columns = 500;
        s.analysis.jitter.enabled = true;
        s.analysis.jitter.bins = 64;
        let rec = sine_record(1000.0, 4.0, 1_000_000, 10_000 + 2 * MARGIN + 1);
        let mut r = Renderer::new();
        let (bytes, _) = r.render(&rec, &Calibration::default(), &s, 0, true);
        let (_, sections) = frame::decode(bytes).unwrap();
        let h = sections
            .iter()
            .find(|x| x.kind == SectionKind::PeriodHistogram as u8)
            .unwrap();
        assert_eq!(h.values.len(), 4 + 64);
        let mean = f64::from(h.values[2]);
        assert!((mean - 1e-3).abs() < 1e-6, "{mean}");
        let counts: f32 = h.values[4..].iter().sum();
        assert!(counts >= 8.0, "{counts}"); // ten periods on screen
    }

    #[test]
    fn search_hits_cover_the_whole_record() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-4; // 1 ms on screen of a 10 ms record
        s.display.columns = 500;
        s.search.enabled = true;
        s.search.level = 0.0;
        let rec = sine_record(1000.0, 4.0, 1_000_000, 10_000 + 2 * MARGIN + 1);
        let mut r = Renderer::new();
        let (bytes, _) = r.render(&rec, &Calibration::default(), &s, 0, true);
        let (_, sections) = frame::decode(bytes).unwrap();
        let h = sections
            .iter()
            .find(|x| x.kind == SectionKind::SearchHits as u8)
            .unwrap();
        let ts: Vec<f32> = h.values.chunks(3).map(|c| c[0]).collect();
        // Rising zero crossings of a 1 kHz sine, 1 ms apart, across ±5 ms.
        assert!(ts.len() >= 9, "{ts:?}");
        assert!(ts.windows(2).all(|w| ((w[1] - w[0]) - 1e-3).abs() < 2e-6));
        assert!(h.values.chunks(3).all(|c| c[1] == 0.0 && c[2] == 1.0));
        // The screen is ±0.5 ms; hits come from the whole record.
        assert!(ts[0] < -4e-3 && ts[ts.len() - 1] > 4e-3, "{ts:?}");
    }

    #[test]
    fn gate_ranges() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3; // 10 ms window
        s.trigger.position = 0.5;
        let view = View::new(&s, 1e6, 50_000.0, false);
        let n = 100_000;
        assert_eq!(Renderer::gate_range(&s, &view, n), view.range(n));
        s.measure_gate.mode = GateMode::Cursors;
        s.measure_gate.t0 = 1e-3;
        s.measure_gate.t1 = -1e-3; // either order
        assert_eq!(Renderer::gate_range(&s, &view, n), 49_000..51_000);
        s.measure_gate.mode = GateMode::Zoom;
        s.display.zoom.enabled = true;
        s.display.zoom.center = 2e-3;
        s.display.zoom.factor = 10.0; // 1 ms span
        assert_eq!(Renderer::gate_range(&s, &view, n), 51_500..52_500);
        // Zoom gate without a zoom window falls back to the screen.
        s.display.zoom.enabled = false;
        assert_eq!(Renderer::gate_range(&s, &view, n), view.range(n));
    }

    #[test]
    fn formula_math_matches_builtin_op() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3;
        s.display.columns = 500;
        s.math.enabled = true;
        s.math.op = math::MathOp::Sub;
        let rec = sine_record(1000.0, 4.0, 1_000_000, 10_000 + 2 * MARGIN + 1);
        let cal = Calibration::default();
        let mut r = Renderer::new();
        r.render(&rec, &cal, &s, 0, false);
        let want: Vec<f32> = r.math.iter().map(|v| v * 10.0).collect();
        s.math.op = math::MathOp::Formula;
        s.math.formula = "(CH1 - CH2) * 10".into();
        r.render(&rec, &cal, &s, 0, false);
        assert_eq!(r.math.len(), want.len());
        assert!(r.math.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-4));
        // A broken formula draws nothing and does not panic.
        s.math.formula = "CH1 +".into();
        r.render(&rec, &cal, &s, 0, false);
        assert!(r.math.is_empty());
    }

    #[test]
    fn zoom_window_shows_real_samples() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3; // 10 ms = 10 000 samples at 1 MS/s
        s.display.columns = 1000;
        s.math.enabled = true;
        s.math.op = math::MathOp::Sub;
        s.display.zoom.enabled = true;
        s.display.zoom.factor = 1000.0; // 10 µs = 10 samples
        s.display.zoom.center = 2e-6;
        let n = 10_000 + 2 * MARGIN + 1;
        let rec = sine_record(1000.0, 4.0, 1_000_000, n);
        let mut r = Renderer::new();
        let cal = Calibration::default();
        let (bytes, _) = r.render(&rec, &cal, &s, 0, false);
        let (_, sections) = frame::decode(bytes).unwrap();
        let zooms: Vec<_> = sections
            .iter()
            .filter(|x| x.kind == SectionKind::ZoomTrace as u8)
            .collect();
        assert_eq!(
            zooms.iter().map(|z| z.channel).collect::<Vec<_>>(),
            [0, 1, frame::channel::MATH]
        );
        let z = zooms[0];
        assert_eq!(z.values.len(), 2 + 2 * 1000);
        let (t_start, t_step) = (f64::from(z.values[0]), f64::from(z.values[1]));
        assert!((t_step - 1e-8).abs() < 1e-12, "{t_step}");
        assert!(
            (t_start - (2e-6 - 5e-6 + 0.5e-8)).abs() < 1e-10,
            "{t_start}"
        );
        let (min, max) = z.values[2..].split_at(1000);
        for i in (0..1000).step_by(37) {
            let t = t_start + i as f64 * t_step;
            let phase = (rec.trigger_index + t * 1e6) / 1e6;
            let want = 2.0 * (2.0 * std::f64::consts::PI * 1000.0 * phase).sin();
            // Zoomed far in: a plain (interpolated) line through the samples.
            assert_eq!(min[i], max[i]);
            assert!(
                (f64::from(min[i]) - want).abs() < 0.06,
                "{i}: {} vs {want}",
                min[i]
            );
        }
        // No allocation once warmed up.
        let p = (r.zmin[0].as_ptr(), r.zmax[2].as_ptr());
        let _ = r.render(&rec, &cal, &s, 0, false);
        assert_eq!(p, (r.zmin[0].as_ptr(), r.zmax[2].as_ptr()));
        // Off: no zoom sections.
        s.display.zoom.enabled = false;
        let (bytes, _) = r.render(&rec, &cal, &s, 0, false);
        let (_, sections) = frame::decode(bytes).unwrap();
        assert!(
            !sections
                .iter()
                .any(|x| x.kind == SectionKind::ZoomTrace as u8)
        );
    }

    #[test]
    fn zoom_factor_two_matches_main_trace_span() {
        let mut s = Settings::default();
        s.timebase.sec_per_div = 1e-3;
        s.display.columns = 500;
        s.display.zoom.enabled = true;
        s.display.zoom.factor = 2.0;
        let rec = sine_record(1000.0, 4.0, 1_000_000, 10_000 + 2 * MARGIN + 1);
        let mut r = Renderer::new();
        let (bytes, _) = r.render(&rec, &Calibration::default(), &s, 0, false);
        let (h, sections) = frame::decode(bytes).unwrap();
        let z = sections
            .iter()
            .find(|x| x.kind == SectionKind::ZoomTrace as u8 && x.channel == 0)
            .unwrap();
        assert!((f64::from(z.values[1]) - h.t_step / 2.0).abs() < 1e-12);
        // The zoomed span covers the middle half of the screen.
        assert!((f64::from(z.values[0]) - (h.t_start / 2.0)).abs() < 1e-8);
        let (min, max) = z.values[2..].split_at(500);
        let lo = min.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = max.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(lo < -1.9 && hi > 1.9, "{lo} {hi}");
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
