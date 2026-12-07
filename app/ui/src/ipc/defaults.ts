// Default settings and client-side helpers that mirror backend rules.

import { formatSI } from "../util/si";
import type { DecoderSettings, MeasureKind, MeasureUnit, Settings, Status } from "./types";

export function defaultDecoder(): DecoderSettings {
  return {
    enabled: false,
    kind: "uart",
    threshold: [null, null],
    format: "hex",
    uart: { channel: 0, baud: 115200, dataBits: 8, parity: "none", stopBits: 1, idleLow: false },
    i2c: { scl: 0, sda: 1 },
    spi: { clk: 0, data: 1, cpol: 0, cpha: 0, bits: 8, msbFirst: true, gap: 10e-6 },
    onewire: { channel: 0 },
    ws2812: { channel: 0 },
    nec: { channel: 0, activeLow: true },
    pwm: { channel: 0, activeLow: false, servo: false },
    can: { channel: 0, bitrate: 500000, invert: false },
    sigrok: { decoder: "", channels: {}, options: {}, stack: "", stackOptions: {}, row: "" },
  };
}

export function defaultSettings(): Settings {
  return {
    channels: [
      { enabled: true, voltsPerDiv: 1, offset: 2, coupling: "dc", probe: 1, invert: false },
      { enabled: true, voltsPerDiv: 1, offset: -2, coupling: "dc", probe: 1, invert: false },
    ],
    timebase: { secPerDiv: 200e-6, delay: 0 },
    trigger: {
      mode: "auto",
      type: "edge",
      source: 0,
      edge: "rising",
      level: 0,
      hysteresis: 0.02,
      position: 0.5,
      reject: "none",
      pulse: { polarity: "positive", condition: "lt", t1: 1e-6, t2: 2e-6 },
      runt: { polarity: "positive", low: 0.5, high: 1.5 },
      timeout: { polarity: "high", time: 1e-3 },
      slope: { edge: "rising", low: 0.2, high: 0.8, condition: "lt", time: 1e-6 },
      decode: { lane: 0, match: "any", value: 0 },
    },
    acquisition: { mode: "normal", averages: 16, sampleRate: null, memoryDepth: null, historyBudgetMb: 256, etsFactor: 10 },
    display: {
      columns: 1000,
      interpolation: "sinc",
      persistence: 0,
      xy: false,
      fft: { enabled: false, source: 0, window: "hann", scale: "db", averages: 1 },
      zoom: { enabled: false, center: 0, factor: 10 },
    },
    math: { enabled: false, op: "sub", formula: "(CH1-CH2)*10", a: 0, b: 1, cutoffHz: 1000, voltsPerDiv: 0.5, offset: 0 },
    measurements: [
      { kind: "freq", channel: 0 },
      { kind: "vpp", channel: 0 },
      { kind: "vrms", channel: 0 },
      { kind: "freq", channel: 1 },
      { kind: "duty", channel: 1 },
      { kind: "rise", channel: 1 },
    ],
    measureStats: false,
    measureTable: [false, false, false],
    measureGate: { mode: "screen", t0: -1e-4, t1: 1e-4 },
    search: { enabled: false, kind: "edge", source: 0, edge: "rising", level: 0, level2: 1, width: 1e-6 },
    calOutputHz: 1000,
    theme: "dark",
    decoders: [defaultDecoder(), defaultDecoder()],
    analysis: {
      histogram: { enabled: false, source: 0, bins: 256 },
      jitter: { enabled: false, source: 0, bins: 256 },
      eye: { enabled: false, source: 0, bitRate: null },
      mask: { enabled: false, source: 0, reference: 0, toleranceX: 0.2, toleranceY: 0.4, stopOnFail: false },
      curve: { enabled: false, ohms: 1000, drive: "calibration", toneHz: 100, toneLevel: 0.5 },
    },
  };
}

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** Fill `into` (a full default object) from `from`, keeping defaults where `from` lacks a key or has the wrong shape. */
function merge(into: Record<string, unknown>, from: Record<string, unknown>): void {
  for (const k of Object.keys(into)) {
    const d = into[k];
    const v = from[k];
    if (v === undefined) continue;
    if (isObj(d)) {
      // An empty default is an open-ended map (sigrok channels and
      // options): take it whole.
      if (isObj(v)) {
        if (Object.keys(d).length === 0) into[k] = structuredClone(v);
        else merge(d, v);
      }
    } else if (Array.isArray(d)) {
      if (!Array.isArray(v)) continue;
      // Fixed-length tuples of objects (channels, decoders) merge per element;
      // other arrays (measurements, thresholds) are taken as they are.
      if (d.length > 0 && d.length === v.length && isObj(d[0])) d.forEach((e, i) => isObj(v[i]) && merge(e as Record<string, unknown>, v[i] as Record<string, unknown>));
      else into[k] = v;
    } else if (d === null || v === null || typeof v === typeof d) {
      into[k] = v;
    }
  }
}

/**
 * Settings from the engine with every missing field filled from the
 * defaults, so a v1 engine (or an older settings file) never leaves the UI
 * reading `undefined`.
 */
export function withDefaults(s: unknown): Settings {
  const out = defaultSettings();
  if (isObj(s)) merge(out as unknown as Record<string, unknown>, s);
  return out;
}

export function emptyStatus(): Status {
  return {
    state: "stopped",
    source: { kind: "none", name: "No source", serial: null, firmware: null, connected: false, file: null },
    sampleRate: 0,
    recordLength: 0,
    recordSeq: 0,
    activeChannels: 2,
    hardwareGain: [1, 1],
    digitalZoom: [false, false],
    clipping: [false, false],
    calibrated: false,
    measurements: [],
    measureTable: [],
    history: { count: 0, index: null },
    perf: { bufferFill: 0, lostBlocks: 0, lostBytes: 0, processingMs: 0, engineFps: 0 },
    messages: [],
    mask: null,
    eye: null,
    logger: null,
    bode: null,
    curve: null,
  };
}

