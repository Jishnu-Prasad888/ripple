// Small DSP for the mock backend: measurements and a radix-2 FFT. The real
// numbers come from ripple-dsp; this only has to be plausible and stable.

import type { FftWindow, MeasureKind } from "../types";

export interface Levels {
  min: number;
  max: number;
  top: number;
  base: number;
  mid: number;
}

export function levels(x: Float32Array, n: number): Levels {
  let min = Infinity;
  let max = -Infinity;
  for (let i = 0; i < n; i++) {
    const v = x[i] as number;
    if (v < min) min = v;
    if (v > max) max = v;
  }
  // Top/base: modes of the upper and lower halves of a coarse histogram.
  const bins = 64;
  const hist = new Uint32Array(bins);
  const span = max - min || 1;
  for (let i = 0; i < n; i++) {
    const b = Math.min(bins - 1, Math.floor((((x[i] as number) - min) / span) * bins));
    hist[b] = (hist[b] as number) + 1;
  }
  let lo = 0;
  let hi = bins - 1;
  for (let b = 0; b < bins / 2; b++) if ((hist[b] as number) > (hist[lo] as number)) lo = b;
  for (let b = bins / 2; b < bins; b++) if ((hist[b] as number) > (hist[hi] as number)) hi = b;
  // A sine has no flat top: fall back to min/max when the modes are weak.
  const strong = (b: number) => (hist[b] as number) > n * 0.05;
  const base = strong(lo) ? min + ((lo + 0.5) / bins) * span : min;
  const top = strong(hi) ? min + ((hi + 0.5) / bins) * span : max;
  return { min, max, top, base, mid: (top + base) / 2 };
}

/** Times (in samples, fractional) where x crosses `level`. */
function crossings(x: Float32Array, n: number, level: number, hyst: number, rising: boolean, out: number[]): void {
  out.length = 0;
  let armed = false;
  for (let i = 1; i < n; i++) {
    const a = x[i - 1] as number;
    const b = x[i] as number;
    if (rising) {
      if (a < level - hyst) armed = true;
      if (armed && a < level && b >= level) {
        out.push(i - 1 + (level - a) / (b - a));
        armed = false;
      }
    } else {
      if (a > level + hyst) armed = true;
      if (armed && a > level && b <= level) {
        out.push(i - 1 + (a - level) / (a - b));
        armed = false;
      }
    }
  }
}

const rise: number[] = [];
const fall: number[] = [];
const tmpA: number[] = [];
const tmpB: number[] = [];

function edgeTime(x: Float32Array, n: number, lo: number, hi: number, rising: boolean, dt: number): number | null {
  // Average 10–90 % transition time over all edges.
  crossings(x, n, lo, 0, rising, tmpA);
  crossings(x, n, hi, 0, rising, tmpB);
  let sum = 0;
  let count = 0;
  for (const a of rising ? tmpA : tmpB) {
    const other = rising ? tmpB : tmpA;
    const b = other.find((t) => t > a);
    if (b !== undefined && b - a < n / 4) {
      sum += b - a;
      count++;
    }
  }
  return count ? (sum / count) * dt : null;
}

/** Measure one quantity. `dt` = seconds per sample. `other` for phase/delay. */
export function measure(kind: MeasureKind, x: Float32Array, n: number, dt: number, other?: Float32Array): number | null {
  if (n < 4) return null;
  if (kind === "power") {
    if (!other) return null;
    let p = 0;
    for (let i = 0; i < n; i++) p += (x[i] as number) * (other[i] as number);
    return p / n;
  }
  const L = levels(x, n);
  const amp = L.max - L.min;
  const hyst = amp * 0.05;
  switch (kind) {
    case "vpp":
      return amp;
    case "vmax":
      return L.max;
    case "vmin":
      return L.min;
    case "vtop":
      return L.top;
    case "vbase":
      return L.base;
    case "vamp":
      return L.top - L.base;
    case "vmean":
    case "vrms": {
      let s = 0;
      let s2 = 0;
      for (let i = 0; i < n; i++) {
        const v = x[i] as number;
        s += v;
        s2 += v * v;
      }
      return kind === "vmean" ? s / n : Math.sqrt(s2 / n);
    }
  }
  // Timing needs a real signal, not noise around a DC level.
  if (amp < 0.04) return null;
  if (kind === "overshoot" || kind === "preshoot") {
    const a = L.top - L.base;
    if (a < 0.04) return null;
    return Math.max(0, kind === "overshoot" ? ((L.max - L.top) / a) * 100 : ((L.base - L.min) / a) * 100);
  }
  crossings(x, n, L.mid, hyst, true, rise);
  crossings(x, n, L.mid, hyst, false, fall);
  const period = rise.length >= 2 ? (((rise[rise.length - 1] as number) - (rise[0] as number)) / (rise.length - 1)) * dt : null;
  switch (kind) {
    case "period":
      return period;
    case "freq":
      return period ? 1 / period : null;
    case "duty":
    case "pwidth":
    case "nwidth": {
      if (!period || rise.length < 1) return null;
      const r = rise[0] as number;
      const f = fall.find((t) => t > r);
      if (f === undefined) return null;
      const pw = (f - r) * dt;
      if (kind === "pwidth") return pw;
      if (kind === "nwidth") return period - pw;
      const duty = (pw / period) * 100;
      return duty >= 0 && duty <= 100 ? duty : null;
    }
    case "rise":
      return edgeTime(x, n, L.base + 0.1 * (L.top - L.base), L.base + 0.9 * (L.top - L.base), true, dt);
    case "fall":
      return edgeTime(x, n, L.base + 0.1 * (L.top - L.base), L.base + 0.9 * (L.top - L.base), false, dt);
    case "jitter":
    case "jitterpp": {
      if (rise.length < 3) return null;
      let mean = 0;
      let m2 = 0;
      let lo = Infinity;
      let hi = -Infinity;
      for (let i = 1; i < rise.length; i++) {
        const p = ((rise[i] as number) - (rise[i - 1] as number)) * dt;
        const d = p - mean;
        mean += d / i;
        m2 += d * (p - mean);
        lo = Math.min(lo, p);
        hi = Math.max(hi, p);
      }
      return kind === "jitter" ? Math.sqrt(m2 / (rise.length - 1)) : hi - lo;
    }
    case "settle":
    case "ringfreq":
      return stepResponse(x, n, dt, L, kind);
    case "phase":
    case "delay": {
      if (!other || !period || rise.length < 1) return null;
      const Lo = levels(other, n);
      const r2: number[] = [];
      crossings(other, n, Lo.mid, (Lo.max - Lo.min) * 0.05, true, r2);
      const r = rise[0] as number;
      const b = r2.find((t) => t > r);
      if (b === undefined) return null;
      const d = (b - r) * dt;
      if (kind === "delay") return d;
      let ph = (d / period) * 360;
      ph = ((ph % 360) + 360) % 360;
      return ph > 180 ? ph - 360 : ph;
    }
  }
  return null;
}

