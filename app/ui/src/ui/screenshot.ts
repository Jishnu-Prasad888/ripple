// Offscreen screenshots at 2x: a fresh WebGL2 context renders the current
// frame, the overlay draws in print mode, and a 2D canvas composes the
// result with an info strip (and, for "window", a status/measurement band).

import { MEASURE_INFO } from "../ipc/defaults";
import type { Theme } from "../ipc/types";
import { computeLayout } from "../render/layout";
import { mathLabel, MONO_FONT, Overlay, UI_FONT } from "../render/overlay";
import { Renderer } from "../render/renderer";
import { palette } from "../render/theme";
import type { App } from "../state/app";
import { triggerModeText, triggerSummary } from "../state/describe";
import { formatPoints, formatRate, formatScale, formatSI } from "../util/si";

export interface ScreenshotOptions {
  scale?: number;
  waveformOnly?: boolean;
  theme?: Theme;
}

export function renderScreenshot(app: App, cssW: number, cssH: number, opts: ScreenshotOptions = {}): string {
  const scale = opts.scale ?? 2;
  const theme = opts.theme ?? app.settings.theme;
  const p = palette(theme);
  const s = structuredClone(app.settings);
  s.display.persistence = 0; // a still image shows the current frame
  const l = computeLayout(cssW, cssH, scale, s);

  const glc = document.createElement("canvas");
  glc.width = l.width;
  glc.height = l.height;
  const r = new Renderer(glc, { preserveDrawingBuffer: true });
  r.draw({ settings: s, frame: app.frame, view: app.view, palette: p, layout: l, now: performance.now(), extras: app.extras });

  const ovc = document.createElement("canvas");
  ovc.width = l.width;
  ovc.height = l.height;
  const ov = new Overlay(ovc);
  ov.draw({
    settings: s,
    status: app.status,
    frame: app.frame,
    view: { ...app.view, dragging: null },
    palette: p,
    layout: l,
    spectrum: r.spectrum,
    sampleAt: (ch, t) => r.sampleAt(app.frame, ch, t),
    print: true,
    extras: app.extras,
    sigrok: app.sigrok,
    mask: app.maskCounts,
    maskFailColumns: r.maskFailColumns,
  });

  const d = scale;
  const infoH = Math.round(54 * d);
  const topH = opts.waveformOnly ? 0 : Math.round(30 * d);
  const measH = opts.waveformOnly || s.measurements.length === 0 ? 0 : Math.round(46 * d);
  const out = document.createElement("canvas");
  out.width = l.width;
  out.height = topH + l.height + measH + infoH;
  const ctx = out.getContext("2d");
  if (!ctx) throw new Error("2D canvas unavailable");
  ctx.fillStyle = p.chrome;
  ctx.fillRect(0, 0, out.width, out.height);
  ctx.drawImage(glc, 0, topH);
  ctx.drawImage(ovc, 0, topH);
  r.dispose();

  const st = app.status;
  const font = (size: number, mono = false, weight = 500) => `${weight} ${Math.round(size * d)}px ${mono ? MONO_FONT : UI_FONT}`;
  ctx.textBaseline = "middle";

  if (topH) {
    ctx.fillStyle = p.raised;
    ctx.fillRect(0, 0, out.width, topH);
    ctx.fillStyle = p.line;
    ctx.fillRect(0, topH - d, out.width, d);
    ctx.font = font(13, false, 700);
    ctx.fillStyle = p.text;
    ctx.textAlign = "left";
    ctx.fillText("Ripple", 12 * d, topH / 2);
    const state = st.state === "paused" ? "Paused" : st.state === "stopped" ? "Stopped" : st.state === "triggered" || st.state === "running" ? "Running" : st.state[0]!.toUpperCase() + st.state.slice(1);
    ctx.font = font(12, false, 600);
    ctx.fillStyle = st.state === "paused" ? p.info : st.state === "stopped" ? p.stop : p.run;
    ctx.fillText(state, 72 * d, topH / 2);
    ctx.font = font(12, true, 500);
    ctx.fillStyle = p.textDim;
    const src = st.source.kind === "file" ? `File ${st.source.name}` : st.source.kind === "simulator" ? "Demo signal" : st.source.name;
    ctx.fillText(`${formatRate(st.sampleRate)}   ${formatPoints(st.recordLength)}   ${src}`, 150 * d, topH / 2);
  }

  if (measH) {
    const y0 = topH + l.height;
    ctx.fillStyle = p.raised;
    ctx.fillRect(0, y0, out.width, measH);
    const n = s.measurements.length;
    const cw = Math.min(200 * d, out.width / Math.max(1, n));
    s.measurements.forEach((m, i) => {
      const v = st.measurements.find((x) => x.kind === m.kind && x.channel === m.channel);
      const x = 12 * d + i * cw;
      ctx.fillStyle = p.channels[m.channel];
      ctx.fillRect(x, y0 + 10 * d, 3 * d, measH - 20 * d);
      ctx.font = font(11, false, 600);
      ctx.fillStyle = p.textDim;
      ctx.textAlign = "left";
      ctx.fillText(`${MEASURE_INFO[m.kind].label} ${m.channel === 2 ? "M" : `CH${m.channel + 1}`}`, x + 10 * d, y0 + 15 * d);
      ctx.font = font(15, true, 500);
      ctx.fillStyle = p.text;
      ctx.fillText(formatSI(v?.value ?? null, MEASURE_INFO[m.kind].unit), x + 10 * d, y0 + 32 * d);
    });
  }

  // Info strip.
  const y0 = out.height - infoH;
  ctx.fillStyle = theme === "dark" ? p.sunken : p.raised;
  ctx.fillRect(0, y0, out.width, infoH);
  ctx.fillStyle = p.line;
  ctx.fillRect(0, y0, out.width, d);
  let x = 14 * d;
  const line1 = y0 + 18 * d;
  const line2 = y0 + 38 * d;
  const item = (label: string, value: string, color: string) => {
    ctx.font = font(11.5, false, 600);
    ctx.fillStyle = color;
    ctx.textAlign = "left";
    ctx.fillText(label, x, line1);
    x += ctx.measureText(label).width + 6 * d;
    ctx.font = font(12, true, 500);
    ctx.fillStyle = p.text;
    ctx.fillText(value, x, line1);
    x += ctx.measureText(value).width + 18 * d;
  };
  for (const ch of [0, 1] as const) {
    const c = s.channels[ch];
    if (c.enabled) item(`CH${ch + 1}`, `${formatScale(c.voltsPerDiv, "V")}/div ${c.coupling.toUpperCase()}${c.probe === 10 ? " ×10" : ""}`, p.channels[ch]);
  }
  if (s.math.enabled) item("M", `${mathLabel(s)} ${formatScale(s.math.voltsPerDiv, "V")}/div`, p.channels[2]);
  item("Time", `${formatScale(s.timebase.secPerDiv, "s")}/div${s.timebase.delay ? ` delay ${formatSI(s.timebase.delay, "s")}` : ""}`, p.textDim);
  item("Rate", formatRate(st.sampleRate || 0), p.textDim);
  item("Trig", `${triggerSummary(s)} ${triggerModeText(s)}`, s.trigger.type === "decode" ? p.textDim : p.channels[s.trigger.source]);

  ctx.font = font(11.5, true, 400);
  ctx.fillStyle = p.textDim;
  ctx.textAlign = "left";
  const meas = s.measurements
    .map((m) => {
      const v = st.measurements.find((q) => q.kind === m.kind && q.channel === m.channel);
      return `${m.channel === 2 ? "M" : `CH${m.channel + 1}`} ${MEASURE_INFO[m.kind].label} ${formatSI(v?.value ?? null, MEASURE_INFO[m.kind].unit)}`;
    })
    .join("    ");
  ctx.fillText(meas, 14 * d, line2);
  ctx.textAlign = "right";
  const now = new Date();
  ctx.fillStyle = p.textFaint;
  ctx.fillText(`${now.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "2-digit" })} ${now.toLocaleTimeString()}  ·  Ripple`, out.width - 14 * d, line2);
  if (st.source.kind === "file") {
    ctx.fillStyle = p.info;
    ctx.fillText(`File: ${st.source.name}`, out.width - 14 * d, line1);
  }

  return out.toDataURL("image/png").replace(/^data:image\/png;base64,/, "");
}

export async function takeScreenshot(app: App, cssW: number, cssH: number, copy: boolean, opts: ScreenshotOptions = {}): Promise<void> {
  let b64: string;
  try {
    b64 = renderScreenshot(app, cssW, cssH, opts);
  } catch (e) {
    app.toast(`Screenshot failed: ${String(e)}`, "error");
    return;
  }
  const where = await app.run("Screenshot", () => app.backend.saveScreenshot(b64, copy));
  if (where) app.toast(where === "clipboard" ? "Screenshot copied to the clipboard" : `Screenshot saved to ${where}`, "ok");
}
