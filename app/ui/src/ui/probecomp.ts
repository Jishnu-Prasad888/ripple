// Probe compensation helper: watch the calibration square wave on a channel
// and say whether the ×10 probe's trimmer needs turning, with the three
// textbook shapes for reference.

import { findSection } from "../ipc/frame";
import { SectionKind } from "../ipc/types";
import type { App } from "../state/app";
import { probeCompShape, type CompVerdict } from "../state/tools";
import { formatSI } from "../util/si";
import { h, setText, toggleClass } from "./dom";
import { Sheet } from "./sheet";

const SHAPES: Record<Exclude<CompVerdict, "unknown">, { title: string; path: string; hint: string }> = {
  under: { title: "Under-compensated", path: "M4 40 L4 30 C8 14 14 10 30 10 L30 40 C34 40 34 40 56 40 L56 30 C60 14 66 10 82 10 L82 40", hint: "Rounded leading corners: turn the trimmer the other way." },
  good: { title: "Compensated", path: "M4 40 L4 10 L30 10 L30 40 L56 40 L56 10 L82 10 L82 40", hint: "Square corners and flat tops. Leave it here." },
  over: { title: "Over-compensated", path: "M4 40 L4 4 C6 9 10 10 30 10 L30 40 L56 40 L56 4 C58 9 62 10 82 10 L82 40", hint: "Spiky leading edges: turn the trimmer back." },
};

const NS = "http://www.w3.org/2000/svg";

function shapeSvg(path: string): SVGSVGElement {
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 86 46");
  svg.setAttribute("aria-hidden", "true");
  const p = document.createElementNS(NS, "path");
  p.setAttribute("d", path);
  p.setAttribute("fill", "none");
  p.setAttribute("stroke", "currentColor");
  p.setAttribute("stroke-width", "2");
  p.setAttribute("stroke-linejoin", "round");
  svg.append(p);
  return svg;
}

export class ProbeCompSheet {
  private sheet: Sheet;
  private ch: 0 | 1 = 1;
  private cards: Record<string, HTMLElement> = {};
  private verdict: HTMLElement;
  private detail: HTMLElement;
  private chBtns: HTMLButtonElement[];
  private last = 0;
  private smooth: number | null = null;

