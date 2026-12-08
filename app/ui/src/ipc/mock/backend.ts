// In-browser stand-in for the Tauri engine. Synthesises frames (binary, in the
// real wire format) and status objects that honour the settings, so the whole
// UI can be developed and demoed without the backend.

import type { Backend, SaveKind } from "../backend";
import { formatRate } from "../../util/si";
import { cloneSettings, defaultSettings, MAX_RATE_1CH, MAX_RATE_2CH, MEASURE_INFO, MEMORY_DEPTHS, pickGain, SAMPLE_RATES, zoomWording } from "../defaults";
import { FrameWriter } from "../frame";
import {
  ANN_ERRORS,
  Chan,
  FrameFlag,
  REF_SLOTS,
  SectionKind,
  SPECTRUM_DB,
  TABLE_KINDS,
  type ActionsConfig,
  type AppEvent,
  type AutomationState,
  type Badge,
  type BodePoint,
  type BodeRequest,
  type CalibrationResult,
  type CalibrationStep,
  type CaptureInfo,
  type ChannelIndex,
  type ChannelSettings,
  type CurveStatus,
  type DemoPart,
  type ExportFormat,
  type MeasureChannel,
  type MeasureKind,
  type MeasurementValue,
  type RemoteConfig,
  type RunAction,
  type RunState,
  type Settings,
  type SetupInfo,
  type SigrokDecoded,
  type SigrokStatus,
  type Status,
  type UsbDevice,
  type UsbScan,
} from "../types";
import { EyeAccumulator, histogram, maskEnvelope, maskFails } from "./analysis";
import { solveCurve, type MockDrive } from "./curve";
import { decoderName } from "../../state/describe";
import { Formula, mathUses } from "../../state/formula";
import { Fft, measure, periods, toneMetrics, type ToneMetrics } from "./dsp";
import { search, type Query } from "./search";
import { EYE_BIT_RATE, SignalModel } from "./signals";

interface Rec {
  tTrig: number;
  tBegin: number;
  tEnd: number;
  rate: number;
  triggered: boolean;
  channels: [ChannelSettings, ChannelSettings];
  /** Status.recordSeq while this record is shown. */
  seq?: number;
}

interface BodeState {
  running: boolean;
  progress: number;
  points: BodePoint[];
  error: string | null;
  timer: ReturnType<typeof setInterval> | null;
}

interface StoredCapture {
  info: CaptureInfo;
  rec: Rec;
}

const FFT_N = 4096;
const MEAS_N = 4096;
/** Points the mock searches across the whole record. */
const SEARCH_N = 50_000;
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
  const mt = (s as { measureTable?: boolean[] }).measureTable;
  s.measureTable = [!!mt?.[0], !!mt?.[1], !!mt?.[2]];
  s.calOutputHz = Math.round(Math.min(100000, Math.max(32, s.calOutputHz)));
  // v2
  a.etsFactor = Math.round(Math.min(64, Math.max(2, a.etsFactor || 10)));
  const z = s.display.zoom;
  z.factor = Math.min(1000, Math.max(2, z.factor || 10));
  if (!Number.isFinite(z.center)) z.center = 0;
  const p = t.pulse;
  p.t1 = Math.max(1e-9, p.t1);
  p.t2 = Math.max(1e-9, p.t2);
  if (p.t2 < p.t1) [p.t1, p.t2] = [p.t2, p.t1];
  if (t.runt.high < t.runt.low) [t.runt.low, t.runt.high] = [t.runt.high, t.runt.low];
  if (t.slope.high < t.slope.low) [t.slope.low, t.slope.high] = [t.slope.high, t.slope.low];
  t.timeout.time = Math.max(1e-9, t.timeout.time);
  t.slope.time = Math.max(1e-9, t.slope.time);
  t.decode.value = Math.max(0, Math.min(65535, Math.round(t.decode.value)));
  for (const d of s.decoders) {
    d.uart.baud = Math.round(Math.min(10e6, Math.max(50, d.uart.baud)));
    d.spi.bits = Math.round(Math.min(16, Math.max(4, d.spi.bits)));
    d.spi.gap = Math.min(1, Math.max(1e-8, d.spi.gap));
  }
  const an = s.analysis;
  an.histogram.bins = Math.round(Math.min(1024, Math.max(16, an.histogram.bins)));
  an.mask.toleranceX = Math.min(4, Math.max(0, an.mask.toleranceX));
  an.mask.toleranceY = Math.min(4, Math.max(0, an.mask.toleranceY));
  // The engine keeps two reference slots for masks.
  an.mask.reference = an.mask.reference === 1 ? 1 : 0;
  if (an.eye.bitRate !== null) an.eye.bitRate = Math.max(1, an.eye.bitRate);
  return s;
}

export class MockBackend implements Backend {
  readonly kind = "mock" as const;

  private settings = defaultSettings();
  private model = new SignalModel();
  private writer = new FrameWriter(256 * 1024);
  private onFrame: ((b: ArrayBuffer) => void) | null = null;
  private onStatus: ((s: Status) => void) | null = null;
  private onEvent: ((e: AppEvent) => void) | null = null;
  private automation: AutomationState = {
    remote: { enabled: false, port: 5025 },
    actions: { enabled: false, on: "trigger", save: true, beep: false, runCommand: false, command: "", minInterval: 2 },
    listening: null,
    clients: 0,
    remoteError: null,
    fired: 0,
    lastError: null,
  };
  private actionAt = -Infinity;
  private demoPart: DemoPart | null = null;
  private curvePp = { v: 0, i: 0 };

  private state: RunState = "running";
  private rec: Rec | null = null;
  private recSeq = 0;
  private seq = 0;
  private nextFrameAt = 0;
  private history: Rec[] = [];
  private historyIndex: number | null = null;
  private refs: (Float32Array | null)[] = new Array(REF_SLOTS).fill(null);
  private captures: StoredCapture[] = [];
  private file: StoredCapture | null = null;
  /** No scope: the state the desktop app is in when none is found. The page
   *  starts like this with `?scope=none`. */
  private hardware = typeof location !== "undefined" && new URLSearchParams(location.search).get("scope") === "none";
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