/** Settling time (2 %) or ringing frequency, averaged over every edge that settles (as the engine's step_response). */
function stepResponse(x: Float32Array, n: number, dt: number, L: { top: number; base: number }, kind: "settle" | "ringfreq"): number | null {
  const amp = L.top - L.base;
  const edges = [...rise.map((t) => ({ t, up: true })), ...fall.map((t) => ({ t, up: false }))].sort((a, b) => a.t - b.t);
  const tol = 0.02 * amp;
  let sum = 0;
  let count = 0;
  for (let e = 0; e < edges.length; e++) {
    const edge = edges[e] as { t: number; up: boolean };
    const start = Math.ceil(edge.t);
    const stop = Math.min(n, Math.floor(edges[e + 1]?.t ?? n));
    if (stop < start + 8) continue;
    const target = edge.up ? L.top : L.base;
    let settled = start;
    for (let i = stop - 1; i >= start; i--) {
      if (Math.abs((x[i] as number) - target) > tol) {
        settled = i + 1;
        break;
      }
    }
    if (stop - settled < Math.max(2, Math.floor((stop - start) / 10))) continue;
    if (kind === "settle") {
      sum += (settled - edge.t) * dt;
      count++;
      continue;
    }
    const cr: number[] = [];
    crossings(x.subarray(start, settled), settled - start, target, tol / 2, true, cr);
    const cf: number[] = [];
    crossings(x.subarray(start, settled), settled - start, target, tol / 2, false, cf);
    const all = [...cr, ...cf].sort((a, b) => a - b);
    if (all.length >= 2) {
      const half = (((all[all.length - 1] as number) - (all[0] as number)) / (all.length - 1)) * dt;
      if (half > 0) {
        sum += 1 / (2 * half);
        count++;
      }
    }
  }
  return count ? sum / count : null;
}

/** Single periods (seconds) between rising mid-level crossings. */
export function periods(x: Float32Array, n: number, dt: number): number[] {
  if (n < 4) return [];
  const L = levels(x, n);
  if (L.max - L.min < 0.04) return [];
  crossings(x, n, L.mid, (L.max - L.min) * 0.05, true, rise);
  const out: number[] = [];
  for (let i = 1; i < rise.length; i++) out.push(((rise[i] as number) - (rise[i - 1] as number)) * dt);
  return out;
}

// ---- tone analysis (THD, SNR, SINAD, ENOB) ----

export interface ToneMetrics {
  thd: number;
  snr: number;
  sinad: number;
  enob: number;
}

const ffts = new Map<number, { fft: Fft; out: Float32Array }>();

/**
 * Single-tone analysis of `x[0..n)`: the largest non-DC peak is the
 * fundamental, harmonics 2..10 are distortion, everything else is noise.
 * Ratios of window-summed powers, so the window gain cancels.
 */
