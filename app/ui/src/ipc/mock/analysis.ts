// Mock versions of the engine's analysis passes: voltage histogram, eye
// density folded on the bit clock, and mask envelope + pass/fail test.

/** Voltage histogram of `x[0..n)` over `bins` bins starting at v0 (width dv). */
export function histogram(x: Float32Array, n: number, v0: number, dv: number, out: Float32Array): void {
  out.fill(0);
  const bins = out.length;
  for (let i = 0; i < n; i++) {
    const v = x[i] as number;
    if (!Number.isFinite(v)) continue;
    const b = Math.floor((v - v0) / dv);
    if (b >= 0 && b < bins) out[b] = (out[b] as number) + 1;
  }
}

/**
 * Eye density: w × h counts, 2 UI wide from −1 UI, rows from v0 by dv.
 * Records fold onto the bit clock; older records decay like persistence.
 */
export class EyeAccumulator {
  w = 0;
  h = 256;
  counts = new Float32Array(0);
  private key = "";

  reset(w: number, key: string): void {
    if (w === this.w && key === this.key) return;
    this.w = w;
    this.key = key;
    this.counts = new Float32Array(w * this.h);
  }

  /**
   * Add samples `v(t)` at absolute times `t0 + i·dt`. `phase0` is an absolute
   * time of a bit boundary (the eye's centre crossing), `ui` the bit period.
   */
  add(sample: (i: number) => number, n: number, t0: number, dt: number, phase0: number, ui: number, v0: number, dv: number, decay = 0.85): void {
    const c = this.counts;
    for (let i = 0; i < c.length; i++) c[i] = (c[i] as number) * decay;
    const w = this.w;
    const h = this.h;
    for (let i = 0; i < n; i++) {
      const t = t0 + i * dt;
      // Fold into [−1, 1) UI around a bit boundary.
      let ph = ((t - phase0) / ui) % 2;
      if (ph < 0) ph += 2;
      const x = Math.floor(((ph < 1 ? ph + 1 : ph - 1) / 2) * w);
      const y = Math.floor((sample(i) - v0) / dv);
      if (x >= 0 && x < w && y >= 0 && y < h) c[y * w + x] = (c[y * w + x] as number) + 1;
    }
  }
}

/**
 * Mask envelope around a reference trace: ± tolY volts, widened by ± tolCols
 * columns. `ref` holds min[cols] then max[cols]; NaN columns stay NaN.
 */
export function maskEnvelope(ref: Float32Array, cols: number, tolV: number, tolCols: number, lo: Float32Array, hi: Float32Array): void {
  const r = Math.max(0, Math.round(tolCols));
  for (let i = 0; i < cols; i++) {
    let mn = Infinity;
    let mx = -Infinity;
    for (let k = Math.max(0, i - r); k <= Math.min(cols - 1, i + r); k++) {
      const a = ref[k] as number;
      const b = ref[cols + k] as number;
      if (Number.isFinite(a) && a < mn) mn = a;
      if (Number.isFinite(b) && b > mx) mx = b;
    }
    lo[i] = Number.isFinite(mn) ? mn - tolV : NaN;
    hi[i] = Number.isFinite(mx) ? mx + tolV : NaN;
  }
}

/** Does any column of the trace leave the envelope? */
export function maskFails(mn: Float32Array, mx: Float32Array, lo: Float32Array, hi: Float32Array, cols: number): boolean {
  for (let i = 0; i < cols; i++) {
    const a = lo[i] as number;
    const b = hi[i] as number;
    if (!Number.isFinite(a) || !Number.isFinite(b)) continue;
    const x = mn[i] as number;
    const y = mx[i] as number;
    if (!Number.isFinite(x)) continue;
    if (x < a || y > b) return true;
  }
  return false;
}