  // v2 state
  private zMins: Float32Array[] = [];
  private zMaxs: Float32Array[] = [];
  private zMath = new Float32Array(0);
  private maskLo = new Float32Array(0);
  private maskHi = new Float32Array(0);
  private annBuf: number[] = [];
  private laneErrors: [number, number] = [0, 0];
  private hist = new Float32Array(0);
  private eye = new EyeAccumulator();
  private eyeFilled = false;
  private eyeStatus: { bitRate: number; ui: number } | null = null;
  private maskActive = false;
  private maskKey = "";
  private maskCount = { tested: 0, failed: 0 };
  private maskFailAt = -Infinity;
  private logger: { path: string; bytes: number; samples: number; seconds: number; maxBytes: number | null; lastAt: number } | null = null;
  private bode: BodeState | null = null;
  private seeded = false;
  private toneIn = new Float32Array(FFT_N);
  private toneCache = new Map<number, ToneMetrics | null>();
  private memSetups = new Map<string, { settings: Settings; modified: string }>();

  private tableValues: MeasurementValue[] = [];
  private measValues: MeasurementValue[] = [];
  private stats: { n: number; mean: number; m2: number; min: number; max: number }[] = [];
  private statsKey = "";

  private frameTimes: number[] = [];
  private processingMs = 0;

  private clock(): number {
    return 1000 + performance.now() / 1000;
  }

  async subscribe(onFrame: (buf: ArrayBuffer) => void, onStatus: (s: Status) => void, onEvent?: (e: AppEvent) => void): Promise<void> {
    this.onFrame = onFrame;
    this.onStatus = onStatus;
    this.onEvent = onEvent ?? null;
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

  private etsKey = "";
  private etsRecords = 0;

  /** Fraction of ETS phase bins filled: about three records per bin. */
  private etsFill(): number {
    return Math.min(1, this.etsRecords / (3 * this.settings.acquisition.etsFactor));
  }

  private acquire(now: number): void {
    const s = this.settings;
    const t0 = performance.now();
    const spd = s.timebase.secPerDiv;
    // ETS interleaves repetitive records to an effective rate of rate × factor.
    // Like the engine, it sends plain records until half the phase bins are filled.
    const etsKey = s.acquisition.mode === "ets" && spd < 0.1 ? JSON.stringify([s.acquisition.etsFactor, s.timebase, s.trigger]) : "";
    if (etsKey !== this.etsKey) {
      this.etsKey = etsKey;
      this.etsRecords = 0;
    }
    if (etsKey) this.etsRecords++;
    const rate = this.sampleRate() * (etsKey && this.etsFill() >= 0.5 ? s.acquisition.etsFactor : 1);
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
    rec.seq = ++this.recSeq;
    if (rec.triggered) this.triggerAction(now);
    this.rec = rec;
    this.history.push(rec);
    if (this.history.length > HISTORY_MAX) this.history.shift();
    this.emitFrame(rec, this.state === "paused" ? FrameFlag.SINGLE | FrameFlag.PAUSED : 0, true);
    this.processingMs = performance.now() - t0;
    this.frameTimes.push(now);
    while (this.frameTimes.length && (this.frameTimes[0] as number) < now - 1) this.frameTimes.shift();
  }

  private ensureBuffers(cols: number): void {
    if (cols === this.cols) return;
    this.cols = cols;
    this.mins = [0, 1].map(() => new Float32Array(cols));
    this.maxs = [0, 1].map(() => new Float32Array(cols));
    this.zMins = [0, 1].map(() => new Float32Array(cols));
    this.zMaxs = [0, 1].map(() => new Float32Array(cols));
    this.mathV = new Float32Array(cols);
    this.zMath = new Float32Array(cols);
    this.maskLo = new Float32Array(cols);
    this.maskHi = new Float32Array(cols);
    this.samples = new Float32Array(cols * 4);
  }

  /** Min/max per column of channel `ch` over columns centred at tStart + i·tStep (relative to the trigger). */
  private renderColumns(rec: Rec, ch: 0 | 1, tStart: number, tStep: number, cols: number, mn: Float32Array, mx: Float32Array): void {
    const cs = rec.channels[ch];
    const { range } = pickGain(cs.voltsPerDiv, cs.probe);
    const rate = rec.rate;
    const recA = rec.tTrig + rec.tBegin;
    const recB = rec.tTrig + rec.tEnd;
    const interp = this.settings.display.interpolation;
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
  }

  /** Render a record through the current view settings into a binary frame. `fresh` = a new acquisition (not a re-render). */
  private emitFrame(rec: Rec, extraFlags = 0, fresh = false): void {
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

    const needMath = s.math.enabled || (s.analysis.histogram.enabled && s.analysis.histogram.source === 2);
    const zoom = s.display.zoom.enabled && !roll && !s.display.xy;
    const zSpan = span / s.display.zoom.factor;
    const zStep = zSpan / cols;
    const zStart = s.display.zoom.center - zSpan / 2 + zStep / 2;
    const mask = s.analysis.mask;
    for (const ch of [0, 1] as const) {
      const cs = rec.channels[ch];
      const used = s.channels[ch].enabled || (needMath && mathUses(s.math, ch)) || (mask.enabled && mask.source === ch);
      if (!used) continue;
      const { range } = pickGain(cs.voltsPerDiv, cs.probe);
      const mn = this.mins[ch] as Float32Array;
      const mx = this.maxs[ch] as Float32Array;
      this.renderColumns(rec, ch, tStart, tStep, cols, mn, mx);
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
      if (zoom && (s.channels[ch].enabled || (s.math.enabled && mathUses(s.math, ch)))) {
        this.renderColumns(rec, ch, zStart, zStep, cols, this.zMins[ch] as Float32Array, this.zMaxs[ch] as Float32Array);
        if (s.channels[ch].enabled) w.section(SectionKind.ZoomTrace, ch, 0, [[zStart, zStep], this.zMins[ch] as Float32Array, this.zMaxs[ch] as Float32Array]);
      }
    }

    if (needMath) {
      this.computeMath(cols, left, tStep, this.mins, this.maxs, this.mathV);
      if (s.math.enabled) w.section(SectionKind.Trace, Chan.MATH, 0, [this.mathV, this.mathV]);
      if (zoom && s.math.enabled) {
        this.computeMath(cols, zStart, zStep, this.zMins, this.zMaxs, this.zMath);
        w.section(SectionKind.ZoomTrace, Chan.MATH, 0, [[zStart, zStep], this.zMath, this.zMath]);
      }
    }

    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const r = this.refs[slot];
      if (!r) continue;
      if (r.length === cols * 2) w.section(SectionKind.Trace, Chan.REF_BASE + slot, 0, [r]);
    }

    this.fillMeasurementBuffers(rec, left, span);

    const curve = s.analysis.curve.enabled;
    if (curve) this.curveRanges();
    if (s.display.xy || curve) {
      const n = Math.min(this.measN, this.xy.length / 2);
      const stride = this.measN / n;
      for (let i = 0; i < n; i++) {
        const k = Math.floor(i * stride);
        const a = this.meas[0][k] as number;
        const b = this.meas[1][k] as number;
        this.xy[2 * i] = a;
        // The component tester plots the series resistor's volts.
        this.xy[2 * i + 1] = curve ? b - a : b;
      }
      w.section(SectionKind.Xy, 0, 0, [this.xy.subarray(0, 2 * n)]);
    }

    if (s.display.fft.enabled) this.writeSpectrum(w, rec, cols, tStep);
    this.writeAnalysis(w, rec, cols, fresh);
    // Gated measurements look at part of the record (Settings.measureGate).
    const g = s.measureGate;
    if (g.mode === "cursors") this.fillMeasurementBuffers(rec, Math.min(g.t0, g.t1), Math.abs(g.t1 - g.t0));
    else if (g.mode === "zoom" && s.display.zoom.enabled) {
      const zs = span / Math.max(1, s.display.zoom.factor);
      this.fillMeasurementBuffers(rec, s.display.zoom.center - zs / 2, zs);
    }
    this.computeMeasurements(cols, tStep, rec);

    const buf = w.finish();
    this.onFrame?.(buf);
  }

