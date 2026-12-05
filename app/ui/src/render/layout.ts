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
  /** Time-domain plot (10 × 8 divisions), the overview when zoom is on. Its width is Settings.display.columns. */
  yt: Rect;
  /** Magnified view (10 × 8 divisions) under the overview when the zoom window is on. */
  zoom: Rect | null;
  /** Where detail goes: cursors, markers, decoder lanes and the histogram (the zoom view if on, else yt). */
  detail: Rect;
  /** Decoder annotation lanes under the detail view, by lane index (null when off). */
  lanes: [Rect | null, Rect | null];
  /** Square XY plot when XY mode is on (8 × 8 divisions), replacing the YT plot. */
  xy: Rect | null;
  /** Spectrum pane when the FFT is on. */
  fft: Rect | null;
  /** Eye diagram pane (2 UI × 8 divisions) when the eye is on. */
  eye: Rect | null;
}

/** A horizontal time window: seconds from the trigger at the left edge, and the width. */
export interface TimeWindow {
  left: number;
  span: number;
}

export const DIV_X = 10;
export const DIV_Y = 8;
export const FFT_DIV_Y = 6;

/** Gutters around the plot, in CSS pixels: markers left/right, readouts top/bottom. */
export const GUTTER = { left: 24, right: 24, top: 22, bottom: 32 };
/** Gap above a lower pane (FFT, eye) and above the zoom view: room for a title chip. */
export const PANE_GAP = 30;
export const LANE_H = 22;
const LANE_GAP = 4;
const SIDE_GAP = 14;

/** Is the zoom window shown? (Not in XY mode.) */
export function zoomOn(s: Settings): boolean {
  return !!s.display.zoom?.enabled && !s.display.xy;
}

export function computeLayout(cssW: number, cssH: number, dpr: number, s: Settings): Layout {
  const width = Math.max(1, Math.round(cssW * dpr));
  const height = Math.max(1, Math.round(cssH * dpr));
  const gl = Math.round(GUTTER.left * dpr);
  const gr = Math.round(GUTTER.right * dpr);
  const gt = Math.round(GUTTER.top * dpr);
  const gb = Math.round(GUTTER.bottom * dpr);
  const w = Math.max(16, width - gl - gr);
  const totalH = Math.max(16, height - gt - gb);
  const gap = Math.round(PANE_GAP * dpr);

  // Decoder lanes sit under the detail view (time-domain only).
  const laneOn = [0, 1].map((i) => !s.display.xy && !!s.decoders?.[i]?.enabled);
  const laneH = Math.round(LANE_H * dpr);
  const laneGap = Math.round(LANE_GAP * dpr);
  const lanesH = laneOn.reduce((a, on) => a + (on ? laneH + laneGap : 0), 0);

  // Lower panes: spectrum and eye diagram, side by side when both are on.
  const eyeOn = !!s.analysis?.eye.enabled;
  const fftOn = s.display.fft.enabled;
  let mainH = totalH - lanesH;
  let fft: Rect | null = null;
  let eye: Rect | null = null;
  if (fftOn || eyeOn) {
    mainH = Math.round((totalH - lanesH - gap) * 0.56);
    const y = gt + mainH + lanesH + gap;
    const h = totalH - mainH - lanesH - gap;
    if (fftOn && eyeOn) {
      const side = Math.round(SIDE_GAP * dpr);
      const fw = Math.round((w - side) * 0.58);
      fft = { x: gl, y, w: fw, h };
      eye = { x: gl + fw + side, y, w: w - fw - side, h };
    } else if (fftOn) fft = { x: gl, y, w, h };
    else eye = { x: gl, y, w, h };
  }

  let yt: Rect = { x: gl, y: gt, w, h: mainH };
  let zoom: Rect | null = null;
  if (zoomOn(s)) {
    const over = Math.max(Math.round(40 * dpr), Math.round((mainH - gap) * 0.3));
    yt = { x: gl, y: gt, w, h: over };
    zoom = { x: gl, y: gt + over + gap, w, h: mainH - over - gap };
  }
  const detail = zoom ?? yt;
  const lanes: [Rect | null, Rect | null] = [null, null];
  let ly = detail.y + detail.h + laneGap;
  for (const i of [0, 1] as const) {
    if (!laneOn[i]) continue;
    lanes[i] = { x: gl, y: ly, w, h: laneH };
    ly += laneH + laneGap;
  }
  let xy: Rect | null = null;
  if (s.display.xy) {
    const side = Math.min(w, mainH);
    xy = { x: gl + Math.round((w - side) / 2), y: gt + Math.round((mainH - side) / 2), w: side, h: side };
  }
  return { dpr, width, height, yt, zoom, detail, lanes, xy, fft, eye };
}

/** The main time window (the whole screen, or the overview when zoom is on). */
export function mainWindow(s: Settings): TimeWindow {
  return { left: screenLeft(s), span: screenSpan(s) };
}

/** The zoom window: 10·secPerDiv/factor around the zoom centre. */
export function zoomWindow(s: Settings): TimeWindow {
  const z = s.display.zoom;
  const span = screenSpan(s) / Math.max(1, z.factor);
  return { left: z.center - span / 2, span };
}

/** The window of the detail view. */
export function detailWindow(s: Settings): TimeWindow {
  return zoomOn(s) ? zoomWindow(s) : mainWindow(s);
}

export function winToX(r: Rect, w: TimeWindow, t: number): number {
  return r.x + ((t - w.left) / w.span) * r.w;
}

export function xToWin(r: Rect, w: TimeWindow, x: number): number {
  return w.left + ((x - r.x) / r.w) * w.span;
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
