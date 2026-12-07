// Event search for the mock engine: the same rules as
// crates/ripple-dsp/src/search.rs (edges with hysteresis, runts between two
// thresholds, glitches narrower than a width). Indices are fractional.

export type Query =
  | { kind: "edge"; level: number; hyst: number; rising: boolean; falling: boolean }
  | { kind: "runt"; lo: number; hi: number }
  | { kind: "glitch"; level: number; hyst: number; width: number };

export interface Hit {
  at: number;
  width: number;
  rising: boolean;
}

const cross = (p: number, v: number, level: number, i: number) => i - 1 + (v !== p ? Math.min(1, Math.max(0, (level - p) / (v - p))) : 1);

function crossings(x: ArrayLike<number>, n: number, level: number, hyst: number, f: (at: number, up: boolean) => void): void {
  const h = Math.abs(hyst) / 2;
  let high: boolean | null = null;
  let at: number | null = null;
  let prev: number | null = null;
  for (let i = 0; i < n; i++) {
    const v = x[i] as number;
    if (!Number.isFinite(v)) {
      prev = null;
      continue;
    }
    if (prev !== null && prev < level !== v < level) at = cross(prev, v, level, i);
    if (high === false && v > level + h) {
      f(at ?? i, true);
      high = true;
    } else if (high === true && v < level - h) {
      f(at ?? i, false);
      high = false;
    } else if (high === null) {
      if (v > level + h) high = true;
      else if (v < level - h) high = false;
    }
    prev = v;
  }
}

/** Every hit of `q` in the first `n` samples of `x`, at most `max`. */
export function search(x: ArrayLike<number>, n: number, q: Query, max: number): { hits: Hit[]; more: boolean } {
  const hits: Hit[] = [];
  let more = false;
  const push = (h: Hit) => (hits.length < max ? hits.push(h) : (more = true));
  if (q.kind === "edge") {
    crossings(x, n, q.level, q.hyst, (at, up) => {
      if ((up && q.rising) || (!up && q.falling)) push({ at, width: 0, rising: up });
    });
  } else if (q.kind === "glitch") {
    let last: { t: number; up: boolean } | null = null;
    crossings(x, n, q.level, q.hyst, (at, up) => {
      if (last && last.up !== up && at - last.t < q.width) push({ at: last.t, width: at - last.t, rising: last.up });
      last = { t: at, up };
    });
  } else {
    const lo = Math.min(q.lo, q.hi);
    const hi = Math.max(q.lo, q.hi);
    const zone = (v: number) => (v >= lo ? 1 : 0) + (v > hi ? 1 : 0);
    let prev: number | null = null;
    let from: number | null = null;
    let start = 0;
    for (let i = 0; i < n; i++) {
      const v = x[i] as number;
      if (!Number.isFinite(v)) {
        prev = null;
        from = null;
        continue;
      }
      if (prev !== null) {
        const pz = zone(prev);
        const z = zone(v);
        if (pz !== z) {
          if (pz === 0 && z === 1) (from = 0), (start = cross(prev, v, lo, i));
          else if (pz === 2 && z === 1) (from = 2), (start = cross(prev, v, hi, i));
          else if (pz === 1 && z === 0 && from === 0) {
            push({ at: start, width: cross(prev, v, lo, i) - start, rising: true });
            from = null;
          } else if (pz === 1 && z === 2 && from === 2) {
            push({ at: start, width: cross(prev, v, hi, i) - start, rising: false });
            from = null;
          } else from = null;
        }
      }
      prev = v;
    }
  }
  return { hits, more };
}