  /** Decoder annotations, histogram, eye density and the mask envelope. */
  private writeAnalysis(w: FrameWriter, rec: Rec, cols: number, fresh: boolean): void {
    const s = this.settings;
    const a = s.analysis;
    // Decoders: report what the traffic generator sent within the record.
    this.laneErrors = [0, 0];
    s.decoders.forEach((d, lane) => {
      const tr = this.model.lanes[lane as 0 | 1];
      if (!d.enabled || !tr) return;
      const out = this.annBuf;
      out.length = 0;
      tr.itemsIn(rec.tTrig + rec.tBegin, rec.tTrig + rec.tEnd, rec.tTrig, out, 4096);
      for (let i = 2; i < out.length; i += 4) if (ANN_ERRORS.includes(out[i] as number)) this.laneErrors[lane as 0 | 1]++;
      w.section(SectionKind.Annotations, lane, 0, [out]);
    });

    if (a.histogram.enabled) {
      const src = a.histogram.source;
      const { vpd, offset } = src === 2 ? { vpd: s.math.voltsPerDiv, offset: s.math.offset } : { vpd: s.channels[src].voltsPerDiv, offset: s.channels[src].offset };
      const bins = Math.max(16, Math.min(1024, a.histogram.bins));
      if (this.hist.length !== bins) this.hist = new Float32Array(bins);
      const v0 = -4 * vpd - offset;
      const dv = (8 * vpd) / bins;
      if (src === 2) histogram(this.mathV, cols, v0, dv, this.hist);
      else histogram(this.meas[src], this.measN, v0, dv, this.hist);
      w.section(SectionKind.Histogram, src, 0, [[v0, dv], this.hist]);
    }

    if (a.jitter.enabled) {
      const src = a.jitter.source;
      const ps = src === 2 ? periods(this.mathV, cols, (10 * s.timebase.secPerDiv) / cols) : periods(this.meas[src], this.measN, this.measDt);
      if (ps.length >= 2) {
        const n = ps.length;
        const mean = ps.reduce((x, y) => x + y, 0) / n;
        const rms = Math.sqrt(ps.reduce((x, p) => x + (p - mean) ** 2, 0) / n);
        const half = Math.max(4 * rms, ((Math.max(...ps) - Math.min(...ps)) / 2) * 1.05, 0.01 * mean);
        const bins = Math.max(16, Math.min(1024, a.jitter.bins));
        const p0 = mean - half;
        const dp = (2 * half) / bins;
        const counts = new Float32Array(bins);
        for (const p of ps) {
          const k = Math.floor((p - p0) / dp);
          if (k >= 0 && k < bins) counts[k] = (counts[k] as number) + 1;
        }
        w.section(SectionKind.PeriodHistogram, src, 0, [[p0, dp, mean, rms], counts]);
      }
    }

    if (s.search.enabled) this.writeSearch(w, rec);

    if (a.eye.enabled) {
      const src = a.eye.source;
      const cs = rec.channels[src];
      const { range } = pickGain(cs.voltsPerDiv, cs.probe);
      const bitRate = a.eye.bitRate ?? EYE_BIT_RATE;
      const ui = 1 / bitRate;
      const vpd = s.channels[src].voltsPerDiv;
      const v0 = -4 * vpd - s.channels[src].offset;
      const dv = (8 * vpd) / this.eye.h;
      // Contract: w = min(columns, 512), h = 256.
      this.eye.reset(Math.min(cols, 512), JSON.stringify([a.eye, s.channels[src], s.timebase]));
      if (fresh || !this.eyeFilled) {
        this.eyeFilled = true;
        const n = Math.min(Math.round((rec.tEnd - rec.tBegin) * rec.rate), 40000);
        const dt = (rec.tEnd - rec.tBegin) / n;
        const t0 = rec.tTrig + rec.tBegin;
        // The PRBS starts at a bit boundary at absolute 0, so bit centres are at ui/2:
        // 0 UI is the sampling point, crossings fall at ±0.5 UI.
        this.eye.add((i) => this.model.sample(src, Math.round((t0 + i * dt) * rec.rate), rec.rate, cs, range), n, t0, dt, ui / 2 + this.model.crossingDelay(src as 0 | 1), ui, v0, dv);
      }
      w.section(SectionKind.Density, src, 0, [[this.eye.w, this.eye.h, -ui, (2 * ui) / this.eye.w, v0, dv], this.eye.counts]);
      this.eyeStatus = { bitRate, ui };
    } else {
      this.eyeStatus = null;
      this.eyeFilled = false;
    }

    this.maskActive = false;
    if (a.mask.enabled) {
      const ref = this.refs[a.mask.reference];
      const src = a.mask.source;
      if (ref && ref.length === cols * 2) {
        this.maskActive = true;
        const vpd = s.channels[src].voltsPerDiv;
        maskEnvelope(ref, cols, a.mask.toleranceY * vpd, (a.mask.toleranceX * cols) / 10, this.maskLo, this.maskHi);
        w.section(SectionKind.Trace, Chan.MASK, 0, [this.maskLo, this.maskHi]);
        if (fresh && this.live) {
          this.maskCount.tested++;
          const fail = maskFails(this.mins[src] as Float32Array, this.maxs[src] as Float32Array, this.maskLo, this.maskHi, cols);
          if (fail) {
            this.maskCount.failed++;
            this.maskFailAt = performance.now();
            if (a.mask.stopOnFail) this.state = "stopped";
          }
        }
      }
    }
  }