export function toneMetrics(x: Float32Array, n: number): ToneMetrics | null {
  let size = 256;
  while (size * 2 <= n) size *= 2;
  if (n < 256) return null;
  let f = ffts.get(size);
  if (!f) {
    f = { fft: new Fft(size), out: new Float32Array(size / 2) };
    ffts.set(size, f);
  }
  f.fft.run(x, "blackman", f.out);
  const P = f.fft.power;
  const half = size / 2;
  const lobe = 4;
  let kf = lobe + 1;
  for (let k = lobe + 1; k < half; k++) if ((P[k] as number) > (P[kf] as number)) kf = k;
  const band = (c: number) => {
    let sum = 0;
    for (let k = Math.max(lobe + 1, c - lobe); k <= Math.min(half - 1, c + lobe); k++) sum += P[k] as number;
    return sum;
  };
  const fund = band(kf);
  let harm = 0;
  const used = new Set<number>();
  for (let k = kf - lobe; k <= kf + lobe; k++) used.add(k);
  for (let h = 2; h <= 10 && h * kf + lobe < half; h++) {
    harm += band(h * kf);
    for (let k = h * kf - lobe; k <= h * kf + lobe; k++) used.add(k);
  }
  let noise = 0;
  for (let k = lobe + 1; k < half; k++) if (!used.has(k)) noise += P[k] as number;
  // Noise bins hidden under the tones: extrapolate from the mean noise bin.
  const free = half - lobe - 1 - used.size;
  if (free > 0) noise *= (half - lobe - 1) / free;
  if (!(fund > 0) || !(noise > 0)) return null;
  const sinad = 10 * Math.log10(fund / (noise + harm));
  return { thd: Math.sqrt(harm / fund) * 100, snr: 10 * Math.log10(fund / noise), sinad, enob: (sinad - 1.76) / 6.02 };
}

// ---- FFT ----

export class Fft {
  readonly n: number;
  private re: Float64Array;
  private im: Float64Array;
  private win: Float64Array;
  private winKind: FftWindow | null = null;
  private winGain = 1;
  private rev: Uint32Array;
  readonly power: Float64Array;

  constructor(n: number) {
    this.n = n;
    this.re = new Float64Array(n);
    this.im = new Float64Array(n);
    this.win = new Float64Array(n);
    this.power = new Float64Array(n / 2);
    this.rev = new Uint32Array(n);
    const bits = Math.log2(n);
    for (let i = 0; i < n; i++) {
      let r = 0;
      for (let b = 0; b < bits; b++) r |= ((i >> b) & 1) << (bits - 1 - b);
      this.rev[i] = r;
    }
  }

  private setWindow(kind: FftWindow): void {
    if (kind === this.winKind) return;
    const n = this.n;
    let sum = 0;
    for (let i = 0; i < n; i++) {
      const p = (2 * Math.PI * i) / (n - 1);
      let w = 1;
      if (kind === "hann") w = 0.5 - 0.5 * Math.cos(p);
      else if (kind === "hamming") w = 0.54 - 0.46 * Math.cos(p);
      else if (kind === "blackman") w = 0.42 - 0.5 * Math.cos(p) + 0.08 * Math.cos(2 * p);
      else if (kind === "flattop")
        w = 0.21557895 - 0.41663158 * Math.cos(p) + 0.277263158 * Math.cos(2 * p) - 0.083578947 * Math.cos(3 * p) + 0.006947368 * Math.cos(4 * p);
      this.win[i] = w;
      sum += w;
    }
    this.winGain = sum / n;
    this.winKind = kind;
  }

  /**
   * Single-sided amplitude spectrum in V RMS per bin, written to `out`
   * (length n/2). `avg` > 1 averages power exponentially with previous calls.
   */
  run(x: Float32Array, kind: FftWindow, out: Float32Array, avg = 1): void {
    const n = this.n;
    this.setWindow(kind);
    // Remove DC drift from the window gain by scaling only; bins keep DC.
    for (let i = 0; i < n; i++) {
      const r = this.rev[i] as number;
      this.re[r] = (x[i] as number) * (this.win[i] as number);
      this.im[r] = 0;
    }
    for (let size = 2; size <= n; size <<= 1) {
      const half = size >> 1;
      const step = (-2 * Math.PI) / size;
      for (let start = 0; start < n; start += size) {
        for (let k = 0; k < half; k++) {
          const wr = Math.cos(step * k);
          const wi = Math.sin(step * k);
          const a = start + k;
          const b = a + half;
          const br = this.re[b] as number;
          const bi = this.im[b] as number;
          const tr = br * wr - bi * wi;
          const ti = br * wi + bi * wr;
          this.re[b] = (this.re[a] as number) - tr;
          this.im[b] = (this.im[a] as number) - ti;
          this.re[a] = (this.re[a] as number) + tr;
          this.im[a] = (this.im[a] as number) + ti;
        }
      }
    }
    const scale = 1 / (n * this.winGain);
    const alpha = avg > 1 ? 1 / avg : 1;
    for (let k = 0; k < n / 2; k++) {
      const re = this.re[k] as number;
      const im = this.im[k] as number;
      // Peak amplitude -> RMS: x2 for single-sided, /sqrt2 for RMS (DC bin unscaled).
      const mag = Math.hypot(re, im) * scale * (k === 0 ? 1 : Math.SQRT2);
      const p = mag * mag;
      this.power[k] = alpha === 1 ? p : (this.power[k] as number) * (1 - alpha) + p * alpha;
      out[k] = Math.sqrt(this.power[k] as number);
    }
  }
}
