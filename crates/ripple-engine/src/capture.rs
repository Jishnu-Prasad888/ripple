//! Record assembly: de-interleaves the raw stream into per-channel history
//! rings, scans the trigger source incrementally, and cuts full-resolution
//! records around trigger points (or untriggered for auto and roll).
//!
//! Positions are absolute sample indices since the start of the current
//! segment. Everything is preallocated when the configuration changes; the
//! per-block path does not allocate.

use crate::decoding::DecoderSpec;
use crate::settings::DecodeMatch;
use ripple_core::hw::DeviceConfig;
use ripple_core::trigger::{
    Edge, EdgeTrigger, Polarity, PulseTrigger, Reject, RuntTrigger, SlopeCondition, SlopeTrigger,
    TimeoutTrigger, Trigger, TriggerFilter, WidthCondition,
};
use ripple_dsp::decode::{Annotation, Decoder};
use std::sync::Arc;

/// Extra samples kept on each side of a record for interpolation.
pub const MARGIN: usize = 16;

/// One channel's recent samples.
#[derive(Debug, Default)]
pub struct ChannelRing {
    buf: Vec<u8>,
    /// Absolute index of the next sample to be written.
    end: u64,
}

impl ChannelRing {
    pub fn with_capacity(cap: usize) -> ChannelRing {
        ChannelRing {
            buf: vec![0x80; cap.max(1)],
            end: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn end(&self) -> u64 {
        self.end
    }

    /// Oldest absolute index still held.
    pub fn start(&self) -> u64 {
        self.end.saturating_sub(self.buf.len() as u64)
    }

    #[inline]
    pub fn push(&mut self, s: u8) {
        let cap = self.buf.len() as u64;
        self.buf[(self.end % cap) as usize] = s;
        self.end += 1;
    }

    pub fn push_slice(&mut self, data: &[u8]) {
        let cap = self.buf.len();
        let mut src = data;
        if src.len() > cap {
            self.end += (src.len() - cap) as u64;
            src = &src[src.len() - cap..];
        }
        let at = (self.end % cap as u64) as usize;
        let first = (cap - at).min(src.len());
        self.buf[at..at + first].copy_from_slice(&src[..first]);
        self.buf[..src.len() - first].copy_from_slice(&src[first..]);
        self.end += src.len() as u64;
    }

    /// Copy `out.len()` samples starting at absolute index `from`. Returns
    /// false (copying nothing) if any of them is no longer, or not yet, held.
    pub fn copy_to(&self, from: u64, out: &mut [u8]) -> bool {
        let to = from + out.len() as u64;
        if from < self.start() || to > self.end {
            return false;
        }
        let cap = self.buf.len();
        let at = (from % cap as u64) as usize;
        let first = (cap - at).min(out.len());
        out[..first].copy_from_slice(&self.buf[at..at + first]);
        let rest = out.len() - first;
        out[first..].copy_from_slice(&self.buf[..rest]);
        true
    }

    pub fn clear(&mut self) {
        self.end = 0;
    }
}

/// A full-resolution acquisition, the unit of display, history and saving.
#[derive(Debug, Clone, Default)]
pub struct Record {
    /// Raw samples per channel (`data[1]` empty in single-channel mode).
    pub data: [Vec<u8>; 2],
    pub channels: usize,
    pub config: Option<DeviceConfig>,
    /// Trigger point as a fractional index into `data` (for untriggered
    /// records: where the trigger marker sits).
    pub trigger_index: f64,
    pub triggered: bool,
    pub roll: bool,
    /// Index of the first valid sample (roll mode before the screen fills).
    pub valid_from: usize,
    pub seq: u64,
    pub unix_ms: u64,
}

impl Record {
    pub fn len(&self) -> usize {
        self.data[0].len()
    }

    pub fn is_empty(&self) -> bool {
        self.data[0].is_empty()
    }

    pub fn rate_hz(&self) -> f64 {
        self.config.map_or(1.0, |c| f64::from(c.rate.hz()))
    }

    /// Bytes of sample memory held.
    pub fn bytes(&self) -> usize {
        self.data[0].capacity() + self.data[1].capacity()
    }
}

/// Window geometry in samples, derived from settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// Samples from the window start to the trigger point (may be negative
    /// when the delay moves the whole window after the trigger).
    pub pre: f64,
    /// Samples in the window.
    pub len: usize,
}

impl Window {
    pub fn new(window_secs: f64, position: f64, delay: f64, rate_hz: f64) -> Window {
        let len = (window_secs * rate_hz).ceil().max(2.0) as usize;
        let pre = position * len as f64 - delay * rate_hz;
        Window { pre, len }
    }

