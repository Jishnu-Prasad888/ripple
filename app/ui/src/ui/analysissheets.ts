// Analysis sheets drawn on small 2-D canvases: the timing (period)
// histogram with jitter figures, the trend of any measurement over time,
// and the spectrogram (waterfall) of the FFT.

import { MEASURE_INFO } from "../ipc/defaults";
import { findSection } from "../ipc/frame";
import { SectionKind, type MeasureChannel } from "../ipc/types";
import type { App } from "../state/app";
import { TrendStore, trendKey } from "../state/trend";
import { formatSI } from "../util/si";
import { h, setText } from "./dom";
import { niceTicks, prepCanvas } from "./plotkit";
import { Sheet } from "./sheet";

const SOURCES: { value: MeasureChannel; label: string }[] = [
  { value: 0, label: "CH1" },
  { value: 1, label: "CH2" },
  { value: 2, label: "Math" },
];

function segButtons<T>(label: string, opts: { value: T; label: string }[], get: () => T, set: (v: T) => void): { el: HTMLElement; sync: () => void } {
  const btns = opts.map((o) => h("button", { class: "seg-btn", type: "button", role: "radio", onclick: () => set(o.value) }, o.label));
  const el = h("div", { class: "seg", role: "radiogroup", "aria-label": label }, ...btns);
  const sync = () =>
    btns.forEach((b, i) => {
      const on = opts[i]?.value === get();
      b.classList.toggle("on", on);
      b.setAttribute("aria-checked", String(on));
    });
  return { el, sync };
}

const chanName = (c: MeasureChannel) => (c === 2 ? "Math" : `CH${c + 1}`);
const chanVar = (c: MeasureChannel) => (c === 2 ? "--math" : `--ch${c + 1}`);

// ---- Jitter: timing histogram ----

export class JitterSheet {
  private sheet: Sheet;
  private canvas: HTMLCanvasElement;
  private stats: HTMLElement;
  private src: { el: HTMLElement; sync: () => void };
  private last = 0;
  private hist: { p0: number; dp: number; mean: number; rms: number; counts: number[] } | null = null;

