// Bode plot: sweep the sound card's output through a device under test and
// plot gain (dB) and phase (°) against log frequency as points arrive.

import type { BodePoint, BodeRequest } from "../ipc/types";
import type { App } from "../state/app";
import { bodeCsv, gainAxis, minus3dB } from "../state/tools";
import { formatSI, parseSI } from "../util/si";
import { h, setText } from "./dom";
import { Sheet } from "./sheet";

export class BodeSheet {
  private sheet: Sheet;
  private canvas: HTMLCanvasElement;
  private start: HTMLInputElement;
  private stop: HTMLInputElement;
  private points: HTMLInputElement;
  private amp: HTMLInputElement;
  private device: HTMLSelectElement;
  private runBtn: HTMLButtonElement;
  private csvBtn: HTMLButtonElement;
  private readout: HTMLElement;
  private progress: HTMLElement;
  private hoverX: number | null = null;
  private devicesLoaded = false;
  private req: BodeRequest = { startHz: 20, stopHz: 20000, points: 40, amplitude: 0.5, device: null };

  constructor(private app: App) {
    this.sheet = new Sheet("Bode plot", { cls: "bode" });
    const num = (label: string, value: string, hint: string) => {
      const el = h("input", { class: "field", type: "text", value, spellcheck: "false", "aria-label": label, title: hint });
      return el;
    };
    this.start = num("Start frequency", "20 Hz", "Lowest frequency (SI prefixes work: 20, 1k)");
    this.stop = num("Stop frequency", "20 kHz", "Highest frequency, at most about 0.4 × the sound card's sample rate");
    this.points = num("Points", "40", "Log-spaced points, 2 to 500");
    this.amp = num("Amplitude", "50 %", "Output level, % of the sound card's full scale");
    this.device = h("select", { class: "ctl-select", "aria-label": "Sound-card output" }, h("option", { value: "" }, "Default output"));
    this.runBtn = h("button", { class: "btn-primary", type: "button" }, "Start sweep");
    this.csvBtn = h("button", { class: "btn-ghost", type: "button", disabled: true }, "Copy CSV");
    this.readout = h("div", { class: "bode-readout" });
    this.progress = h("span", { class: "sheet-hint" });
    this.canvas = h("canvas", { class: "bode-plot", role: "img", "aria-label": "Gain and phase against frequency" });
    this.runBtn.addEventListener("click", () => void this.toggleRun());
    this.csvBtn.addEventListener("click", () => void this.copyCsv());
    for (const el of [this.start, this.stop, this.points, this.amp]) {
      el.addEventListener("keydown", (e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          void this.toggleRun();
        }
      });
    }
    this.canvas.addEventListener("pointermove", (e) => {
      const r = this.canvas.getBoundingClientRect();
      this.hoverX = e.clientX - r.left;
      this.draw();
    });
    this.canvas.addEventListener("pointerleave", () => {
      this.hoverX = null;
      this.draw();
    });
    const field = (label: string, el: HTMLElement) => h("label", { class: "field-label" }, label, el);
    this.sheet.body.append(
      h(
        "p",
        { class: "sheet-lede" },
        "Wire the sound card's output to the circuit's input and to CH1, and the circuit's output to CH2.",
      ),
      h("div", { class: "bode-form" }, field("Start", this.start), field("Stop", this.stop), field("Points", this.points), field("Amplitude", this.amp)),
      field("Output", this.device),
      this.canvas,
      this.readout,
      h("div", { class: "sheet-actions" }, this.progress, this.csvBtn, this.runBtn),
    );
    app.on((c) => {
      if (!this.sheet.isOpen) return;
      if (c === "status" || c === "theme") this.update();
    });
    new ResizeObserver(() => this.draw()).observe(this.canvas);
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) {
      this.sheet.close();
      return;
    }
    this.sheet.show();
    this.update();
    if (!this.devicesLoaded) void this.loadDevices();
  }

  private async loadDevices(): Promise<void> {
    const list = (await this.app.run("List sound-card outputs", () => this.app.backend.listAudioOutputs())) ?? [];
    this.devicesLoaded = true;
    this.device.replaceChildren(...(list.length ? list : ["Default output"]).map((d, i) => h("option", { value: i === 0 ? "" : d }, i === 0 ? `${d} (default)` : d)));
  }

  private parse(): BodeRequest | null {
    const f = (el: HTMLInputElement) => parseSI(el.value.replace(/hz$/i, "").trim());
    const a = f(this.start);
    const b = f(this.stop);
    const n = Math.round(Number(this.points.value));
    const pct = parseFloat(this.amp.value);
    if (a === null || b === null || !(a > 0) || !(b > a)) {
      this.app.toast("Bode: the start frequency must be above 0 and below the stop frequency", "warn");
      return null;
    }
    if (!(n >= 2 && n <= 500)) {
      this.app.toast("Bode: points must be between 2 and 500", "warn");
      return null;
    }
    const amplitude = Number.isFinite(pct) ? Math.min(1, Math.max(0.01, pct > 1 ? pct / 100 : pct)) : 0.5;
    return { startHz: a, stopHz: b, points: n, amplitude, device: this.device.value || null };
  }

  private async toggleRun(): Promise<void> {
    const st = this.app.status.bode;
    if (st?.running) {
      await this.app.run("Stop sweep", () => this.app.backend.bodeStop());
      return;
    }
    const req = this.parse();
    if (!req) return;
    this.req = req;
    this.start.value = formatSI(req.startHz, "Hz", { sig: 4, trim: true });
    this.stop.value = formatSI(req.stopHz, "Hz", { sig: 4, trim: true });
    this.amp.value = `${Math.round(req.amplitude * 100)} %`;
    await this.app.run("Bode sweep", () => this.app.backend.bodeStart(req));
  }

  private async copyCsv(): Promise<void> {
    const pts = this.app.status.bode?.points ?? [];
    if (!pts.length) return;
    try {
      await navigator.clipboard.writeText(bodeCsv(pts));
      this.app.toast(`Copied ${pts.length} points as CSV`, "ok");
    } catch (e) {
      this.app.toast(`Copy failed: ${String(e)}`, "error");
    }
  }

  private update(): void {
    const st = this.app.status.bode ?? null;
    const running = !!st?.running;
    setText(this.runBtn, running ? "Stop sweep" : "Start sweep");
    this.runBtn.classList.toggle("danger", running);
    this.csvBtn.disabled = !st?.points.length;
    if (st?.error) setText(this.progress, st.error);
    else if (running) setText(this.progress, `Sweeping… ${Math.round(st.progress * 100)} %`);
    else if (st?.points.length) setText(this.progress, `${st.points.length} points`);
    else setText(this.progress, "");
    this.progress.classList.toggle("warn", !!st?.error);
    this.draw();
  }

  private draw(): void {
    const c = this.canvas;
    const dpr = window.devicePixelRatio || 1;
    const cw = c.clientWidth;
    const ch = c.clientHeight;
    if (!cw || !ch) return;
    if (c.width !== Math.round(cw * dpr) || c.height !== Math.round(ch * dpr)) {
      c.width = Math.round(cw * dpr);
      c.height = Math.round(ch * dpr);
    }
    const ctx = c.getContext("2d");
    if (!ctx) return;
    const css = getComputedStyle(document.documentElement);
    const col = (v: string) => css.getPropertyValue(v).trim();
    const pts = this.app.status.bode?.points ?? [];
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, cw, ch);
    const L = 38;
    const R = 34;
    const T = 18;
    const B = 22;
    const w = cw - L - R;
    const hh = ch - T - B;
    ctx.fillStyle = col("--sunken");
    ctx.fillRect(L, T, w, hh);
    const fa = pts[0]?.freq ?? this.req.startHz;
    const fb = Math.max(pts[pts.length - 1]?.freq ?? this.req.stopHz, this.req.stopHz, fa * 1.01);
    const la = Math.log10(Math.min(fa, this.req.startHz));
    const lb = Math.log10(fb);
    const fx = (f: number) => L + ((Math.log10(f) - la) / (lb - la)) * w;
    const { top, bottom } = gainAxis(pts);
    const gy = (g: number) => T + ((top - g) / (top - bottom)) * hh;
    const py = (p: number) => T + ((180 - p) / 360) * hh;
    ctx.font = `500 10px ${col("--mono") || "monospace"}`;
    ctx.lineWidth = 1;
    // Decades and gain lines.
    ctx.strokeStyle = col("--line");
    ctx.fillStyle = col("--text-faint");
    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    for (let d = Math.ceil(la); d <= Math.floor(lb); d++) {
      for (let m = 1; m < 10; m++) {
        const lf = d + Math.log10(m);
        if (lf < la || lf > lb) continue;
        const x = Math.round(L + ((lf - la) / (lb - la)) * w) + 0.5;
        ctx.globalAlpha = m === 1 ? 1 : 0.4;
        ctx.beginPath();
        ctx.moveTo(x, T);
        ctx.lineTo(x, T + hh);
        ctx.stroke();
        ctx.globalAlpha = 1;
        if (m === 1) ctx.fillText(formatSI(10 ** d, "Hz", { sig: 3, trim: true }), x, T + hh + 5);
      }
    }
    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    const step = top - bottom > 60 ? 20 : 10;
    for (let g = bottom; g <= top; g += step) {
      const y = Math.round(gy(g)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(L, y);
      ctx.lineTo(L + w, y);
      ctx.stroke();
      ctx.fillStyle = col("--ch1");
      ctx.fillText(`${g}`, L - 5, y);
    }
    ctx.textAlign = "left";
    ctx.fillStyle = col("--ch2");
    for (const p of [180, 90, 0, -90, -180]) ctx.fillText(`${p}°`, L + w + 5, py(p));
    ctx.fillStyle = col("--text-faint");
    ctx.textAlign = "right";
    ctx.textBaseline = "top";
    ctx.fillText("dB", L - 5, 2);
    ctx.textAlign = "left";
    ctx.fillStyle = col("--ch2");
    ctx.fillText("phase", L + w + 5, 2);
    // −3 dB marker.
    const m3 = minus3dB(pts);
    if (m3) {
      const x = Math.round(fx(m3.freq)) + 0.5;
      ctx.strokeStyle = col("--text-dim");
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(x, T);
      ctx.lineTo(x, T + hh);
      ctx.moveTo(L, Math.round(gy(m3.ref - 3)) + 0.5);
      ctx.lineTo(L + w, Math.round(gy(m3.ref - 3)) + 0.5);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillStyle = col("--text-dim");
      ctx.textAlign = x > L + w - 90 ? "right" : "left";
      ctx.fillText(`−3 dB ${formatSI(m3.freq, "Hz", { sig: 3 })}`, x + (ctx.textAlign === "right" ? -4 : 4), T + 3);
    }
    // Phase then gain, each a line with dots at the measured points.
    const series = (get: (p: BodePoint) => number, y: (v: number) => number, color: string) => {
      ctx.strokeStyle = color;
      ctx.fillStyle = color;
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      pts.forEach((p, i) => (i ? ctx.lineTo(fx(p.freq), y(get(p))) : ctx.moveTo(fx(p.freq), y(get(p)))));
      ctx.stroke();
      for (const p of pts) {
        ctx.beginPath();
        ctx.arc(fx(p.freq), y(get(p)), 2, 0, Math.PI * 2);
        ctx.fill();
      }
    };
    ctx.save();
    ctx.beginPath();
    ctx.rect(L, T, w, hh);
    ctx.clip();
    series((p) => p.phaseDeg, py, col("--ch2"));
    series((p) => p.gainDb, gy, col("--ch1"));
    ctx.restore();
    if (!pts.length) {
      ctx.fillStyle = col("--text-faint");
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.font = `500 12px ${col("--ui") || "sans-serif"}`;
      ctx.fillText(this.app.status.bode?.running ? "Waiting for the first point…" : "Start a sweep to plot gain and phase", L + w / 2, T + hh / 2);
    }
    // Cursor: nearest point to the pointer.
    let text = "";
    if (this.hoverX !== null && pts.length) {
      let best = pts[0] as BodePoint;
      for (const p of pts) if (Math.abs(fx(p.freq) - this.hoverX) < Math.abs(fx(best.freq) - this.hoverX)) best = p;
      const x = Math.round(fx(best.freq)) + 0.5;
      ctx.strokeStyle = col("--text");
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(x, T);
      ctx.lineTo(x, T + hh);
      ctx.stroke();
      text = `${formatSI(best.freq, "Hz", { sig: 4 })}   gain ${best.gainDb.toFixed(2)} dB   phase ${best.phaseDeg.toFixed(1)}°`;
    } else if (m3) {
      text = `−3 dB at ${formatSI(m3.freq, "Hz", { sig: 4 })} (from ${m3.ref.toFixed(2)} dB at the start)`;
    } else if (pts.length) {
      text = "Point at the plot to read a frequency.";
    }
    setText(this.readout, text);
  }
}
