// 2D canvas overlay above the WebGL canvas: scale readouts, ground / trigger
// markers, cursors with readouts, spectrum axes and peak labels, the zoom
// region, decoder lanes, the histogram, mask and eye readouts. Records hit
// regions for the interaction layer.
//
// It is redrawn only when something it shows changes (settings, status, view,
// layout) or, per frame, when it shows frame-dependent values (tracking
// cursors, spectrum peaks), so text formatting stays off the steady-state path.

import { MEASURE_INFO, zoomWording } from "../ipc/defaults";
import { annotationAt, annotationCount, histogramView, type Annotation, type Frame } from "../ipc/frame";
import { FrameFlag, REF_SLOTS, type DecoderSettings, type Settings, type Status } from "../ipc/types";
import {
  annotationStyle,
  annotationTexts,
  curveText,
  decoderBits,
  decoderColorChannel,
  decoderName,
  sourceName,
  triggerModeText,
  triggerSummary,
  triggerTypeName,
  triggerUsesLevel,
  type AnnotationStyle,
} from "../state/describe";
import type { Extras } from "../state/extras";
import { laneRow, type SigrokStore } from "../state/sigrok";
import type { ViewState } from "../state/view";
import { formatScale, formatSI } from "../util/si";
import {
  channelScale,
  detailWindow,
  DIV_X,
  FFT_DB_PER_DIV,
  FFT_DB_TOP,
  FFT_DIV_Y,
  GUTTER,
  mainWindow,
  voltsToY,
  winToX,
  zoomWindow,
  type Layout,
  type Rect,
  type TimeWindow,
} from "./layout";
import type { SpectrumInfo } from "./renderer";
import { channelColor, hexToRgb, rgbCss, type Palette } from "./theme";

export type HitKind =
  | "ground"
  | "trig-level"
  | "trig-pos"
  | "cursor-t0"
  | "cursor-t1"
  | "cursor-v0"
  | "cursor-v1"
  | "readout"
  /** A readout tile's source tag: opens its control-panel section (`field`). */
  | "tile"
  | "zoom-region"
  | "zoom-l"
  | "zoom-r";

export interface Hit {
  kind: HitKind;
  x: number;
  y: number;
  w: number;
  h: number;
  /** Channel for ground markers / readouts. */
  ch: number;
  /** Editable field for readouts, e.g. "vpd:0", "tdiv", "delay", "level". */
  field: string;
}

export interface OverlayInput {
  settings: Settings;
  status: Status;
  frame: Frame | null;
  view: ViewState;
  palette: Palette;
  layout: Layout;
  spectrum: SpectrumInfo;
  sampleAt: (ch: number, t: number) => number | null;
  /** Print mode for screenshots: skip interactive affordances. */
  print?: boolean;
  /** Latest decoder lanes, histogram and eye density. */
  extras?: Extras;
  /** sigrok lane results (v3). */
  sigrok?: SigrokStore;
  /** Mask counts since the last reset. */
  mask?: { tested: number; failed: number } | null;
  /** Columns of the current frame outside the mask. */
  maskFailColumns?: number;
}

export const UI_FONT = '"Inter Variable", "Inter", system-ui, sans-serif';
export const MONO_FONT = '"JetBrains Mono Variable", "JetBrains Mono", ui-monospace, monospace';

const MATH_SYMBOL: Record<string, string> = {
  add: "+",
  sub: "−",
  mul: "×",
  div: "÷",
};

export function mathLabel(s: Settings): string {
  const m = s.math;
  if (m.op === "formula") return m.formula.length > 28 ? `${m.formula.slice(0, 27)}…` : m.formula;
  const a = `CH${m.a + 1}`;
  const b = `CH${m.b + 1}`;
  if (m.op in MATH_SYMBOL) return `${a} ${MATH_SYMBOL[m.op]} ${b}`;
  if (m.op === "integrate") return `∫ ${a}`;
  if (m.op === "differentiate") return `d${a}/dt`;
  if (m.op === "lowpass") return `LP ${a} ${formatScale(m.cutoffHz, "Hz")}`;
  return `HP ${a} ${formatScale(m.cutoffHz, "Hz")}`;
}

export class Overlay {
  readonly hits: Hit[] = [];
  private hitCount = 0;
  private ctx: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;
  private dpr = 1;
  private p!: Palette;

  constructor(readonly canvas: HTMLCanvasElement | OffscreenCanvas) {
    const ctx = canvas.getContext("2d") as CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D | null;
    if (!ctx) throw new Error("2D canvas is not available");
    this.ctx = ctx;
    for (let i = 0; i < 48; i++) this.hits.push({ kind: "readout", x: 0, y: 0, w: 0, h: 0, ch: 0, field: "" });
  }

  get hitTotal(): number {
    return this.hitCount;
  }

  private hit(kind: HitKind, x: number, y: number, w: number, h: number, ch = 0, field = ""): void {
    const hh = this.hits[this.hitCount];
    if (!hh) return;
    this.hitCount++;
    hh.kind = kind;
    hh.x = x;
    hh.y = y;
    hh.w = w;
    hh.h = h;
    hh.ch = ch;
    hh.field = field;
  }

  /** Topmost hit at device-pixel (x, y). */
  hitTest(x: number, y: number, pad = 0): Hit | null {
    for (let i = this.hitCount - 1; i >= 0; i--) {
      const h = this.hits[i] as Hit;
      if (x >= h.x - pad && x <= h.x + h.w + pad && y >= h.y - pad && y <= h.y + h.h + pad) return h;
    }
    return null;
  }

  private font(size: number, mono = false, weight = 500): string {
    return `${weight} ${Math.round(size * this.dpr)}px ${mono ? MONO_FONT : UI_FONT}`;
  }

  draw(o: OverlayInput): void {
    const { layout: l, settings: s } = o;
    const ctx = this.ctx;
    this.dpr = l.dpr;
    this.p = o.palette;
    this.hitCount = 0;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, l.width, l.height);
    ctx.textBaseline = "middle";