  constructor(private app: App) {
    this.sheet = new Sheet("Jitter", { cls: "plotsheet", onClose: () => app.update((s) => (s.analysis.jitter.enabled = false), { undoable: false }) });
    this.canvas = h("canvas", { class: "plot-canvas", role: "img", "aria-label": "Histogram of single periods" });
    this.stats = h("div", { class: "plot-stats" });
    this.src = segButtons("Source", SOURCES, () => app.settings.analysis.jitter.source, (v) => app.update((s) => (s.analysis.jitter.source = v)));
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "Every single period on screen (or in the measurement gate), binned. A clean clock is one narrow bar; jitter spreads it."),
      h("div", { class: "cap-tools" }, this.src.el),
      this.canvas,
      this.stats,
    );
    new ResizeObserver(() => this.draw()).observe(this.canvas);
    app.on((c) => {
      if (!this.sheet.isOpen) return;
      if (c === "settings") this.src.sync();
      if (c !== "frame") return;
      this.src.sync();
      const now = performance.now();
      if (now - this.last < 100) return;
      this.last = now;
      this.read();
      this.draw();
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) return this.sheet.close();
    const src = this.app.view.selected;
    this.app.update((s) => {
      s.analysis.jitter.enabled = true;
      s.analysis.jitter.source = src;
    });
    this.hist = null;
    this.src.sync();
    this.sheet.show();
    this.draw();
  }

  private read(): void {
    const f = this.app.frame;
    const sec = f && findSection(f, SectionKind.PeriodHistogram, this.app.settings.analysis.jitter.source);
    if (!f || !sec || sec.count < 5) {
      this.hist = null;
      return;
    }
    const d = f.data;
    const o = sec.offset;
    this.hist = {
      p0: d[o] as number,
      dp: d[o + 1] as number,
      mean: d[o + 2] as number,
      rms: d[o + 3] as number,
      counts: Array.from(d.subarray(o + 4, o + sec.count)),
    };
  }

  private draw(): void {
    const p = prepCanvas(this.canvas);
    if (!p) return;
    const { ctx, w, h: hh, col } = p;
    const L = 10;
    const R = 10;
    const T = 10;
    const B = 22;
    const pw = w - L - R;
    const ph = hh - T - B;
    ctx.fillStyle = col("--sunken");
    ctx.fillRect(L, T, pw, ph);
    const hs = this.hist;
    const src = this.app.settings.analysis.jitter.source;
    if (!hs) {
      ctx.fillStyle = col("--text-faint");
      ctx.font = `13px ${col("--ui") || "sans-serif"}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(`Needs at least three edges of ${chanName(src)} on screen`, L + pw / 2, T + ph / 2);
      setText(this.stats, "");
      return;
    }
    const n = hs.counts.length;
    const max = Math.max(1, ...hs.counts);
    const total = hs.counts.reduce((a, b) => a + b, 0);
    ctx.fillStyle = col(chanVar(src));
    const bw = pw / n;
    for (let i = 0; i < n; i++) {
      const c = hs.counts[i] as number;
      if (!c) continue;
      const bh = Math.max(1, (c / max) * (ph - 4));
      ctx.fillRect(L + i * bw, T + ph - bh, Math.max(1, bw - (bw > 3 ? 1 : 0)), bh);
    }
    // Mean marker and ±1σ band.
    const x = (t: number) => L + ((t - hs.p0) / (hs.dp * n)) * pw;
    ctx.fillStyle = col("--text");
    ctx.globalAlpha = 0.08;
    ctx.fillRect(x(hs.mean - hs.rms), T, Math.max(1, x(hs.mean + hs.rms) - x(hs.mean - hs.rms)), ph);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = col("--text-dim");
    ctx.setLineDash([3, 3]);
    ctx.beginPath();
    ctx.moveTo(Math.round(x(hs.mean)) + 0.5, T);
    ctx.lineTo(Math.round(x(hs.mean)) + 0.5, T + ph);
    ctx.stroke();
    ctx.setLineDash([]);
    // Axis: offsets from the mean.
    ctx.fillStyle = col("--text-faint");
    ctx.font = `500 10px ${col("--mono") || "monospace"}`;
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    const half = (hs.dp * n) / 2;
    for (const t of niceTicks(-half, half, 4)) ctx.fillText(t === 0 ? formatSI(hs.mean, "s", { sig: 4 }) : `${t > 0 ? "+" : ""}${formatSI(t, "s", { sig: 2, trim: true })}`, x(hs.mean + t), T + ph + 6);
    const lo = hs.counts.findIndex((c) => c > 0);
    const hi = n - 1 - [...hs.counts].reverse().findIndex((c) => c > 0);
    const pp = (hi - lo + 1) * hs.dp;
    this.stats.replaceChildren(
      ...[
        ["Periods", String(total)],
        ["Mean", formatSI(hs.mean, "s", { sig: 5 })],
        ["RMS jitter", formatSI(hs.rms, "s", { sig: 3 })],
        ["Spread", `≤ ${formatSI(pp, "s", { sig: 3 })}`],
      ].map(([k, v]) => h("div", { class: "plot-stat" }, h("span", {}, k as string), h("b", {}, v as string))),
    );
  }
}

// ---- Trend of a measurement over time ----

export class TrendSheet {
  readonly store = new TrendStore();
  private sheet: Sheet;
  private canvas: HTMLCanvasElement;
  private pick: HTMLSelectElement;
  private readout: HTMLElement;
  private key = "";
  private last = 0;

  constructor(private app: App) {
    this.sheet = new Sheet("Trend", { cls: "plotsheet" });
    this.canvas = h("canvas", { class: "plot-canvas", role: "img", "aria-label": "Measurement against time" });
    this.pick = h("select", { class: "ctl-select", "aria-label": "Measurement" });
    this.pick.addEventListener("change", () => this.draw());
    this.readout = h("div", { class: "plot-stats" });
    const clear = h("button", { class: "btn-ghost", type: "button", onclick: () => (this.store.clear(), this.draw()) }, "Clear");
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "Each measurement is recorded about ten times a second while the scope runs, the last 10 000 values."),
      h("div", { class: "cap-tools" }, this.pick, clear),
      this.canvas,
      this.readout,
    );
    new ResizeObserver(() => this.draw()).observe(this.canvas);
    app.on((c) => {
      // Acquiring in any form (not stopped or paused on history).
      const st = app.status.state;
      if (c === "status" && st !== "stopped" && st !== "paused") this.store.record(performance.now(), app.status.measurements);
      if (!this.sheet.isOpen) return;
      if (c === "settings") this.options();
      if (c === "status") {
        const now = performance.now();
        if (now - this.last < 200) return;
        this.last = now;
        this.draw();
      }
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) return this.sheet.close();
    this.options();
    this.sheet.show();
    this.draw();
  }

  private options(): void {
    const ms = this.app.settings.measurements;
    const k = JSON.stringify(ms);
    if (k === this.key) return;
    this.key = k;
    const keep = this.pick.value;
    this.pick.replaceChildren(...ms.map((m) => h("option", { value: trendKey(m) }, `${MEASURE_INFO[m.kind].title} · ${m.kind === "power" ? "1×2" : chanName(m.channel)}`)));
    if (ms.some((m) => trendKey(m) === keep)) this.pick.value = keep;
  }

  private draw(): void {
    const p = prepCanvas(this.canvas);
    if (!p) return;
    const { ctx, w, h: hh, col } = p;
    const L = 64;
    const R = 10;
    const T = 10;
    const B = 22;
    const pw = w - L - R;
    const ph = hh - T - B;
    ctx.fillStyle = col("--sunken");
    ctx.fillRect(L, T, pw, ph);
    const m = this.app.settings.measurements.find((x) => trendKey(x) === this.pick.value);
    const s = this.store.series.get(this.pick.value);
    ctx.font = `500 10px ${col("--mono") || "monospace"}`;
    if (!m || !s || s.size < 2) {
      ctx.fillStyle = col("--text-faint");
      ctx.font = `13px ${col("--ui") || "sans-serif"}`;
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(m ? "Waiting for values: run the scope" : "Add a measurement first", L + pw / 2, T + ph / 2);
      setText(this.readout, "");
      return;
    }
    const unit = MEASURE_INFO[m.kind].unit;
    let lo = Infinity;
    let hi = -Infinity;
    for (let i = 0; i < s.size; i++) {
      const v = s.at(i)[1];
      lo = Math.min(lo, v);
      hi = Math.max(hi, v);
    }
    const pad = (hi - lo) * 0.08 || Math.abs(hi) * 0.01 || 1;
    lo -= pad;
    hi += pad;
    const t0 = s.at(0)[0];
    const t1 = s.at(s.size - 1)[0];
    const span = Math.max(1, t1 - t0);
    const x = (t: number) => L + ((t - t0) / span) * pw;
    const y = (v: number) => T + ((hi - v) / (hi - lo)) * ph;
    ctx.strokeStyle = col("--line");
    ctx.fillStyle = col("--text-faint");
    ctx.lineWidth = 1;
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    for (const v of niceTicks(lo, hi, 4)) {
      const yy = Math.round(y(v)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(L, yy);
      ctx.lineTo(L + pw, yy);
      ctx.stroke();
      ctx.fillText(formatSI(v, unit, { sig: 3, trim: true }), L - 6, yy);
    }
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    for (const sec of niceTicks(0, span / 1000, 5)) ctx.fillText(`${sec === 0 ? "" : "+"}${formatSI(sec, "s", { sig: 2, trim: true })}`, x(t0 + sec * 1000), T + ph + 6);
    // Decimate to one min/max pair per pixel column.
    ctx.strokeStyle = col(chanVar(m.channel));
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    const cols = Math.max(1, Math.floor(pw));
    let i = 0;
    let first = true;
    for (let c = 0; c < cols && i < s.size; c++) {
      const tEnd = t0 + ((c + 1) / cols) * span;
      let mn = Infinity;
      let mx = -Infinity;
      while (i < s.size && s.at(i)[0] <= tEnd + 1e-9) {
        const v = s.at(i)[1];
        mn = Math.min(mn, v);
        mx = Math.max(mx, v);
        i++;
      }
      if (mn === Infinity) continue;
      const xx = L + c + 0.5;
      if (first) ctx.moveTo(xx, y(mn));
      else ctx.lineTo(xx, y(mn));
      ctx.lineTo(xx, y(mx));
      first = false;
    }
    ctx.stroke();
    const last = s.at(s.size - 1)[1];
    let mean = 0;
    for (let k = 0; k < s.size; k++) mean += s.at(k)[1];
    mean /= s.size;
    this.readout.replaceChildren(
      ...[
        ["Now", formatSI(last, unit, { sig: 4 })],
        ["Mean", formatSI(mean, unit, { sig: 4 })],
        ["Min", formatSI(lo + pad, unit, { sig: 4 })],
        ["Max", formatSI(hi - pad, unit, { sig: 4 })],
        ["Points", String(s.size)],
      ].map(([k, v]) => h("div", { class: "plot-stat" }, h("span", {}, k as string), h("b", {}, v as string))),
    );
  }
}

// ---- Spectrogram ----

/** Dark → accent blue → amber → near white, for dB magnitude. */
function heat(u: number): [number, number, number] {
  const stops: [number, number, number, number][] = [
    [0, 8, 9, 12],
    [0.35, 28, 60, 140],
    [0.6, 92, 157, 255],
    [0.82, 255, 196, 64],
    [1, 255, 250, 235],
  ];
  const x = Math.min(1, Math.max(0, u));
  for (let i = 1; i < stops.length; i++) {
    const b = stops[i] as [number, number, number, number];
    if (x <= b[0]) {
      const a = stops[i - 1] as [number, number, number, number];
      const f = (x - a[0]) / (b[0] - a[0]);
      return [a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f, a[3] + (b[3] - a[3]) * f];
    }
  }
  return [255, 250, 235];
}

const SPEC_ROWS = 240;
const SPEC_RANGE_DB = 80;

export class SpectrogramSheet {
  private sheet: Sheet;
  private canvas: HTMLCanvasElement;
  /** History image: one row per FFT, newest at the top. */
  private img: OffscreenCanvas | HTMLCanvasElement | null = null;
  private cols = 0;
  private fMax = 0;
  private topDb = -Infinity;
  private seq = -1;
  private axis: HTMLElement;
  private lut = new Uint8ClampedArray(256 * 3);

  constructor(private app: App) {
    this.sheet = new Sheet("Spectrogram", { cls: "plotsheet" });
    this.canvas = h("canvas", { class: "plot-canvas tall", role: "img", "aria-label": "Spectrum against time, newest at the top" });
    this.axis = h("div", { class: "spec-axis" });
    const clear = h("button", { class: "btn-ghost", type: "button", onclick: () => this.reset() }, "Clear");
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, `One row per FFT, newest at the top; colour is level over the top ${SPEC_RANGE_DB} dB. Uses the FFT source and window.`),
      h("div", { class: "cap-tools" }, clear),
      this.canvas,
      this.axis,
    );
    for (let i = 0; i < 256; i++) {
      const [r, g, b] = heat(i / 255);
      this.lut.set([r, g, b], i * 3);
    }
    new ResizeObserver(() => this.blit()).observe(this.canvas);
    app.on((c) => {
      if (this.sheet.isOpen && c === "frame") this.push();
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) return this.sheet.close();
    if (!this.app.settings.display.fft.enabled) this.app.update((s) => (s.display.fft.enabled = true));
    this.reset();
    this.sheet.show();
  }

  private reset(): void {
    this.img = null;
    this.topDb = -Infinity;
    this.blit();
  }

  private push(): void {
    const f = this.app.frame;
    if (!f || f.seq === this.seq) return;
    const sec = f.sections.find((s) => s.kind === SectionKind.Spectrum && s.count > 4);
    if (!sec) return;
    this.seq = f.seq;
    const d = f.data;
    const bins = sec.count - 2;
    const db = (sec.flags & 1) !== 0;
    const fMax = (d[sec.offset] as number) + (d[sec.offset + 1] as number) * bins;
    const cols = Math.min(512, bins);
    if (!this.img || cols !== this.cols || Math.abs(fMax - this.fMax) > 1e-6 * fMax) {
      this.cols = cols;
      this.fMax = fMax;
      this.img = typeof OffscreenCanvas !== "undefined" ? new OffscreenCanvas(cols, SPEC_ROWS) : Object.assign(document.createElement("canvas"), { width: cols, height: SPEC_ROWS });
      const c = this.img.getContext("2d") as CanvasRenderingContext2D | null;
      if (c) {
        c.fillStyle = "rgb(8,9,12)";
        c.fillRect(0, 0, cols, SPEC_ROWS);
      }
      this.topDb = -Infinity;
    }
    const ctx = this.img.getContext("2d") as CanvasRenderingContext2D | null;
    if (!ctx) return;
    // Peak of each output column, in dB.
    const row = new Float32Array(cols);
    let peak = -Infinity;
    for (let c = 0; c < cols; c++) {
      const a = Math.floor((c * bins) / cols);
      const b = Math.max(a + 1, Math.floor(((c + 1) * bins) / cols));
      let m = -Infinity;
      for (let i = a; i < b; i++) {
        const v = d[sec.offset + 2 + i] as number;
        const vdb = db ? v : 20 * Math.log10(Math.max(1e-9, v));
        if (vdb > m) m = vdb;
      }
      row[c] = m;
      if (m > peak) peak = m;
    }
    // The colour scale follows the loudest bin, rising fast and falling slowly.
    this.topDb = peak > this.topDb ? peak : this.topDb - 0.05 * (this.topDb - peak);
    ctx.drawImage(this.img as CanvasImageSource, 0, 0, cols, SPEC_ROWS - 1, 0, 1, cols, SPEC_ROWS - 1);
    const line = ctx.createImageData(cols, 1);
    for (let c = 0; c < cols; c++) {
      const u = 1 - (this.topDb - (row[c] as number)) / SPEC_RANGE_DB;
      const k = Math.round(Math.min(1, Math.max(0, u)) * 255) * 3;
      line.data[c * 4] = this.lut[k] as number;
      line.data[c * 4 + 1] = this.lut[k + 1] as number;
      line.data[c * 4 + 2] = this.lut[k + 2] as number;
      line.data[c * 4 + 3] = 255;
    }
    ctx.putImageData(line, 0, 0);
    this.blit();
  }

  private blit(): void {
    const p = prepCanvas(this.canvas);
    if (!p) return;
    const { ctx, w, h: hh, col } = p;
    ctx.fillStyle = col("--sunken");
    ctx.fillRect(0, 0, w, hh);
    if (this.img) {
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(this.img as CanvasImageSource, 0, 0, w, hh);
    }
    const ticks = niceTicks(0, this.fMax, 5);
    this.axis.replaceChildren(
      ...ticks.map((f) => h("span", { style: `left:${(f / (this.fMax || 1)) * 100}%` }, formatSI(f, "Hz", { sig: 3, trim: true }))),
    );
  }
}