  private searchBuf = new Float32Array(0);

  /** Search the whole record (sampled at most SEARCH_N points) and send section 10. */
  private writeSearch(w: FrameWriter, rec: Rec): void {
    const q = this.settings.search;
    const src = q.source;
    if (src === 2) return; // the mock's math channel covers the screen only
    const cs = rec.channels[src];
    const { range } = pickGain(cs.voltsPerDiv, cs.probe);
    const kA = Math.ceil((rec.tTrig + rec.tBegin) * rec.rate);
    const kB = Math.floor((rec.tTrig + rec.tEnd) * rec.rate);
    const count = Math.max(0, kB - kA + 1);
    const n = Math.min(SEARCH_N, count);
    if (n < 2) return;
    const step = (count - 1) / (n - 1);
    if (this.searchBuf.length < n) this.searchBuf = new Float32Array(n);
    for (let i = 0; i < n; i++) this.searchBuf[i] = this.model.sample(src, kA + Math.round(i * step), rec.rate, cs, range);
    const dt = step / rec.rate;
    const hyst = 0.1 * cs.voltsPerDiv;
    const query: Query =
      q.kind === "edge"
        ? { kind: "edge", level: q.level, hyst, rising: q.edge !== "falling", falling: q.edge !== "rising" }
        : q.kind === "runt"
          ? { kind: "runt", lo: q.level, hi: q.level2 }
          : { kind: "glitch", level: q.level, hyst, width: q.width / dt };
    const { hits, more } = search(this.searchBuf, n, query, 2000);
    const out = new Float32Array(hits.length * 3);
    const t0 = kA / rec.rate - rec.tTrig;
    hits.forEach((h, i) => out.set([t0 + h.at * dt, h.width * dt, h.rising ? 1 : 0], i * 3));
    w.section(SectionKind.SearchHits, src, more ? 1 : 0, [out]);
  }

  private formula: { src: string; f: Formula | null } | null = null;
  private colA = new Float32Array(0);
  private colB = new Float32Array(0);

