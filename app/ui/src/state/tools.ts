// Pure helpers behind the tool sheets: Bode plot analysis and CSV, probe
// compensation verdicts, capture thumbnails, and jumping to a decoded item.

import type { BodePoint, Settings } from "../ipc/types";

// ---- Bode ----

/**
 * First frequency where the gain falls 3 dB below the low-frequency gain
 * (the first point), interpolated on a log-frequency axis. Null when the
 * sweep never drops that far.
 */
export function minus3dB(points: readonly BodePoint[]): { freq: number; ref: number } | null {
  const first = points[0];
  if (!first || points.length < 2) return null;
  const ref = first.gainDb;
  const target = ref - 3;
  for (let i = 1; i < points.length; i++) {
    const a = points[i - 1] as BodePoint;
    const b = points[i] as BodePoint;
    if (a.gainDb >= target && b.gainDb < target) {
      const k = (a.gainDb - target) / (a.gainDb - b.gainDb);
      const la = Math.log10(a.freq);
      const lb = Math.log10(b.freq);
      return { freq: 10 ** (la + k * (lb - la)), ref };
    }
  }
  return null;
}

export function bodeCsv(points: readonly BodePoint[]): string {
  const rows = points.map((p) => `${p.freq.toPrecision(6)},${p.gainDb.toFixed(3)},${p.phaseDeg.toFixed(2)}`);
  return ["frequency_hz,gain_db,phase_deg", ...rows].join("\n") + "\n";
}

/** Log-spaced frequencies the sweep will visit, for the empty plot's axis. */
export function logSpace(a: number, b: number, n: number): number[] {
  if (n < 2) return [a];
  const la = Math.log10(a);
  const lb = Math.log10(b);
  return Array.from({ length: n }, (_, i) => 10 ** (la + ((lb - la) * i) / (n - 1)));
}

/** Nice gain axis: multiples of 10 dB covering the data, at least 30 dB tall. */
export function gainAxis(points: readonly BodePoint[]): { top: number; bottom: number } {
  let hi = -Infinity;
  let lo = Infinity;
  for (const p of points) {
    if (Number.isFinite(p.gainDb)) {
      hi = Math.max(hi, p.gainDb);
      lo = Math.min(lo, p.gainDb);
    }
  }
  if (!Number.isFinite(hi)) return { top: 10, bottom: -40 };
  let top = Math.ceil((hi + 1) / 10) * 10;
  let bottom = Math.floor((lo - 1) / 10) * 10;
  if (top - bottom < 30) bottom = top - 30;
  if (top - bottom > 120) bottom = top - 120;
  return { top, bottom };
}

// ---- Probe compensation ----

export type CompVerdict = "under" | "good" | "over" | "unknown";

/**
 * Shape of a square wave: compare each plateau just after its edge with its
 * settled end. A peaky start (over-compensated) or a rounded one
 * (under-compensated) shows as a tilt, in % of the amplitude.
 * `v` is one value per column (the column midpoint).
 */
export function probeCompShape(v: ArrayLike<number>, n: number): { verdict: CompVerdict; tilt: number } {
  let lo = Infinity;
  let hi = -Infinity;
  for (let i = 0; i < n; i++) {
    const x = v[i] as number;
    if (!Number.isFinite(x)) continue;
    if (x < lo) lo = x;
    if (x > hi) hi = x;
  }
  const amp = hi - lo;
  if (!(amp > 0)) return { verdict: "unknown", tilt: 0 };
  const mid = (hi + lo) / 2;
  // Only a square wave: most columns sit near one of two levels (a sine does not).
  let flat = 0;
  let total = 0;
  for (let i = 0; i < n; i++) {
    const x = v[i] as number;
    if (!Number.isFinite(x)) continue;
    total++;
    if (Math.abs(x - mid) > amp * 0.3) flat++;
  }
  if (flat < total * 0.75) return { verdict: "unknown", tilt: 0 };
  // Plateaus between mid-level crossings.
  const segs: [number, number, boolean][] = [];
  let start = -1;
  let high = false;
  for (let i = 0; i < n; i++) {
    const x = v[i] as number;
    if (!Number.isFinite(x)) continue;
    const h = x > mid;
    if (start < 0) {
      start = i;
      high = h;
    } else if (h !== high) {
      segs.push([start, i, high]);
      start = i;
      high = h;
    }
  }
  // Skip the first and last plateaus: they are cut by the screen edges.
  const inner = segs.slice(1);
  let sum = 0;
  let count = 0;
  for (const [a, b, isHigh] of inner) {
    const len = b - a;
    if (len < 12) continue;
    const mean = (i0: number, i1: number) => {
      let s = 0;
      let k = 0;
      for (let i = i0; i < i1; i++) {
        const x = v[i] as number;
        if (Number.isFinite(x)) {
          s += x;
          k++;
        }
      }
      return k ? s / k : NaN;
    };
    const early = mean(a + Math.ceil(len * 0.04), a + Math.ceil(len * 0.2));
    const late = mean(b - Math.ceil(len * 0.3), b);
    if (!Number.isFinite(early) || !Number.isFinite(late)) continue;
    // Positive = the plateau starts beyond where it settles (overshoot side).
    sum += ((isHigh ? early - late : late - early) / amp) * 100;
    count++;
  }
  if (!count) return { verdict: "unknown", tilt: 0 };
  const tilt = sum / count;
  return { verdict: tilt > 2.5 ? "over" : tilt < -2.5 ? "under" : "good", tilt };
}

// ---- Captures ----

/** SVG path for one channel's thumbnail (raw codes, 128 = 0 V) in a w×h box, codes `range` spanning the height. */
export function thumbnailPath(t: { min: number[]; max: number[] }, w: number, h: number, range: [number, number] = [0, 255]): string {
  const n = Math.min(t.min.length, t.max.length);
  if (n < 2) return "";
  const [c0, c1] = range;
  const y = (c: number) => (h - 1 - ((Math.max(c0, Math.min(c1, c)) - c0) / (c1 - c0)) * (h - 2)).toFixed(1);
  const x = (i: number) => ((i / (n - 1)) * w).toFixed(1);
  // Outline of the min/max envelope: max left to right, min right to left.
  let d = `M${x(0)} ${y(t.max[0] as number)}`;
  for (let i = 1; i < n; i++) d += `L${x(i)} ${y(t.max[i] as number)}`;
  for (let i = n - 1; i >= 0; i--) d += `L${x(i)} ${y(t.min[i] as number)}`;
  return `${d}Z`;
}

// ---- Decoded items ----

/**
 * Settings change that brings time `t` (seconds from the trigger) to the
 * middle of the view: the zoom centre when the zoom window is on, otherwise
 * the delay.
 */
export function centreOn(s: Settings, t: number): void {
  if (s.display.zoom.enabled) {
    s.display.zoom.center = t;
    return;
  }
  const span = 10 * s.timebase.secPerDiv;
  s.timebase.delay = t - (0.5 - s.trigger.position) * span;
}
