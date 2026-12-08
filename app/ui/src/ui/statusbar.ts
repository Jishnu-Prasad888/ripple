// Top status bar: run state, transport buttons, acquisition facts, badges, source.

import { zoomWording } from "../ipc/defaults";
import type { Badge, RunState } from "../ipc/types";
import type { App } from "../state/app";
import { triggerModeText, triggerSummary } from "../state/describe";
import { formatBytes, formatPoints, formatRate } from "../util/si";
import type { Action } from "./actions";
import { h, icon, ICONS, setAttr, setText, toggleClass } from "./dom";

const STATE_TEXT: Record<RunState, string> = {
  stopped: "Stopped",
  running: "Running",
  waiting: "Waiting",
  triggered: "Triggered",
  auto: "Auto",
  roll: "Roll",
  paused: "Paused",
  "single-armed": "Armed",
  disconnected: "Disconnected",
};

const STATE_TONE: Record<RunState, string> = {
  stopped: "stop",
  running: "run",
  waiting: "warn",
  triggered: "run",
  auto: "run",
  roll: "run",
  paused: "paused",
  "single-armed": "warn",
  disconnected: "stop",
};

export class StatusBar {
  readonly el: HTMLElement;
  private state: HTMLElement;
  private stateText: HTMLElement;
  private runBtn: HTMLButtonElement;
  private pauseBtn: HTMLButtonElement;
  private rate: HTMLElement;
  private record: HTMLElement;
  private trig: HTMLElement;
  private history: HTMLElement;
  private rec: HTMLButtonElement;
  private recText: HTMLElement;
  private badges: HTMLElement;
  private source: HTMLElement;
  private sourceDot: HTMLElement;
  private sourceText: HTMLElement;
  private fileChip: HTMLElement;
  private badgeChip: HTMLButtonElement;
  private badgeCount: HTMLElement;
  private views: { el: HTMLButtonElement; on: () => boolean }[] = [];
  private pop: HTMLElement | null = null;
  private current: Badge[] = [];
  private badgeKey = "";
  private fitKey = "";
  private fitLevel = 0;