  private computeMath(cols: number, t0: number, dt: number, mins: Float32Array[], maxs: Float32Array[], out: Float32Array): void {
    const m = this.settings.math;
    if (m.op === "formula") {
      if (this.formula?.src !== m.formula) {
        let f: Formula | null = null;
        try {
          f = Formula.parse(m.formula);
        } catch {
          f = null;
        }
        this.formula = { src: m.formula, f };
      }
      const f = this.formula.f;
      if (!f) return void out.fill(NaN, 0, cols);
      if (this.colA.length < cols) (this.colA = new Float32Array(cols)), (this.colB = new Float32Array(cols));
      for (const [ch, col] of [[0, this.colA], [1, this.colB]] as const) {
        const lo = mins[ch] as Float32Array;
        const hi = maxs[ch] as Float32Array;
        for (let i = 0; i < cols; i++) col[i] = ((lo[i] as number) + (hi[i] as number)) / 2;
      }
      f.eval([this.colA.subarray(0, cols), this.colB.subarray(0, cols)], t0, dt, out, cols);
      return;
    }
    const A = mins[m.a] as Float32Array;
    const Amx = maxs[m.a] as Float32Array;
    const B = mins[m.b] as Float32Array;
    const Bmx = maxs[m.b] as Float32Array;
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

  /** THD/SNR/SINAD/ENOB of a channel over a deeper stretch of the record (eight screens), once per record. */
  private tone(ch: 0 | 1, rec: Rec): ToneMetrics | null {
    if (this.toneCache.has(ch)) return this.toneCache.get(ch) ?? null;
    const cs = rec.channels[ch];
    const { range } = pickGain(cs.voltsPerDiv, cs.probe);
    const span = 8 * 10 * this.settings.timebase.secPerDiv;
    const fdt = Math.max(1 / rec.rate, span / FFT_N);
    const t0 = rec.tTrig + rec.tBegin;
    for (let i = 0; i < FFT_N; i++) this.toneIn[i] = this.model.sample(ch, Math.round((t0 + i * fdt) * rec.rate), rec.rate, cs, range);
    const m = toneMetrics(this.toneIn, FFT_N);
    this.toneCache.set(ch, m);
    return m;
  }

  /** The measurement table, as the engine fills Status.measureTable. */
  private computeTable(cols: number, colDt: number): void {
    const s = this.settings;
    const on = s.measureTable;
    const out: MeasurementValue[] = [];
    const push = (kind: MeasureKind, channel: MeasureChannel, v: number | null) =>
      out.push({ kind, channel, value: v !== null && Number.isFinite(v) ? v : null, unit: MEASURE_INFO[kind].unit, stats: null });
    for (const ch of [0, 1, 2] as const) {
      if (!on[ch]) continue;
      for (const kind of TABLE_KINDS) {
        if (ch === 2) push(kind, ch, s.math.enabled ? measure(kind, this.mathV, cols, colDt) : null);
        else push(kind, ch, s.channels[ch].enabled ? measure(kind, this.meas[ch], this.measN, this.measDt) : null);
      }
    }
    if (on[0] && on[1]) {
      const both = s.channels[0].enabled && s.channels[1].enabled;
      for (const kind of ["delay", "phase"] as const) push(kind, 0, both ? measure(kind, this.meas[0], this.measN, this.measDt, this.meas[1]) : null);
    }
    this.tableValues = out;
  }

  private computeMeasurements(cols: number, colDt: number, rec: Rec): void {
    this.toneCache.clear();
    const s = this.settings;
    this.computeTable(cols, colDt);
    const key = JSON.stringify([s.measurements, s.channels, s.timebase, s.trigger, s.math]);
    if (key !== this.statsKey) {
      this.statsKey = key;
      this.stats = s.measurements.map(() => ({ n: 0, mean: 0, m2: 0, min: Infinity, max: -Infinity }));
    }
    this.measValues = s.measurements.map((m, i) => {
      let value: number | null;
      if (m.kind === "power") {
        // mean(v1 · v2), CH2 read as a current at 1 V/A; the channel is ignored.
        value = s.channels[0].enabled && s.channels[1].enabled ? measure("power", this.meas[0], this.measN, this.measDt, this.meas[1]) : null;
      } else if (m.kind === "thd" || m.kind === "snr" || m.kind === "sinad" || m.kind === "enob") {
        const tm = m.channel === 2 || !s.channels[m.channel].enabled ? null : this.tone(m.channel, rec);
        value = tm ? tm[m.kind] : null;
      } else if (m.channel === 2) {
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
    if (!this.hardware) {
      if (clipping[0]) messages.push({ level: "error", code: "clip-ch1", text: "CH1 clipping: the signal exceeds the hardware range" });
      if (clipping[1]) messages.push({ level: "error", code: "clip-ch2", text: "CH2 clipping: the signal exceeds the hardware range" });
      if (zoom[0] && s.channels[0].enabled) messages.push({ level: "info", code: "zoom-ch1", text: zoomWording(0, g[0].gain, s.channels[0].voltsPerDiv, s.channels[0].probe).long });
      if (zoom[1] && s.channels[1].enabled) messages.push({ level: "info", code: "zoom-ch2", text: zoomWording(1, g[1].gain, s.channels[1].voltsPerDiv, s.channels[1].probe).long });
      if (this.file) messages.push({ level: "info", code: "file-replay", text: `Replaying ${this.file.info.name}` });
      const req = s.acquisition.sampleRate;
      if (req !== null && s.channels[1].enabled && req > MAX_RATE_2CH) messages.push({ level: "warn", code: "rate-limited", text: "Two-channel rate cap: 15 MS/s" });
    }
    const rate = this.rec?.rate ?? this.sampleRate();
    if (!this.hardware) this.v2Badges(messages, now);
    const lg = this.logger;
    const status: Status = {
      state: this.hardware ? "disconnected" : this.state,
      source: this.hardware
        ? { kind: "none", name: "No scope", serial: null, firmware: null, connected: true, file: null }
        : this.file
          ? { kind: "file", name: this.file.info.name, serial: null, firmware: null, connected: true, file: this.file.info.path }
          : { kind: "simulator", name: "Demo signal", serial: "SIM-0001", firmware: "mock", connected: true, file: null },
      sampleRate: rate,
      recordLength: this.rec ? Math.round((this.rec.tEnd - this.rec.tBegin) * this.rec.rate) : 0,
      recordSeq: this.rec?.seq ?? 0,
      activeChannels: s.channels[1].enabled ? 2 : 1,
      hardwareGain: [g[0].gain, g[1].gain],
      digitalZoom: zoom,
      clipping,
      calibrated: this.calibrated,
      measurements: this.measValues,
      measureTable: this.tableValues,
      history: { count: this.history.length, index: this.historyIndex },
      perf: {
        bufferFill: this.live ? 0.02 + 0.03 * Math.abs(Math.sin(now * 0.7)) : 0,
        lostBlocks: 0,
        lostBytes: 0,
        processingMs: this.processingMs,
        engineFps: this.live ? this.frameTimes.length : 0,
      },
      messages,
      mask: this.maskActive ? { ...this.maskCount } : null,
      eye: this.eyeStatus,
      curve: s.analysis.curve.enabled ? this.curveStatus(s.analysis.curve.ohms) : null,
      logger: lg ? { path: lg.path, bytes: lg.bytes, samples: lg.samples, seconds: lg.seconds } : null,
      bode: this.bode ? { running: this.bode.running, progress: this.bode.progress, points: [...this.bode.points], error: this.bode.error } : null,
    };
    this.onStatus?.(status);
  }

  /** ETS, mask, logger and decoder notices; also advances the mock logger. */
  private v2Badges(messages: Badge[], now: number): void {
    const s = this.settings;
    if (s.acquisition.mode === "ets") {
      const f = s.acquisition.etsFactor;
      const fill = Math.round(this.etsFill() * 100);
      messages.push({
        level: "info",
        code: "ets",
        text: fill < 100 ? `ETS ×${f}: filling phase bins, ${fill} %` : `ETS ×${f}: repetitive signals only, ${formatRate(this.sampleRate() * f)} effective`,
      });
    }
    if (this.maskActive && this.maskCount.failed > 0) {
      const recent = performance.now() - this.maskFailAt < 2000;
      messages.push({ level: recent ? "error" : "warn", code: "mask-fail", text: `Mask: ${this.maskCount.failed} of ${this.maskCount.tested} records failed` });
    }
    const errs = this.laneErrors;
    for (const lane of [0, 1] as const) {
      if (errs[lane] > 0 && s.decoders[lane].enabled) {
        const d = s.decoders[lane];
        const n = errs[lane];
        messages.push({ level: "warn", code: "decode-error", text: `Lane ${lane + 1} ${decoderName(d)}: ${n} decode error${n === 1 ? "" : "s"} in this record` });
      }
    }
    const lg = this.logger;
    if (lg) {
      const dt = Math.max(0, now - lg.lastAt);
      lg.lastAt = now;
      if (this.live && !this.file) {
        const chans = s.channels[1].enabled ? 2 : 1;
        const r = this.sampleRate();
        lg.samples += r * dt;
        lg.bytes += r * dt * chans;
        lg.seconds += dt;
      }
      if (lg.maxBytes !== null && lg.bytes >= lg.maxBytes) {
        lg.bytes = lg.maxBytes;
        this.logger = null;
        messages.push({ level: "info", code: "logger", text: "Logger stopped at its size limit" });
        return;
      }
      messages.push({ level: "info", code: "logger", text: `Logging to ${lg.path}` });
    }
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
    this.model.configure(this.settings);
    // A demo part follows the tester's drive and resistor.
    if (this.demoPart) this.model.curve = solveCurve(this.demoDrive(), this.settings.analysis.curve.ohms, this.demoPart);
    const mk = JSON.stringify([this.settings.analysis.mask, this.settings.channels, this.settings.timebase]);
    if (mk !== this.maskKey) {
      // The engine restarts the count when the test changes.
      this.maskKey = mk;
      this.maskCount = { tested: 0, failed: 0 };
    }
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
      thumbnail: this.thumbnail(this.rec, this.settings.channels[1].enabled ? 2 : 1),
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
    if (format === "sr") throw new Error("sigrok .sr export needs the desktop app");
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
    } else if (format === "vcd") {
      // Analog channels only, 1 ps timescale, changes only.
      const out = ["$version Ripple demo $end", "$timescale 1ps $end", "$scope module ripple $end", "$var real 64 ! CH1 $end", '$var real 64 " CH2 $end', "$upscope $end", "$enddefinitions $end"];
      const last = [NaN, NaN];
      for (let i = 0; i < n; i++) {
        const lines: string[] = [];
        for (const c of [0, 1] as const) {
          const v = Math.round(ch[c][i]! * 1000) / 1000;
          if (v !== last[c]) {
            last[c] = v;
            lines.push(`r${v} ${c === 0 ? "!" : '"'}`);
          }
        }
        if (lines.length) out.push(`#${Math.round((i / rec.rate) * 1e12)}`, ...lines);
      }
      blob = new Blob([out.join("\n") + "\n"], { type: "text/plain" });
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
    const mk = (name: string, daysAgo: number, note: string, tags: string[], rate: number, half: number): StoredCapture => {
      const rec = { ...base, rate, tBegin: -half, tEnd: half };
      return {
        info: {
          path: `~/Documents/Ripple/${name}`,
          name,
          timestamp: new Date(Date.now() - daysAgo * 86400e3).toISOString(),
          note,
          tags,
          sampleRate: rate,
          recordLength: Math.round(2 * half * rate),
          channels: 2,
          thumbnail: this.thumbnail(rec, 2),
        },
        rec,
      };
    };
    this.captures.push(
      mk("ripple_2026-12-04_22-41-07.ripple", 1, "Cal output after probe compensation", ["probe", "cal"], 15e6, 1e-3),
      mk("ripple_2026-12-02_18-03-55.ripple", 3, "PWM ringing on the motor driver gate", ["pwm", "ringing"], 10e6, 0.3e-3),
      mk("ripple_2026-11-28_09-12-30.ripple", 7, "", [], 1e6, 4e-3),
    );
  }

  /** 160 columns of raw ADC codes per channel (0..255, 128 = 0 V), as stored in a capture's metadata. */
  private thumbnail(rec: Rec, channels: number): { min: number[]; max: number[] }[] {
    const cols = 160;
    const out: { min: number[]; max: number[] }[] = [];
    for (let ch = 0; ch < channels; ch++) {
      const cs = rec.channels[ch as 0 | 1];
      const { range } = pickGain(cs.voltsPerDiv, cs.probe);
      const min: number[] = [];
      const max: number[] = [];
      const t0 = rec.tTrig + rec.tBegin;
      const dt = (rec.tEnd - rec.tBegin) / cols;
      for (let i = 0; i < cols; i++) {
        let lo = 255;
        let hi = 0;
        for (let j = 0; j < 12; j++) {
          const v = this.model.sample(ch as 0 | 1, Math.round((t0 + (i + j / 12) * dt) * rec.rate), rec.rate, cs, range);
          const code = Math.max(0, Math.min(255, Math.round(128 + (v / cs.probe / range) * 128)));
          lo = Math.min(lo, code);
          hi = Math.max(hi, code);
        }
        min.push(lo);
        max.push(hi);
      }
      out.push({ min, max });
    }
    return out;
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

  /** The mock's "scope": back to the synthetic signals. */
  private connectMockScope(): void {
    this.hardware = false;
    this.file = null;
    this.state = "running";
    this.nextFrameAt = 0;
    this.changed();
  }

  async connectHardware(): Promise<void> {
    await sleep(300);
    if (this.hardware) throw new Error("no Hantek 6022BE found");
  }

  async listUsbDevices(): Promise<UsbScan> {
    await sleep(60);
    const dev = (bus: string, address: number, id: string, kind: UsbDevice["kind"], product: string | null, manufacturer: string | null, accessible = true): UsbDevice => ({ bus, address, id, kind, product, manufacturer, serial: null, accessible });
    return {
      devices: [
        dev("1", 7, "04b4:8613", "fx2", null, null),
        dev("1", 4, "046d:c52b", "other", "USB Receiver", "Logitech"),
        dev("1", 5, "0bda:0129", "other", "USB2.0-CRW", "Generic", false),
        dev("1", 1, "1d6b:0002", "hub", "xHCI Host Controller", "Linux Foundation", false),
      ],
      udevRule: null,
      udevRuleText: 'ATTR{idVendor}=="04b4", ATTR{idProduct}=="6022", TAG+="uaccess", GROUP="plugdev", MODE="0660"\nATTR{idVendor}=="04b5", ATTR{idProduct}=="6022", TAG+="uaccess", GROUP="plugdev", MODE="0660"\n',
      lastError: this.hardware ? "no Hantek 6022BE found" : null,
      searching: this.hardware,
    };
  }

  async connectUsb(bus: string, address: number): Promise<void> {
    await sleep(900);
    const d = (await this.listUsbDevices()).devices.find((x) => x.bus === bus && x.address === address);
    if (!d) throw new Error("not found");
    if (d.kind !== "fx2") throw new Error(`${d.id} did not accept the 6022BE firmware (request stalled): it is probably not the scope`);
    this.connectMockScope();
  }

  // ---- v2 commands ----

  /** Peak-to-peak volts across the part and across the resistor, on screen. */
  private curveRanges(): void {
    let vLo = Infinity;
    let vHi = -Infinity;
    let rLo = Infinity;
    let rHi = -Infinity;
    for (let k = 0; k < this.measN; k++) {
      const a = this.meas[0][k] as number;
      const r = (this.meas[1][k] as number) - a;
      vLo = Math.min(vLo, a);
      vHi = Math.max(vHi, a);
      rLo = Math.min(rLo, r);
      rHi = Math.max(rHi, r);
    }
    this.curvePp = { v: this.measN ? vHi - vLo : 0, i: this.measN ? rHi - rLo : 0 };
  }

  /** The demo reports the part it placed; with the default signals it cannot tell. */
  private curveStatus(ohms: number): CurveStatus {
    const known = this.demoPart && this.model.curve ? this.model.curve.status : { part: "unknown" as const, value: null, at: null };
    return { ...known, vPp: this.curvePp.v, iPp: this.curvePp.i / Math.max(1, ohms) };
  }

  private demoDrive(): MockDrive {
    const s = this.settings;
    const c = s.analysis.curve;
    return c.drive === "calibration" ? { kind: "square", hz: s.calOutputHz } : { kind: "sine", hz: c.toneHz, peak: 2 };
  }

  async curveTone(): Promise<void> {
    // The demo has no sound card to drive; its demo parts play a sine instead.
  }

  /** Development only (README screenshots, UI checks): a part on the tester. */
  async curveDemo(part: DemoPart | null): Promise<string> {
    this.demoPart = part;
    if (!part) {
      this.model.curve = null;
      return "demo signals";
    }
    this.model.curve = solveCurve(this.demoDrive(), this.settings.analysis.curve.ohms, part);
    return this.model.curve.name;
  }

  /** The demo runs trigger actions, but only beeps: nothing is saved or run. */
  private triggerAction(now: number): void {
    const a = this.automation.actions;
    if (!a.enabled || a.on !== "trigger" || now - this.actionAt < a.minInterval) return;
    this.actionAt = now;
    this.automation.fired++;
    this.onEvent?.({ kind: "action", event: "trigger", beep: a.beep, saved: null, command: false, error: null });
  }

  async getAutomation(): Promise<AutomationState> {
    return structuredClone(this.automation);
  }

  async setRemote(remote: RemoteConfig): Promise<AutomationState> {
    this.automation.remote = { ...remote };
    this.automation.remoteError = remote.enabled ? "Remote control needs the desktop app; the browser demo cannot listen on a port." : null;
    return this.getAutomation();
  }

  async setActions(actions: ActionsConfig): Promise<AutomationState> {
    this.automation.actions = { ...actions, minInterval: Math.max(0.5, Number.isFinite(actions.minInterval) ? actions.minInterval : 2), command: actions.command.trim() };
    this.automation.lastError = null;
    return this.getAutomation();
  }

  async saveReport(html: string, path: string | null): Promise<string> {
    const name = path?.split(/[\\/]/).pop() ?? `ripple_report_${stamp()}.html`;
    downloadBlob(new Blob([html], { type: "text/html" }), name);
    return path ?? `Downloads/${name}`;
  }

  async saveSvg(svg: string, path: string | null): Promise<string> {
    const name = path?.split(/[\\/]/).pop() ?? `ripple_${stamp()}.svg`;
    downloadBlob(new Blob([svg], { type: "image/svg+xml" }), name);
    return path ?? `Downloads/${name}`;
  }

  private setupStore(): Map<string, { settings: Settings; modified: string }> {
    try {
      const raw = localStorage.getItem("ripple.mock.setups");
      if (raw) return new Map(Object.entries(JSON.parse(raw) as Record<string, { settings: Settings; modified: string }>));
    } catch {
      // No localStorage (tests): keep setups in memory.
    }
    if (this.memSetups.size === 0 && !this.seeded) this.seedSetups();
    return this.memSetups;
  }

  private seedSetups(): void {
    this.seeded = true;
    const uart = cloneSettings(this.settings);
    uart.channels[0] = { ...uart.channels[0], enabled: true, voltsPerDiv: 1, offset: -1.6 };
    uart.channels[1] = { ...uart.channels[1], enabled: false };
    uart.timebase = { secPerDiv: 200e-6, delay: 0 };
    uart.trigger = { ...uart.trigger, level: 1.6, position: 0.1 };
    uart.decoders[0] = { ...uart.decoders[0], enabled: true, kind: "uart", format: "ascii" };
    this.memSetups.set("UART 115200 on CH1", { settings: uart, modified: new Date(Date.now() - 2 * 86400e3).toISOString() });
    const cal = cloneSettings(this.settings);
    cal.channels[1] = { ...cal.channels[1], probe: 10, voltsPerDiv: 10, offset: -20 };
    this.memSetups.set("Probe compensation", { settings: cal, modified: new Date(Date.now() - 9 * 86400e3).toISOString() });
  }

  private storeSetups(m: Map<string, { settings: Settings; modified: string }>): void {
    this.memSetups = m;
    try {
      localStorage.setItem("ripple.mock.setups", JSON.stringify(Object.fromEntries(m)));
    } catch {
      // In memory only.
    }
  }

  async listSetups(): Promise<SetupInfo[]> {
    await sleep(10);
    return [...this.setupStore()].map(([name, v]) => ({ name, modified: v.modified })).sort((a, b) => b.modified.localeCompare(a.modified));
  }

  async saveSetup(name: string): Promise<void> {
    const n = name.trim();
    if (!n) throw new Error("a setup needs a name");
    if (/[\\/:*?"<>|]/.test(n)) throw new Error('a setup name cannot contain / \\ : * ? " < > |');
    const m = this.setupStore();
    const st = cloneSettings(this.settings);
    // Not part of a setup: the plot width and the theme belong to this window.
    delete (st as Partial<Settings>).theme;
    delete (st.display as Partial<Settings["display"]>).columns;
    m.set(n, { settings: st, modified: new Date().toISOString() });
    this.storeSetups(m);
    await sleep(20);
  }

  async loadSetup(name: string): Promise<Settings> {
    const v = this.setupStore().get(name);
    if (!v) throw new Error(`no setup named "${name}"`);
    const st = { ...cloneSettings(this.settings), ...structuredClone(v.settings) } as Settings;
    st.display = { ...st.display, columns: this.settings.display.columns };
    st.theme = this.settings.theme;
    return this.applySettings(st);
  }

  async deleteSetup(name: string): Promise<void> {
    const m = this.setupStore();
    if (!m.delete(name)) throw new Error(`no setup named "${name}"`);
    this.storeSetups(m);
  }

  async loggerStart(path: string | null, maxBytes: number | null): Promise<string> {
    if (this.logger) throw new Error("the logger is already running");
    if (this.file) throw new Error("close the capture first: the logger records the live stream");
    const p = path ?? `~/Documents/Ripple/ripple_log_${stamp()}.ripple`;
    this.logger = { path: p, bytes: 0, samples: 0, seconds: 0, maxBytes, lastAt: this.clock() };
    this.statusDirty = true;
    return p;
  }

  async loggerStop(): Promise<void> {
    this.logger = null;
    this.statusDirty = true;
  }

  async listAudioOutputs(): Promise<string[]> {
    await sleep(20);
    return ["Built-in Audio Analog Stereo", "USB Audio CODEC", "HDMI / DisplayPort 1"];
  }

  async bodeStart(req: BodeRequest): Promise<void> {
    if (this.bode?.timer) clearInterval(this.bode.timer);
    if (!(req.startHz > 0) || !(req.stopHz > req.startHz)) throw new Error("the stop frequency must be above the start frequency");
    const n = Math.max(2, Math.min(500, Math.round(req.points)));
    const b: BodeState = { running: true, progress: 0, points: [], error: null, timer: null };
    this.bode = b;
    // The demo device under test: an RC low-pass, R = 1 kΩ, C = 100 nF (fc ≈ 1.59 kHz).
    const fc = 1 / (2 * Math.PI * 1e3 * 100e-9);
    let i = 0;
    const finish = (error: string | null) => {
      b.running = false;
      b.error = error;
      if (b.timer) clearInterval(b.timer);
      b.timer = null;
      this.statusDirty = true;
    };
    b.timer = setInterval(() => {
      const f = req.startHz * Math.pow(req.stopHz / req.startHz, i / (n - 1));
      // The demo sound card runs at 48 kHz: useful up to 0.4 × that.
      if (f > 19.2e3) return finish("Stopped at 19.2 kHz: the sound card's output ends at 0.4 × its 48 kHz rate");
      const x = f / fc;
      const jitter = Math.sin(i * 12.9898) * 0.04;
      b.points.push({ freq: f, gainDb: -10 * Math.log10(1 + x * x) + jitter / Math.max(0.05, req.amplitude), phaseDeg: (-Math.atan(x) * 180) / Math.PI + jitter * 3 });
      i++;
      b.progress = i / n;
      this.statusDirty = true;
      if (i >= n) finish(null);
    }, 90);
  }

  async sigrokStatus(): Promise<SigrokStatus> {
    return {
      available: false,
      version: null,
      error: "Demo mode runs in the browser, so sigrok decoders are not available here. In the desktop app they need libsigrokdecode: sudo apt install libsigrokdecode4",
      decoders: [],
    };
  }

  async sigrokDecode(): Promise<SigrokDecoded> {
    throw new Error("sigrok decoders are not available in demo mode");
  }

  async bodeStop(): Promise<void> {
    if (!this.bode) return;
    if (this.bode.timer) clearInterval(this.bode.timer);
    this.bode.timer = null;
    this.bode.running = false;
    this.statusDirty = true;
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

  async pickSavePath(kind: SaveKind, defaultName: string): Promise<string | null> {
    const ext = kind;
    return defaultName.endsWith(`.${ext}`) ? defaultName : `${defaultName}.${ext}`;
  }
}
