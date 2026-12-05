// 2D canvas overlay above the WebGL canvas: scale readouts, ground / trigger
// markers, cursors with readouts, spectrum axes and peak labels. Records hit
// regions for the interaction layer.
//
// It is redrawn only when something it shows changes (settings, status, view,
// layout) or, per frame, when it shows frame-dependent values (tracking
// cursors, spectrum peaks), so text formatting stays off the steady-state path.

import { MEASURE_INFO, zoomWording } from "../ipc/defaults";
import type { Frame } from "../ipc/frame";
import { FrameFlag, REF_SLOTS, type Settings, type Status } from "../ipc/types";
import type { ViewState } from "../state/view";
import { formatScale, formatSI } from "../util/si";
import {
  channelScale,
  DIV_X,
  FFT_DB_PER_DIV,
  FFT_DB_TOP,
  FFT_DIV_Y,
  GUTTER,
  timeToX,
  voltsToY,
  type Layout,
  type Rect,
} from "./layout";
import type { SpectrumInfo } from "./renderer";
import { channelColor, rgbCss, type Palette } from "./theme";

export type HitKind =
  | "ground"
  | "trig-level"
  | "trig-pos"
  | "cursor-t0"
  | "cursor-t1"
  | "cursor-v0"
  | "cursor-v1"
  | "readout";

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
}

export const UI_FONT = '"Barlow Semi Condensed", system-ui, sans-serif';
export const MONO_FONT = '"IBM Plex Mono", ui-monospace, monospace';

const MATH_SYMBOL: Record<string, string> = {
  add: "+",
  sub: "−",
  mul: "×",
  div: "÷",
};

