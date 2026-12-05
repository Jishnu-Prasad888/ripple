// Synthetic 6022BE: analytic signals sampled at the selected rate with
// deterministic noise and 8-bit quantisation, so a frozen record regenerates
// identically when the paused view is zoomed or panned.
//
// v2: a decoder lane drives its channels with matching serial traffic, the
// eye diagram's source carries a PRBS, mask testing adds rare glitches, and
// CH2 on a ×10 probe shows an over-compensated probe.

import { tableAt, type CurveTables } from "./curve";
import { pickGain } from "../defaults";
import { ANN_DATA, ANN_ERRORS, type ChannelSettings, type DecoderSettings, type Settings } from "../types";
import { canTraffic, i2cTraffic, necTraffic, onewireTraffic, prbsTraffic, pwmTraffic, spiTraffic, Traffic, uartTraffic, ws2812Traffic } from "./protocols";

/** CH1: 1 kHz sine, 1.6 Vpp, with a little 3rd harmonic. */
export function ch1Clean(t: number): number {
  const w = 2 * Math.PI * 1000 * t;
  return 0.8 * Math.sin(w) + 0.016 * Math.sin(3 * w + 0.4);
}
export const CH1_DC = 0;

/**
 * CH2: the scope's calibration square wave, 0..2 V with an RC edge, 90° after
 * CH1. `comp` > 0 adds the decaying overshoot of an over-compensated probe,
 * < 0 the rounded corner of an under-compensated one (fraction of 2 V).
 */
export function ch2Clean(t: number, hz: number, comp = 0): number {
  const period = 1 / hz;
  const tau = Math.min(1.2e-6, period / 40);
  let ph = (t - 0.25e-3) / period;
  ph -= Math.floor(ph);
  const tt = ph * period;
  const half = period / 2;
  const tc = period / 14;
  if (tt < half) {
    const rise = 1 - Math.exp(-tt / tau);
    return 2 * rise + 2 * comp * Math.exp(-tt / tc) * rise;
  }
  const fall = Math.exp(-(tt - half) / tau);
  return 2 * fall - 2 * comp * Math.exp(-(tt - half) / tc) * (1 - fall);
}
export const CH2_DC = 1.0;

/**
 * The PRBS rate the mock uses for the eye diagram (its "recovered" clock).
 * Slightly off a round number so the bit clock is not locked to the sample
 * clock and successive records fill every column of the eye.
 */
export const EYE_BIT_RATE = 49_993;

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

const GLITCH_PERIOD = 23.7e-3;
const GLITCH_WIDTH = 25e-6;

export class SignalModel {
  calHz = 1000;
  readonly models: [ChannelModel, ChannelModel];
  /** Traffic driving each channel (decoders, eye PRBS), or null for the default signal. */
  readonly drive: [Traffic | null, Traffic | null] = [null, null];
  /** Traffic each decoder lane reads (null when the lane is off or its channels are taken). */
  readonly lanes: [Traffic | null, Traffic | null] = [null, null];
  /** Channel with rare glitches (mask testing), or -1. */
  glitchCh = -1;
  /** Probe compensation error per channel (see ch2Clean). */
  comp: [number, number] = [0, 0];
  /** A component-tester demo part, replacing both channels. */
  curve: CurveTables | null = null;
  private key = "";

  constructor() {
    this.models = [
      { clean: ch1Clean, dc: CH1_DC, noise: 0.006 },
      { clean: (t) => ch2Clean(t, this.calHz, this.comp[1]), dc: CH2_DC, noise: 0.008 },
    ];
  }

  /** Rebuild the traffic generators when the settings that shape them change. */
  configure(s: Settings): void {
    this.calHz = s.calOutputHz;
    this.comp = [0, s.channels[1].probe === 10 ? 0.08 : 0];
    this.glitchCh = s.analysis.mask.enabled ? s.analysis.mask.source : -1;
    const key = JSON.stringify([s.decoders.map((d) => [d.enabled, d.kind, d.uart, d.i2c, d.spi, d.onewire, d.ws2812, d.nec, d.pwm, d.can]), s.analysis.eye.enabled, s.analysis.eye.source]);
    if (key === this.key) return;
    this.key = key;
    this.drive[0] = this.drive[1] = null;
    this.lanes[0] = this.lanes[1] = null;
    s.decoders.forEach((d, lane) => {
      if (!d.enabled) return;
      const tr = traffic(d);
      if (!tr) return;
      const chans = ([0, 1] as const).filter((c) => tr.drives(c));
      if (chans.some((c) => this.drive[c] !== null)) {
        // Both lanes decode the same wires: share the first lane's traffic if it is the same kind.
        const other = this.lanes[0];
        if (other && lane === 1 && s.decoders[0].kind === d.kind) this.lanes[1] = other;
        return;
      }
      for (const c of chans) this.drive[c] = tr;
      this.lanes[lane as 0 | 1] = tr;
    });
    const eye = s.analysis.eye;
    if (eye.enabled && !this.drive[eye.source]) this.drive[eye.source] = prbsTraffic(eye.source, EYE_BIT_RATE);
  }

