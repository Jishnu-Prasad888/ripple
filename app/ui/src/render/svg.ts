// Vector export of the time-domain screen: graticule, traces (min/max
// envelopes as paths), references, mask, zoom view, decoder lanes, scale
// readouts and an info strip. Pure string building, no DOM, so it is tested
// directly. Spectrum, eye and XY panes stay in the PNG screenshot.

import { MEASURE_INFO } from "../ipc/defaults";
import { annotationAt, findSection, zoomTraceView, type Annotation, type Frame } from "../ipc/frame";
import { Chan, FrameFlag, REF_SLOTS, SectionKind, type Settings, type Status } from "../ipc/types";
import { annotationStyle, annotationTexts, decoderBits, decoderColorChannel, decoderName, sourceName, triggerModeText, triggerSummary } from "../state/describe";
import type { Extras } from "../state/extras";
import type { RefInfo } from "../state/view";
import { formatPoints, formatRate, formatScale, formatSI } from "../util/si";
import { channelScale, computeLayout, detailWindow, DIV_X, DIV_Y, mainWindow, screenLeft, screenSpan, zoomWindow, type Rect, type TimeWindow } from "./layout";
import type { Palette } from "./theme";

export interface SvgInput {
  settings: Settings;
  status: Status;
  frame: Frame | null;
  palette: Palette;
  /** CSS pixels of the plot area (the scope view). */
  width: number;
  height: number;
  refs?: readonly (RefInfo | null)[];
  extras?: Extras;
  /** Timestamp for the info strip. */
  now?: Date;
}

const INFO_H = 46;