export function mathLabel(s: Settings): string {
  const m = s.math;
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
      this.drawRefMarkers(o);
      this.drawGroundMarkers(o);
      this.drawTriggerMarkers(o);
      this.drawCursors(o);
    } else if (l.xy) {
      this.drawXyLabels(o, l.xy);
    }
    if (l.fft) this.drawSpectrumAxes(o, l.fft);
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
    const r = l.yt;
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
    const r = l.yt;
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
    const r = l.yt;
    const ctx = this.ctx;
    const d = this.dpr;
    const src = s.trigger.source;
    const color = channelColor(this.p, src);
    const { vpd, offset } = channelScale(s, src);
    const raw = voltsToY(r, vpd, offset, s.trigger.level);
    const { y, dir } = this.clampY(r, raw);
    const x = r.x + r.w + 1 * d;
    this.flag(x, y, -1, color, "T", dir);
    this.hit("trig-level", x - 2 * d, y - 9 * d, 24 * d, 18 * d, src, "level");

    if (view.dragging === "trigger-level" && !o.print) {
      ctx.save();
      ctx.strokeStyle = color;
      ctx.globalAlpha = 0.8;
      ctx.setLineDash([4 * d, 4 * d]);
      ctx.lineWidth = d;
      ctx.beginPath();
      ctx.moveTo(r.x, Math.round(raw) + 0.5);
      ctx.lineTo(r.x + r.w, Math.round(raw) + 0.5);
      ctx.stroke();
      ctx.restore();
      this.label(r.x + r.w - 8 * d, raw - 11 * d, formatSI(s.trigger.level, "V", { sig: 3 }), color, "right");
    }

    // Trigger point (time zero) along the top edge.
    if (o.frame && o.frame.flags & FrameFlag.ROLL) return;
    const tx = timeToX(r, s, 0);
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

  private drawCursors(o: OverlayInput): void {
    const { settings: s, layout: l, view } = o;
    const c = view.cursors;
    if (c.mode === "off") return;
    const r = l.yt;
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
        const x = Math.round(timeToX(r, s, c.t[i] as number)) + 0.5;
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
        const x = timeToX(r, s, t);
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

  /** A readout chip: coloured key, label, value and optional tags. Returns its width. */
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
  ): number {
    const ctx = this.ctx;
    const d = this.dpr;
    const padX = 8 * d;
    const gap = 6 * d;
    const h = 22 * d;
    ctx.font = this.font(11.5, false, 600);
    const lw = ctx.measureText(label).width;
    ctx.font = this.font(12, true, 500);
    const vw = ctx.measureText(value).width;
    ctx.font = this.font(10.5, false, 600);
    const tw = tags.map(([t]) => ctx.measureText(t).width + 8 * d);
    const keyW = color ? 3 * d : 0;
    const w = keyW + padX + lw + gap + vw + tw.reduce((a, b) => a + b + 4 * d, 0) + padX;
    const x0 = align === "left" ? x : x - w;
    const y0 = y - h / 2;
    ctx.fillStyle = selected ? this.p.raised : rgbCss(this.p.screen, 0);
    ctx.beginPath();
    ctx.roundRect(x0, y0, w, h, 4 * d);
    ctx.fill();
    if (selected) {
      ctx.strokeStyle = this.p.lineStrong;
      ctx.lineWidth = d;
      ctx.stroke();
    }
    if (color) {
      ctx.fillStyle = color;
      ctx.fillRect(x0 + 1 * d, y0 + 4 * d, keyW, h - 8 * d);
    }
    let cx = x0 + keyW + padX;
    ctx.textAlign = "left";
    ctx.fillStyle = color ?? this.p.textDim;
    ctx.font = this.font(11.5, false, 600);
    ctx.fillText(label, cx, y + 0.5 * d);
    cx += lw + gap;
    ctx.fillStyle = this.p.text;
    ctx.font = this.font(12, true, 500);
    ctx.fillText(value, cx, y + 0.5 * d);
    const valueX = cx;
    cx += vw;
    ctx.font = this.font(10.5, false, 600);
    tags.forEach(([t, c], i) => {
      cx += 4 * d;
      const ww = tw[i] as number;
      ctx.strokeStyle = c;
      ctx.lineWidth = d;
      ctx.globalAlpha = 0.9;
      ctx.beginPath();
      ctx.roundRect(cx + 0.5, y - 7.5 * d, ww - 1, 15 * d, 3 * d);
      ctx.stroke();
      ctx.globalAlpha = 1;
      ctx.fillStyle = c;
      ctx.fillText(t, cx + 4 * d, y + 0.5 * d);
      cx += ww;
    });
    if (field) this.hit("readout", valueX - 2 * d, y0, vw + 4 * d, h, ch, field);
    return w;
  }

  private drawReadouts(o: OverlayInput): void {
    const { settings: s, status: st, layout: l, view } = o;
    const d = this.dpr;
    const y = l.height - (GUTTER.bottom / 2) * d;
    let x = l.yt.x - 6 * d;
    const p = this.p;
    const gap = 6 * d;
    for (const ch of [0, 1] as const) {
      const c = s.channels[ch];
      if (!c.enabled) continue;
      const tags: [string, string][] = [];
      tags.push([c.coupling === "ac" ? "AC" : "DC", p.textFaint]);
      if (c.probe === 10) tags.push(["×10", p.textDim]);
      if (c.invert) tags.push(["inv", p.textDim]);
      if (st.digitalZoom[ch]) tags.push([`zoom ${zoomWording(ch, st.hardwareGain[ch], c.voltsPerDiv, c.probe).factor}`, p.warn]);
      if (st.clipping[ch]) tags.push(["clip", p.error]);
      x += this.chip(x, y, p.channels[ch], `CH${ch + 1}`, `${formatScale(c.voltsPerDiv, "V")}/div`, tags, "left", view.selected === ch, `vpd:${ch}`, ch) + gap;
    }
    if (s.math.enabled) {
      x += this.chip(x, y, p.channels[2], "M", `${formatScale(s.math.voltsPerDiv, "V")}/div`, [[mathLabel(s), p.textDim]], "left", view.selected === 2, "vpd:2", 2) + gap;
    }
    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const ref = view.refs[slot];
      if (!ref) continue;
      x += this.chip(x, y, p.channels[3], `R${slot + 1}`, `${formatScale(ref.voltsPerDiv, "V")}/div`, [], "left", false, "", 3 + slot) + gap;
    }

    // Right side: trigger, delay, timebase.
    let rx = l.yt.x + l.yt.w + 6 * d;
    const t = s.trigger;
    const edge = t.edge === "rising" ? "↑" : "↓";
    const mode = t.mode === "auto" ? "Auto" : t.mode === "normal" ? "Normal" : "Single";
    rx -=
      this.chip(rx, y, p.channels[t.source], `Trig CH${t.source + 1} ${edge}`, formatSI(t.level, "V", { sig: 3 }), [[mode, p.textDim]], "right", false, "level", t.source) + gap;
    if (s.timebase.delay !== 0) rx -= this.chip(rx, y, null, "Delay", formatSI(s.timebase.delay, "s", { sig: 4 }), [], "right", false, "delay", 0) + gap;
    const roll = o.frame ? (o.frame.flags & FrameFlag.ROLL) !== 0 : false;
    this.chip(rx, y, null, "Time", `${formatScale(s.timebase.secPerDiv, "s")}/div`, roll ? [["roll", p.info]] : [], "right", false, "tdiv", 0);
  }

  // ---- XY / FFT ----

  private drawXyLabels(o: OverlayInput, r: Rect): void {
    const s = o.settings;
    const ctx = this.ctx;
    const d = this.dpr;
    ctx.font = this.font(11.5, false, 600);
    ctx.textAlign = "left";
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

  // ---- notices ----

  private drawNotices(o: OverlayInput): void {
    const { status: st, layout: l, frame } = o;
    const ctx = this.ctx;
    const d = this.dpr;
    const r = o.settings.display.xy && l.xy ? l.xy : l.yt;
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