  /** Delay from a driven bit boundary to its mid-level crossing (the edges are RC-shaped). */
  crossingDelay(ch: 0 | 1): number {
    const d = this.drive[ch];
    return d ? d.tau * Math.LN2 : 0;
  }

  private dc(ch: 0 | 1): number {
    const d = this.drive[ch];
    return d ? d.vHigh / 2 : this.models[ch].dc;
  }

  /** Signal at the probe tip for channel `ch` (no noise). */
  clean(ch: 0 | 1, t: number, cs: ChannelSettings): number {
    const d = this.drive[ch];
    let v = this.curve ? tableAt(ch === 0 ? this.curve.part : this.curve.drive, this.curve.hz, t) : d ? d.value(ch, t) : this.models[ch].clean(t);
    if (ch === this.glitchCh) {
      const ph = t - Math.floor(t / GLITCH_PERIOD) * GLITCH_PERIOD;
      if (ph < GLITCH_WIDTH) v += 0.6 * Math.sin((Math.PI * ph) / GLITCH_WIDTH);
    }
    if (cs.coupling === "ac") v -= this.dc(ch);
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
    const d = this.drive[ch];
    const peak = d ? (cs.coupling === "ac" ? d.vHigh / 2 : d.vHigh) : ch === 0 ? 0.82 : cs.coupling === "ac" ? 1.0 : 2.0;
    return peak / cs.probe > range;
  }

  /** Math of the clean signals, for triggering on MATH. */
  private mathClean(s: Settings, t: number): number {
    const a = this.clean(s.math.a, t, s.channels[s.math.a]) * (s.channels[s.math.a].invert ? -1 : 1);
    const b = this.clean(s.math.b, t, s.channels[s.math.b]) * (s.channels[s.math.b].invert ? -1 : 1);
    switch (s.math.op) {
      case "add":
        return a + b;
      case "sub":
        return a - b;
      case "mul":
        return a * b;
      case "div":
        return Math.abs(b) < 1e-3 ? 0 : a / b;
      default:
        return a;
    }
  }

  /**
   * Next trigger after `t0` (absolute), or null. The mock treats every
   * trigger type except "decode" as an edge trigger on the source; driven
   * channels trigger on the start of each transmission, decode triggers on
   * the first matching item.
   */
  findTrigger(s: Settings, t0: number): number | null {
    const t = s.trigger;
    if (t.type === "decode") {
      const lane = this.lanes[t.decode.lane];
      if (!lane) return null;
      const d = t.decode;
      return lane.nextItem(t0, (it) => (d.match === "any" ? ANN_DATA.includes(it.code) || ANN_ERRORS.includes(it.code) : d.match === "error" ? ANN_ERRORS.includes(it.code) : it.value === d.value && ANN_DATA.includes(it.code)));
    }
    const src = t.source;
    const driven = src === 2 ? this.drive[s.math.a] : this.drive[src];
    if (driven) return driven.nextEdge(t0);
    let f: (t: number) => number;
    if (src === 2) f = (x) => this.mathClean(s, x);
    else {
      const cs = s.channels[src];
      const sign = cs.invert ? -1 : 1;
      f = (x) => sign * this.clean(src, x, cs);
    }
    const period = src === 1 ? 1 / this.calHz : 1e-3;
    const step = period / 512;
    const L = t.level;
    const rising = t.edge === "rising";
    let prev = f(t0);
    for (let i = 1; i <= 1100; i++) {
      const x = t0 + i * step;
      const v = f(x);
      const hit = rising ? prev < L && v >= L : prev > L && v <= L;
      if (hit) {
        let a = x - step;
        let b = x;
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

function traffic(d: DecoderSettings): Traffic | null {
  switch (d.kind) {
    case "uart":
      return uartTraffic(d.uart);
    case "i2c":
      return i2cTraffic(d.i2c);
    case "spi":
      return spiTraffic(d.spi);
    case "onewire":
      return onewireTraffic(d.onewire);
    case "ws2812":
      return ws2812Traffic(d.ws2812);
    case "nec":
      return necTraffic(d.nec);
    case "pwm":
      return pwmTraffic(d.pwm);
    case "can":
      return canTraffic(d.can);
    case "sigrok":
      return null;
  }
}
