// 1-2-5 stepping for V/div and time/div.

const MANTISSAS = [1, 2, 5];

/** The 1-2-5 step at index `i` (index 0 = 1e0). */
function stepAt(i: number): number {
  const decade = Math.floor(i / 3);
  const m = MANTISSAS[((i % 3) + 3) % 3] as number;
  return m * Math.pow(10, decade);
}

/** Index of the largest 1-2-5 step <= v (with a little tolerance). */
function indexBelow(v: number): number {
  const decade = Math.floor(Math.log10(v) + 1e-9);
  let best = decade * 3;
  for (let k = 0; k < 3; k++) {
    const i = decade * 3 + k;
    if (stepAt(i) <= v * (1 + 1e-6)) best = i;
  }
  return best;
}

/** Is `v` (nearly) on the 1-2-5 sequence? */
export function isStep(v: number): boolean {
  const s = stepAt(indexBelow(v));
  return Math.abs(s - v) <= v * 1e-6;
}

/**
 * Step `v` by `dir` positions in the 1-2-5 sequence. Values off the sequence
 * snap to the next step in the requested direction. Result clamped to [min, max].
 */
export function step125(v: number, dir: number, min = 0, max = Infinity): number {
  if (!(v > 0)) return min > 0 ? min : 1;
  const below = indexBelow(v);
  let i: number;
  if (dir > 0) i = below + dir;
  else if (dir < 0) i = (isStep(v) ? below : below + 1) + dir;
  else return v;
  const r = stepAt(i);
  // Clean up float noise (0.30000000000000004).
  const clean = parseFloat(r.toPrecision(6));
  return Math.min(max, Math.max(min, clean));
}

/** Snap to the nearest 1-2-5 step. */
export function nearestStep(v: number): number {
  const lo = stepAt(indexBelow(v));
  const hi = step125(lo, 1);
  return parseFloat((v / lo < hi / v ? lo : hi).toPrecision(6));
}

export const VDIV_MIN = 1e-3; // at x1 probe
export const VDIV_MAX = 10;
export const TDIV_MIN = 5e-9;
export const TDIV_MAX = 50;

export function clamp(v: number, lo: number, hi: number): number {
  return v < lo ? lo : v > hi ? hi : v;
}
