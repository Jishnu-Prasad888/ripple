// Shared bits for the small 2-D canvas plots in sheets (jitter, trend,
// spectrogram): HiDPI sizing, theme colours and tick placement.

export interface PlotCtx {
  ctx: CanvasRenderingContext2D;
  w: number;
  h: number;
  col: (cssVar: string) => string;
}

/** Size the canvas to its CSS box at the device pixel ratio; null if hidden. */
export function prepCanvas(c: HTMLCanvasElement): PlotCtx | null {
  const dpr = window.devicePixelRatio || 1;
  const w = c.clientWidth;
  const h = c.clientHeight;
  if (!w || !h) return null;
  if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) {
    c.width = Math.round(w * dpr);
    c.height = Math.round(h * dpr);
  }
  const ctx = c.getContext("2d");
  if (!ctx) return null;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  const css = getComputedStyle(document.documentElement);
  return { ctx, w, h, col: (v) => css.getPropertyValue(v).trim() };
}

/** Round tick values covering [lo, hi], about `n` of them (1-2-5 steps). */
export function niceTicks(lo: number, hi: number, n = 5): number[] {
  if (!(hi > lo) || !Number.isFinite(lo) || !Number.isFinite(hi)) return [];
  const raw = (hi - lo) / Math.max(1, n);
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = ([1, 2, 5, 10].find((m) => m * mag >= raw) ?? 10) * mag;
  const out: number[] = [];
  for (let v = Math.ceil(lo / step) * step; v <= hi + step * 1e-9; v += step) out.push(Math.abs(v) < step * 1e-9 ? 0 : v);
  return out;
}
