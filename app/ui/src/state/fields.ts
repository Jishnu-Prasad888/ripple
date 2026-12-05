// Numeric settings addressable by id, shared by the canvas readouts, the
// panel controls, the numeric editor and the keyboard.

import type { Settings } from "../ipc/types";
import { channelScale } from "../render/layout";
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
  if (id.startsWith("baud:") || id.startsWith("canrate:") || id.startsWith("spibits:") || id.startsWith("gap:") || id.startsWith("thr:")) return decoderField(id);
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
        step: (s, dir) => (s.trigger.level = snapZero(s.trigger.level + dir * divStep(trigVpd(s)), 1e-9)),
      };
    case "hysteresis":
      return {
        label: "Hysteresis",
        unit: "V",
        get: (s) => s.trigger.hysteresis,
        set: (s, v) => (s.trigger.hysteresis = Math.max(0, v)),
        step: (s, dir) => (s.trigger.hysteresis = Math.max(0, s.trigger.hysteresis + dir * divStep(trigVpd(s)) * 0.5)),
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
    case "zoom-factor":
      return {
        label: "Zoom factor",
        unit: "×",
        get: (s) => s.display.zoom.factor,
        set: (s, v) => (s.display.zoom.factor = clamp(v, 2, 1000)),
        step: (s, dir) => (s.display.zoom.factor = step125(s.display.zoom.factor, dir, 2, 1000)),
      };
    case "zoom-center":
      return {
        label: "Zoom centre",
        unit: "s",
        get: (s) => s.display.zoom.center,
        set: (s, v) => (s.display.zoom.center = v),
        step: (s, dir) => {
          const z = s.display.zoom;
          z.center = snapZero(z.center + (dir * s.timebase.secPerDiv) / z.factor, (s.timebase.secPerDiv / z.factor) * 1e-3);
        },
      };
    case "ets":
      return {
        label: "ETS factor",
        unit: "×",
        get: (s) => s.acquisition.etsFactor,
        set: (s, v) => (s.acquisition.etsFactor = clamp(Math.round(v), 2, 64)),
        step: (s, dir) => (s.acquisition.etsFactor = clamp(Math.round(step125(s.acquisition.etsFactor, dir, 2, 64)), 2, 64)),
      };
    case "pulse-t1":
    case "pulse-t2":
    case "timeout":
    case "slope-time": {
      const get = (s: Settings) =>
        id === "pulse-t1" ? s.trigger.pulse.t1 : id === "pulse-t2" ? s.trigger.pulse.t2 : id === "timeout" ? s.trigger.timeout.time : s.trigger.slope.time;
      const set = (s: Settings, v: number) => {
        const x = clamp(v, 1e-9, 100);
        if (id === "pulse-t1") s.trigger.pulse.t1 = x;
        else if (id === "pulse-t2") s.trigger.pulse.t2 = x;
        else if (id === "timeout") s.trigger.timeout.time = x;
        else s.trigger.slope.time = x;
      };
      const label = id === "pulse-t1" ? "Width t1" : id === "pulse-t2" ? "Width t2" : id === "timeout" ? "Timeout" : "Slope time";
      return { label, unit: "s", get, set, step: (s, dir) => set(s, step125(get(s), dir, 1e-9, 100)) };
    }
    case "runt-low":
    case "runt-high":
    case "slope-low":
    case "slope-high": {
      const t = (s: Settings) => (id.startsWith("runt") ? s.trigger.runt : s.trigger.slope);
      const hi = id.endsWith("high");
      const get = (s: Settings) => (hi ? t(s).high : t(s).low);
      const set = (s: Settings, v: number) => {
        if (hi) t(s).high = v;
        else t(s).low = v;
      };
      return {
        label: `${id.startsWith("runt") ? "Runt" : "Slope"} ${hi ? "high" : "low"}`,
        unit: "V",
        get,
        set,
        step: (s, dir) => set(s, snapZero(get(s) + dir * divStep(trigVpd(s)), 1e-9)),
      };
    }
    case "decode-value":
      return {
        label: "Match value",
        unit: "",
        get: (s) => s.trigger.decode.value,
        set: (s, v) => (s.trigger.decode.value = clamp(Math.round(v), 0, 65535)),
        step: (s, dir) => (s.trigger.decode.value = clamp(s.trigger.decode.value + dir, 0, 65535)),
      };
    case "hbins":
      return {
        label: "Histogram bins",
        unit: "",
        get: (s) => s.analysis.histogram.bins,
        set: (s, v) => (s.analysis.histogram.bins = clamp(Math.round(v), 16, 1024)),
        step: (s, dir) => (s.analysis.histogram.bins = clamp(dir > 0 ? s.analysis.histogram.bins * 2 : s.analysis.histogram.bins / 2, 16, 1024)),
      };
    case "eyerate":
      return {
        label: "Bit rate",
        unit: "b/s",
        get: (s) => s.analysis.eye.bitRate ?? NaN,
        set: (s, v) => (s.analysis.eye.bitRate = clamp(v, 1, 100e6)),
        step: (s, dir) => (s.analysis.eye.bitRate = step125(s.analysis.eye.bitRate ?? 10e3, dir, 1, 100e6)),
      };
    case "mask-tx":
    case "mask-ty": {
      const x = id === "mask-tx";
      const get = (s: Settings) => (x ? s.analysis.mask.toleranceX : s.analysis.mask.toleranceY);
      const set = (s: Settings, v: number) => {
        const c = clamp(Math.round(v * 100) / 100, 0, 4);
        if (x) s.analysis.mask.toleranceX = c;
        else s.analysis.mask.toleranceY = c;
      };
      return { label: x ? "Tolerance X" : "Tolerance Y", unit: "div", get, set, step: (s, dir) => set(s, get(s) + dir * 0.05) };
    }
  }
  return null;
}