export function esc(t: string): string {
  return t.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

const n2 = (v: number) => (Math.round(v * 100) / 100).toString();

function rgb(c: [number, number, number] | readonly number[]): string {
  return `rgb(${Math.round((c[0] as number) * 255)},${Math.round((c[1] as number) * 255)},${Math.round((c[2] as number) * 255)})`;
}

/** Min/max columns → one closed envelope path (max left to right, min back), split at NaN gaps. */
export function envelopePath(data: ArrayLike<number>, off: number, cols: number, x: (i: number) => number, y: (v: number) => number): string {
  let d = "";
  let i = 0;
  while (i < cols) {
    while (i < cols && !Number.isFinite(data[off + i] as number)) i++;
    const a = i;
    while (i < cols && Number.isFinite(data[off + i] as number) && Number.isFinite(data[off + cols + i] as number)) i++;
    const b = i;
    if (b - a < 1) {
      i++;
      continue;
    }
    d += `M${n2(x(a))} ${n2(y(data[off + cols + a] as number))}`;
    for (let k = a + 1; k < b; k++) d += `L${n2(x(k))} ${n2(y(data[off + cols + k] as number))}`;
    for (let k = b - 1; k >= a; k--) d += `L${n2(x(k))} ${n2(y(data[off + k] as number))}`;
    d += "Z";
  }
  return d;
}

/** Midline through each column's (min+max)/2: a crisp trace where the envelope is thin. */
export function midPath(data: ArrayLike<number>, off: number, cols: number, x: (i: number) => number, y: (v: number) => number): string {
  let d = "";
  let pen = false;
  for (let i = 0; i < cols; i++) {
    const lo = data[off + i] as number;
    const hi = data[off + cols + i] as number;
    if (!Number.isFinite(lo) || !Number.isFinite(hi)) {
      pen = false;
      continue;
    }
    d += `${pen ? "L" : "M"}${n2(x(i))} ${n2(y((lo + hi) / 2))}`;
    pen = true;
  }
  return d;
}

export function buildSvg(o: SvgInput): string {
  const p = o.palette;
  // Time-domain only: lay the plot out without the spectrum, eye or XY panes.
  const s: Settings = structuredClone(o.settings);
  s.display.fft.enabled = false;
  s.display.xy = false;
  s.analysis.eye.enabled = false;
  const W = Math.round(o.width);
  const H = Math.round(o.height) + INFO_H;
  const l = computeLayout(o.width, o.height, 1, s);
  const f = o.frame;
  const scr = rgb(p.screen);
  const grid = rgb(p.grid);
  const out: string[] = [];
  out.push(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}" font-family="JetBrains Mono, ui-monospace, monospace" font-size="11">`,
    `<title>Ripple ${esc(new Date(o.now ?? Date.now()).toISOString())}</title>`,
    `<rect width="${W}" height="${H}" fill="${scr}"/>`,
  );

  const graticule = (r: Rect, nx: number, ny: number) => {
    const g: string[] = [];
    for (let i = 0; i <= nx; i++) {
      const x = n2(r.x + (r.w * i) / nx);
      g.push(`M${x} ${r.y}V${r.y + r.h}`);
    }
    for (let j = 0; j <= ny; j++) {
      const y = n2(r.y + (r.h * j) / ny);
      g.push(`M${r.x} ${y}H${r.x + r.w}`);
    }
    out.push(`<path d="${g.join("")}" stroke="${grid}" stroke-opacity="${p.gridAlpha}" stroke-width="1" fill="none"/>`);
    // Centre axes, a little stronger, with minor ticks.
    const cx = r.x + r.w / 2;
    const cy = r.y + r.h / 2;
    const t: string[] = [`M${n2(cx)} ${r.y}V${r.y + r.h}`, `M${r.x} ${n2(cy)}H${r.x + r.w}`];
    for (let i = 0; i <= nx * 5; i++) t.push(`M${n2(r.x + (r.w * i) / (nx * 5))} ${n2(cy - 3)}v6`);
    for (let j = 0; j <= ny * 5; j++) t.push(`M${n2(cx - 3)} ${n2(r.y + (r.h * j) / (ny * 5))}h6`);
    out.push(`<path d="${t.join("")}" stroke="${grid}" stroke-opacity="${p.axisAlpha}" stroke-width="1" fill="none"/>`);
    out.push(`<rect x="${r.x}" y="${r.y}" width="${r.w}" height="${r.h}" fill="none" stroke="${grid}" stroke-opacity="${p.gridAlpha * 1.6}"/>`);
  };

  const clipId = (name: string, r: Rect) => {
    out.push(`<clipPath id="${name}"><rect x="${r.x}" y="${r.y}" width="${r.w}" height="${r.h}"/></clipPath>`);
    return `clip-path="url(#${name})"`;
  };

  const yOf = (r: Rect, ch: number, vpdOverride?: { vpd: number; offset: number }) => {
    const sc = vpdOverride ?? channelScale(s, ch);
    return (v: number) => r.y + r.h / 2 - ((v + sc.offset) / sc.vpd / (DIV_Y / 2)) * (r.h / 2);
  };

  const trace = (data: ArrayLike<number>, off: number, cols: number, x: (i: number) => number, y: (v: number) => number, color: string, clip: string, dashed = false) => {
    const env = envelopePath(data, off, cols, x, y);
    const mid = midPath(data, off, cols, x, y);
    out.push(`<g ${clip}>`);
    if (env) out.push(`<path d="${env}" fill="${color}" fill-opacity="0.35" stroke="${color}" stroke-width="0.6" stroke-linejoin="round"/>`);
    if (mid) out.push(`<path d="${mid}" fill="none" stroke="${color}" stroke-width="1.4" stroke-linejoin="round" stroke-linecap="round"${dashed ? ' stroke-dasharray="4 3"' : ""}/>`);
    out.push("</g>");
  };

  // ---- main (overview) ----
  const yt = l.yt;
  graticule(yt, DIV_X, DIV_Y);
  const ytClip = clipId("yt", yt);
  const roll = !!f && (f.flags & FrameFlag.ROLL) !== 0;
  const colX = (r: Rect, win: TimeWindow, t0: number, dt: number) => (i: number) => r.x + ((t0 + i * dt - win.left) / win.span) * r.w;
  if (f) {
    const cols = f.columns;
    const x = roll ? (i: number) => yt.x + ((i + 0.5) / cols) * yt.w : colX(yt, { left: screenLeft(s), span: screenSpan(s) }, f.tStart, f.tStep);
    const visible = (ch: number) => (ch === 2 ? s.math.enabled : s.channels[ch as 0 | 1].enabled);
    // Mask envelope behind the traces.
    if (s.analysis.mask.enabled) {
      const m = findSection(f, SectionKind.Trace, Chan.MASK);
      if (m && m.count === cols * 2) {
        const y = yOf(yt, s.analysis.mask.source);
        const env = envelopePath(f.data, m.offset, cols, x, y);
        out.push(`<path ${ytClip} d="${env}" fill="${p.channels[3]}" fill-opacity="0.14" stroke="${p.channels[3]}" stroke-opacity="0.6" stroke-width="0.8"/>`);
      }
    }
    // References, dashed in the ref grey.
    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const info = o.refs?.[slot];
      const sec = findSection(f, SectionKind.Trace, Chan.REF_BASE + slot);
      if (!info || !sec || sec.count !== cols * 2) continue;
      trace(f.data, sec.offset, cols, x, yOf(yt, 0, { vpd: info.voltsPerDiv, offset: info.offset }), p.channels[3], ytClip, true);
    }
    for (const ch of [2, 1, 0]) {
      if (!visible(ch)) continue;
      const sec = findSection(f, SectionKind.Trace, ch);
      if (!sec || sec.count !== cols * 2) continue;
      trace(f.data, sec.offset, cols, x, yOf(yt, ch), p.channels[ch] as string, ytClip);
    }
    // ---- zoom view ----
    if (l.zoom) {
      const zr = l.zoom;
      const zw = zoomWindow(s);
      const mw = mainWindow(s);
      // Shade the overview outside the zoom region.
      const x0 = Math.max(yt.x, Math.min(yt.x + yt.w, yt.x + ((zw.left - mw.left) / mw.span) * yt.w));
      const x1 = Math.max(yt.x, Math.min(yt.x + yt.w, yt.x + ((zw.left + zw.span - mw.left) / mw.span) * yt.w));
      out.push(`<path d="M${n2(yt.x)} ${yt.y}H${n2(x0)}V${yt.y + yt.h}H${n2(yt.x)}ZM${n2(x1)} ${yt.y}H${yt.x + yt.w}V${yt.y + yt.h}H${n2(x1)}Z" fill="${scr}" fill-opacity="0.6"/>`);
      out.push(`<rect x="${n2(x0)}" y="${yt.y + 0.5}" width="${n2(Math.max(1, x1 - x0))}" height="${yt.h - 1}" fill="none" stroke="${p.textDim}"/>`);
      graticule(zr, DIV_X, DIV_Y);
      const zClip = clipId("zoom", zr);
      for (const ch of [2, 1, 0]) {
        if (!visible(ch)) continue;
        const sec = findSection(f, SectionKind.ZoomTrace, ch);
        const v = sec ? zoomTraceView(f, sec) : null;
        if (!v || v.columns < 2) continue;
        trace(f.data, v.offset, v.columns, colX(zr, zw, v.tStart, v.tStep), yOf(zr, ch), p.channels[ch] as string, zClip);
      }
      out.push(text(zr.x, zr.y - 8, `Zoom ×${parseFloat(s.display.zoom.factor.toPrecision(4))} · ${formatScale(zw.span / DIV_X, "s")}/div · centre ${formatSI(s.display.zoom.center, "s", { sig: 4 })}`, p.textDim));
    }
    // ---- decoder lanes ----
    const win = detailWindow(s);
    const a: Annotation = { t0: 0, t1: 0, code: 0, value: 0 };
    for (const lane of [0, 1] as const) {
      const r = l.lanes[lane];
      const dec = s.decoders[lane];
      const ref = o.extras?.lanes[lane];
      if (!r || !dec) continue;
      const color = p.channels[decoderColorChannel(dec)] as string;
      const lc = clipId(`lane${lane}`, r);
      out.push(`<g ${lc}>`);
      const n = ref ? ref.sec.count / 4 : 0;
      for (let i = 0; i < n && ref; i++) {
        annotationAt(ref.frame, ref.sec, i, a);
        const ax0 = r.x + ((a.t0 - win.left) / win.span) * r.w;
        const ax1 = r.x + ((a.t1 - win.left) / win.span) * r.w;
        if (ax1 < r.x || ax0 > r.x + r.w) continue;
        const st = annotationStyle(a.code);
        const stroke = st === "error" ? p.error : st === "frame" || st === "ack" ? p.textFaint : color;
        const fillOp = st === "addr" ? 0.28 : st === "error" ? 0.2 : st === "data" ? 0.12 : 0.08;
        const fill = st === "error" ? p.error : st === "frame" || st === "ack" ? p.textFaint : color;
        out.push(`<rect x="${n2(ax0)}" y="${r.y + 3}" width="${n2(Math.max(1, ax1 - ax0))}" height="${r.h - 6}" rx="3" fill="${fill}" fill-opacity="${fillOp}" stroke="${stroke}" stroke-width="0.8"/>`);
        const room = ax1 - ax0 - 6;
        const t = annotationTexts(a.code, a.value, dec.format, decoderBits(dec), { span: a.t1 - a.t0, servo: dec.kind === "pwm" && dec.pwm.servo }).find((x) => x.length * 6.6 <= room);
        if (t) out.push(text((ax0 + ax1) / 2, r.y + r.h / 2 + 4, t, st === "error" ? p.error : p.text, "middle"));
      }
      out.push("</g>");
      const name = `${lane + 1} ${decoderName(dec)}`;
      out.push(`<rect x="${r.x}" y="${r.y + 2}" width="${n2(name.length * 6.6 + 14)}" height="${r.h - 4}" fill="${scr}" fill-opacity="0.92"/>`);
      out.push(`<rect x="${r.x}" y="${r.y + 4}" width="3" height="${r.h - 8}" fill="${color}"/>`);
      out.push(text(r.x + 7, r.y + r.h / 2 + 4, name, color, "start", 700));
    }
  }

  // ---- readouts along the bottom gutter ----
  const last = l.lanes[1] ?? l.lanes[0] ?? l.detail;
  const by = last.y + last.h + 20;
  let x = yt.x;
  for (const ch of [0, 1] as const) {
    const c = s.channels[ch];
    if (!c.enabled) continue;
    const t = `CH${ch + 1} ${formatScale(c.voltsPerDiv, "V")}/div ${c.coupling.toUpperCase()}${c.probe === 10 ? " ×10" : ""}`;
    out.push(text(x, by, t, p.channels[ch]));
    x += t.length * 6.6 + 16;
  }
  if (s.math.enabled) out.push(text(x, by, `M ${formatScale(s.math.voltsPerDiv, "V")}/div`, p.channels[2]));
  const time = `Time ${formatScale(s.timebase.secPerDiv, "s")}/div${s.acquisition.mode === "ets" ? ` ETS ×${s.acquisition.etsFactor}` : ""} · Trig ${triggerSummary(s)} · ${triggerModeText(s)}`;
  out.push(text(yt.x + yt.w, by, time, p.textDim, "end"));

  // ---- info strip ----
  const iy = H - INFO_H;
  out.push(`<rect x="0" y="${iy}" width="${W}" height="${INFO_H}" fill="${p.sunken}"/>`, `<path d="M0 ${iy + 0.5}H${W}" stroke="${p.line}"/>`);
  const st = o.status;
  const src = st.source.kind === "file" ? `File ${st.source.name}` : st.source.kind === "simulator" ? "Demo signal" : st.source.name;
  const now = o.now ?? new Date();
  out.push(text(14, iy + 18, `${formatRate(st.sampleRate || 0)} · ${formatPoints(st.recordLength || 0)} · ${src}`, p.textDim));
  out.push(text(W - 14, iy + 18, `${now.toISOString().slice(0, 19).replace("T", " ")} · Ripple`, p.textFaint, "end"));
  const meas = s.measurements
    .map((m) => {
      const v = st.measurements.find((q) => q.kind === m.kind && q.channel === m.channel);
      return `${m.kind === "power" ? "" : `${sourceName(m.channel)} `}${MEASURE_INFO[m.kind].label} ${formatSI(v?.value ?? null, MEASURE_INFO[m.kind].unit)}`;
    })
    .join(" · ");
  if (meas) out.push(text(14, iy + 36, meas, p.text));
  out.push("</svg>");
  return out.join("\n");
}

function text(x: number, y: number, t: string, color: string, anchor: "start" | "middle" | "end" = "start", weight = 500): string {
  return `<text x="${n2(x)}" y="${n2(y)}" fill="${color}" text-anchor="${anchor}" font-weight="${weight}">${esc(t)}</text>`;
}
