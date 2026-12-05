// Synthetic 6022BE: analytic signals sampled at the selected rate with
// deterministic noise and 8-bit quantisation, so a frozen record regenerates
// identically when the paused view is zoomed or panned.

import { pickGain } from "../defaults";
import type { ChannelSettings, Settings } from "../types";

/** CH1: 1 kHz sine, 1.6 Vpp, with a little 3rd harmonic. */
export function ch1Clean(t: number): number {
  const w = 2 * Math.PI * 1000 * t;
  return 0.8 * Math.sin(w) + 0.016 * Math.sin(3 * w + 0.4);
}
export const CH1_DC = 0;

/** CH2: the scope's calibration square wave, 0..2 V with an RC edge, 90° after CH1. */
export function ch2Clean(t: number, hz: number): number {
  const period = 1 / hz;
  const tau = Math.min(1.2e-6, period / 40);
  let ph = (t - 0.25e-3) / period;
  ph -= Math.floor(ph);
  const tt = ph * period;
  const half = period / 2;
  if (tt < half) return 2 * (1 - Math.exp(-tt / tau) * 1);
  return 2 * Math.exp(-(tt - half) / tau);
}
export const CH2_DC = 1.0;

/** murmur3 finaliser on (index, channel) -> uint32. */
function hash(i: number, ch: number): number {
  const lo = i % 4294967296;
  const hi = Math.floor(i / 4294967296);
  let h = (lo ^ Math.imul(hi + 0x632be5ab, 0x85ebca6b) ^ Math.imul(ch + 1, 0x27d4eb2f)) >>> 0;
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35);
  h ^= h >>> 16;
  return h >>> 0;
}

/** Approximately N(0,1) noise from one hash (sum of three 10-bit uniforms). */
function gauss(i: number, ch: number): number {
  const h = hash(i, ch);
  const a = (h & 1023) / 1024;
  const b = ((h >>> 10) & 1023) / 1024;
  const c = ((h >>> 20) & 1023) / 1024;
  return (a + b + c - 1.5) * 2;
}

export interface ChannelModel {
  clean: (t: number) => number;
  dc: number;
  noise: number;
}

export class SignalModel {
  calHz = 1000;
  readonly models: [ChannelModel, ChannelModel];

  constructor() {
    this.models = [
      { clean: ch1Clean, dc: CH1_DC, noise: 0.006 },
      { clean: (t) => ch2Clean(t, this.calHz), dc: CH2_DC, noise: 0.008 },
    ];
  }

  /** Signal at the probe tip for channel `ch` (no noise). */
  clean(ch: 0 | 1, t: number, cs: ChannelSettings): number {
    const m = this.models[ch];
    let v = m.clean(t);
    if (cs.coupling === "ac") v -= m.dc;
    return v;
  }

  /** ADC sample number `k` (absolute: t = k / rate), in volts at the probe tip. */
  sample(ch: 0 | 1, k: number, rate: number, cs: ChannelSettings, range: number): number {
    const m = this.models[ch];
    let v = this.clean(ch, k / rate, cs) + m.noise * gauss(k, ch);
    const lsb = (2 * range) / 256;
    let raw = v / cs.probe;
    raw = Math.round(raw / lsb) * lsb;
    if (raw > range) raw = range;
    if (raw < -range) raw = -range;
    v = raw * cs.probe;
    return cs.invert ? -v : v;
  }

  clipping(ch: 0 | 1, cs: ChannelSettings): boolean {
    const { range } = pickGain(cs.voltsPerDiv, cs.probe);
    const peak = ch === 0 ? 0.82 : cs.coupling === "ac" ? 1.0 : 2.0;
    return peak / cs.probe > range;
  }

  /** Next crossing of the trigger source after `t0` (absolute), or null. */
  findTrigger(s: Settings, t0: number): number | null {
    const src = s.trigger.source === 2 ? s.math.a : s.trigger.source;
    const cs = s.channels[src];
    const sign = cs.invert ? -1 : 1;
    const f = (t: number) => sign * this.clean(src, t, cs);
    const period = src === 0 ? 1e-3 : 1 / this.calHz;
    const step = period / 512;
    const L = s.trigger.level;
    const rising = s.trigger.edge === "rising";
    let prev = f(t0);
    for (let i = 1; i <= 1100; i++) {
      const t = t0 + i * step;
      const v = f(t);
      const hit = rising ? prev < L && v >= L : prev > L && v <= L;
      if (hit) {
        let a = t - step;
        let b = t;
        for (let k = 0; k < 40; k++) {
          const m = (a + b) / 2;
          const vm = f(m);
          if (rising ? vm < L : vm > L) a = m;
          else b = m;
        }
        return (a + b) / 2;
      }
      prev = v;
    }
    return null;
  }
}