export function cloneSettings(s: Settings): Settings {
  return structuredClone(s);
}

export const MEASURE_INFO: Record<MeasureKind, { label: string; unit: MeasureUnit; title: string }> = {
  vpp: { label: "Vpp", unit: "V", title: "Peak-to-peak" },
  vmax: { label: "Max", unit: "V", title: "Maximum" },
  vmin: { label: "Min", unit: "V", title: "Minimum" },
  vmean: { label: "Mean", unit: "V", title: "Mean" },
  vrms: { label: "RMS", unit: "V", title: "RMS" },
  vamp: { label: "Ampl", unit: "V", title: "Amplitude (top − base)" },
  vtop: { label: "Top", unit: "V", title: "Top" },
  vbase: { label: "Base", unit: "V", title: "Base" },
  freq: { label: "Freq", unit: "Hz", title: "Frequency" },
  period: { label: "Period", unit: "s", title: "Period" },
  duty: { label: "Duty", unit: "%", title: "Duty cycle" },
  rise: { label: "Rise", unit: "s", title: "Rise time 10–90 %" },
  fall: { label: "Fall", unit: "s", title: "Fall time 90–10 %" },
  pwidth: { label: "+Width", unit: "s", title: "Positive pulse width" },
  nwidth: { label: "−Width", unit: "s", title: "Negative pulse width" },
  phase: { label: "Phase", unit: "°", title: "Phase vs other channel" },
  delay: { label: "Delay", unit: "s", title: "Delay vs other channel" },
  power: { label: "Power", unit: "W", title: "Power (CH1 × CH2)" },
  overshoot: { label: "Over", unit: "%", title: "Overshoot" },
  preshoot: { label: "Pre", unit: "%", title: "Preshoot" },
  thd: { label: "THD", unit: "%", title: "Total harmonic distortion" },
  snr: { label: "SNR", unit: "dB", title: "Signal-to-noise ratio" },
  sinad: { label: "SINAD", unit: "dB", title: "Signal to noise and distortion" },
  enob: { label: "ENOB", unit: "bits", title: "Effective number of bits" },
  settle: { label: "Settle", unit: "s", title: "Settling time (2 %)" },
  ringfreq: { label: "Ring", unit: "Hz", title: "Ringing frequency" },
  jitter: { label: "Jitter", unit: "s", title: "Period jitter (RMS)" },
  jitterpp: { label: "Jit pp", unit: "s", title: "Period jitter (peak to peak)" },
};

/** Hardware gains of the 6022BE, most sensitive first. */
export const HW_GAIN_STEPS: readonly number[] = [10, 5, 2, 1];

/** ADC full scale at the BNC for a gain: ±5.12 V / gain. */
export function fullScale(gain: number): number {
  return 5.12 / gain;
}

/** Fraction of full scale the engine treats as the usable ±4 div range. */
export const USABLE_FRACTION = 0.78;

/**
 * Digital zoom factor of a V/div on a hardware gain:
 * (full scale × 0.78) / (4 × V/div at the input). 1 = native range; > 1 = zoomed.
 */
export function zoomFactor(gain: number, voltsPerDiv: number, probe: number): number {
  return (fullScale(gain) * USABLE_FRACTION) / ((4 * voltsPerDiv) / probe);
}

/** Most sensitive gain whose usable range covers ±4 div (docs/IPC.md); digital zoom when it covers more than that. */
export function pickGain(voltsPerDiv: number, probe: number): { gain: number; range: number; digitalZoom: boolean; factor: number } {
  const need = (4 * voltsPerDiv) / probe;
  for (const gain of HW_GAIN_STEPS) {
    if (fullScale(gain) * USABLE_FRACTION >= need * 0.99) {
      const factor = zoomFactor(gain, voltsPerDiv, probe);
      return { gain, range: fullScale(gain), digitalZoom: factor > 1.05, factor };
    }
  }
  return { gain: 1, range: fullScale(1), digitalZoom: false, factor: zoomFactor(1, voltsPerDiv, probe) };
}

/**
 * Wording for a channel's digital zoom from Status.hardwareGain and the V/div,
 * e.g. "CH1 digital zoom ×2.5: hardware range ±5.12 V". The range is at the probe tip.
 */
export function zoomWording(ch: 0 | 1, gain: number, voltsPerDiv: number, probe: number): { factor: string; short: string; long: string } {
  const g = gain > 0 ? gain : 1;
  const f = zoomFactor(g, voltsPerDiv, probe);
  const factor = `×${parseFloat(f.toPrecision(f >= 10 ? 3 : 2))}`;
  const range = `±${formatSI(fullScale(g) * probe, "V", { sig: 3, trim: true })}`;
  const short = `CH${ch + 1} digital zoom ${factor}`;
  return { factor, short, long: `${short}: hardware range ${range}` };
}

export const SAMPLE_RATES: readonly number[] = [
  100, 200, 500, 1e3, 2e3, 5e3, 10e3, 20e3, 50e3, 100e3, 200e3, 500e3, 1e6, 2e6, 4e6, 8e6, 10e6, 12e6, 15e6, 16e6, 24e6, 30e6,
];
export const MAX_RATE_1CH = 30e6;
export const MAX_RATE_2CH = 15e6;
export const MEMORY_DEPTHS: readonly number[] = [1e3, 10e3, 100e3, 1e6, 4e6, 16e6];
