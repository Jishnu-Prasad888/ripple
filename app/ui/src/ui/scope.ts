// The waveform view: WebGL canvas + 2D overlay, render scheduling, pointer
// interaction (wheel, drag, double-click), and the debug overlay.

import { FrameFlag } from "../ipc/types";
import { computeLayout, detailWindow, inside, mainWindow, screenSpan, xToWin, yToVolts, channelScale, type Layout } from "../render/layout";
import { Overlay, type Hit } from "../render/overlay";
import { PerfStats } from "../render/perf";
import { Renderer } from "../render/renderer";
import type { App, Change } from "../state/app";
import { field } from "../state/fields";
import { formatCount } from "../util/si";
import { h, setText } from "./dom";
import { openNumberEditor } from "./numedit";

type Drag =
  | { kind: "trigger-level" }
  | { kind: "trigger-pos"; startX: number; startPos: number }
  | { kind: "offset"; ch: number; startY: number; startOffset: number }
  | { kind: "pan"; startX: number; startY: number; startDelay: number; startOffsets: [number, number]; ch: number; axis: "x" | "y" | null; xy: boolean; zoom: boolean; startCenter: number }
  | { kind: "cursor"; which: "t0" | "t1" | "v0" | "v1" }
  | { kind: "zoom-move"; startX: number; startCenter: number }
  | { kind: "zoom-edge" };

export class ScopeView {
  readonly el: HTMLDivElement;
  readonly glCanvas: HTMLCanvasElement;
  readonly overlayCanvas: HTMLCanvasElement;
  private renderer: Renderer | null = null;
  private overlay: Overlay;
  private perf = new PerfStats();
  private perfEl: HTMLDivElement;
  private perfRows: Record<string, HTMLElement> = {};
  private layout: Layout | null = null;
  private cssW = 0;
  private cssH = 0;
  private dpr = 1;
  private raf = 0;
  private needOverlay = true;
  private lastRollFlag = false;
  private drag: Drag | null = null;
  private wheelAcc = 0;
  private perfTimer: ReturnType<typeof setInterval> | null = null;
  private glError: string | null = null;

  /** Opens a control-panel section (set by main.ts); readout tiles link to it. */
  onReveal: ((section: string) => void) | null = null;