  constructor(
    private app: App,
    act: (id: string) => Action | undefined,
  ) {
    const run = (id: string) => () => act(id)?.run();
    const btn = (id: string, label: string, ic: string, extra = "") => {
      const a = act(id);
      const keys = a?.keys?.join(" / ");
      return h(
        "button",
        { class: `sb-btn ${extra}`, type: "button", title: keys ? `${label} (${keys})` : label, "aria-label": label, onclick: run(id) },
        icon(ic, 15),
      );
    };
    this.stateText = h("span", { class: "sb-state-text" }, "—");
    this.state = h("div", { class: "sb-state", role: "status", "aria-live": "polite" }, h("span", { class: "sb-led" }), this.stateText);
    this.runBtn = h("button", { class: "sb-btn sb-run", type: "button", title: "Run / stop (R): green while acquiring, red when stopped", "aria-pressed": "false", onclick: run("run-stop") }, h("span", { class: "sb-run-lamp" }), h("span", {}, "Run / Stop"));
    this.pauseBtn = h("button", { class: "sb-btn", type: "button", title: "Pause (Space)", "aria-label": "Pause", onclick: run("pause") }, icon(ICONS.pause, 15));
    const single = h("button", { class: "sb-btn sb-text", type: "button", title: "Single acquisition", onclick: run("single") }, "Single");
    const auto = h("button", { class: "sb-btn sb-text", type: "button", title: "Auto-set (A)", onclick: run("autoset") }, "Auto-set");

    // View switches: the main views one click away, lit while on.
    const view = (id: string, label: string, on: () => boolean) => {
      const a = act(id);
      const keys = a?.keys?.join(" / ");
      const el = h("button", { class: "sb-btn sb-view", type: "button", "aria-pressed": "false", title: keys ? `${a?.title ?? label} (${keys})` : label, onclick: run(id) }, label);
      this.views.push({ el, on });
      return el;
    };
    const s0 = () => app.settings;
    const views = h(
      "div",
      { class: "sb-views", role: "group", "aria-label": "Views" },
      view("fft", "FFT", () => s0().display.fft.enabled),
      view("xy", "XY", () => s0().display.xy),
      view("zoom", "Zoom", () => s0().display.zoom.enabled),
      view("math", "Math", () => s0().math.enabled),
      view("cursors", "Cursors", () => app.view.cursors.mode !== "off"),
    );

    const fact = (label: string, cls: string) => {
      const v = h("span", { class: "sb-v" }, "—");
      return [h("div", { class: `sb-fact ${cls}` }, h("span", { class: "sb-k" }, label), v), v] as const;
    };
    const [rateEl, rate] = fact("Rate", "sb-low");
    const [recEl, record] = fact("Record", "sb-low");
    const [trigEl, trig] = fact("Trigger", "sb-trig");
    this.rate = rate;
    this.record = record;
    this.trig = trig;
    this.history = h("div", { class: "sb-history", hidden: true }, icon(ICONS.history, 14), h("span", { class: "sb-v" }));
    this.recText = h("span", { class: "sb-rec-text" });
    this.rec = h(
      "button",
      { class: "sb-rec", type: "button", hidden: true, title: "Data logger recording: open the logger (Shift+L)", onclick: run("logger") },
      h("span", { class: "sb-rec-dot" }),
      h("span", { class: "sb-rec-label" }, "REC"),
      this.recText,
    );
    this.badges = h("div", { class: "sb-badges", "aria-live": "polite" });
    this.badgeCount = h("span", { class: "sb-chip-n" });
    this.badgeChip = h(
      "button",
      { class: "sb-chip", type: "button", hidden: true, "aria-haspopup": "true", "aria-expanded": "false", onclick: () => this.togglePop() },
      h("span", { class: "sb-chip-dot" }),
      this.badgeCount,
    );
    this.fileChip = h("div", { class: "sb-file", hidden: true, title: "Replaying a saved capture, not live data" }, icon(ICONS.file, 13), h("span", {}, "File"));
    this.sourceDot = h("span", { class: "sb-dot" });
    this.sourceText = h("span", { class: "sb-source-text" });
    // A button: with no scope it opens the "No oscilloscope found" dialog.
    this.source = h("button", { class: "sb-source", type: "button" }, this.sourceDot, this.sourceText);
    this.source.addEventListener("click", run("hardware"));

    this.el = h(
      "header",
      { class: "statusbar" },
      h("div", { class: "sb-brand", "aria-label": "Ripple" }, brandMark(), h("span", {}, "Ripple")),
      this.state,
      h("div", { class: "sb-transport" }, this.runBtn, single, this.pauseBtn, auto),
      views,
      h("div", { class: "sb-facts" }, rateEl, recEl, trigEl, this.history),
      this.rec,
      this.badges,
      this.badgeChip,
      h("div", { class: "sb-spacer" }),
      this.fileChip,
      this.source,
      h(
        "div",
        { class: "sb-tools" },
        btn("screenshot", "Screenshot", ICONS.camera),
        btn("export-svg", "Export SVG", ICONS.vector),
        btn("save", "Save capture", ICONS.save),
        btn("open", "Open capture", ICONS.open),
        h("button", { class: "sb-btn sb-palette", type: "button", title: "Command palette (Ctrl+K)", onclick: run("palette") }, icon(ICONS.search, 14), h("kbd", {}, "Ctrl K")),
        btn("panel", "Control panel", ICONS.panel),
      ),
    );
    app.on((c) => {
      if (c === "status" || c === "settings" || c === "view") this.update();
    });
    new ResizeObserver(() => this.fit(true)).observe(this.el);
    this.update();
  }

  /**
   * Drop lower-priority content until the bar fits, one level at a time:
   * 1 Rate/Record labels, 2 badges collapse into a chip, 3 Trigger label and
   * source name, 4 Rate/Record values, 5 brand name and palette hint.
   * The run state, transport buttons and trigger readout are never hidden.
   */
  private fit(force = false): void {
    const key = [...this.el.querySelectorAll(".sb-v, .sb-source-text, .sb-state-text")].map((e) => e.textContent).join("|") + this.badgeKey;
    if (!force && key === this.fitKey) return;
    const el = this.el;
    if (!el.clientWidth) return;
    this.fitKey = key;
    const MAX = 5;
    let level = 0;
    const apply = (n: number) => {
      for (let i = 1; i <= MAX; i++) toggleClass(el, `fit-${i}`, i <= n);
    };
    apply(0);
    while (level < MAX && el.scrollWidth > el.clientWidth + 1) apply(++level);
    if (level !== this.fitLevel) {
      this.fitLevel = level;
      this.syncChip();
    }
  }

