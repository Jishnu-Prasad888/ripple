// In-browser stand-in for the Tauri engine. Synthesises frames (binary, in the
// real wire format) and status objects that honour the settings, so the whole
// UI can be developed and demoed without the backend.

import type { Backend } from "../backend";
import { cloneSettings, defaultSettings, MAX_RATE_1CH, MAX_RATE_2CH, MEASURE_INFO, MEMORY_DEPTHS, pickGain, SAMPLE_RATES, zoomWording } from "../defaults";
import { FrameWriter } from "../frame";
import {
  Chan,
  FrameFlag,
  REF_SLOTS,
  SectionKind,
  SPECTRUM_DB,
  type Badge,
  type CalibrationResult,
  type CalibrationStep,
  type CaptureInfo,
  type ChannelIndex,
  type ChannelSettings,
  type ExportFormat,
  type MeasureChannel,
  type MeasurementValue,
  type RunAction,
  type RunState,
  type Settings,
  type Status,
} from "../types";
import { Fft, measure } from "./dsp";
import { SignalModel } from "./signals";

interface Rec {
  tTrig: number;
  tBegin: number;
  tEnd: number;
  rate: number;
  triggered: boolean;
  channels: [ChannelSettings, ChannelSettings];
}

interface StoredCapture {
  info: CaptureInfo;
  rec: Rec;
}

const FFT_N = 4096;
const MEAS_N = 4096;
const SAMPLES_PER_COLUMN = 16;
const HISTORY_MAX = 64;

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