  constructor(private app: App) {
    this.glCanvas = h("canvas", { class: "scope-gl", "aria-hidden": "true" });
    this.overlayCanvas = h("canvas", {
      class: "scope-overlay",
      role: "img",
      "aria-label": "Oscilloscope waveform display. Wheel changes time per division, Shift+wheel volts per division, drag to move.",
      tabindex: "-1",
    });
    this.perfEl = h("div", { class: "perf-overlay", hidden: true, "aria-live": "off" });
    for (const [k, label] of [
      ["fps", "UI fps"],
      ["ms", "Frame time"],
      ["worst", "Worst (5 s)"],
      ["gap", "Max frame gap (5 s)"],
      ["engine", "Engine fps"],
      ["recv", "Frames in / s"],
      ["proc", "Processing"],
      ["fill", "Buffer fill"],
      ["lost", "Lost blocks"],
      ["size", "Frame size"],
      ["backend", "Backend"],
    ] as const) {
      const v = h("span", { class: "perf-v" }, "—");
      this.perfRows[k] = v;
      this.perfEl.append(h("div", { class: "perf-row" }, h("span", { class: "perf-k" }, label), v));
    }
    this.el = h("div", { class: "scope" }, this.glCanvas, this.overlayCanvas, this.perfEl);
    this.overlay = new Overlay(this.overlayCanvas);
    try {
      this.renderer = new Renderer(this.glCanvas);
    } catch (e) {
      this.glError = String(e);
    }
    this.glCanvas.addEventListener("webglcontextlost", (e) => e.preventDefault());
    this.glCanvas.addEventListener("webglcontextrestored", () => {
      this.renderer = new Renderer(this.glCanvas);
      this.request(true);
    });

    new ResizeObserver((entries) => {
      const r = entries[0]?.contentRect;
      if (!r) return;
      this.cssW = r.width;
      this.cssH = r.height;
      this.resize();
    }).observe(this.el);
    window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`).addEventListener("change", () => this.resize());

    app.on((c) => this.onChange(c));
    this.bindPointer();
  }

  private onChange(c: Change): void {
    if (c === "frame") {
      this.perf.frame(performance.now());
      const f = this.app.frame;
      const roll = f ? (f.flags & FrameFlag.ROLL) !== 0 : false;
      // Overlay content that depends on the frame itself.
      const s = this.app.settings;
      const a = s.analysis;
      // Frame-dependent overlay content: tracking cursors, spectrum peaks, decoder lanes, histogram, eye.
      const needs =
        this.app.view.cursors.mode === "track" ||
        s.display.fft.enabled ||
        roll !== this.lastRollFlag ||
        s.decoders.some((d) => d.enabled) ||
        a.histogram.enabled ||
        a.eye.enabled ||
        a.mask.enabled;
      this.lastRollFlag = roll;
      this.request(needs);
      return;
    }
    if (c === "settings") this.layout = null;
    if (c === "view") this.perfEl.hidden = !this.app.view.overlay;
    if (c === "view") this.syncPerfTimer();
    this.request(true);
  }

  private syncPerfTimer(): void {
    if (this.app.view.overlay && !this.perfTimer) {
      this.perfTimer = setInterval(() => this.updatePerf(), 250);
      this.updatePerf();
    } else if (!this.app.view.overlay && this.perfTimer) {
      clearInterval(this.perfTimer);
      this.perfTimer = null;
    }
  }

  private resize(): void {
    this.dpr = window.devicePixelRatio || 1;
    const w = Math.max(1, Math.round(this.cssW * this.dpr));
    const hh = Math.max(1, Math.round(this.cssH * this.dpr));
    for (const c of [this.glCanvas, this.overlayCanvas]) {
      if (c.width !== w) c.width = w;
      if (c.height !== hh) c.height = hh;
    }
    this.layout = null;
    const l = this.getLayout();
    this.app.setColumns(l.yt.w);
    this.request(true);
  }

  getLayout(): Layout {
    if (!this.layout) this.layout = computeLayout(this.cssW, this.cssH, this.dpr, this.app.settings);
    return this.layout;
  }

  /** Schedule a redraw on the next animation frame. */
  request(overlay = false): void {
    if (overlay) this.needOverlay = true;
    if (this.raf) return;
    this.raf = requestAnimationFrame((t) => this.frameCb(t));
  }

  private frameCb(_t: number): void {
    this.raf = 0;
    if (this.cssW < 2 || this.cssH < 2) return;
    const t0 = performance.now();
    const app = this.app;
    const l = this.getLayout();
    if (this.renderer) {
      this.renderer.draw({ settings: app.settings, frame: app.frame, view: app.view, palette: app.palette, layout: l, now: t0, extras: app.extras });
    }
    if (this.needOverlay) {
      this.needOverlay = false;
      this.drawOverlay(l);
    }
    const t1 = performance.now();
    this.perf.draw(t1, t1 - t0);
  }

  private drawOverlay(l: Layout): void {
    const app = this.app;
    const r = this.renderer;
    if (!r) {
      const ctx = this.overlayCanvas.getContext("2d");
      if (ctx) {
        ctx.clearRect(0, 0, l.width, l.height);
        ctx.fillStyle = app.palette.error;
        ctx.font = `${14 * l.dpr}px sans-serif`;
        ctx.fillText(`Waveform display unavailable: ${this.glError ?? "WebGL2 missing"}`, 20 * l.dpr, 30 * l.dpr);
      }
      return;
    }
    this.overlay.draw({
      settings: app.settings,
      status: app.status,
      frame: app.frame,
      view: app.view,
      palette: app.palette,
      layout: l,
      spectrum: r.spectrum,
      sampleAt: (ch, t) => r.sampleAt(app.frame, ch, t),
      extras: app.extras,
      sigrok: app.sigrok,
      mask: app.maskCounts,
      maskFailColumns: r.maskFailColumns,
    });
  }

  private updatePerf(): void {
    const s = this.perf.summary(performance.now());
    const st = this.app.status;
    const set = (k: string, v: string) => {
      const el = this.perfRows[k];
      if (el) setText(el, v);
    };
    set("fps", s.fps.toFixed(0));
    set("ms", `${s.avgMs.toFixed(2)} ms`);
    set("worst", `${s.worstMs.toFixed(2)} ms`);
    set("gap", `${s.worstGapMs.toFixed(0)} ms`);
    set("engine", st.perf.engineFps.toFixed(0));
    set("recv", s.frameFps.toFixed(0));
    set("proc", `${st.perf.processingMs.toFixed(2)} ms`);
    set("fill", `${(st.perf.bufferFill * 100).toFixed(1)} %`);
    set("lost", `${st.perf.lostBlocks} (${formatCount(st.perf.lostBytes)} B)`);
    set("size", this.app.frame ? `${(this.app.frame.byteLength / 1024).toFixed(1)} KiB` : "—");
    set("backend", this.app.backend.kind === "mock" ? "mock (browser)" : "Tauri");
    this.perfRows.lost?.classList.toggle("bad", st.perf.lostBlocks > 0);
    this.perfRows.worst?.classList.toggle("bad", s.worstMs > 16);
  }

  // ---- interaction ----

  private toDevice(e: MouseEvent): { x: number; y: number } {
    const r = this.overlayCanvas.getBoundingClientRect();
    return { x: (e.clientX - r.left) * this.dpr, y: (e.clientY - r.top) * this.dpr };
  }

  private bindPointer(): void {
    const c = this.overlayCanvas;
    c.addEventListener("wheel", (e) => this.onWheel(e), { passive: false });
    c.addEventListener("pointerdown", (e) => this.onDown(e));
    c.addEventListener("pointermove", (e) => this.onMove(e));
    c.addEventListener("pointerup", (e) => this.onUp(e));
    c.addEventListener("pointercancel", (e) => this.onUp(e));
    c.addEventListener("dblclick", (e) => this.onDblClick(e));
  }

  private onWheel(e: WheelEvent): void {
    e.preventDefault();
    const raw = e.deltaY !== 0 ? e.deltaY : e.deltaX;
    // Line/page deltas are one notch; pixel deltas (trackpads) accumulate.
    const delta = e.deltaMode === 0 ? raw : Math.sign(raw) * 100;
    this.wheelAcc += delta;
    if (Math.abs(this.wheelAcc) < 50) return;
    const dir = this.wheelAcc > 0 ? 1 : -1; // scroll down = zoom out
    this.wheelAcc = 0;
    const p = this.toDevice(e);
    const hit = this.overlay.hitTest(p.x, p.y);
    const app = this.app;
    if (hit && hit.kind === "readout" && hit.field) {
      const f = field(hit.field);
      if (f) app.update((s) => f.step(s, hit.field === "level" || hit.field === "delay" ? -dir : dir));
      return;
    }
    const l = this.getLayout();
    if (inside(l.fft, p.x, p.y) || inside(l.eye, p.x, p.y)) return;
    const inZoom = !!l.zoom && (inside(l.zoom, p.x, p.y) || inside(l.lanes[0], p.x, p.y) || inside(l.lanes[1], p.x, p.y));
    if (inZoom && !e.shiftKey) {
      // Over the magnified view the wheel changes the zoom factor (scroll down = less zoom).
      const f = field("zoom-factor");
      if (f) app.update((s) => f.step(s, -dir));
      return;
    }
    if (e.shiftKey) {
      const f = field(`vpd:${app.view.selected}`);
      if (f) app.update((s) => f.step(s, dir));
    } else {
      const f = field("tdiv");
      if (f) app.update((s) => f.step(s, dir));
    }
  }

  private onDown(e: PointerEvent): void {
    if (e.button !== 0) return;
    const p = this.toDevice(e);
    const hit = this.overlay.hitTest(p.x, p.y, 2 * this.dpr);
    const app = this.app;
    const s = app.settings;
    const l = this.getLayout();
    if (hit?.kind === "tile") {
      this.onReveal?.(hit.field);
      return;
    }
    let drag: Drag | null = null;
    if (hit) drag = this.dragFromHit(hit, p.y, p.x);
    const inZoom = !!l.zoom && (inside(l.zoom, p.x, p.y) || inside(l.lanes[0], p.x, p.y) || inside(l.lanes[1], p.x, p.y));
    const inLanes = inside(l.lanes[0], p.x, p.y) || inside(l.lanes[1], p.x, p.y);
    if (!drag && (inside(l.yt, p.x, p.y) || inside(l.xy, p.x, p.y) || inZoom || inLanes) && !inside(l.fft, p.x, p.y)) {
      drag = {
        kind: "pan",
        startX: p.x,
        startY: p.y,
        startDelay: s.timebase.delay,
        startOffsets: [s.channels[0].offset, s.channels[1].offset],
        ch: app.view.selected,
        axis: null,
        xy: s.display.xy,
        zoom: inZoom,
        startCenter: s.display.zoom.center,
      };
      if (app.view.selected === 2) drag.startOffsets = [s.math.offset, s.channels[1].offset];
    }
    if (!drag) return;
    this.drag = drag;
    this.overlayCanvas.setPointerCapture(e.pointerId);
    app.updateView((v) => {
      v.dragging = drag.kind === "pan" ? null : drag.kind === "cursor" ? "cursor" : drag.kind === "trigger-pos" ? "trigger-pos" : drag.kind;
    });
  }

  private dragFromHit(hit: Hit, y: number, x: number): Drag | null {
    const s = this.app.settings;
    switch (hit.kind) {
      case "trig-level":
        return { kind: "trigger-level" };
      case "trig-pos":
        return { kind: "trigger-pos", startX: x, startPos: s.trigger.position };
      case "ground": {
        const ch = hit.ch;
        if (ch !== this.app.view.selected) this.app.updateView((v) => (v.selected = ch as 0 | 1 | 2));
        return { kind: "offset", ch, startY: y, startOffset: channelScale(s, ch).offset };
      }
      case "cursor-t0":
        return { kind: "cursor", which: "t0" };
      case "cursor-t1":
        return { kind: "cursor", which: "t1" };
      case "cursor-v0":
        return { kind: "cursor", which: "v0" };
      case "cursor-v1":
        return { kind: "cursor", which: "v1" };
      case "zoom-region":
        return { kind: "zoom-move", startX: x, startCenter: s.display.zoom.center };
      case "zoom-l":
      case "zoom-r":
        return { kind: "zoom-edge" };
      default:
        return null;
    }
  }

  private onMove(e: PointerEvent): void {
    const p = this.toDevice(e);
    const d = this.drag;
    const app = this.app;
    const l = this.getLayout();
    if (!d) {
      const hit = this.overlay.hitTest(p.x, p.y, 2 * this.dpr);
      let cursor = "crosshair";
      if (hit) {
        if (hit.kind === "trig-level" || hit.kind === "ground" || hit.kind === "cursor-v0" || hit.kind === "cursor-v1") cursor = "ns-resize";
        else if (hit.kind === "trig-pos" || hit.kind === "cursor-t0" || hit.kind === "cursor-t1" || hit.kind === "zoom-l" || hit.kind === "zoom-r") cursor = "ew-resize";
        else if (hit.kind === "zoom-region") cursor = "grab";
        else if (hit.kind === "readout") cursor = "text";
        else if (hit.kind === "tile") cursor = "pointer";
      } else if (!inside(l.yt, p.x, p.y) && !inside(l.xy, p.x, p.y) && !inside(l.zoom, p.x, p.y)) cursor = "default";
      if (this.overlayCanvas.style.cursor !== cursor) this.overlayCanvas.style.cursor = cursor;
      return;
    }
    const s = app.settings;
    const r = l.yt;
    switch (d.kind) {
      case "trigger-level": {
        const { vpd, offset } = channelScale(s, s.trigger.source);
        const v = yToVolts(l.detail, vpd, offset, p.y);
        app.update((st) => (st.trigger.level = roundTo(v, vpd / 50)));
        break;
      }
      case "trigger-pos": {
        const pos = d.startPos + (p.x - d.startX) / r.w;
        app.update((st) => (st.trigger.position = Math.min(1, Math.max(0, Math.round(pos * 200) / 200))));
        break;
      }
      case "offset": {
        const { vpd } = channelScale(s, d.ch);
        const dv = ((d.startY - p.y) / (l.detail.h / 8)) * vpd;
        const f = field(`offset:${d.ch}`);
        if (f) app.update((st) => f.set(st, roundTo(d.startOffset + dv, vpd / 25)));
        break;
      }
      case "pan": {
        const dx = p.x - d.startX;
        const dy = p.y - d.startY;
        if (!d.axis) {
          if (Math.hypot(dx, dy) < 4 * this.dpr) return;
          d.axis = Math.abs(dx) > Math.abs(dy) ? "x" : "y";
        }
        if (d.xy) {
          const rr = l.xy ?? r;
          const ch = d.axis === "x" ? 0 : 1;
          const vpd = s.channels[ch].voltsPerDiv;
          const dv = ((d.axis === "x" ? dx : -dy) / (rr.w / 8)) * vpd;
          app.update((st) => (st.channels[ch].offset = roundTo(d.startOffsets[ch] + dv, vpd / 25)));
        } else if (d.axis === "x" && d.zoom) {
          // Dragging the magnified view moves the zoom window under it.
          const span = detailWindow(s).span;
          const dt = (dx / r.w) * span;
          app.update((st) => (st.display.zoom.center = roundTo(d.startCenter - dt, span / 500)));
        } else if (d.axis === "x") {
          const dt = (dx / r.w) * screenSpan(s);
          app.update((st) => (st.timebase.delay = roundTo(d.startDelay - dt, st.timebase.secPerDiv / 50)));
        } else {
          const { vpd } = channelScale(s, d.ch);
          const dv = (-dy / (l.detail.h / 8)) * vpd;
          const start = d.ch === 2 ? d.startOffsets[0] : d.startOffsets[d.ch as 0 | 1];
          const f = field(`offset:${d.ch}`);
          if (f) app.update((st) => f.set(st, roundTo(start + dv, vpd / 25)));
        }
        break;
      }
      case "cursor": {
        const c = app.view.cursors;
        const dr = l.detail;
        app.updateView((v) => {
          if (d.which === "t0" || d.which === "t1") v.cursors.t[d.which === "t0" ? 0 : 1] = xToWin(dr, detailWindow(s), p.x);
          else {
            const { vpd, offset } = channelScale(s, c.channel);
            v.cursors.v[d.which === "v0" ? 0 : 1] = yToVolts(dr, vpd, offset, p.y);
          }
        });
        break;
      }
      case "zoom-move": {
        const span = mainWindow(s).span;
        const dt = ((p.x - d.startX) / r.w) * span;
        app.update((st) => (st.display.zoom.center = roundTo(d.startCenter + dt, span / 2000)));
        break;
      }
      case "zoom-edge": {
        // Resize symmetrically about the zoom centre.
        const mw = mainWindow(s);
        const cx = r.x + ((s.display.zoom.center - mw.left) / mw.span) * r.w;
        const half = Math.max(2 * this.dpr, Math.abs(p.x - cx));
        const factor = Math.min(1000, Math.max(2, r.w / (2 * half)));
        app.update((st) => (st.display.zoom.factor = parseFloat(factor.toPrecision(3))));
        break;
      }
    }
  }

  private onUp(e: PointerEvent): void {
    if (!this.drag) return;
    this.drag = null;
    if (this.overlayCanvas.hasPointerCapture(e.pointerId)) this.overlayCanvas.releasePointerCapture(e.pointerId);
    this.app.updateView((v) => (v.dragging = null));
  }

  private onDblClick(e: MouseEvent): void {
    const p = this.toDevice(e);
    const hit = this.overlay.hitTest(p.x, p.y, 2 * this.dpr);
    if (!hit) return;
    const id = hit.kind === "trig-level" ? "level" : hit.kind === "ground" ? `offset:${hit.ch}` : hit.field;
    if (!id) return;
    const f = field(id);
    if (!f) return;
    const rect = this.overlayCanvas.getBoundingClientRect();
    openNumberEditor({
      x: rect.left + hit.x / this.dpr,
      y: rect.top + hit.y / this.dpr,
      w: hit.w / this.dpr,
      h: hit.h / this.dpr,
      label: f.label,
      unit: f.unit,
      value: f.get(this.app.settings),
      commit: (v) => this.app.update((s) => f.set(s, v)),
    });
  }

  /** Current renderer (for screenshots and tracking readouts). */
  get gl(): Renderer | null {
    return this.renderer;
  }

  get stats(): PerfStats {
    return this.perf;
  }

}

function roundTo(v: number, q: number): number {
  if (!(q > 0)) return v;
  const r = Math.round(v / q) * q;
  return Math.abs(r) < q / 2 ? 0 : parseFloat(r.toPrecision(6));
}