  private collapsed(): boolean {
    return this.fitLevel >= 2 && this.current.length > 0;
  }

  private syncChip(): void {
    const all = this.current;
    this.badgeChip.hidden = !(this.fitLevel >= 2 && all.length > 0);
    if (!all.length) this.closePop();
    const worst = all.some((b) => b.level === "error") ? "error" : all.some((b) => b.level === "warn") ? "warn" : "info";
    setAttr(this.badgeChip, "data-level", worst);
    setText(this.badgeCount, String(all.length));
    const summary = all.map((b) => b.text).join("\n");
    this.badgeChip.title = summary;
    setAttr(this.badgeChip, "aria-label", `${all.length} notice${all.length === 1 ? "" : "s"}: ${summary}`);
    if (this.pop && !this.collapsed()) this.closePop();
    else if (this.pop) this.fillPop();
  }

  private togglePop(): void {
    if (this.pop) this.closePop();
    else this.openPop();
  }

  private openPop(): void {
    const pop = h("div", { class: "sb-pop", role: "dialog", "aria-label": "Notices" });
    this.pop = pop;
    this.fillPop();
    document.body.append(pop);
    const r = this.badgeChip.getBoundingClientRect();
    const left = Math.max(8, Math.min(r.left, window.innerWidth - pop.offsetWidth - 8));
    pop.style.left = `${left}px`;
    pop.style.top = `${r.bottom + 6}px`;
    setAttr(this.badgeChip, "aria-expanded", "true");
    setTimeout(() => {
      document.addEventListener("pointerdown", this.onOutside, true);
      document.addEventListener("keydown", this.onKey, true);
    });
  }

  private fillPop(): void {
    if (!this.pop) return;
    this.pop.replaceChildren(
      ...this.current.map((b) => h("div", { class: `sb-pop-item badge-${b.level}` }, h("span", { class: "sb-pop-dot" }), h("span", {}, b.text))),
    );
  }

  private closePop(): void {
    if (!this.pop) return;
    this.pop.remove();
    this.pop = null;
    setAttr(this.badgeChip, "aria-expanded", "false");
    document.removeEventListener("pointerdown", this.onOutside, true);
    document.removeEventListener("keydown", this.onKey, true);
  }

  private onOutside = (e: PointerEvent) => {
    const t = e.target as Node;
    if (this.pop?.contains(t) || this.badgeChip.contains(t)) return;
    this.closePop();
  };