function stamp(d = new Date()): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}_${p(d.getHours())}-${p(d.getMinutes())}-${p(d.getSeconds())}`;
}

export function downloadBlob(blob: Blob, name: string): void {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Normalise like the engine would: clamp, snap, cap. Exported for tests. */
export function normaliseSettings(input: Settings): Settings {
  const s = cloneSettings(input);
  for (const c of s.channels) {
    c.probe = c.probe === 10 ? 10 : 1;
    const lo = 1e-3 * c.probe;
    const hi = 10 * c.probe;
    c.voltsPerDiv = Math.min(hi, Math.max(lo, c.voltsPerDiv || lo));
    c.offset = Math.max(-40 * c.voltsPerDiv, Math.min(40 * c.voltsPerDiv, c.offset || 0));
  }
  s.timebase.secPerDiv = Math.min(50, Math.max(5e-9, s.timebase.secPerDiv || 1e-3));
  s.timebase.delay = Math.max(-1000 * s.timebase.secPerDiv, Math.min(1000 * s.timebase.secPerDiv, s.timebase.delay || 0));
  const t = s.trigger;
  t.position = Math.min(1, Math.max(0, t.position));
  const src = s.channels[t.source === 2 ? s.math.a : t.source];
  const lim = 5 * src.probe;
  t.level = Math.min(lim, Math.max(-lim, t.level));
  t.hysteresis = Math.min(lim, Math.max(0, t.hysteresis));
  const a = s.acquisition;
  a.averages = Math.min(256, Math.max(2, Math.round(a.averages)));
  if (a.sampleRate !== null) {
    const max = s.channels[1].enabled ? MAX_RATE_2CH : MAX_RATE_1CH;
    let best = SAMPLE_RATES[0] as number;
    for (const r of SAMPLE_RATES) if (r <= Math.min(max, a.sampleRate * 1.0001)) best = r;
    a.sampleRate = best;
  }
  if (a.memoryDepth !== null) {
    let best = MEMORY_DEPTHS[0] as number;
    for (const m of MEMORY_DEPTHS) if (Math.abs(Math.log(m / a.memoryDepth)) < Math.abs(Math.log(best / a.memoryDepth))) best = m;
    a.memoryDepth = best;
  }
  a.historyBudgetMb = Math.max(16, Math.min(8192, a.historyBudgetMb));
  s.display.columns = Math.max(16, Math.min(8192, Math.round(s.display.columns)));
  s.display.fft.averages = Math.max(1, Math.min(64, Math.round(s.display.fft.averages)));
  s.math.cutoffHz = Math.max(1, s.math.cutoffHz);
  s.math.voltsPerDiv = Math.max(1e-3, s.math.voltsPerDiv);
  s.measurements = s.measurements.slice(0, 8);
  s.calOutputHz = Math.round(Math.min(100000, Math.max(32, s.calOutputHz)));
  return s;
}

export class MockBackend implements Backend {
  readonly kind = "mock" as const;

  private settings = defaultSettings();
  private model = new SignalModel();
  private writer = new FrameWriter(256 * 1024);
  private onFrame: ((b: ArrayBuffer) => void) | null = null;
  private onStatus: ((s: Status) => void) | null = null;

  private state: RunState = "running";
  private rec: Rec | null = null;
  private seq = 0;
  private nextFrameAt = 0;
  private history: Rec[] = [];
  private historyIndex: number | null = null;
  private refs: (Float32Array | null)[] = new Array(REF_SLOTS).fill(null);
  private captures: StoredCapture[] = [];
  private file: StoredCapture | null = null;
  private hardware = false;
  private calibrated = true;
  private dirty = true;
  private statusDirty = true;
  private lastStatusAt = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;

  // Preallocated work buffers.
  private cols = 0;
  private mins: Float32Array[] = [];
  private maxs: Float32Array[] = [];
  private mathV = new Float32Array(0);
  private samples = new Float32Array(0);
  private meas: [Float32Array, Float32Array] = [new Float32Array(MEAS_N), new Float32Array(MEAS_N)];
  private measN = 0;
  private measDt = 1;
  private fft = new Fft(FFT_N);
  private fftIn = new Float32Array(FFT_N);
  private fftOut = new Float32Array(FFT_N / 2);
  private xy = new Float32Array(2048);
  private fftKey = "";

  private measValues: MeasurementValue[] = [];
  private stats: { n: number; mean: number; m2: number; min: number; max: number }[] = [];
  private statsKey = "";

  private frameTimes: number[] = [];
  private processingMs = 0;

  private clock(): number {
    return 1000 + performance.now() / 1000;
  }

  async subscribe(onFrame: (buf: ArrayBuffer) => void, onStatus: (s: Status) => void): Promise<void> {
    this.onFrame = onFrame;
    this.onStatus = onStatus;
    this.schedule();
  }

  private schedule(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      this.tick();
      this.schedule();
    }, 1000 / 60);
  }

  private get live(): boolean {
    return this.state === "running" || this.state === "waiting" || this.state === "triggered" || this.state === "auto" || this.state === "roll" || this.state === "single-armed";
  }

  private sampleRate(): number {
    const s = this.settings;
    const max = s.channels[1].enabled ? MAX_RATE_2CH : MAX_RATE_1CH;
    if (s.acquisition.sampleRate !== null) return Math.min(max, s.acquisition.sampleRate);
    const span = 10 * s.timebase.secPerDiv;
    let best = SAMPLE_RATES[0] as number;
    for (const r of SAMPLE_RATES) if (r <= max && span * r <= 2e6) best = r;
    return best;
  }

  private tLeft(s: Settings): number {
    const spd = s.timebase.secPerDiv;
    if (spd >= 0.1 && s.trigger.mode !== "single") return -10 * spd;
    return s.timebase.delay - s.trigger.position * 10 * spd;
  }

  private tick(): void {
    const now = this.clock();
    if (this.live && !this.file && !this.hardware) {
      if (now >= this.nextFrameAt) this.acquire(now);
    } else if (this.dirty && this.rec) {
      this.emitFrame(this.rec);
    }
    if (this.statusDirty || now - this.lastStatusAt > 0.1) this.emitStatus(now);
  }

  private acquire(now: number): void {
    const s = this.settings;
    const t0 = performance.now();
    const rate = this.sampleRate();
    const spd = s.timebase.secPerDiv;
    const span = 10 * spd;
    const depth = s.acquisition.memoryDepth;
    const dur = Math.max(span, depth ? depth / rate : 0);
    const left = this.tLeft(s);
    const extra = (dur - span) / 2;
    const roll = spd >= 0.1 && s.trigger.mode !== "single";
    let rec: Rec | null = null;
    let next: RunState = this.state;
    const chans = structuredClone(s.channels);
    if (roll) {
      rec = { tTrig: now, tBegin: -span, tEnd: 0, rate, triggered: false, channels: chans };
      next = "roll";
    } else {
      const tt = this.model.findTrigger(s, now);
      if (tt !== null) {
        rec = { tTrig: tt, tBegin: left - extra, tEnd: left + span + extra, rate, triggered: true, channels: chans };
        next = this.state === "single-armed" ? "paused" : "triggered";
      } else if (s.trigger.mode === "auto" && this.state !== "single-armed") {
        rec = { tTrig: now, tBegin: left - extra, tEnd: left + span + extra, rate, triggered: false, channels: chans };
        next = "auto";
      } else {
        next = this.state === "single-armed" ? "single-armed" : "waiting";
      }
    }
    if (next !== this.state) {
      this.state = next;
      this.statusDirty = true;
    }
    // Real acquisitions cannot outpace their own record length.
    this.nextFrameAt = now + Math.max(1 / 60, roll ? 1 / 30 : dur * 1.05);
    if (!rec) return;
    this.rec = rec;
    this.history.push(rec);
    if (this.history.length > HISTORY_MAX) this.history.shift();
    this.emitFrame(rec, this.state === "paused" ? FrameFlag.SINGLE | FrameFlag.PAUSED : 0);
    this.processingMs = performance.now() - t0;
    this.frameTimes.push(now);
    while (this.frameTimes.length && (this.frameTimes[0] as number) < now - 1) this.frameTimes.shift();
  }

  private ensureBuffers(cols: number): void {
    if (cols === this.cols) return;
    this.cols = cols;
    this.mins = [0, 1].map(() => new Float32Array(cols));
    this.maxs = [0, 1].map(() => new Float32Array(cols));
    this.mathV = new Float32Array(cols);
    this.samples = new Float32Array(cols * 4);
  }

  /** Render a record through the current view settings into a binary frame. */
  private emitFrame(rec: Rec, extraFlags = 0): void {
    this.dirty = false;
    const s = this.settings;
    const cols = s.display.columns;
    this.ensureBuffers(cols);
    const spd = s.timebase.secPerDiv;
    const span = 10 * spd;
    const roll = this.state === "roll";
    const left = roll ? rec.tBegin : this.tLeft(s);
    const tStep = span / cols;
    const tStart = left + tStep / 2;
    const rate = rec.rate;
    const recA = rec.tTrig + rec.tBegin;
    const recB = rec.tTrig + rec.tEnd;
    const visibleSamples = span * rate;

    let flags = extraFlags;
    if (rec.triggered) flags |= FrameFlag.TRIGGERED;
    if (roll) flags |= FrameFlag.ROLL;
    if (this.file) flags |= FrameFlag.FILE;
    if (this.state === "paused") flags |= FrameFlag.PAUSED;

    const w = this.writer;
    w.begin({ flags, seq: ++this.seq, tStart, tStep, columns: cols, sampleRate: rate, recordLen: Math.round((rec.tEnd - rec.tBegin) * rate) });

    const needMath = s.math.enabled;
    const interp = s.display.interpolation;
    for (const ch of [0, 1] as const) {
      const cs = rec.channels[ch];
      const used = s.channels[ch].enabled || (needMath && (s.math.a === ch || s.math.b === ch));
      if (!used) continue;
      const { range } = pickGain(cs.voltsPerDiv, cs.probe);
      const mn = this.mins[ch] as Float32Array;
      const mx = this.maxs[ch] as Float32Array;
      for (let i = 0; i < cols; i++) {
        const tc = rec.tTrig + tStart + i * tStep;
        const a = tc - tStep / 2;
        const b = tc + tStep / 2;
        if (b < recA || a > recB) {
          mn[i] = NaN;
          mx[i] = NaN;
          continue;
        }
        const kA = Math.ceil(Math.max(a, recA) * rate);
        const kB = Math.floor(Math.min(b, recB) * rate);
        const count = kB - kA + 1;
        if (count >= 1) {
          let lo = Infinity;
          let hi = -Infinity;
          const n = Math.min(count, SAMPLES_PER_COLUMN);
          for (let j = 0; j < n; j++) {
            const k = n === 1 ? kA : kA + Math.round((j * (count - 1)) / (n - 1));
            const v = this.model.sample(ch, k, rate, cs, range);
            if (v < lo) lo = v;
            if (v > hi) hi = v;
          }
          mn[i] = lo;
          mx[i] = hi;
        } else {
          // Zoomed in past the sample rate: interpolate between real samples.
          const x = tc * rate;
          const k0 = Math.floor(x);
          const fr = x - k0;
          const v0 = this.model.sample(ch, k0, rate, cs, range);
          const v1 = this.model.sample(ch, k0 + 1, rate, cs, range);
          let v: number;
          if (interp === "sinc") {
            const sg = cs.invert ? -1 : 1;
            const c0 = sg * this.model.clean(ch, k0 / rate, cs);
            const c1 = sg * this.model.clean(ch, (k0 + 1) / rate, cs);
            const ct = sg * this.model.clean(ch, tc, cs);
            v = ct + (v0 - c0) * (1 - fr) + (v1 - c1) * fr;
          } else {
            v = v0 + (v1 - v0) * fr;
          }
          mn[i] = v;
          mx[i] = v;
        }
      }
      if (s.channels[ch].enabled) w.section(SectionKind.Trace, ch, 0, [mn, mx]);

      // Real sample points when fewer samples than columns are visible.
      if (s.channels[ch].enabled && visibleSamples < cols) {
        const kA = Math.ceil(Math.max(rec.tTrig + left, recA) * rate);
        const kB = Math.floor(Math.min(rec.tTrig + left + span, recB) * rate);
        let n = 0;
        for (let k = kA; k <= kB && n + 2 <= this.samples.length; k++) {
          this.samples[n++] = k / rate - rec.tTrig;
          this.samples[n++] = this.model.sample(ch, k, rate, cs, range);
        }
        w.section(SectionKind.Samples, ch, 0, [this.samples.subarray(0, n)]);
      }
    }

    if (needMath) {
      this.computeMath(cols, tStep);
      w.section(SectionKind.Trace, Chan.MATH, 0, [this.mathV, this.mathV]);
    }

    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const r = this.refs[slot];
      if (!r) continue;
      if (r.length === cols * 2) w.section(SectionKind.Trace, Chan.REF_BASE + slot, 0, [r]);
    }

    this.fillMeasurementBuffers(rec, left, span);

    if (s.display.xy) {
      const n = Math.min(this.measN, this.xy.length / 2);
      const stride = this.measN / n;
      for (let i = 0; i < n; i++) {
        const k = Math.floor(i * stride);
        this.xy[2 * i] = this.meas[0][k] as number;
        this.xy[2 * i + 1] = this.meas[1][k] as number;
      }
      w.section(SectionKind.Xy, 0, 0, [this.xy.subarray(0, 2 * n)]);
    }

    if (s.display.fft.enabled) this.writeSpectrum(w, rec, cols, tStep);

    this.computeMeasurements(cols, tStep);

    const buf = w.finish();
    this.onFrame?.(buf);
  }

  private computeMath(cols: number, dt: number): void {
    const m = this.settings.math;
    const A = this.mins[m.a] as Float32Array;
    const Amx = this.maxs[m.a] as Float32Array;
    const B = this.mins[m.b] as Float32Array;
    const Bmx = this.maxs[m.b] as Float32Array;
    const out = this.mathV;
    const alpha = 1 - Math.exp(-2 * Math.PI * m.cutoffHz * dt);
    let acc = 0;
    let lp = NaN;
    let prev = NaN;
    for (let i = 0; i < cols; i++) {
      const a = ((A[i] as number) + (Amx[i] as number)) / 2;
      const b = ((B[i] as number) + (Bmx[i] as number)) / 2;
      let v: number;
      switch (m.op) {
        case "add":
          v = a + b;
          break;
        case "sub":
          v = a - b;
          break;
        case "mul":
          v = a * b;
          break;
        case "div":
          v = Math.abs(b) < 1e-3 ? NaN : a / b;
          break;
        case "integrate":
          if (!Number.isNaN(a)) acc += a * dt;
          v = Number.isNaN(a) ? NaN : acc;
          break;
        case "differentiate":
          v = Number.isNaN(prev) ? NaN : (a - prev) / dt;
          prev = a;
          break;
        case "lowpass":
        case "highpass":
          lp = Number.isNaN(lp) ? a : lp + alpha * (a - lp);
          v = m.op === "lowpass" ? lp : a - lp;
          break;
      }
      out[i] = v;
    }
  }

  private fillMeasurementBuffers(rec: Rec, left: number, span: number): void {
    const rate = rec.rate;
    const a = Math.max(rec.tTrig + left, rec.tTrig + rec.tBegin);
    const b = Math.min(rec.tTrig + left + span, rec.tTrig + rec.tEnd);
    const kA = Math.ceil(a * rate);
    const kB = Math.floor(b * rate);
    const count = Math.max(0, kB - kA + 1);
    const n = Math.min(MEAS_N, count);
    this.measN = n;
    this.measDt = n > 1 ? ((count - 1) / (n - 1)) / rate : 1 / rate;
    for (const ch of [0, 1] as const) {
      const cs = rec.channels[ch];
      const { range } = pickGain(cs.voltsPerDiv, cs.probe);
      const out = this.meas[ch];
      for (let i = 0; i < n; i++) {
        const k = n === count ? kA + i : kA + Math.round((i * (count - 1)) / (n - 1));
        out[i] = this.model.sample(ch, k, rate, cs, range);
      }
    }
  }

  private writeSpectrum(w: FrameWriter, rec: Rec, cols: number, colDt: number): void {
    const f = this.settings.display.fft;
    const key = JSON.stringify([f, this.settings.timebase, this.settings.channels]);
    const avg = key === this.fftKey ? f.averages : 1;
    this.fftKey = key;
    let fdt: number;
    if (f.source === 2) {
      // Resample the math trace onto the FFT length (zero-order hold).
      const n = cols;
      for (let i = 0; i < FFT_N; i++) {
        const v = this.mathV[Math.min(n - 1, Math.floor((i * n) / FFT_N))] as number;
        this.fftIn[i] = Number.isNaN(v) ? 0 : v;
      }
      fdt = (colDt * n) / FFT_N;
    } else {
      // Like an engine FFT over a deeper record: 8 screens, decimated to FFT_N points.
      const ch = f.source;
      const cs = rec.channels[ch];
      const { range } = pickGain(cs.voltsPerDiv, cs.probe);
      const span = 8 * colDt * cols;
      fdt = Math.max(1 / rec.rate, span / FFT_N);
      const t0 = rec.tTrig + rec.tBegin;
      for (let i = 0; i < FFT_N; i++) this.fftIn[i] = this.model.sample(ch, Math.round((t0 + i * fdt) * rec.rate), rec.rate, cs, range);
    }
    this.fft.run(this.fftIn, f.window, this.fftOut, avg);
    const db = f.scale === "db";
    if (db) for (let i = 0; i < this.fftOut.length; i++) this.fftOut[i] = 20 * Math.log10(Math.max(1e-7, this.fftOut[i] as number));
    w.section(SectionKind.Spectrum, f.source, db ? SPECTRUM_DB : 0, [[0, 1 / (FFT_N * fdt)], this.fftOut]);
  }

  private computeMeasurements(cols: number, colDt: number): void {
    const s = this.settings;
    const key = JSON.stringify([s.measurements, s.channels, s.timebase, s.trigger, s.math]);
    if (key !== this.statsKey) {
      this.statsKey = key;
      this.stats = s.measurements.map(() => ({ n: 0, mean: 0, m2: 0, min: Infinity, max: -Infinity }));
    }
    this.measValues = s.measurements.map((m, i) => {
      let value: number | null;
      if (m.channel === 2) {
        value = s.math.enabled ? measure(m.kind, this.mathV, cols, colDt) : null;
      } else {
        const other = this.meas[m.channel === 0 ? 1 : 0];
        value = s.channels[m.channel].enabled || m.kind === "phase" ? measure(m.kind, this.meas[m.channel], this.measN, this.measDt, other) : null;
      }
      if (value !== null && !Number.isFinite(value)) value = null;
      const st = this.stats[i];
      if (st && value !== null && this.live) {
        st.n++;
        const d = value - st.mean;
        st.mean += d / st.n;
        st.m2 += d * (value - st.mean);
        st.min = Math.min(st.min, value);
        st.max = Math.max(st.max, value);
      }
      return {
        kind: m.kind,
        channel: m.channel,
        value,
        unit: MEASURE_INFO[m.kind].unit,
        stats:
          s.measureStats && st && st.n > 0
            ? { min: st.min, max: st.max, mean: st.mean, std: st.n > 1 ? Math.sqrt(st.m2 / (st.n - 1)) : 0, count: st.n }
            : null,
      };
    });
    this.statusDirty = true;
  }

  private emitStatus(now: number): void {
    this.lastStatusAt = now;
    this.statusDirty = false;
    const s = this.settings;
    const g = [pickGain(s.channels[0].voltsPerDiv, s.channels[0].probe), pickGain(s.channels[1].voltsPerDiv, s.channels[1].probe)] as const;
    const clipping: [boolean, boolean] = [this.model.clipping(0, s.channels[0]) && s.channels[0].enabled, this.model.clipping(1, s.channels[1]) && s.channels[1].enabled];
    const zoom: [boolean, boolean] = [g[0].digitalZoom, g[1].digitalZoom];
    const messages: Badge[] = [];
    if (this.hardware) {
      messages.push({ level: "error", code: "no-device", text: "No Hantek 6022BE found. Plug it in, or switch to the demo source." });
    } else {
      if (clipping[0]) messages.push({ level: "error", code: "clip-ch1", text: "CH1 clipping: the signal exceeds the hardware range" });
      if (clipping[1]) messages.push({ level: "error", code: "clip-ch2", text: "CH2 clipping: the signal exceeds the hardware range" });
      if (zoom[0] && s.channels[0].enabled) messages.push({ level: "info", code: "zoom-ch1", text: zoomWording(0, g[0].gain, s.channels[0].voltsPerDiv, s.channels[0].probe).long });
      if (zoom[1] && s.channels[1].enabled) messages.push({ level: "info", code: "zoom-ch2", text: zoomWording(1, g[1].gain, s.channels[1].voltsPerDiv, s.channels[1].probe).long });
      if (this.file) messages.push({ level: "info", code: "file-replay", text: `Replaying ${this.file.info.name}` });
      const req = s.acquisition.sampleRate;
      if (req !== null && s.channels[1].enabled && req > MAX_RATE_2CH) messages.push({ level: "warn", code: "rate-limited", text: "Two-channel rate cap: 15 MS/s" });
    }
    const rate = this.rec?.rate ?? this.sampleRate();
    const status: Status = {
      state: this.hardware ? "disconnected" : this.state,
      source: this.hardware
        ? { kind: "none", name: "Hantek 6022BE", serial: null, firmware: null, connected: false, file: null }
        : this.file
          ? { kind: "file", name: this.file.info.name, serial: null, firmware: null, connected: true, file: this.file.info.path }
          : { kind: "simulator", name: "Demo signal", serial: "SIM-0001", firmware: "mock", connected: true, file: null },
      sampleRate: rate,
      recordLength: this.rec ? Math.round((this.rec.tEnd - this.rec.tBegin) * this.rec.rate) : 0,
      activeChannels: s.channels[1].enabled ? 2 : 1,
      hardwareGain: [g[0].gain, g[1].gain],
      digitalZoom: zoom,
      clipping,
      calibrated: this.calibrated,
      measurements: this.measValues,
      history: { count: this.history.length, index: this.historyIndex },
      perf: {
        bufferFill: this.live ? 0.02 + 0.03 * Math.abs(Math.sin(now * 0.7)) : 0,
        lostBlocks: 0,
        lostBytes: 0,
        processingMs: this.processingMs,
        engineFps: this.live ? this.frameTimes.length : 0,
      },
      messages,
    };
    this.onStatus?.(status);
  }

  private changed(): void {
    this.dirty = true;
    this.statusDirty = true;
  }

  // ---- commands ----

  async getSettings(): Promise<Settings> {
    await sleep(5);
    return cloneSettings(this.settings);
  }

  async applySettings(settings: Settings): Promise<Settings> {
    this.settings = normaliseSettings(settings);
    this.model.calHz = this.settings.calOutputHz;
    if (this.state === "single-armed" && this.settings.trigger.mode !== "single") this.state = "running";
    this.changed();
    // Let a live acquisition pick the change up immediately.
    this.nextFrameAt = 0;
    await sleep(2);
    return cloneSettings(this.settings);
  }

  async runControl(action: RunAction): Promise<void> {
    this.historyIndex = null;
    switch (action) {
      case "run":
        this.state = this.settings.trigger.mode === "single" ? "single-armed" : "running";
        this.nextFrameAt = 0;
        break;
      case "stop":
        this.state = "stopped";
        break;
      case "single":
        this.state = "single-armed";
        this.nextFrameAt = 0;
        break;
      case "toggle_pause":
        if (this.state === "paused" || this.state === "stopped") {
          this.state = "running";
          this.nextFrameAt = 0;
        } else {
          this.state = "paused";
        }
        break;
    }
    this.changed();
  }

  async autoset(): Promise<Settings> {
    const s = cloneSettings(this.settings);
    s.channels[0] = { ...s.channels[0], enabled: true, voltsPerDiv: 1, offset: 2, coupling: "dc" };
    s.channels[1] = { ...s.channels[1], enabled: true, voltsPerDiv: 1, offset: -2, coupling: "dc" };
    s.timebase = { secPerDiv: 200e-6, delay: 0 };
    s.trigger = { ...s.trigger, mode: "auto", source: 0, edge: "rising", level: 0, position: 0.5 };
    await sleep(120);
    if (this.state === "stopped" || this.state === "paused") this.state = "running";
    return this.applySettings(s);
  }

  async historyStep(delta: number): Promise<void> {
    if (this.state !== "paused" || this.history.length === 0) return;
    const cur = this.historyIndex ?? this.history.length - 1;
    const next = Math.max(0, Math.min(this.history.length - 1, cur + delta));
    this.historyIndex = next;
    this.rec = this.history[next] ?? this.rec;
    this.changed();
  }

  async setReference(slot: number, channel: MeasureChannel | null): Promise<void> {
    if (slot < 0 || slot >= REF_SLOTS) throw new Error(`no reference slot ${slot}`);
    if (channel === null) {
      this.refs[slot] = null;
    } else {
      const cols = this.cols;
      if (!cols) throw new Error("no waveform to copy yet");
      const r = new Float32Array(cols * 2);
      if (channel === 2) {
        r.set(this.mathV, 0);
        r.set(this.mathV, cols);
      } else {
        r.set(this.mins[channel] as Float32Array, 0);
        r.set(this.maxs[channel] as Float32Array, cols);
      }
      this.refs[slot] = r;
    }
    this.changed();
  }

  async saveCapture(path: string | null, note: string, tags: string[]): Promise<string> {
    if (!this.rec) throw new Error("nothing to save yet");
    const name = `ripple_${stamp()}.ripple`;
    const p = path ?? `~/Documents/Ripple/${name}`;
    const info: CaptureInfo = {
      path: p,
      name: p.split("/").pop() ?? name,
      timestamp: new Date().toISOString(),
      note,
      tags,
      sampleRate: this.rec.rate,
      recordLength: Math.round((this.rec.tEnd - this.rec.tBegin) * this.rec.rate),
      channels: this.settings.channels[1].enabled ? 2 : 1,
    };
    this.captures.unshift({ info, rec: structuredClone(this.rec) });
    await sleep(80);
    return p;
  }

  async openCapture(path: string): Promise<void> {
    let c = this.captures.find((x) => x.info.path === path);
    if (!c) {
      // A file picked from disk in the browser: replay a frozen demo record under its name.
      const base = this.rec ?? { tTrig: this.clock(), tBegin: -1e-3, tEnd: 1e-3, rate: 15e6, triggered: true, channels: structuredClone(this.settings.channels) };
      c = {
        info: { path, name: path.split(/[\\/]/).pop() ?? path, timestamp: new Date().toISOString(), note: "", tags: [], sampleRate: base.rate, recordLength: Math.round((base.tEnd - base.tBegin) * base.rate), channels: 2 },
        rec: structuredClone(base),
      };
    }
    await sleep(60);
    this.file = c;
    this.rec = structuredClone(c.rec);
    this.state = "paused";
    this.historyIndex = null;
    this.changed();
  }

  async closeCapture(): Promise<void> {
    this.file = null;
    this.state = "running";
    this.nextFrameAt = 0;
    this.changed();
  }

  async exportCapture(path: string, format: ExportFormat): Promise<void> {
    const rec = this.rec;
    if (!rec) throw new Error("nothing to export yet");
    const n = Math.min(100_000, Math.round((rec.tEnd - rec.tBegin) * rec.rate));
    const k0 = Math.ceil((rec.tTrig + rec.tBegin) * rec.rate);
    const ch = [0, 1].map((c) => {
      const cs = rec.channels[c as 0 | 1];
      const { range } = pickGain(cs.voltsPerDiv, cs.probe);
      const out = new Float32Array(n);
      for (let i = 0; i < n; i++) out[i] = this.model.sample(c as 0 | 1, k0 + i, rec.rate, cs, range);
      return out;
    }) as [Float32Array<ArrayBuffer>, Float32Array<ArrayBuffer>];
    let blob: Blob;
    if (format === "csv") {
      const lines = ["time_s,ch1_v,ch2_v"];
      for (let i = 0; i < n; i++) lines.push(`${((k0 + i) / rec.rate - rec.tTrig).toExponential(6)},${ch[0][i]!.toFixed(4)},${ch[1][i]!.toFixed(4)}`);
      blob = new Blob([lines.join("\n")], { type: "text/csv" });
    } else if (format === "npy") {
      const header = `{'descr': '<f4', 'fortran_order': False, 'shape': (2, ${n}), }`;
      const pad = 64 - ((10 + header.length + 1) % 64);
      const h = header + " ".repeat(pad) + "\n";
      const pre = new Uint8Array(10 + h.length);
      pre.set([0x93, 0x4e, 0x55, 0x4d, 0x50, 0x59, 1, 0, h.length & 0xff, h.length >> 8]);
      for (let i = 0; i < h.length; i++) pre[10 + i] = h.charCodeAt(i);
      blob = new Blob([pre, ch[0], ch[1]], { type: "application/octet-stream" });
    } else {
      const data = new Int16Array(n * 2);
      for (let i = 0; i < n; i++) {
        data[2 * i] = Math.max(-32768, Math.min(32767, Math.round((ch[0][i]! / 5) * 32767)));
        data[2 * i + 1] = Math.max(-32768, Math.min(32767, Math.round((ch[1][i]! / 5) * 32767)));
      }
      const hdr = new DataView(new ArrayBuffer(44));
      const sr = Math.min(4294967295, Math.round(rec.rate));
      const str = (o: number, t: string) => [...t].forEach((c, i) => hdr.setUint8(o + i, c.charCodeAt(0)));
      str(0, "RIFF");
      hdr.setUint32(4, 36 + data.byteLength, true);
      str(8, "WAVE");
      str(12, "fmt ");
      hdr.setUint32(16, 16, true);
      hdr.setUint16(20, 1, true);
      hdr.setUint16(22, 2, true);
      hdr.setUint32(24, sr, true);
      hdr.setUint32(28, sr * 4, true);
      hdr.setUint16(32, 4, true);
      hdr.setUint16(34, 16, true);
      str(36, "data");
      hdr.setUint32(40, data.byteLength, true);
      blob = new Blob([hdr.buffer, data.buffer], { type: "audio/wav" });
    }
    downloadBlob(blob, path.split(/[\\/]/).pop() ?? `export.${format}`);
  }

  async listCaptures(): Promise<CaptureInfo[]> {
    await sleep(30);
    if (this.captures.length === 0) this.seedCaptures();
    return this.captures.map((c) => c.info);
  }

  private seedCaptures(): void {
    const base = { tTrig: 1000.000123, tBegin: -1e-3, tEnd: 1e-3, rate: 15e6, triggered: true, channels: structuredClone(this.settings.channels) };
    const mk = (name: string, daysAgo: number, note: string, tags: string[], rate: number): StoredCapture => ({
      info: {
        path: `~/Documents/Ripple/${name}`,
        name,
        timestamp: new Date(Date.now() - daysAgo * 86400e3).toISOString(),
        note,
        tags,
        sampleRate: rate,
        recordLength: 30000,
        channels: 2,
      },
      rec: { ...base, rate },
    });
    this.captures.push(
      mk("ripple_2026-12-04_22-41-07.ripple", 1, "Cal output after probe compensation", ["probe", "cal"], 15e6),
      mk("ripple_2026-12-02_18-03-55.ripple", 3, "PWM ringing on the motor driver gate", ["pwm", "ringing"], 10e6),
      mk("ripple_2026-11-28_09-12-30.ripple", 7, "", [], 1e6),
    );
  }

  async saveScreenshot(pngBase64: string, copy: boolean): Promise<string> {
    const bin = atob(pngBase64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    const blob = new Blob([bytes], { type: "image/png" });
    if (copy && typeof ClipboardItem !== "undefined" && navigator.clipboard?.write) {
      try {
        await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
        return "clipboard";
      } catch {
        // Fall through to a download.
      }
    }
    const name = `ripple_${stamp()}.png`;
    downloadBlob(blob, name);
    return `Downloads/${name}`;
  }

  async calibrationMeasure(step: CalibrationStep, channel: ChannelIndex): Promise<CalibrationResult> {
    await sleep(900);
    const rnd = (k: number) => Math.sin(k * 12.9898 + channel * 78.233) * 0.5;
    const perGain = [1, 2, 5, 10].map((gain, i) =>
      step === "zero"
        ? { gain, offset: 0.012 * rnd(i) * (gain / 2), gainFactor: 1, ok: true }
        : { gain, offset: 0, gainFactor: 1 + 0.03 * rnd(i + 4), ok: true },
    );
    return {
      channel,
      step,
      perGain,
      message: step === "zero" ? `CH${channel + 1} zero offsets measured at 4 gains` : `CH${channel + 1} gain measured against the ${this.settings.calOutputHz} Hz calibration output`,
    };
  }

  async calibrationCommit(_toEeprom: boolean): Promise<void> {
    await sleep(200);
    this.calibrated = true;
    this.statusDirty = true;
  }

  async calibrationReset(): Promise<void> {
    await sleep(100);
    this.statusDirty = true;
  }

  async connectDemo(): Promise<void> {
    this.hardware = false;
    this.file = null;
    this.state = "running";
    this.nextFrameAt = 0;
    this.changed();
  }

  async connectHardware(): Promise<void> {
    await sleep(300);
    this.hardware = true;
    this.state = "disconnected";
    this.changed();
  }

  pickOpenCapture(): Promise<string | null> {
    return new Promise((resolve) => {
      const input = document.createElement("input");
      input.type = "file";
      input.accept = ".ripple";
      input.addEventListener("change", () => resolve(input.files?.[0]?.name ?? null), { once: true });
      input.addEventListener("cancel", () => resolve(null), { once: true });
      input.click();
    });
  }

  async pickSavePath(kind: ExportFormat | "ripple", defaultName: string): Promise<string | null> {
    const ext = kind === "ripple" ? "ripple" : kind;
    return defaultName.endsWith(`.${ext}`) ? defaultName : `${defaultName}.${ext}`;
  }
}