export const CAN_RATES: readonly number[] = [10000, 20000, 50000, 83333, 100000, 125000, 250000, 500000, 800000, 1e6];
export const BAUD_RATES: readonly number[] = [300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 250000, 460800, 500000, 921600, 1e6, 2e6, 3e6];

function laneOf(id: string): 0 | 1 {
  return id.split(":")[1] === "1" ? 1 : 0;
}

function decoderField(id: string): FieldDef | null {
  const lane = laneOf(id);
  const d = (s: Settings) => s.decoders[lane];
  const kind = id.split(":")[0];
  if (kind === "baud") {
    return {
      label: "Baud rate",
      unit: "Bd",
      get: (s) => d(s).uart.baud,
      set: (s, v) => (d(s).uart.baud = clamp(Math.round(v), 50, 10e6)),
      step: (s, dir) => {
        const b = d(s).uart.baud;
        const next = dir > 0 ? BAUD_RATES.find((r) => r > b * 1.0001) : [...BAUD_RATES].reverse().find((r) => r < b * 0.9999);
        if (next !== undefined) d(s).uart.baud = next;
      },
    };
  }
  if (kind === "canrate") {
    return {
      label: "Bit rate",
      unit: "b/s",
      get: (s) => d(s).can.bitrate,
      set: (s, v) => (d(s).can.bitrate = clamp(Math.round(v), 1000, 1e6)),
      step: (s, dir) => {
        const b = d(s).can.bitrate;
        const next = dir > 0 ? CAN_RATES.find((r) => r > b * 1.0001) : [...CAN_RATES].reverse().find((r) => r < b * 0.9999);
        if (next !== undefined) d(s).can.bitrate = next;
      },
    };
  }
  if (kind === "spibits") {
    return {
      label: "Word bits",
      unit: "",
      get: (s) => d(s).spi.bits,
      set: (s, v) => (d(s).spi.bits = clamp(Math.round(v), 4, 16)),
      step: (s, dir) => (d(s).spi.bits = clamp(d(s).spi.bits + dir, 4, 16)),
    };
  }
  if (kind === "gap") {
    return {
      label: "Word gap",
      unit: "s",
      get: (s) => d(s).spi.gap,
      set: (s, v) => (d(s).spi.gap = clamp(v, 1e-8, 1)),
      step: (s, dir) => (d(s).spi.gap = step125(d(s).spi.gap, dir, 1e-8, 1)),
    };
  }
  if (kind === "thr") {
    const ch = id.split(":")[2] === "1" ? 1 : 0;
    return {
      label: `CH${ch + 1} threshold`,
      unit: "V",
      get: (s) => d(s).threshold[ch] ?? NaN,
      set: (s, v) => (d(s).threshold[ch] = v),
      step: (s, dir) => {
        const c = s.channels[ch];
        const cur = d(s).threshold[ch] ?? -c.offset;
        d(s).threshold[ch] = snapZero(cur + (dir * c.voltsPerDiv) / 10, 1e-9);
      },
    };
  }
  return null;
}

/** V/div of the trigger source (CH1, CH2 or Math). */
function trigVpd(s: Settings): number {
  return channelScale(s, s.trigger.source).vpd;
}

function snapZero(v: number, eps: number): number {
  return Math.abs(v) < eps ? 0 : v;
}