    /// Samples needed after the trigger point.
    pub fn post(&self) -> f64 {
        self.len as f64 - self.pre
    }
}

/// What the trigger looks for. Levels are raw code units (of the source,
/// or of the math table's code scale), times are samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TriggerShape {
    Edge {
        edge: Edge,
        level: f32,
        hysteresis: f32,
    },
    Pulse {
        polarity: Polarity,
        cond: WidthCondition,
        t1: f64,
        t2: f64,
        level: f32,
        hysteresis: f32,
    },
    Runt {
        polarity: Polarity,
        low: f32,
        high: f32,
        hysteresis: f32,
    },
    Timeout {
        state: Polarity,
        level: f32,
        hysteresis: f32,
        time: f64,
    },
    Slope {
        edge: Edge,
        low: f32,
        high: f32,
        cond: SlopeCondition,
        time: f64,
    },
    /// Fires at the start of each decoded item that matches. A sigrok lane
    /// has no decoder here and never fires.
    Decode {
        decoder: Option<DecoderSpec>,
        matcher: DecodeMatch,
        value: u32,
    },
}

impl TriggerShape {
    fn build(&self) -> Box<dyn Trigger> {
        match *self {
            TriggerShape::Edge {
                edge,
                level,
                hysteresis,
            } => Box::new(EdgeTrigger::new(edge, level, hysteresis)),
            TriggerShape::Pulse {
                polarity,
                cond,
                t1,
                t2,
                level,
                hysteresis,
            } => Box::new(PulseTrigger::new(polarity, cond, t1, t2, level, hysteresis)),
            TriggerShape::Runt {
                polarity,
                low,
                high,
                hysteresis,
            } => Box::new(RuntTrigger::new(polarity, low, high, hysteresis)),
            TriggerShape::Timeout {
                state,
                level,
                hysteresis,
                time,
            } => Box::new(TimeoutTrigger::new(state, level, hysteresis, time)),
            TriggerShape::Slope {
                edge,
                low,
                high,
                cond,
                time,
            } => Box::new(SlopeTrigger::new(edge, low, high, cond, time)),
            TriggerShape::Decode { .. } => Box::new(EdgeTrigger::new(Edge::Rising, 128.0, 0.0)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TriggerSpec {
    /// 0 = CH1, 1 = CH2, 2 = MATH (through `math_table`).
    pub source: usize,
    pub shape: TriggerShape,
    pub reject: Reject,
    pub sample_rate_hz: f64,
    /// For source 2: `table[a << 8 | b]` is the math channel's code for raw
    /// CH1 = a, CH2 = b (pointwise math operations).
    pub math_table: Option<Arc<[u8]>>,
}

impl TriggerSpec {
    /// A plain edge trigger on a channel (tests, simple callers).
    pub fn edge(source: usize, edge: Edge, level: f32, hysteresis: f32) -> TriggerSpec {
        TriggerSpec {
            source,
            shape: TriggerShape::Edge {
                edge,
                level,
                hysteresis,
            },
            reject: Reject::None,
            sample_rate_hz: 1.0,
            math_table: None,
        }
    }
}

/// Most decoded items kept per scan step (a decode trigger only needs the
/// matching ones; the rest are dropped immediately).
const MAX_SCAN_ANNOTATIONS: usize = 4096;

const MAX_PENDING: usize = 64;

/// De-interleaves, scans, and cuts records.
pub struct Recorder {
    rings: [ChannelRing; 2],
    channels: usize,
    config: Option<DeviceConfig>,
    trigger: Box<dyn Trigger>,
    filter: Option<TriggerFilter>,
    decoder: Option<Box<dyn Decoder>>,
    annotations: Vec<Annotation>,
    spec: Option<TriggerSpec>,
    /// Pending trigger positions (absolute, fractional), oldest first.
    pending: [f64; MAX_PENDING],
    pending_len: usize,
    scanned: u64,
    /// Absolute end of the last record produced (for auto timeouts).
    last_record_end: u64,
    carry: Option<u8>,
    scratch: Vec<u8>,
    scratch_b: Vec<u8>,
    filtered: Vec<u8>,
}

impl Default for Recorder {
    fn default() -> Self {
        Recorder::new()
    }
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder {
            rings: [ChannelRing::with_capacity(1), ChannelRing::with_capacity(1)],
            channels: 1,
            config: None,
            trigger: Box::new(EdgeTrigger::new(Edge::Rising, 128.0, 0.0)),
            filter: None,
            decoder: None,
            annotations: Vec::new(),
            spec: None,
            pending: [0.0; MAX_PENDING],
            pending_len: 0,
            scanned: 0,
            last_record_end: 0,
            carry: None,
            scratch: Vec::new(),
            scratch_b: Vec::new(),
            filtered: Vec::new(),
        }
    }

    pub fn config(&self) -> Option<DeviceConfig> {
        self.config
    }

    /// Start a new segment (after any restart). Reallocates rings to hold at
    /// least `ring_samples` per channel.
    pub fn begin_segment(&mut self, config: DeviceConfig, ring_samples: usize) {
        self.config = Some(config);
        self.channels = config.channels.count();
        for (i, r) in self.rings.iter_mut().enumerate() {
            let want = if i < self.channels {
                ring_samples.max(1024)
            } else {
                1
            };
            if r.capacity() != want {
                *r = ChannelRing::with_capacity(want);
            } else {
                r.clear();
            }
        }
        if self.scratch.len() < 64 * 1024 {
            self.scratch = vec![0; 64 * 1024];
            self.scratch_b = vec![0; 64 * 1024];
            self.filtered = vec![0; 64 * 1024];
            self.annotations = Vec::with_capacity(MAX_SCAN_ANNOTATIONS);
        }
        self.reset_trigger();
        self.last_record_end = 0;
        self.carry = None;
    }

    /// Discontinuity inside a segment (lost samples): history before this
    /// point can no longer be joined to what follows.
    pub fn discontinuity(&mut self) {
        let cfg = self.config;
        let cap = self.rings[0].capacity();
        if let Some(c) = cfg {
            self.begin_segment(c, cap);
        }
    }

    pub fn set_trigger(&mut self, spec: Option<TriggerSpec>) {
        if self.spec != spec {
            self.spec = spec;
            self.reset_trigger();
        }
    }

    fn reset_trigger(&mut self) {
        if let Some(s) = &self.spec {
            self.trigger = s.shape.build();
            self.filter = match s.reject {
                Reject::None => None,
                r => Some(TriggerFilter::new(r, s.sample_rate_hz)),
            };
            self.decoder = match &s.shape {
                TriggerShape::Decode { decoder, .. } => decoder.map(|d| d.build()),
                _ => None,
            };
        }
        self.trigger.reset();
        if let Some(f) = &mut self.filter {
            f.reset();
        }
        if let Some(d) = &mut self.decoder {
            d.reset();
        }
        self.pending_len = 0;
        self.scanned = self.rings[0].end();
    }

    /// Newest absolute sample index + 1.
    pub fn end(&self) -> u64 {
        self.rings[0].end()
    }

    pub fn ring(&self, ch: usize) -> &ChannelRing {
        &self.rings[ch.min(1)]
    }

    /// Feed raw interleaved bytes from the stream.
    pub fn push(&mut self, mut bytes: &[u8]) {
        if self.config.is_none() {
            return;
        }
        if self.channels == 1 {
            self.rings[0].push_slice(bytes);
        } else {
            if let Some(c) = self.carry.take() {
                if let Some((&b, rest)) = bytes.split_first() {
                    self.rings[0].push(c);
                    self.rings[1].push(b);
                    bytes = rest;
                } else {
                    self.carry = Some(c);
                    return;
                }
            }
            let pairs = bytes.chunks_exact(2);
            if let [last] = pairs.remainder() {
                self.carry = Some(*last);
            }
            for p in pairs {
                self.rings[0].push(p[0]);
                self.rings[1].push(p[1]);
            }
        }
        self.scan();
    }

    fn scan(&mut self) {
        let Some(spec) = &self.spec else {
            self.scanned = self.end();
            return;
        };
        let decode = match spec.shape {
            TriggerShape::Decode { matcher, value, .. } => Some((matcher, value)),
            _ => None,
        };
        let two = self.channels == 2;
        let math = if spec.source >= 2 {
            spec.math_table.clone()
        } else {
            None
        };
        // Decoders and math read both channels; edge-like triggers read one.
        let src = if spec.source >= 2 {
            0
        } else {
            spec.source.min(self.channels - 1)
        };
        let ring_start = self.rings[src].start();
        if self.scanned < ring_start {
            self.trigger.reset();
            if let Some(f) = &mut self.filter {
                f.reset();
            }
            if let Some(d) = &mut self.decoder {
                d.reset();
            }
            self.scanned = ring_start;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        let mut scratch_b = std::mem::take(&mut self.scratch_b);
        let mut filtered = std::mem::take(&mut self.filtered);
        let need_b = two && (decode.is_some() || math.is_some());
        while self.scanned < self.rings[src].end() {
            let n = ((self.rings[src].end() - self.scanned) as usize).min(scratch.len());
            let base = self.scanned;
            if !self.rings[src].copy_to(base, &mut scratch[..n]) {
                break;
            }
            if need_b && !self.rings[1].copy_to(base, &mut scratch_b[..n]) {
                break;
            }
            if let Some((matcher, value)) = decode {
                self.annotations.clear();
                if let Some(d) = &mut self.decoder {
                    let b: &[u8] = if two { &scratch_b[..n] } else { &[] };
                    d.feed([&scratch[..n], b], base, &mut self.annotations);
                }
                for i in 0..self.annotations.len() {
                    let a = self.annotations[i];
                    if crate::decoding::matches(&a, matcher, value) {
                        self.add_pending(a.start as f64);
                    }
                }
                self.scanned = base + n as u64;
                continue;
            }
            if let Some(t) = &math {
                for i in 0..n {
                    let b = if two { scratch_b[i] } else { scratch[i] };
                    scratch[i] = t[(usize::from(scratch[i]) << 8) | usize::from(b)];
                }
            }
            let data: &[u8] = match &mut self.filter {
                Some(f) => {
                    f.process(&scratch[..n], &mut filtered[..n]);
                    &filtered[..n]
                }
                None => &scratch[..n],
            };
            let mut off = 0usize;
            while off < n {
                match self.trigger.scan(&data[off..n]) {
                    Some((i, pos)) => {
                        let p = base as f64 + off as f64 + pos;
                        if self.pending_len == MAX_PENDING {
                            self.pending.copy_within(1.., 0);
                            self.pending_len -= 1;
                        }
                        self.pending[self.pending_len] = p;
                        self.pending_len += 1;
                        off += i + 1;
                    }
                    None => break,
                }
            }
            self.scanned = base + n as u64;
        }
        self.scratch = scratch;
        self.scratch_b = scratch_b;
        self.filtered = filtered;
    }

    fn add_pending(&mut self, pos: f64) {
        if self.pending_len == MAX_PENDING {
            self.pending.copy_within(1.., 0);
            self.pending_len -= 1;
        }
        self.pending[self.pending_len] = pos;
        self.pending_len += 1;
    }

    /// The newest trigger whose whole window (plus margins) is available, or
    /// None. Older pending triggers are discarded.
    pub fn take_trigger(&mut self, w: &Window) -> Option<f64> {
        let end = self.end() as f64;
        let start = self.rings[0].start() as f64;
        let mut best = None;
        let mut keep_from = self.pending_len;
        for i in (0..self.pending_len).rev() {
            let t = self.pending[i];
            let first = t - w.pre - MARGIN as f64;
            let last = t + w.post() + MARGIN as f64;
            if last <= end && first >= start && t >= self.last_record_end as f64 {
                best = Some(t);
                keep_from = i + 1;
                break;
            }
            if last > end {
                keep_from = i; // not complete yet: keep it
            }
        }
        if best.is_some() || keep_from < self.pending_len {
            // Drop everything older than what we keep.
            let drop = if best.is_some() { keep_from } else { 0 };
            self.pending.copy_within(drop..self.pending_len, 0);
            self.pending_len -= drop;
        }
        best
    }

    /// Cut a record around trigger position `t` into `rec` (reusing its
    /// buffers). Returns false if the samples are not available.
    pub fn cut_triggered(&mut self, t: f64, w: &Window, rec: &mut Record) -> bool {
        let first = (t - w.pre).floor() as i64 - MARGIN as i64;
        if first < 0 {
            return false;
        }
        let len = w.len + 2 * MARGIN + 1;
        if !self.fill(first as u64, len, rec) {
            return false;
        }
        rec.trigger_index = t - first as f64;
        rec.triggered = true;
        rec.roll = false;
        rec.valid_from = 0;
        self.last_record_end = (first as u64) + len as u64;
        true
    }

    /// Cut an untriggered record from the newest samples. The trigger marker
    /// sits at `w.pre` samples from the window start.
    pub fn cut_latest(&mut self, w: &Window, roll: bool, rec: &mut Record) -> bool {
        let len = w.len + 2 * MARGIN + 1;
        let end = self.end();
        let held = end - self.rings[0].start();
        let avail = (held.min(len as u64)) as usize;
        if avail < 2 {
            return false;
        }
        let first = end - avail as u64;
        // Left-pad so the newest sample is at the right edge.
        let pad = len - avail;
        if !self.fill_at(first, len, pad, rec) {
            return false;
        }
        rec.valid_from = pad;
        rec.trigger_index = MARGIN as f64 + w.pre;
        rec.triggered = false;
        rec.roll = roll;
        self.last_record_end = end;
        true
    }

    fn fill(&self, first: u64, len: usize, rec: &mut Record) -> bool {
        self.fill_at(first, len, 0, rec)
    }

    /// Resize `rec` to `len` samples, fill the first `pad` with mid-scale and
    /// copy the rest from absolute index `first`.
    fn fill_at(&self, first: u64, len: usize, pad: usize, rec: &mut Record) -> bool {
        for (ch, data) in rec.data.iter_mut().enumerate() {
            let want = if ch < self.channels { len } else { 0 };
            data.resize(want, 0x80);
        }
        for ch in 0..self.channels {
            rec.data[ch][..pad].fill(0x80);
            if !self.rings[ch].copy_to(first, &mut rec.data[ch][pad..]) {
                return false;
            }
        }
        rec.channels = self.channels;
        rec.config = self.config;
        true
    }

    /// Samples since the last record ended (for auto-trigger timeouts).
    pub fn samples_since_record(&self) -> u64 {
        self.end().saturating_sub(self.last_record_end)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ripple_core::hw::{ChannelCount, SampleRate};

    fn cfg(ch: ChannelCount) -> DeviceConfig {
        DeviceConfig {
            channels: ch,
            rate: SampleRate::from_hz(1_000_000).unwrap(),
            ..Default::default()
        }
    }

    fn square(n: usize, period: usize, phase: usize) -> Vec<u8> {
        (0..n)
            .map(|i| {
                if ((i + phase) / (period / 2)) % 2 == 0 {
                    60
                } else {
                    200
                }
            })
            .collect()
    }

    #[test]
    fn ring_wraps_and_copies() {
        let mut r = ChannelRing::with_capacity(8);
        r.push_slice(&[1, 2, 3, 4, 5, 6]);
        r.push_slice(&[7, 8, 9, 10]);
        assert_eq!(r.start(), 2);
        let mut out = [0u8; 4];
        assert!(r.copy_to(5, &mut out));
        assert_eq!(out, [6, 7, 8, 9]);
        assert!(!r.copy_to(1, &mut out));
        assert!(!r.copy_to(8, &mut out));
        r.push_slice(&[0; 20]);
        assert_eq!(r.end(), 30);
    }

    #[test]
    fn deinterleaves_with_odd_splits() {
        let mut rec = Recorder::new();
        rec.begin_segment(cfg(ChannelCount::Two), 1024);
        rec.push(&[1, 101, 2]);
        rec.push(&[102, 3, 103]);
        let mut a = [0u8; 3];
        let mut b = [0u8; 3];
        assert!(rec.ring(0).copy_to(0, &mut a));
        assert!(rec.ring(1).copy_to(0, &mut b));
        assert_eq!(a, [1, 2, 3]);
        assert_eq!(b, [101, 102, 103]);
    }

    #[test]
    fn triggered_records_line_up() {
        let mut r = Recorder::new();
        r.begin_segment(cfg(ChannelCount::One), 100_000);
        r.set_trigger(Some(TriggerSpec::edge(0, Edge::Rising, 130.0, 10.0)));
        let w = Window::new(200e-6, 0.5, 0.0, 1e6); // 200 samples
        let mut record = Record::default();
        let mut seen = Vec::new();
        for phase in [0usize, 7, 13, 29] {
            let block = square(1000, 100, phase);
            for chunk in block.chunks(37) {
                r.push(chunk);
                if let Some(t) = r.take_trigger(&w) {
                    assert!(r.cut_triggered(t, &w, &mut record));
                    let ti = record.trigger_index;
                    // The trigger point is a real rising edge in the record.
                    let i = ti.floor() as usize;
                    assert!(record.data[0][i] < 130 && record.data[0][i + 1] >= 130);
                    // And sits at the requested position.
                    assert!((ti - (MARGIN as f64 + 100.0)).abs() < 1.0);
                    seen.push(ti);
                }
            }
        }
        assert!(!seen.is_empty());
    }

    #[test]
    fn latest_pads_until_full() {
        let mut r = Recorder::new();
        r.begin_segment(cfg(ChannelCount::One), 10_000);
        let w = Window::new(1e-3, 1.0, 0.0, 1e6); // 1000 samples
        r.push(&[90; 100]);
        let mut rec = Record::default();
        assert!(r.cut_latest(&w, true, &mut rec));
        assert_eq!(rec.len(), 1000 + 2 * MARGIN + 1);
        assert_eq!(rec.valid_from, rec.len() - 100);
        assert_eq!(rec.data[0][rec.len() - 1], 90);
    }

    #[test]
    fn discontinuity_resets_history() {
        let mut r = Recorder::new();
        r.begin_segment(cfg(ChannelCount::One), 4096);
        r.push(&[1; 500]);
        r.discontinuity();
        assert_eq!(r.end(), 0);
    }
}
