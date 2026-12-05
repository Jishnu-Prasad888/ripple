// Default settings and client-side helpers that mirror backend rules.

import type { MeasureKind, MeasureUnit, Settings, Status } from "./types";

export function defaultSettings(): Settings {
  return {
    channels: [
      { enabled: true, voltsPerDiv: 0.5, offset: 1.0, coupling: "dc", probe: 1, invert: false },
      { enabled: true, voltsPerDiv: 0.5, offset: -1.8, coupling: "dc", probe: 1, invert: false },
    ],
    timebase: { secPerDiv: 200e-6, delay: 0 },
    trigger: { mode: "auto", source: 0, edge: "rising", level: 0, hysteresis: 0.02, position: 0.5 },
    acquisition: { mode: "normal", averages: 16, sampleRate: null, memoryDepth: null, historyBudgetMb: 256 },
    display: {
      columns: 1000,
      interpolation: "sinc",
      persistence: 0,
      xy: false,
      fft: { enabled: false, source: 0, window: "hann", scale: "db", averages: 1 },
    },
    math: { enabled: false, op: "sub", a: 0, b: 1, cutoffHz: 1000, voltsPerDiv: 0.5, offset: 0 },
    measurements: [
      { kind: "freq", channel: 0 },
      { kind: "vpp", channel: 0 },
      { kind: "vrms", channel: 0 },
      { kind: "freq", channel: 1 },
      { kind: "duty", channel: 1 },
      { kind: "rise", channel: 1 },
    ],
    measureStats: false,
    calOutputHz: 1000,
    theme: "dark",
  };
}

export function emptyStatus(): Status {
  return {
    state: "stopped",
    source: { kind: "none", name: "No source", serial: null, firmware: null, connected: false, file: null },
    sampleRate: 0,
    recordLength: 0,
    activeChannels: 2,
    hardwareGain: [1, 1],
    digitalZoom: [false, false],
    clipping: [false, false],
    calibrated: false,
    measurements: [],
    history: { count: 0, index: null },
    perf: { bufferFill: 0, lostBlocks: 0, lostBytes: 0, processingMs: 0, engineFps: 0 },
    messages: [],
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
};

/** Hardware ranges of the 6022BE: gain -> full-scale ± volts at the BNC. */
export const HW_GAINS: readonly [number, number][] = [
  [10, 0.5],
  [5, 1],
  [2, 2.5],
  [1, 5],
];

/** Most sensitive gain whose range covers ±4 div (docs/IPC.md); digital zoom if the screen shows well under the range. */
export function pickGain(voltsPerDiv: number, probe: number): { gain: number; range: number; digitalZoom: boolean } {
  const need = (4 * voltsPerDiv) / probe;
  for (const [gain, range] of HW_GAINS) {
    if (range >= need * 0.999) return { gain, range, digitalZoom: need < range * 0.8 * 0.999 };
  }
  return { gain: 1, range: 5, digitalZoom: false };
}

export const SAMPLE_RATES: readonly number[] = [
  100, 200, 500, 1e3, 2e3, 5e3, 10e3, 20e3, 50e3, 100e3, 200e3, 500e3, 1e6, 2e6, 4e6, 8e6, 10e6, 12e6, 15e6, 16e6, 24e6, 30e6,
];
export const MAX_RATE_1CH = 30e6;
export const MAX_RATE_2CH = 15e6;
export const MEMORY_DEPTHS: readonly number[] = [1e3, 10e3, 100e3, 1e6, 4e6, 16e6];