  constructor(private app: App) {
    this.sheet = new Sheet("Probe compensation", { cls: "probecomp" });
    this.chBtns = ([0, 1] as const).map((c) =>
      h("button", { class: "seg-btn", type: "button", role: "radio", onclick: () => ((this.ch = c), (this.smooth = null), this.update(true)) }, `CH${c + 1}`),
    );
    const shapes = h(
      "div",
      { class: "pc-shapes" },
      ...(["under", "good", "over"] as const).map((k) => {
        const el = h("div", { class: `pc-shape pc-${k}` }, shapeSvg(SHAPES[k].path), h("span", {}, SHAPES[k].title));
        this.cards[k] = el;
        return el;
      }),
    );
    this.verdict = h("p", { class: "pc-verdict", role: "status", "aria-live": "polite" });
    this.detail = h("p", { class: "ctl-note pc-detail" });
    const setup = h("button", { class: "btn-ghost", type: "button", title: "1 kHz calibration output, ×10 probe, 200 µs/div, trigger and overshoot on this channel" }, "Set up the scope");
    setup.addEventListener("click", () => this.setUp());
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "Hook the ×10 probe to the scope's calibration terminal and turn its trimmer until the square wave's corners are square."),
      h("div", { class: "cap-tools" }, h("div", { class: "seg", role: "radiogroup", "aria-label": "Channel" }, ...this.chBtns), setup),
      shapes,
      this.verdict,
      this.detail,
    );
    app.on((c) => {
      if (!this.sheet.isOpen) return;
      if (c === "frame") {
        const now = performance.now();
        if (now - this.last < 200) return;
        this.last = now;
        this.update(false);
      } else if (c === "settings") this.update(true);
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) {
      this.sheet.close();
      return;
    }
    // Default to the channel that has a ×10 probe.
    const s = this.app.settings;
    this.ch = s.channels[1].probe === 10 && s.channels[0].probe !== 10 ? 1 : s.channels[0].probe === 10 ? 0 : (this.app.view.selected === 1 ? 1 : 0);
    this.smooth = null;
    this.sheet.show();
    this.update(true);
  }

  /** A sensible view of the 1 kHz calibration square wave on the chosen channel. */
  private setUp(): void {
    const ch = this.ch;
    this.app.update((s) => {
      s.calOutputHz = 1000;
      const c = s.channels[ch];
      if (c.probe !== 10) {
        c.voltsPerDiv *= 10 / c.probe;
        c.offset *= 10 / c.probe;
        c.probe = 10;
      }
      c.enabled = true;
      c.coupling = "dc";
      // The calibration square wave is about 2 V: 0.5 V/div shows its corners clearly.
      c.voltsPerDiv = 0.5;
      c.offset = -1;
      s.timebase.secPerDiv = 200e-6;
      s.trigger.source = ch;
      s.trigger.type = "edge";
      if (!s.measurements.some((m) => m.kind === "overshoot" && m.channel === ch) && s.measurements.length < 8) s.measurements.push({ kind: "overshoot", channel: ch });
    });
  }

  private update(force: boolean): void {
    const app = this.app;
    this.chBtns.forEach((b, i) => {
      toggleClass(b, "on", i === this.ch);
      b.setAttribute("aria-checked", i === this.ch ? "true" : "false");
    });
    const f = app.frame;
    const sec = f ? findSection(f, SectionKind.Trace, this.ch) : null;
    let verdict: CompVerdict = "unknown";
    let small = false;
    if (f && sec && sec.count === f.columns * 2 && app.settings.channels[this.ch].enabled) {
      const n = f.columns;
      const mid = new Float32Array(n);
      for (let i = 0; i < n; i++) mid[i] = ((f.data[sec.offset + i] as number) + (f.data[sec.offset + n + i] as number)) / 2;
      const r = probeCompShape(mid, n);
      // A corner of a few % needs a wave at least two divisions tall to see.
      let lo = Infinity;
      let hi = -Infinity;
      for (let i = 0; i < n; i++) if (Number.isFinite(mid[i] as number)) ((lo = Math.min(lo, mid[i] as number)), (hi = Math.max(hi, mid[i] as number)));
      small = hi - lo < 2 * app.settings.channels[this.ch].voltsPerDiv;
      if (r.verdict !== "unknown" && !small) {
        // Smooth over a few updates so the verdict does not flicker on noise.
        this.smooth = this.smooth === null || force ? r.tilt : this.smooth * 0.6 + r.tilt * 0.4;
        verdict = this.smooth > 2.5 ? "over" : this.smooth < -2.5 ? "under" : "good";
      }
    }
    for (const [k, el] of Object.entries(this.cards)) toggleClass(el, "on", k === verdict);
    const probe = app.settings.channels[this.ch].probe;
    if (verdict === "unknown" && small) {
      setText(this.verdict, `Make the wave on CH${this.ch + 1} taller.`);
      setText(this.detail, "Use a smaller V/div so it spans at least two divisions, or press Set up the scope.");
    } else if (verdict === "unknown") {
      setText(this.verdict, `No square wave on CH${this.ch + 1} yet.`);
      setText(this.detail, `Connect the probe tip to the calibration terminal (${formatSI(app.settings.calOutputHz, "Hz", { sig: 3, trim: true })}) and show two or three periods.`);
    } else {
      const sh = SHAPES[verdict];
      setText(this.verdict, `CH${this.ch + 1}: ${sh.title.toLowerCase()}`);
      const ov = app.status.measurements.find((m) => m.kind === "overshoot" && m.channel === this.ch)?.value;
      const tilt = `${(this.smooth ?? 0) >= 0 ? "+" : "−"}${Math.abs(this.smooth ?? 0).toFixed(1)} % corner`;
      setText(this.detail, `${sh.hint} ${tilt}${ov !== null && ov !== undefined ? `, overshoot ${ov.toFixed(1)} %` : ""}.${probe !== 10 ? " This channel is set to a ×1 probe." : ""}`);
    }
    this.verdict.dataset.verdict = verdict;
  }
}
