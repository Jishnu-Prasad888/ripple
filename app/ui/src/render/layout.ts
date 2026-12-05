// Screen geometry and the volts/time <-> pixel mapping (docs/IPC.md, "Screen conventions").

import type { Settings } from "../ipc/types";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Layout {
  dpr: number;
  /** Canvas size in device pixels. */
  width: number;
  height: number;
  /** Time-domain plot (10 × 8 divisions). Its width is Settings.display.columns. */
  yt: Rect;
  /** Square XY plot when XY mode is on (8 × 8 divisions), replacing the YT plot. */
  xy: Rect | null;
  /** Spectrum pane when the FFT is on. */
  fft: Rect | null;
}

export const DIV_X = 10;
export const DIV_Y = 8;
export const FFT_DIV_Y = 6;

/** Gutters around the plot, in CSS pixels: markers left/right, readouts top/bottom. */
export const GUTTER = { left: 24, right: 24, top: 22, bottom: 32 };
const FFT_GAP = 30;

export function computeLayout(cssW: number, cssH: number, dpr: number, s: Settings): Layout {
  const width = Math.max(1, Math.round(cssW * dpr));
  const height = Math.max(1, Math.round(cssH * dpr));
  const gl = Math.round(GUTTER.left * dpr);
  const gr = Math.round(GUTTER.right * dpr);
  const gt = Math.round(GUTTER.top * dpr);
  const gb = Math.round(GUTTER.bottom * dpr);
  const w = Math.max(16, width - gl - gr);
  const totalH = Math.max(16, height - gt - gb);
  let mainH = totalH;
  let fft: Rect | null = null;
  if (s.display.fft.enabled) {
    const gap = Math.round(FFT_GAP * dpr);
    mainH = Math.round((totalH - gap) * 0.56);
    fft = { x: gl, y: gt + mainH + gap, w, h: totalH - mainH - gap };
  }
  const yt: Rect = { x: gl, y: gt, w, h: mainH };
  let xy: Rect | null = null;
  if (s.display.xy) {
    const side = Math.min(w, mainH);
    xy = { x: gl + Math.round((w - side) / 2), y: gt + Math.round((mainH - side) / 2), w: side, h: side };
  }
  return { dpr, width, height, yt, xy, fft };
}

/** Time at the left edge of the screen, relative to the trigger. */
export function screenLeft(s: Settings): number {
  return s.timebase.delay - s.trigger.position * DIV_X * s.timebase.secPerDiv;
}

export function screenSpan(s: Settings): number {
  return DIV_X * s.timebase.secPerDiv;
}

/** Vertical scale of a frame channel (0 CH1, 1 CH2, 2 Math). */
export function channelScale(s: Settings, ch: number): { vpd: number; offset: number } {
  if (ch === 2) return { vpd: s.math.voltsPerDiv, offset: s.math.offset };
  const c = s.channels[ch === 1 ? 1 : 0];
  return { vpd: c.voltsPerDiv, offset: c.offset };
}

/** Volts on a channel -> device-pixel y inside `r`. */
export function voltsToY(r: Rect, vpd: number, offset: number, v: number): number {
  const div = (v + offset) / vpd;
  return r.y + r.h / 2 - (div / (DIV_Y / 2)) * (r.h / 2);
}

export function yToVolts(r: Rect, vpd: number, offset: number, y: number): number {
  const div = ((r.y + r.h / 2 - y) / (r.h / 2)) * (DIV_Y / 2);
  return div * vpd - offset;
}

export function timeToX(r: Rect, s: Settings, t: number): number {
  return r.x + ((t - screenLeft(s)) / screenSpan(s)) * r.w;
}

export function xToTime(r: Rect, s: Settings, x: number): number {
  return screenLeft(s) + ((x - r.x) / r.w) * screenSpan(s);
}

export function inside(r: Rect | null, x: number, y: number, pad = 0): boolean {
  return !!r && x >= r.x - pad && x <= r.x + r.w + pad && y >= r.y - pad && y <= r.y + r.h + pad;
}

/** dB axis of the spectrum pane. */
export const FFT_DB_TOP = 20;
export const FFT_DB_PER_DIV = 20;