  private onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.stopPropagation();
    this.closePop();
    this.badgeChip.focus();
  };

  /** Zoom badges get their wording from hardwareGain and V/div, whatever the backend wrote. */
  private describe(b: Badge): Badge {
    if (b.code !== "zoom-ch1" && b.code !== "zoom-ch2") return b;
    const ch = b.code === "zoom-ch1" ? 0 : 1;
    const c = this.app.settings.channels[ch];
    return { ...b, text: zoomWording(ch, this.app.status.hardwareGain[ch], c.voltsPerDiv, c.probe).long };
  }

  private update(): void {
    const st = this.app.status;
    const s = this.app.settings;
    setText(this.stateText, STATE_TEXT[st.state]);
    setAttr(this.state, "data-tone", STATE_TONE[st.state]);
    const live = !(st.state === "stopped" || st.state === "paused" || st.state === "disconnected");
    toggleClass(this.runBtn, "is-live", live);
    setAttr(this.runBtn, "aria-pressed", live ? "true" : "false");
    for (const v of this.views) {
      const on = v.on();
      toggleClass(v.el, "is-on", on);
      setAttr(v.el, "aria-pressed", on ? "true" : "false");
    }
    toggleClass(this.pauseBtn, "is-on", st.state === "paused");
    setText(this.rate, st.sampleRate ? formatRate(st.sampleRate) : "—");
    setText(this.record, st.recordLength ? `${formatPoints(st.recordLength)}` : "—");
    const t = s.trigger;
    setText(this.trig, `${triggerSummary(s)} · ${triggerModeText(s)}`);
    void t;

    const lg = st.logger ?? null;
    this.rec.hidden = !lg;
    if (lg) {
      setText(this.recText, `${formatBytes(lg.bytes)} · ${formatElapsed(lg.seconds)}`);
      this.rec.title = `Recording to ${lg.path}\nOpen the logger (Shift+L)`;
    }

    const hi = st.history.index;
    this.history.hidden = !(st.state === "paused" && st.history.count > 0);
    const hv = this.history.querySelector(".sb-v");
    if (hv) setText(hv, hi === null ? `${st.history.count} in history` : `${hi + 1} / ${st.history.count}`);
    this.history.title = "Step through history with ← and → while paused";

    // Badges: rebuild only when the set changes.
    const extra: Badge[] = [];
    if (st.perf.lostBlocks > 0 && !st.messages.some((m) => m.code === "lost-samples"))
      extra.push({ level: "error", code: "lost-samples", text: `${st.perf.lostBlocks} blocks lost` });
    // The REC indicator stands in for the logger badge.
    const all = [...st.messages.filter((m) => m.code !== "file-replay" && !(m.code === "logger" && st.logger)), ...extra].map((b) => this.describe(b));
    const key = all.map((b) => `${b.level}:${b.code}:${b.text}`).join("|");
    if (key !== this.badgeKey) {
      this.badgeKey = key;
      this.current = all;
      this.badges.replaceChildren(...all.map((b) => h("span", { class: `badge badge-${b.level}`, title: b.text }, badgeLabel(b))));
      this.syncChip();
    }

    const src = st.source;
    this.fileChip.hidden = src.kind !== "file";
    if (src.kind === "file") this.fileChip.title = `Replaying ${src.file ?? src.name}. Close it from the command palette to go back to live.`;
    toggleClass(this.sourceDot, "ok", src.connected && src.kind !== "none");
    toggleClass(this.source, "missing", src.kind === "none");
    const parts = [src.kind === "simulator" ? "Simulator" : src.kind === "none" ? "No scope" : src.name];
    if (src.kind === "hantek" && src.serial) parts.push(src.serial);
    if (src.firmware && src.kind === "hantek") parts.push(`fw ${src.firmware}`);
    if (src.kind === "file") parts[0] = src.name;
    if (!src.connected && src.kind !== "file" && src.kind !== "none") parts.push("not connected");
    setText(this.sourceText, parts.join(" · "));
    this.source.title = src.kind === "none" ? "No scope connected: click for USB devices and troubleshooting" : [src.name, src.serial && `Serial ${src.serial}`, src.firmware && `Firmware ${src.firmware}`, st.calibrated ? "Calibrated" : "Not calibrated"].filter(Boolean).join("\n");
    this.fit();
  }
}

function badgeLabel(b: Badge): string {
  switch (b.code) {
    case "clip-ch1":
      return "CH1 clipping";
    case "clip-ch2":
      return "CH2 clipping";
    case "zoom-ch1":
    case "zoom-ch2":
      return b.text.split(":")[0] ?? b.text;
    case "lost-samples":
      return "Lost samples";
    case "disconnected":
      return "Disconnected";
    case "no-device":
      return "No scope found";
    case "uncalibrated":
      return "Uncalibrated";
    case "rate-limited":
      return "Rate capped";
    case "ets":
      // The engine says how filled the phase bins are; show it while filling.
      return [b.text.match(/ETS ×\d+/)?.[0] ?? "ETS", b.text.match(/\d+\s*%/)?.[0]].filter(Boolean).join(" ");
    case "mask-fail":
      return "Mask fail";
    case "decode-error":
      return "Decode error";
    default:
      return b.text.length > 28 ? `${b.text.slice(0, 27)}…` : b.text;
  }
}

/** "12 s", "4:05", "1:02:03". */
export function formatElapsed(sec: number): string {
  const t = Math.max(0, Math.floor(sec));
  const h = Math.floor(t / 3600);
  const m = Math.floor((t % 3600) / 60);
  const s = t % 60;
  if (h) return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  if (m) return `${m}:${String(s).padStart(2, "0")}`;
  return `${s} s`;
}

function brandMark(): SVGSVGElement {
  // One period of a damped ripple.
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 16");
  svg.setAttribute("width", "20");
  svg.setAttribute("height", "14");
  svg.setAttribute("aria-hidden", "true");
  const p = document.createElementNS(ns, "path");
  p.setAttribute("d", "M1 8 C3 1, 5 1, 7 8 S11 14, 13 8 S16 4, 18 8 S21 10, 23 8");
  p.setAttribute("fill", "none");
  p.setAttribute("stroke", "currentColor");
  p.setAttribute("stroke-width", "2");
  p.setAttribute("stroke-linecap", "round");
  svg.append(p);
  return svg;
}
