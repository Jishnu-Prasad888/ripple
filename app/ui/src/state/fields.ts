// Numeric settings addressable by id, shared by the canvas readouts, the
// panel controls, the numeric editor and the keyboard.

import type { Settings } from "../ipc/types";
import { clamp, step125, TDIV_MAX, TDIV_MIN, VDIV_MAX, VDIV_MIN } from "../util/steps";

export interface FieldDef {
  label: string;
  unit: string;
  get(s: Settings): number;
  set(s: Settings, v: number): void;
  /** Step up/down (wheel, arrows, +/- buttons). */
  step(s: Settings, dir: number): void;
}

function chanOf(id: string): 0 | 1 | 2 {
  const n = Number(id.split(":")[1]);
  return n === 1 ? 1 : n === 2 ? 2 : 0;
}

/** Fine step for continuous values: 1/10 division (or 1/50 with fine). */
function divStep(vpd: number): number {
  return vpd / 10;
}

export function field(id: string): FieldDef | null {
  if (id.startsWith("vpd:")) {
    const ch = chanOf(id);
    return {
      label: ch === 2 ? "Math V/div" : `CH${ch + 1} V/div`,
      unit: "V",
      get: (s) => (ch === 2 ? s.math.voltsPerDiv : s.channels[ch].voltsPerDiv),
      set: (s, v) => {
        if (ch === 2) s.math.voltsPerDiv = Math.max(1e-3, v);
        else {
          const c = s.channels[ch];
          c.voltsPerDiv = clamp(v, VDIV_MIN * c.probe, VDIV_MAX * c.probe);
        }
      },
      step: (s, dir) => {
        if (ch === 2) s.math.voltsPerDiv = step125(s.math.voltsPerDiv, dir, 1e-3, 1e4);
        else {
          const c = s.channels[ch];
          c.voltsPerDiv = step125(c.voltsPerDiv, dir, VDIV_MIN * c.probe, VDIV_MAX * c.probe);
        }
      },
    };
  }
  if (id.startsWith("offset:")) {
    const ch = chanOf(id);
    const get = (s: Settings) => (ch === 2 ? s.math.offset : s.channels[ch].offset);
    const vpd = (s: Settings) => (ch === 2 ? s.math.voltsPerDiv : s.channels[ch].voltsPerDiv);
    const set = (s: Settings, v: number) => {
      if (ch === 2) s.math.offset = v;
      else s.channels[ch].offset = v;
    };
    return {
      label: ch === 2 ? "Math position" : `CH${ch + 1} position`,
      unit: "V",
      get,
      set,
      step: (s, dir) => set(s, get(s) + dir * divStep(vpd(s))),
    };
  }
  switch (id) {
    case "tdiv":
      return {
        label: "Time/div",
        unit: "s",
        get: (s) => s.timebase.secPerDiv,
        set: (s, v) => (s.timebase.secPerDiv = clamp(v, TDIV_MIN, TDIV_MAX)),
        step: (s, dir) => (s.timebase.secPerDiv = step125(s.timebase.secPerDiv, dir, TDIV_MIN, TDIV_MAX)),
      };
    case "delay":
      return {
        label: "Delay",
        unit: "s",
        get: (s) => s.timebase.delay,
        set: (s, v) => (s.timebase.delay = v),
        step: (s, dir) => (s.timebase.delay = snapZero(s.timebase.delay + dir * s.timebase.secPerDiv * 0.1, s.timebase.secPerDiv * 1e-3)),
      };
    case "level":
      return {
        label: "Trigger level",
        unit: "V",
        get: (s) => s.trigger.level,
        set: (s, v) => (s.trigger.level = v),
        step: (s, dir) => (s.trigger.level = snapZero(s.trigger.level + dir * divStep(s.channels[s.trigger.source].voltsPerDiv), 1e-9)),
      };
    case "hysteresis":
      return {
        label: "Hysteresis",
        unit: "V",
        get: (s) => s.trigger.hysteresis,
        set: (s, v) => (s.trigger.hysteresis = Math.max(0, v)),
        step: (s, dir) => (s.trigger.hysteresis = Math.max(0, s.trigger.hysteresis + dir * divStep(s.channels[s.trigger.source].voltsPerDiv) * 0.5)),
      };
    case "position":
      return {
        label: "Trigger position",
        unit: "%",
        get: (s) => s.trigger.position * 100,
        set: (s, v) => (s.trigger.position = clamp(v / 100, 0, 1)),
        step: (s, dir) => (s.trigger.position = clamp(Math.round(s.trigger.position * 20 + dir) / 20, 0, 1)),
      };
    case "cutoff":
      return {
        label: "Filter cutoff",
        unit: "Hz",
        get: (s) => s.math.cutoffHz,
        set: (s, v) => (s.math.cutoffHz = Math.max(1, v)),
        step: (s, dir) => (s.math.cutoffHz = step125(s.math.cutoffHz, dir, 1, 1e7)),
      };
    case "calhz":
      return {
        label: "Cal output",
        unit: "Hz",
        get: (s) => s.calOutputHz,
        set: (s, v) => (s.calOutputHz = clamp(Math.round(v), 32, 100000)),
        step: (s, dir) => (s.calOutputHz = clamp(step125(s.calOutputHz, dir, 50, 100000), 32, 100000)),
      };
    case "persistence":
      return {
        label: "Persistence",
        unit: "s",
        get: (s) => s.display.persistence,
        set: (s, v) => (s.display.persistence = v < 0 ? -1 : v),
        step: (s, dir) => {
          const p = s.display.persistence;
          if (p < 0) s.display.persistence = dir < 0 ? 10 : -1;
          else if (p === 0) s.display.persistence = dir > 0 ? 0.1 : 0;
          else {
            const n = step125(p, dir, 0.1, 10);
            s.display.persistence = dir > 0 && p >= 10 ? -1 : dir < 0 && p <= 0.1 ? 0 : n;
          }
        },
      };
    case "averages":
      return {
        label: "Averages",
        unit: "",
        get: (s) => s.acquisition.averages,
        set: (s, v) => (s.acquisition.averages = clamp(Math.round(v), 2, 256)),
        step: (s, dir) => (s.acquisition.averages = clamp(dir > 0 ? s.acquisition.averages * 2 : s.acquisition.averages / 2, 2, 256)),
      };
    case "fftavg":
      return {
        label: "FFT averages",
        unit: "",
        get: (s) => s.display.fft.averages,
        set: (s, v) => (s.display.fft.averages = clamp(Math.round(v), 1, 64)),
        step: (s, dir) => (s.display.fft.averages = clamp(dir > 0 ? s.display.fft.averages * 2 : Math.floor(s.display.fft.averages / 2), 1, 64)),
      };
  }
  return null;
}

function snapZero(v: number, eps: number): number {
  return Math.abs(v) < eps ? 0 : v;
}