    if (!s.display.xy) {
      if (l.zoom) this.drawZoomRegion(o, l.zoom);
      this.drawHistogram(o);
      this.drawLanes(o);
      this.drawRefMarkers(o);
      this.drawGroundMarkers(o);
      this.drawTriggerMarkers(o);
      this.drawCursors(o);
      this.drawSearchMarks(o);
      this.drawMaskReadout(o);
    } else if (l.xy) {
      this.drawXyLabels(o, l.xy);
    }
    if (l.fft) this.drawSpectrumAxes(o, l.fft);
    if (l.eye) this.drawEyeAxes(o, l.eye);
    this.drawReadouts(o);
    this.drawNotices(o);
  }

  // ---- markers ----

  private flag(x: number, y: number, dir: 1 | -1, color: string, text: string, clampedDir: number): void {
    // A small pentagon tag pointing into the plot (dir 1 = right, -1 = left).
    const ctx = this.ctx;
    const d = this.dpr;
    const h = 15 * d;
    const w = 19 * d;
    const tip = 6 * d;
    ctx.beginPath();
    if (clampedDir !== 0) {
      // Off-screen: an arrow pointing up (-1) or down (+1).
      const cx = x + (dir === 1 ? w / 2 : -w / 2);
      const s = 6 * d;
      ctx.moveTo(cx - s, y - clampedDir * s * 0.2);
      ctx.lineTo(cx + s, y - clampedDir * s * 0.2);
      ctx.lineTo(cx, y + clampedDir * s);
      ctx.closePath();
      ctx.fillStyle = color;
      ctx.fill();
      return;
    }
    const x0 = dir === 1 ? x - w : x + w;
    const xb = dir === 1 ? x - tip : x + tip;
    ctx.moveTo(x0, y - h / 2);
    ctx.lineTo(xb, y - h / 2);
    ctx.lineTo(x, y);
    ctx.lineTo(xb, y + h / 2);
    ctx.lineTo(x0, y + h / 2);
    ctx.closePath();
    ctx.fillStyle = color;
    ctx.fill();
    ctx.fillStyle = this.p.name === "dark" ? "#06080a" : "#ffffff";
    ctx.font = this.font(11, false, 700);
    ctx.textAlign = "center";
    ctx.fillText(text, (x0 + xb) / 2, y + 0.5 * d);
  }

  private clampY(r: Rect, y: number): { y: number; dir: number } {
    const m = 4 * this.dpr;
    if (y < r.y + m) return { y: r.y + 8 * this.dpr, dir: -1 };
    if (y > r.y + r.h - m) return { y: r.y + r.h - 8 * this.dpr, dir: 1 };
    return { y, dir: 0 };
  }

  private drawGroundMarkers(o: OverlayInput): void {
    const { settings: s, layout: l } = o;
    const r = l.detail;
    const list: number[] = [];
    if (s.math.enabled) list.push(2);
    // Selected channel last so its marker is on top.
    for (const ch of [0, 1]) if (s.channels[ch as 0 | 1].enabled && ch !== o.view.selected) list.push(ch);
    if (o.view.selected < 2 && s.channels[o.view.selected as 0 | 1].enabled) list.push(o.view.selected);
    for (const ch of list) {
      const { vpd, offset } = channelScale(s, ch);
      const raw = voltsToY(r, vpd, offset, 0);
      const { y, dir } = this.clampY(r, raw);
      const color = channelColor(this.p, ch);
      const x = r.x - 1 * this.dpr;
      this.flag(x, y, 1, color, ch === 2 ? "M" : String(ch + 1), dir);
      this.hit("ground", r.x - 22 * this.dpr, y - 9 * this.dpr, 24 * this.dpr, 18 * this.dpr, ch, `offset:${ch}`);
    }
  }

  private drawRefMarkers(o: OverlayInput): void {
    const { layout: l, view } = o;
    const r = l.detail;
    const ctx = this.ctx;
    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const ref = view.refs[slot];
      if (!ref) continue;
      const y = this.clampY(r, voltsToY(r, ref.voltsPerDiv, ref.offset, 0)).y;
      ctx.fillStyle = this.p.channels[3];
      ctx.font = this.font(10, false, 600);
      ctx.textAlign = "right";
      ctx.fillText(`R${slot + 1}`, r.x - 26 * this.dpr, y);
    }
  }

  private drawTriggerMarkers(o: OverlayInput): void {
    const { settings: s, layout: l, view } = o;
    const dr = l.detail;
    const ctx = this.ctx;
    const d = this.dpr;
    const src = s.trigger.source;
    const color = channelColor(this.p, src);
    const { vpd, offset } = channelScale(s, src);
    const raw = voltsToY(dr, vpd, offset, s.trigger.level);
    const ttype = s.trigger.type ?? "edge";
    const x = dr.x + dr.w + 1 * d;
    if (triggerUsesLevel(s)) {
      const { y, dir } = this.clampY(dr, raw);
      this.flag(x, y, -1, color, "T", dir);
      this.hit("trig-level", x - 2 * d, y - 9 * d, 24 * d, 18 * d, src, "level");
    } else if (ttype === "runt" || ttype === "slope") {
      // Two thresholds of their own: H and L flags (wheel / double-click to edit).
      const th = ttype === "runt" ? s.trigger.runt : s.trigger.slope;
      for (const [v, label, f] of [
        [th.high, "H", `${ttype}-high`],
        [th.low, "L", `${ttype}-low`],
      ] as const) {
        const { y, dir } = this.clampY(dr, voltsToY(dr, vpd, offset, v));
        this.flag(x, y, -1, color, label, dir);
        this.hit("readout", x - 2 * d, y - 9 * d, 24 * d, 18 * d, src, f);
      }
    }
    const r = l.yt;

    if (view.dragging === "trigger-level" && !o.print) {
      ctx.save();
      ctx.strokeStyle = color;
      ctx.globalAlpha = 0.8;
      ctx.setLineDash([4 * d, 4 * d]);
      ctx.lineWidth = d;
      ctx.beginPath();
      ctx.moveTo(dr.x, Math.round(raw) + 0.5);
      ctx.lineTo(dr.x + dr.w, Math.round(raw) + 0.5);
      ctx.stroke();
      ctx.restore();
      this.label(dr.x + dr.w - 8 * d, raw - 11 * d, formatSI(s.trigger.level, "V", { sig: 3 }), color, "right");
    }

    // Trigger point (time zero) along the top edge.
    if (o.frame && o.frame.flags & FrameFlag.ROLL) return;
    const tx = winToX(r, mainWindow(s), 0);
    const ty = r.y - 2 * d;
    ctx.fillStyle = color;
    const sz = 6 * d;
    if (tx < r.x || tx > r.x + r.w) {
      const left = tx < r.x;
      const ax = left ? r.x + 4 * d : r.x + r.w - 4 * d;
      ctx.beginPath();
      ctx.moveTo(ax + (left ? -sz * 0.4 : sz * 0.4), ty - sz);
      ctx.lineTo(ax + (left ? sz : -sz) * 0.9, ty - sz * 0.5);
      ctx.lineTo(ax + (left ? -sz * 0.4 : sz * 0.4), ty);
      ctx.closePath();
      ctx.fill();
      ctx.font = this.font(10, true, 500);
      ctx.textAlign = left ? "left" : "right";
      ctx.fillText(`T ${formatSI(-s.timebase.delay, "s", { sig: 3, trim: true })}`, ax + (left ? 12 : -12) * d, ty - sz * 0.5);
      this.hit("trig-pos", ax - 10 * d, r.y - 20 * d, 20 * d, 20 * d, src, "delay");
    } else {
      ctx.beginPath();
      ctx.moveTo(tx - sz, ty - sz * 1.4);
      ctx.lineTo(tx + sz, ty - sz * 1.4);
      ctx.lineTo(tx, ty);
      ctx.closePath();
      ctx.fill();
      ctx.font = this.font(9, false, 700);
      ctx.textAlign = "center";
      ctx.fillStyle = this.p.name === "dark" ? "#06080a" : "#ffffff";
      ctx.fillText("T", tx, ty - sz * 0.95);
      this.hit("trig-pos", tx - 10 * d, r.y - 20 * d, 20 * d, 20 * d, src, "position");
    }
  }

  private label(x: number, y: number, text: string, color: string, align: CanvasTextAlign = "left"): void {
    const ctx = this.ctx;
    const d = this.dpr;
    ctx.font = this.font(11, true, 500);
    const w = ctx.measureText(text).width + 10 * d;
    const bx = align === "right" ? x - w : align === "center" ? x - w / 2 : x;
    ctx.fillStyle = rgbCss(this.p.screen, 0.88);
    ctx.fillRect(bx, y - 9 * d, w, 18 * d);
    ctx.fillStyle = color;
    ctx.textAlign = "left";
    ctx.fillText(text, bx + 5 * d, y + 0.5 * d);
  }

  // ---- cursors ----

  /** Search hits: a small tick on the top edge for each, the current one larger. */
  private drawSearchMarks(o: OverlayInput): void {
    if (!o.view.searchMarks.length || o.print) return;
    this.searchMarksIn(o, o.layout.detail, detailWindow(o.settings));
    // With the zoom window on, the overview shows where every hit is.
    if (o.layout.zoom && o.layout.yt !== o.layout.detail) this.searchMarksIn(o, o.layout.yt, mainWindow(o.settings));
  }

  private searchMarksIn(o: OverlayInput, r: Rect, win: TimeWindow): void {
    const marks = o.view.searchMarks;
    const ctx = this.ctx;
    const d = this.dpr;
    ctx.save();
    const tri = (x: number, size: number) => {
      ctx.beginPath();
      ctx.moveTo(x - size, r.y);
      ctx.lineTo(x + size, r.y);
      ctx.lineTo(x, r.y + size * 1.4);
      ctx.closePath();
      ctx.fill();
    };
    ctx.fillStyle = this.p.textDim;
    ctx.globalAlpha = 0.85;
    let lastX = -Infinity;
    for (let i = 0; i < marks.length; i++) {
      if (i === o.view.searchCurrent) continue;
      const x = winToX(r, win, marks[i] as number);
      if (x < r.x || x > r.x + r.w || x - lastX < 2 * d) continue;
      lastX = x;
      tri(x, 3.5 * d);
    }
    const cur = marks[o.view.searchCurrent];
    if (cur !== undefined) {
      const x = winToX(r, win, cur);
      if (x >= r.x && x <= r.x + r.w) {
        ctx.globalAlpha = 1;
        ctx.fillStyle = this.p.info;
        tri(x, 5.5 * d);
        ctx.strokeStyle = this.p.info;
        ctx.globalAlpha = 0.35;
        ctx.lineWidth = d;
        ctx.beginPath();
        ctx.moveTo(Math.round(x) + 0.5, r.y);
        ctx.lineTo(Math.round(x) + 0.5, r.y + r.h);
        ctx.stroke();
      }
    }
    ctx.restore();
  }

  private drawCursors(o: OverlayInput): void {
    const { settings: s, layout: l, view } = o;
    const c = view.cursors;
    if (c.mode === "off") return;
    const r = l.detail;
    const win = detailWindow(s);
    const ctx = this.ctx;
    const d = this.dpr;
    const color = this.p.cursor;
    const chColor = channelColor(this.p, c.channel);
    ctx.save();
    ctx.lineWidth = d;
    ctx.setLineDash([5 * d, 4 * d]);
    const lines: string[] = [];
    const { vpd, offset } = channelScale(s, c.channel);

    if (c.mode === "time" || c.mode === "track") {
      for (let i = 0; i < 2; i++) {
        const x = Math.round(winToX(r, win, c.t[i] as number)) + 0.5;
        ctx.strokeStyle = color;
        ctx.globalAlpha = 0.7;
        ctx.beginPath();
        ctx.moveTo(x, r.y);
        ctx.lineTo(x, r.y + r.h);
        ctx.stroke();
        ctx.globalAlpha = 1;
        this.tag(x, r.y + 10 * d, i === 0 ? "a" : "b", color);
        this.hit(i === 0 ? "cursor-t0" : "cursor-t1", x - 6 * d, r.y, 12 * d, r.h, c.channel);
      }
      const dt = (c.t[1] as number) - (c.t[0] as number);
      lines.push(`Δt   ${formatSI(dt, "s")}`);
      lines.push(`1/Δt ${dt !== 0 ? formatSI(1 / Math.abs(dt), "Hz") : "—"}`);
    }
    if (c.mode === "track") {
      const v0 = o.sampleAt(c.channel, c.t[0]);
      const v1 = o.sampleAt(c.channel, c.t[1]);
      ctx.setLineDash([]);
      for (const [t, v] of [
        [c.t[0], v0],
        [c.t[1], v1],
      ] as const) {
        if (v === null) continue;
        const x = winToX(r, win, t);
        const y = voltsToY(r, vpd, offset, v);
        ctx.strokeStyle = chColor;
        ctx.lineWidth = 1.5 * d;
        ctx.beginPath();
        ctx.arc(x, y, 4.5 * d, 0, Math.PI * 2);
        ctx.stroke();
        ctx.globalAlpha = 0.5;
        ctx.beginPath();
        ctx.moveTo(x - 14 * d, Math.round(y) + 0.5);
        ctx.lineTo(x + 14 * d, Math.round(y) + 0.5);
        ctx.stroke();
        ctx.globalAlpha = 1;
      }
      lines.push(`Va   ${formatSI(v0, "V")}`);
      lines.push(`Vb   ${formatSI(v1, "V")}`);
      lines.push(`ΔV   ${v0 !== null && v1 !== null ? formatSI(v1 - v0, "V") : "—"}`);
    }
    if (c.mode === "volt") {
      for (let i = 0; i < 2; i++) {
        const y = Math.round(voltsToY(r, vpd, offset, c.v[i] as number)) + 0.5;
        ctx.strokeStyle = chColor;
        ctx.globalAlpha = 0.75;
        ctx.beginPath();
        ctx.moveTo(r.x, y);
        ctx.lineTo(r.x + r.w, y);
        ctx.stroke();
        ctx.globalAlpha = 1;
        this.tag(r.x + 12 * d, y, i === 0 ? "a" : "b", chColor);
        this.hit(i === 0 ? "cursor-v0" : "cursor-v1", r.x, y - 6 * d, r.w, 12 * d, c.channel);
      }
      lines.push(`Va   ${formatSI(c.v[0], "V")}`);
      lines.push(`Vb   ${formatSI(c.v[1], "V")}`);
      lines.push(`ΔV   ${formatSI((c.v[1] as number) - (c.v[0] as number), "V")}`);
    }
    ctx.restore();

    // Readout box, top-right inside the plot.
    ctx.font = this.font(11.5, true, 500);
    let w = 0;
    for (const t of lines) w = Math.max(w, ctx.measureText(t).width);
    const pad = 8 * d;
    const lh = 16 * d;
    const titleH = 16 * d;
    const bw = w + pad * 2;
    const bh = lines.length * lh + pad * 2 + titleH;
    const bx = r.x + r.w - bw - 10 * d;
    const by = r.y + 10 * d;
    ctx.fillStyle = rgbCss(this.p.screen, 0.9);
    ctx.fillRect(bx, by, bw, bh);
    ctx.strokeStyle = this.p.lineStrong;
    ctx.lineWidth = d;
    ctx.strokeRect(bx + 0.5, by + 0.5, bw - 1, bh - 1);
    ctx.fillStyle = c.mode === "time" ? this.p.textDim : chColor;
    ctx.font = this.font(11, false, 600);
    ctx.textAlign = "left";
    const title = c.mode === "time" ? "Time cursors" : c.mode === "volt" ? `Voltage cursors · ${chName(c.channel)}` : `Tracking · ${chName(c.channel)}`;
    ctx.fillText(title, bx + pad, by + pad + titleH / 2 - 2 * d);
    ctx.font = this.font(11.5, true, 500);
    ctx.fillStyle = this.p.text;
    lines.forEach((t, i) => ctx.fillText(t, bx + pad, by + pad + titleH + lh * i + lh / 2));
  }

  private tag(x: number, y: number, text: string, color: string): void {
    const ctx = this.ctx;
    const d = this.dpr;
    const w = 13 * d;
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.roundRect(x - w / 2, y - w / 2, w, w, 3 * d);
    ctx.fill();
    ctx.fillStyle = this.p.name === "dark" ? "#06080a" : "#ffffff";
    ctx.font = this.font(10, true, 600);
    ctx.textAlign = "center";
    ctx.fillText(text, x, y + 0.5 * d);
  }

  // ---- readouts ----

  /**
   * A readout tile: a solid colour tag naming the source, the value, then
   * optional outlined tags. Returns its width. `section` makes the tag a link
   * to that control-panel section.
   */
  private chip(
    x: number,
    y: number,
    color: string | null,
    label: string,
    value: string,
    tags: [string, string][],
    align: "left" | "right",
    selected: boolean,
    field: string,
    ch: number,
    section = "",
  ): number {
    const ctx = this.ctx;
    const d = this.dpr;
    const p = this.p;
    const padX = 8 * d;
    const gap = 7 * d;
    const h = 24 * d;
    const r = 4 * d;
    ctx.font = this.font(11.5, false, 650);
    const lw = ctx.measureText(label).width;
    ctx.font = this.font(12, true, 500);
    const vw = ctx.measureText(value).width;
    ctx.font = this.font(10.5, false, 600);
    const tw = tags.map(([t]) => ctx.measureText(t).width + 9 * d);
    const tagW = color ? lw + 12 * d : lw + padX;
    const w = tagW + gap + vw + tw.reduce((a, b) => a + b + 5 * d, 0) + padX;
    const x0 = align === "left" ? x : x - w;
    const y0 = y - h / 2;
    // Tile body.
    ctx.fillStyle = selected ? p.raised : rgbCss(p.screen, 0.86);
    ctx.beginPath();
    ctx.roundRect(x0, y0, w, h, r);
    ctx.fill();
    ctx.strokeStyle = selected && color ? color : selected ? p.lineStrong : p.line;
    ctx.lineWidth = d;
    ctx.beginPath();
    ctx.roundRect(x0 + 0.5 * d, y0 + 0.5 * d, w - d, h - d, r);
    ctx.stroke();
    // Source tag.
    ctx.textAlign = "left";
    ctx.font = this.font(11.5, false, 650);
    if (color) {
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.roundRect(x0 + 2 * d, y0 + 2 * d, tagW - 2 * d, h - 4 * d, 3 * d);
      ctx.fill();
      ctx.fillStyle = p.name === "light" ? "#ffffff" : "#0b0c0e";
      ctx.fillText(label, x0 + 2 * d + 5 * d, y + 0.5 * d);
    } else {
      ctx.fillStyle = p.textDim;
      ctx.fillText(label, x0 + padX, y + 0.5 * d);
    }
    if (section) this.hit("tile", x0, y0, tagW + 2 * d, h, ch, section);
    let cx = x0 + tagW + gap;
    ctx.fillStyle = p.text;
    ctx.font = this.font(12, true, 500);
    ctx.fillText(value, cx, y + 0.5 * d);
    const valueX = cx;
    cx += vw;
    ctx.font = this.font(10.5, false, 600);
    tags.forEach(([t, c], i) => {
      cx += 5 * d;
      const ww = tw[i] as number;
      ctx.strokeStyle = c;
      ctx.lineWidth = d;
      ctx.globalAlpha = 0.75;
      ctx.beginPath();
      ctx.roundRect(cx + 0.5 * d, y - 7.5 * d, ww - d, 15 * d, 3 * d);
      ctx.stroke();
      ctx.globalAlpha = 1;
      ctx.fillStyle = c;
      ctx.fillText(t, cx + 4.5 * d, y + 0.5 * d);
      cx += ww;
    });
    if (field) this.hit("readout", valueX - 2 * d, y0, vw + 4 * d, h, ch, field);
    return w;
  }

  /**
   * A two-line settings tile for the signal bar under the plot: a colour
   * block naming the source, the main setting on top, details below.
   * `field` / `field2` make the lines wheel- and double-click-editable;
   * the colour block opens control-panel section `section`.
   */
  private tile(
    x: number,
    y: number,
    color: string | null,
    label: string,
    main: string,
    details: [string, string][],
    align: "left" | "right",
    selected: boolean,
    field: string,
    field2: string,
    ch: number,
    section: string,
  ): number {
    const ctx = this.ctx;
    const d = this.dpr;
    const p = this.p;
    const h = 40 * d;
    const r = 5 * d;
    const padX = 10 * d;
    ctx.font = this.font(12, false, 650);
    const lw = ctx.measureText(label).width;
    const tagW = Math.max(lw + 16 * d, 34 * d);
    ctx.font = this.font(13.5, true, 500);
    const mw = ctx.measureText(main).width;
    ctx.font = this.font(11, false, 500);
    const sep = "  ·  ";
    const sw = ctx.measureText(sep).width;
    const dws = details.map(([t]) => ctx.measureText(t).width);
    const dw = dws.reduce((a, b) => a + b, 0) + Math.max(0, details.length - 1) * sw;
    const w = tagW + padX + Math.max(mw, dw) + padX;
    const x0 = align === "left" ? x : x - w;
    const y0 = y - h / 2;
    ctx.fillStyle = selected ? p.raised : rgbCss(p.screen, 0.9);
    ctx.beginPath();
    ctx.roundRect(x0, y0, w, h, r);
    ctx.fill();
    ctx.strokeStyle = selected && color ? color : selected ? p.lineStrong : p.line;
    ctx.lineWidth = d;
    ctx.beginPath();
    ctx.roundRect(x0 + 0.5 * d, y0 + 0.5 * d, w - d, h - d, r);
    ctx.stroke();
    // Colour block.
    ctx.fillStyle = color ?? p.raised;
    ctx.beginPath();
    ctx.roundRect(x0 + 2 * d, y0 + 2 * d, tagW - 2 * d, h - 4 * d, 3.5 * d);
    ctx.fill();
    ctx.textAlign = "center";
    ctx.font = this.font(12, false, 650);
    ctx.fillStyle = color ? (p.name === "light" ? "#ffffff" : "#0b0c0e") : p.textDim;
    ctx.fillText(label, x0 + 1 * d + tagW / 2, y + 0.5 * d);
    this.hit("tile", x0, y0, tagW + 2 * d, h, ch, section);
    // Lines.
    const tx = x0 + tagW + padX;
    const y1 = y0 + 14 * d;
    const y2 = y0 + 29 * d;
    ctx.textAlign = "left";
    ctx.font = this.font(13.5, true, 500);
    ctx.fillStyle = p.text;
    ctx.fillText(main, tx, y1);
    ctx.font = this.font(11, false, 500);
    let cx = tx;
    details.forEach(([t, c], i) => {
      if (i > 0) {
        ctx.fillStyle = p.textFaint;
        ctx.fillText(sep, cx, y2);
        cx += sw;
      }
      ctx.fillStyle = c;
      ctx.fillText(t, cx, y2);
      cx += dws[i] as number;
    });
    if (field) this.hit("readout", tx - 2 * d, y0, mw + 4 * d, h / 2 + 2 * d, ch, field);
    if (field2) this.hit("readout", tx - 2 * d, y0 + h / 2, dw + 4 * d, h / 2, ch, field2);
    return w;
  }

  private drawReadouts(o: OverlayInput): void {
    const { settings: s, status: st, layout: l, view } = o;
    const d = this.dpr;
    const y = l.height - (GUTTER.bottom / 2) * d;
    let x = l.yt.x - 6 * d;
    const p = this.p;
    const gap = 8 * d;
    for (const ch of [0, 1] as const) {
      const c = s.channels[ch];
      if (!c.enabled) continue;
      const det: [string, string][] = [[formatSI(c.offset, "V", { sig: 3 }), p.textDim], [c.coupling === "ac" ? "AC" : "DC", p.textDim], [`×${c.probe}`, p.textDim]];
      if (c.invert) det.push(["inverted", p.textDim]);
      if (st.digitalZoom[ch]) det.push([`zoom ${zoomWording(ch, st.hardwareGain[ch], c.voltsPerDiv, c.probe).factor}`, p.warn]);
      if (st.clipping[ch]) det.push(["clipping", p.error]);
      x += this.tile(x, y, p.channels[ch], `CH${ch + 1}`, `${formatScale(c.voltsPerDiv, "V")}/div`, det, "left", view.selected === ch, `vpd:${ch}`, `offset:${ch}`, ch, "channels") + gap;
    }
    if (s.math.enabled) {
      x += this.tile(x, y, p.channels[2], "M", `${formatScale(s.math.voltsPerDiv, "V")}/div`, [[mathLabel(s), p.textDim]], "left", view.selected === 2, "vpd:2", "", 2, "math") + gap;
    }
    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const ref = view.refs[slot];
      if (!ref) continue;
      x += this.tile(x, y, p.channels[3], `R${slot + 1}`, `${formatScale(ref.voltsPerDiv, "V")}/div`, [[ref.label || "reference", p.textDim]], "left", false, "", "", 3 + slot, "refs") + gap;
    }

    // Right side: trigger, then timebase at the far right.
    let rx = l.yt.x + l.yt.w + 6 * d;
    const t = s.trigger;
    const mode = triggerModeText(s);
    const trigColor = t.type === "decode" ? null : p.channels[t.source];
    const edgeType = (t.type ?? "edge") === "edge";
    const trigMain = edgeType ? formatSI(t.level, "V", { sig: 3 }) : triggerSummary(s);
    const trigDet: [string, string][] = edgeType ? [[sourceName(t.source), p.textDim], [t.edge === "rising" ? "Rising" : "Falling", p.textDim], [mode, p.textDim]] : [[triggerTypeName(t.type), p.textDim], [mode, p.textDim]];
    const roll = o.frame ? (o.frame.flags & FrameFlag.ROLL) !== 0 : false;
    const timeDet: [string, string][] = [[`delay ${formatSI(s.timebase.delay, "s", { sig: 4 })}`, p.textDim]];
    if (roll) timeDet.push(["roll", p.info]);
    if (s.acquisition.mode === "ets") timeDet.push([`ETS ×${s.acquisition.etsFactor}`, p.info]);
    rx -= this.tile(rx, y, null, "Time", `${formatScale(s.timebase.secPerDiv, "s")}/div`, timeDet, "right", false, "tdiv", "delay", 0, "timebase") + gap;
    this.tile(rx, y, trigColor, "Trig", trigMain, trigDet, "right", false, edgeType || triggerUsesLevel(s) ? "level" : "", "", t.source, "trigger");
  }

  // ---- XY / FFT ----

  private drawXyLabels(o: OverlayInput, r: Rect): void {
    const s = o.settings;
    const ctx = this.ctx;
    const d = this.dpr;
    ctx.font = this.font(11.5, false, 600);
    ctx.textAlign = "left";
    const curve = s.analysis.curve;
    if (curve.enabled) {
      // Component tester: X is the part's voltage, Y its current
      // ((CH2 − CH1) / R, scaled by CH2's V/div).
      ctx.fillStyle = this.p.channels[0];
      ctx.fillText(`X  V part  ${formatScale(s.channels[0].voltsPerDiv, "V")}/div`, r.x + 10 * d, r.y + 14 * d);
      ctx.fillStyle = this.p.channels[1];
      ctx.fillText(`Y  I  ${formatScale(s.channels[1].voltsPerDiv / curve.ohms, "A")}/div`, r.x + 10 * d, r.y + 32 * d);
      ctx.font = this.font(13, false, 650);
      ctx.fillStyle = this.p.text;
      ctx.fillText(curveText(o.status.curve), r.x + 10 * d, r.y + r.h - 12 * d);
      return;
    }
    ctx.fillStyle = this.p.channels[0];
    ctx.fillText(`X  CH1  ${formatScale(s.channels[0].voltsPerDiv, "V")}/div`, r.x + 10 * d, r.y + 14 * d);
    ctx.fillStyle = this.p.channels[1];
    ctx.fillText(`Y  CH2  ${formatScale(s.channels[1].voltsPerDiv, "V")}/div`, r.x + 10 * d, r.y + 32 * d);
  }

  private drawSpectrumAxes(o: OverlayInput, r: Rect): void {
    const s = o.settings;
    const sp = o.spectrum;
    const ctx = this.ctx;
    const d = this.dpr;
    const f = s.display.fft;
    const color = channelColor(this.p, f.source);
    // Title strip in the gap above the pane.
    const ty = r.y - 15 * d;
    let x = r.x - 6 * d;
    const src = f.source === 2 ? "Math" : `CH${f.source + 1}`;
    const span = sp.valid ? sp.fMax : 0;
    const tags: [string, string][] = [[f.window === "rect" ? "Rect" : f.window[0]!.toUpperCase() + f.window.slice(1), this.p.textDim]];
    if (f.averages > 1) tags.push([`avg ${f.averages}`, this.p.textDim]);
    x += this.chip(x, ty, color, `FFT ${src}`, f.scale === "db" ? `${FFT_DB_PER_DIV} dB/div` : `${formatScale(sp.linTop / FFT_DIV_Y, "V")}/div`, tags, "left", false, "", f.source) + 6 * d;
    this.chip(x, ty, null, "Span", sp.valid ? formatScale(span, "Hz") : "—", [[`${formatScale(span / DIV_X, "Hz")}/div`, this.p.textFaint]], "left", false, "", 0);

    // Axis labels on small screen-coloured plates so the spectrum never hides them.
    const plate = (text: string, x: number, y: number, align: "left" | "center") => {
      ctx.font = this.font(10, true, 400);
      const w = ctx.measureText(text).width + 6 * d;
      const bx = align === "center" ? x - w / 2 : x;
      ctx.fillStyle = rgbCss(this.p.screen, 0.8);
      ctx.fillRect(bx, y - 6.5 * d, w, 13 * d);
      ctx.fillStyle = this.p.textDim;
      ctx.textAlign = "left";
      ctx.fillText(text, bx + 3 * d, y + 0.5 * d);
    };
    for (let j = 0; j < FFT_DIV_Y; j++) {
      const y = r.y + (r.h * j) / FFT_DIV_Y;
      const db = FFT_DB_TOP - j * FFT_DB_PER_DIV;
      const val = f.scale === "db" ? `${db < 0 ? "−" : ""}${Math.abs(db)}${j === 0 ? " dBV" : ""}` : formatScale(sp.linTop * (1 - j / FFT_DIV_Y), "V");
      plate(val, r.x + 3 * d, y + 9 * d, "left");
    }
    if (sp.valid) {
      for (let i = 2; i < DIV_X; i += 2) {
        plate(formatScale((sp.fMax * i) / DIV_X, "Hz"), r.x + (r.w * i) / DIV_X, r.y + r.h - 9 * d, "center");
      }
    }
    // Peak markers.
    if (!sp.valid) return;
    const range = FFT_DIV_Y * FFT_DB_PER_DIV;
    for (let k = 0; k < sp.peakCount; k++) {
      const fr = sp.peakFreq[k] as number;
      const v = sp.peakVal[k] as number;
      const px = r.x + (fr / sp.fMax) * r.w;
      const norm = sp.db ? (v - (FFT_DB_TOP - range)) / range : v / sp.linTop;
      const py = r.y + r.h * (1 - Math.min(1, Math.max(0, norm)));
      const sz = 4.5 * d;
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.moveTo(px - sz, py - sz * 2.4);
      ctx.lineTo(px + sz, py - sz * 2.4);
      ctx.lineTo(px, py - sz * 0.6);
      ctx.closePath();
      ctx.fill();
      if (k < 3) {
        const txt = `${formatSI(fr, "Hz", { sig: 4 })}  ${sp.db ? `${v.toFixed(1).replace("-", "−")} dBV` : formatSI(v, "V", { sig: 3 })}`;
        ctx.font = this.font(10.5, true, 500);
        const w = ctx.measureText(txt).width;
        const lx = Math.min(r.x + r.w - w - 6 * d, Math.max(r.x + 4 * d, px - w / 2));
        const ly = Math.max(r.y + 9 * d, py - sz * 2.4 - 9 * d);
        ctx.fillStyle = rgbCss(this.p.screen, 0.8);
        ctx.fillRect(lx - 3 * d, ly - 7 * d, w + 6 * d, 14 * d);
        ctx.fillStyle = this.p.text;
        ctx.textAlign = "left";
        ctx.fillText(txt, lx, ly + 0.5 * d);
      }
    }
  }

  // ---- zoom window ----

  /** Dim the overview outside the zoom region, frame it with grab handles, and title the zoom view. */
  private drawZoomRegion(o: OverlayInput, zr: Rect): void {
    const s = o.settings;
    const r = o.layout.yt;
    const ctx = this.ctx;
    const d = this.dpr;
    const zw = zoomWindow(s);
    const mw = mainWindow(s);
    const x0 = winToX(r, mw, zw.left);
    const x1 = winToX(r, mw, zw.left + zw.span);
    const cx0 = Math.max(r.x, Math.min(r.x + r.w, x0));
    const cx1 = Math.max(r.x, Math.min(r.x + r.w, x1));
    ctx.fillStyle = rgbCss(this.p.screen, this.p.additive ? 0.62 : 0.55);
    ctx.fillRect(r.x, r.y, cx0 - r.x, r.h);
    ctx.fillRect(cx1, r.y, r.x + r.w - cx1, r.h);
    ctx.strokeStyle = this.p.textDim;
    ctx.lineWidth = d;
    if (cx1 - cx0 >= 1) {
      ctx.strokeRect(Math.round(cx0) + 0.5, r.y + 0.5, Math.max(1, Math.round(cx1 - cx0) - 1), r.h - 1);
    }
    if (!o.print) {
      ctx.fillStyle = this.p.textDim;
      const gh = Math.min(18 * d, r.h * 0.5);
      for (const x of [x0, x1]) {
        if (x < r.x - 1 || x > r.x + r.w + 1) continue;
        ctx.beginPath();
        ctx.roundRect(x - 2 * d, r.y + r.h / 2 - gh / 2, 4 * d, gh, 2 * d);
        ctx.fill();
      }
      const minW = 10 * d;
      const w = Math.max(minW, cx1 - cx0);
      this.hit("zoom-region", (cx0 + cx1) / 2 - w / 2, r.y, w, r.h, 0, "zoom-center");
      this.hit("zoom-l", x0 - 5 * d, r.y, 10 * d, r.h, 0, "zoom-factor");
      this.hit("zoom-r", x1 - 5 * d, r.y, 10 * d, r.h, 0, "zoom-factor");
    }
    // Title strip in the gap above the zoom view.
    const ty = zr.y - 15 * d;
    let x = zr.x - 6 * d;
    const f = s.display.zoom.factor;
    x +=
      this.chip(x, ty, null, "Zoom", `×${parseFloat(f.toPrecision(f >= 100 ? 4 : 3))}`, [[`${formatScale(zw.span / DIV_X, "s")}/div`, this.p.textFaint]], "left", false, "zoom-factor", 0) +
      6 * d;
    this.chip(x, ty, null, "Centre", formatSI(s.display.zoom.center, "s", { sig: 4 }), [], "left", false, "zoom-center", 0);
  }

  // ---- histogram ----

  /** Voltage histogram along the right edge of the detail view, with its mean and σ. */
  private drawHistogram(o: OverlayInput): void {
    const ref = o.extras?.histogram;
    if (!ref) return;
    const h = histogramView(ref.frame, ref.sec);
    if (!h) return;
    const s = o.settings;
    const src = ref.sec.channel;
    const r = o.layout.detail;
    const { vpd, offset } = channelScale(s, src);
    const dd = ref.frame.data;
    let max = 0;
    let sum = 0;
    let s1 = 0;
    let s2 = 0;
    for (let i = 0; i < h.bins; i++) {
      const c = dd[h.offset + i] as number;
      if (c > max) max = c;
      const v = h.v0 + (i + 0.5) * h.dv;
      sum += c;
      s1 += c * v;
      s2 += c * v * v;
    }
    if (!(max > 0)) return;
    const ctx = this.ctx;
    const d = this.dpr;
    const maxW = r.w * 0.16;
    const right = r.x + r.w;
    const color = channelColor(this.p, src);
    ctx.save();
    ctx.beginPath();
    ctx.rect(r.x, r.y, r.w, r.h);
    ctx.clip();
    ctx.beginPath();
    ctx.moveTo(right, voltsToY(r, vpd, offset, h.v0));
    for (let i = 0; i < h.bins; i++) {
      const c = dd[h.offset + i] as number;
      const x = right - (c / max) * maxW;
      ctx.lineTo(x, voltsToY(r, vpd, offset, h.v0 + i * h.dv));
      ctx.lineTo(x, voltsToY(r, vpd, offset, h.v0 + (i + 1) * h.dv));
    }
    ctx.lineTo(right, voltsToY(r, vpd, offset, h.v0 + h.bins * h.dv));
    ctx.closePath();
    ctx.fillStyle = rgbCss(hexToRgb(color), this.p.additive ? 0.24 : 0.2);
    ctx.fill();
    ctx.strokeStyle = rgbCss(hexToRgb(color), 0.75);
    ctx.lineWidth = d;
    ctx.stroke();
    ctx.restore();
    const mean = s1 / sum;
    const std = Math.sqrt(Math.max(0, s2 / sum - mean * mean));
    this.label(right - 8 * d, r.y + r.h - 14 * d, `${sourceName(src)} histogram  μ ${formatSI(mean, "V", { sig: 3 })}  σ ${formatSI(std, "V", { sig: 3 })}`, color, "right");
  }

  // ---- decoder lanes ----

  private readonly ann: Annotation = { t0: 0, t1: 0, code: 0, value: 0 };

  /** Annotation lanes: one box per item, text in the lane's format when it fits. */
  private drawLanes(o: OverlayInput): void {
    const { settings: s, layout: l } = o;
    const ctx = this.ctx;
    const d = this.dpr;
    const p = this.p;
    const win = detailWindow(s);
    const a = this.ann;
    for (const lane of [0, 1] as const) {
      const r = l.lanes[lane];
      const dec = s.decoders?.[lane];
      if (!r || !dec) continue;
      const color = channelColor(p, decoderColorChannel(dec));
      const rgb = hexToRgb(color);
      const err = hexToRgb(p.error);
      ctx.fillStyle = rgbCss(p.grid, p.additive ? 0.035 : 0.05);
      ctx.fillRect(r.x, r.y, r.w, r.h);
      ctx.save();
      ctx.beginPath();
      ctx.rect(r.x, r.y, r.w, r.h);
      ctx.clip();
      ctx.font = this.font(10.5, true, 500);
      ctx.textAlign = "center";
      const cw = ctx.measureText("0").width;
      const ref = o.extras?.lanes[lane];
      const n = ref ? annotationCount(ref.sec) : 0;
      const bits = decoderBits(dec);
      const y0 = r.y + 3 * d;
      const hh = r.h - 6 * d;
      const ym = y0 + hh / 2;
      ctx.lineWidth = d;
      /** One annotation box from t0 to t1 with the first text that fits. */
      const box = (t0: number, t1: number, style: AnnotationStyle, texts: () => string[]) => {
        const x0 = winToX(r, win, t0);
        const x1 = winToX(r, win, t1);
        if (x1 < r.x || x0 > r.x + r.w) return;
        const bw = x1 - x0;
        if (bw < 3 * d) {
          ctx.fillStyle = style === "error" ? p.error : rgbCss(rgb, 0.7);
          ctx.fillRect(x0, y0, Math.max(d, bw), hh);
          return;
        }
        const inset = Math.min(4 * d, bw / 4);
        ctx.beginPath();
        ctx.moveTo(x0, ym);
        ctx.lineTo(x0 + inset, y0 + 0.5);
        ctx.lineTo(x1 - inset, y0 + 0.5);
        ctx.lineTo(x1, ym);
        ctx.lineTo(x1 - inset, y0 + hh - 0.5);
        ctx.lineTo(x0 + inset, y0 + hh - 0.5);
        ctx.closePath();
        let text = p.text;
        if (style === "error") {
          ctx.fillStyle = rgbCss(err, p.additive ? 0.24 : 0.16);
          ctx.strokeStyle = p.error;
          text = p.error;
        } else if (style === "addr") {
          ctx.fillStyle = rgbCss(rgb, p.additive ? 0.32 : 0.26);
          ctx.strokeStyle = color;
        } else if (style === "data") {
          ctx.fillStyle = rgbCss(rgb, p.additive ? 0.13 : 0.12);
          ctx.strokeStyle = rgbCss(rgb, 0.6);
        } else {
          ctx.fillStyle = rgbCss(p.grid, p.additive ? 0.08 : 0.1);
          ctx.strokeStyle = p.textFaint;
          text = p.textDim;
        }
        ctx.fill();
        ctx.stroke();
        // Centre the text on the visible part of the box.
        const vx0 = Math.max(x0, r.x);
        const vx1 = Math.min(x1, r.x + r.w);
        const room = vx1 - vx0 - 2 * inset - 2 * d;
        if (room < cw) return;
        for (const t of texts()) {
          if (t.length * cw <= room) {
            ctx.fillStyle = text;
            ctx.fillText(t, (vx0 + vx1) / 2, ym + 0.5 * d);
            break;
          }
        }
      };
      for (let i = 0; i < n && ref; i++) {
        annotationAt(ref.frame, ref.sec, i, a);
        const { t0, t1, code, value } = a;
        box(t0, t1, annotationStyle(code), () => annotationTexts(code, value, dec.format, bits, { span: t1 - t0, servo: dec.kind === "pwm" && dec.pwm.servo }));
      }
      const sr = dec.kind === "sigrok" ? o.sigrok?.lanes[lane]?.result : null;
      let shown = 0;
      if (sr) {
        const row = laneRow(sr, dec.sigrok);
        for (const it of sr.items) {
          if (it.row !== row || it.t1 < win.left || it.t0 > win.left + win.span) continue;
          shown++;
          box(it.t0, it.t1, it.error ? "error" : "data", () => it.texts);
        }
      }
      ctx.restore();
      // Lane name on a plate at the left.
      const name = `${lane + 1} ${decoderName(dec)}`;
      ctx.font = this.font(10.5, false, 700);
      const tw = ctx.measureText(name).width;
      ctx.fillStyle = rgbCss(p.screen, 0.92);
      ctx.fillRect(r.x, r.y + 2 * d, tw + 14 * d, r.h - 4 * d);
      ctx.fillStyle = color;
      ctx.fillRect(r.x, r.y + 4 * d, 3 * d, r.h - 8 * d);
      ctx.textAlign = "left";
      ctx.fillText(name, r.x + 8 * d, ym + 0.5 * d);
      const note = dec.kind === "sigrok" ? sigrokNote(lane, dec, o.sigrok, shown) : ref ? "" : "No traffic decoded yet";
      if (note) {
        ctx.fillStyle = note.startsWith("!") ? p.error : p.textFaint;
        ctx.font = this.font(11, false, 500);
        ctx.fillText(note.replace(/^!/, ""), r.x + tw + 24 * d, ym + 0.5 * d);
      }
    }
  }

  // ---- mask ----

  private drawMaskReadout(o: OverlayInput): void {
    const s = o.settings;
    const mk = s.analysis?.mask;
    if (!mk?.enabled) return;
    const r = o.layout.yt;
    const d = this.dpr;
    const m = o.mask;
    const y = r.y + (o.status.history.index !== null && !o.print ? 36 : 14) * d;
    if (!m) {
      this.label(r.x + 8 * d, y, `Mask ${sourceName(mk.source)}: copy a trace into R${mk.reference + 1} to test against it`, this.p.textDim);
      return;
    }
    const rate = m.tested ? (m.failed / m.tested) * 100 : 0;
    const text = `Mask ${sourceName(mk.source)} vs R${mk.reference + 1}   ${m.tested} tested   ${m.failed} failed   ${rate.toFixed(rate >= 10 ? 1 : 2)} %`;
    this.label(r.x + 8 * d, y, text, m.failed ? this.p.error : this.p.run);
  }

  // ---- eye ----

  private plate(text: string, x: number, y: number, align: "left" | "center"): void {
    const ctx = this.ctx;
    const d = this.dpr;
    ctx.font = this.font(10, true, 400);
    const w = ctx.measureText(text).width + 6 * d;
    const bx = align === "center" ? x - w / 2 : x;
    ctx.fillStyle = rgbCss(this.p.screen, 0.8);
    ctx.fillRect(bx, y - 6.5 * d, w, 13 * d);
    ctx.fillStyle = this.p.textDim;
    ctx.textAlign = "left";
    ctx.fillText(text, bx + 3 * d, y + 0.5 * d);
  }

  private drawEyeAxes(o: OverlayInput, r: Rect): void {
    const s = o.settings;
    const d = this.dpr;
    const ctx = this.ctx;
    const src = s.analysis.eye.source;
    const color = channelColor(this.p, src);
    const eye = o.status.eye;
    const tags: [string, string][] = [];
    if (eye) {
      tags.push([`UI ${formatSI(eye.ui, "s", { sig: 3 })}`, this.p.textFaint]);
      tags.push([s.analysis.eye.bitRate === null ? "recovered" : "set", this.p.textFaint]);
    }
    this.chip(r.x - 6 * d, r.y - 15 * d, color, `Eye ${sourceName(src)}`, eye ? formatSI(eye.bitRate, "b/s", { sig: 4 }) : "—", tags, "left", false, "eyerate", src);
    const labels = ["−1 UI", "−0.5", "0", "+0.5", "+1 UI"];
    labels.forEach((t, i) => {
      const x = r.x + (r.w * i) / 4;
      this.plate(t, i === 0 ? x + 3 * d : i === 4 ? x - ctx.measureText(t).width - 12 * d : x, r.y + r.h - 9 * d, i === 0 || i === 4 ? "left" : "center");
    });
    const { vpd } = channelScale(s, src);
    this.plate(`${formatScale(vpd, "V")}/div`, r.x + 3 * d, r.y + 9 * d, "left");
    if (!o.extras?.density) {
      ctx.font = this.font(12, false, 500);
      ctx.fillStyle = this.p.textFaint;
      ctx.textAlign = "center";
      ctx.fillText("Collecting the eye…", r.x + r.w / 2, r.y + r.h / 2);
    }
  }


  // ---- notices ----

  private drawNotices(o: OverlayInput): void {
    const { status: st, layout: l, frame } = o;
    const ctx = this.ctx;
    const d = this.dpr;
    const r = o.settings.display.xy && l.xy ? l.xy : l.detail;
    if (st.history.index !== null && !o.print) {
      this.label(r.x + 8 * d, r.y + 14 * d, `History ${st.history.index + 1} / ${st.history.count}`, this.p.text);
    }
    let msg = "";
    if (!frame) {
      if (st.state === "disconnected") msg = "Scope disconnected";
      else if (st.state === "waiting" || st.state === "single-armed") msg = "Waiting for trigger";
      else if (st.source.kind === "none") msg = "No source";
      else msg = "No signal yet";
    } else if (st.state === "waiting" && !o.print) {
      msg = "Waiting for trigger";
    } else if (st.state === "single-armed" && !o.print) {
      msg = "Single: armed";
    }
    if (msg) {
      ctx.font = this.font(13, false, 500);
      ctx.textAlign = "center";
      ctx.fillStyle = this.p.textDim;
      if (frame) this.label(r.x + r.w / 2, r.y + 14 * d, msg, this.p.warn, "center");
      else ctx.fillText(msg, r.x + r.w / 2, r.y + r.h / 2);
    }
  }
}

export function chName(ch: number): string {
  return ch === 2 ? "Math" : ch >= 3 ? `Ref ${ch - 2}` : `CH${ch + 1}`;
}

/** Text of one measurement for the strip and screenshots. */
export function measurementText(kind: keyof typeof MEASURE_INFO, value: number | null): string {
  const info = MEASURE_INFO[kind];
  return formatSI(value, info.unit);
}


/** What a sigrok lane says when it has nothing (or something wrong) to show; "!" marks an error. */
function sigrokNote(lane: 0 | 1, dec: DecoderSettings, store: SigrokStore | undefined, shown: number): string {
  if (!store) return "";
  const st = store.status;
  if (!st) return "Loading sigrok decoders…";
  if (!st.available) return "!sigrok is not available: see the Decode panel";
  if (!dec.sigrok.decoder) return "Choose a sigrok decoder in the Decode panel";
  const l = store.lanes[lane];
  if (l.error) return `!${l.error}`;
  if (!l.result) return "Decoding…";
  return shown ? "" : "Nothing decoded in this row on screen";
}
