// Right-hand control panel: Channels, Timebase, Trigger, Measure, Display, Math, References.

import { MEASURE_INFO, MEMORY_DEPTHS, SAMPLE_RATES, zoomWording } from "../ipc/defaults";
import { MEASURE_KINDS, REF_SLOTS, type MeasureChannel, type MeasureKind } from "../ipc/types";
import { mathLabel } from "../render/overlay";
import type { App } from "../state/app";
import { formatPoints, formatRate, formatScale } from "../util/si";
import type { Action } from "./actions";
import { group, segmented, select, stepper, toggle, type Control } from "./controls";
import { h, icon, ICONS, setText, toggleClass } from "./dom";

export class ControlPanel {
  readonly el: HTMLElement;
  private controls: Control[] = [];
  private dynamic: (() => void)[] = [];

  constructor(
    private app: App,
    private act: (id: string) => Action | undefined,
  ) {
    const body = h("div", { class: "panel-scroll" });
    this.el = h("aside", { class: "panel", "aria-label": "Controls" }, body);
    body.append(
      this.section("channels", "Channels", this.channels()),
      this.section("timebase", "Timebase", this.timebase()),
      this.section("trigger", "Trigger", this.trigger()),
      this.section("measure", "Measure", this.measure()),
      this.section("display", "Display", this.display()),
      this.section("math", "Math", this.math(), "var(--math)"),
      this.section("refs", "References", this.refs(), "var(--ref)"),
      h(
        "div",
        { class: "panel-footer" },
        h("button", { class: "btn-ghost", type: "button", onclick: () => act("calibration")?.run() }, icon(ICONS.wand, 14), "Calibrate…"),
        h("button", { class: "btn-ghost", type: "button", onclick: () => act("captures")?.run() }, icon(ICONS.folder, 14), "Captures…"),
        h("button", { class: "btn-ghost", type: "button", onclick: () => act("help")?.run() }, icon(ICONS.keyboard, 14), "Shortcuts"),
      ),
    );
    app.on((c) => {
      if (c === "settings" || c === "status" || c === "view" || c === "theme") this.update();
    });
    this.update();
  }

  private update(): void {
    toggleClass(this.el, "closed", !this.app.view.panelOpen);
    this.el.toggleAttribute("inert", !this.app.view.panelOpen);
    for (const c of this.controls) c.update();
    for (const d of this.dynamic) d();
  }

  private add<T extends Control>(c: T): T {
    this.controls.push(c);
    return c;
  }

  private section(id: string, title: string, content: HTMLElement, accent?: string): HTMLElement {
    const bodyId = `sec-${id}`;
    const head = h(
      "button",
      { class: "sec-head", type: "button", "aria-controls": bodyId },
      h("span", { class: "sec-chev" }, icon(ICONS.chevron, 12)),
      h("span", { class: "sec-title" }, title),
    );
    const inner = h("div", { class: "sec-inner" }, content);
    const body = h("div", { class: "sec-body", id: bodyId }, inner);
    const sec = h("section", { class: "sec" }, head, body);
    if (accent) sec.style.setProperty("--sec-accent", accent);
    head.addEventListener("click", () => this.app.updateView((v) => (v.collapsed[id] = !v.collapsed[id])));
    this.dynamic.push(() => {
      const closed = !!this.app.view.collapsed[id];
      toggleClass(sec, "collapsed", closed);
      head.setAttribute("aria-expanded", closed ? "false" : "true");
    });
    return sec;
  }

  private channels(): HTMLElement {
    const app = this.app;
    const cards = ([0, 1] as const).map((ch) => {
      const c = () => app.settings.channels[ch];
      const on = this.add(toggle(`CH${ch + 1} on`, () => c().enabled, (v) => app.update((s) => (s.channels[ch].enabled = v)), { compact: true }));
      const head = h(
        "div",
        { class: "ch-head" },
        h("button", { class: "ch-name", type: "button", title: `Select CH${ch + 1} for wheel and arrow keys`, onclick: () => app.updateView((v) => (v.selected = ch)) }, h("span", { class: "ch-key" }), `CH${ch + 1}`),
        h("span", { class: "ch-gain" }),
        on.el,
      );
      const body = group("ch-body", [
        this.add(
          stepper(app, `vpd:${ch}`, "Scale", {
            hint: () => (app.status.digitalZoom[ch] ? `digital zoom ${zoomWording(ch, app.status.hardwareGain[ch], c().voltsPerDiv, c().probe).factor}` : null),
          }),
        ),
        this.add(stepper(app, `offset:${ch}`, "Position")),
        this.add(segmented("Coupling", [{ value: "dc", label: "DC" }, { value: "ac", label: "AC" }], () => c().coupling, (v) => app.update((s) => (s.channels[ch].coupling = v)))),
        this.add(segmented("Probe", [{ value: 1, label: "×1" }, { value: 10, label: "×10" }], () => c().probe, (v) => app.update((s) => {
          const cc = s.channels[ch];
          // Keep the on-screen picture: scale V/div and offset with the probe factor.
          const k = v / cc.probe;
          cc.voltsPerDiv *= k;
          cc.offset *= k;
          cc.probe = v;
        }))),
        this.add(toggle("Invert", () => c().invert, (v) => app.update((s) => (s.channels[ch].invert = v)))),
      ]);
      const card = h("div", { class: `ch-card ch${ch + 1}` }, head, body.el);
      card.style.setProperty("--ch", `var(--ch${ch + 1})`);
      const gain = head.querySelector(".ch-gain") as HTMLElement;
      this.dynamic.push(() => {
        toggleClass(card, "off", !c().enabled);
        toggleClass(card, "selected", app.view.selected === ch);
        const g = app.status.hardwareGain[ch];
        setText(gain, app.status.source.kind === "none" ? "" : `gain ×${g}`);
        gain.title = app.status.digitalZoom[ch] ? zoomWording(ch, g, c().voltsPerDiv, c().probe).long : `Hardware gain ×${g}: native range for this V/div`;
        toggleClass(gain, "zoom", app.status.digitalZoom[ch]);
      });
      return card;
    });
    return h("div", { class: "ch-cards" }, ...cards);
  }

  private timebase(): HTMLElement {
    const app = this.app;
    const acq = () => app.settings.acquisition;
    const rates: { value: number | null; label: string }[] = [{ value: null, label: "Auto" }, ...SAMPLE_RATES.map((r) => ({ value: r, label: formatRate(r) }))];
    const depths: { value: number | null; label: string }[] = [{ value: null, label: "Auto (screen)" }, ...MEMORY_DEPTHS.map((d) => ({ value: d, label: `${formatPoints(d)}` }))];
    const avg = this.add(stepper(app, "averages", "Averages"));
    const c = group("ctl-list", [
      this.add(stepper(app, "tdiv", "Time/div")),
      this.add(stepper(app, "delay", "Delay")),
      this.add(select("Sample rate", rates, () => acq().sampleRate, (v) => app.update((s) => (s.acquisition.sampleRate = v)))),
      this.add(select("Memory", depths, () => acq().memoryDepth, (v) => app.update((s) => (s.acquisition.memoryDepth = v)))),
      this.add(
        segmented(
          "Mode",
          [
            { value: "normal", label: "Normal" },
            { value: "average", label: "Avg", title: "Average" },
            { value: "hires", label: "Hi-res", title: "High resolution" },
            { value: "peak", label: "Peak", title: "Peak detect" },
          ],
          () => acq().mode,
          (v) => app.update((s) => (s.acquisition.mode = v)),
        ),
      ),
      avg,
    ]);
    const rateNote = h("p", { class: "ctl-note" });
    this.dynamic.push(() => {
      avg.el.hidden = acq().mode !== "average";
      const st = app.status;
      setText(rateNote, st.sampleRate ? `Running at ${formatRate(st.sampleRate)}, ${formatPoints(st.recordLength)} per record` : "");
    });
    c.el.append(rateNote);
    return c.el;
  }

  private trigger(): HTMLElement {
    const app = this.app;
    const t = () => app.settings.trigger;
    return group("ctl-list", [
      this.add(
        segmented(
          "Mode",
          [
            { value: "auto", label: "Auto" },
            { value: "normal", label: "Normal" },
            { value: "single", label: "Single" },
          ],
          () => t().mode,
          (v) => {
            app.update((s) => (s.trigger.mode = v));
            if (v === "single") app.runControl("single");
          },
        ),
      ),
      this.add(segmented("Source", [{ value: 0, label: "CH1" }, { value: 1, label: "CH2" }], () => t().source, (v) => app.update((s) => (s.trigger.source = v)))),
      this.add(segmented("Edge", [{ value: "rising", label: "↑ Rising" }, { value: "falling", label: "↓ Falling" }], () => t().edge, (v) => app.update((s) => (s.trigger.edge = v)))),
      this.add(stepper(app, "level", "Level")),
      this.add(stepper(app, "hysteresis", "Hysteresis")),
      this.add(stepper(app, "position", "Position")),
    ]).el;
  }

  private measure(): HTMLElement {
    const app = this.app;
    const list = h("ul", { class: "meas-list", "aria-label": "Active measurements" });
    let key = "";
    const kindSel = h("select", { class: "ctl-select", "aria-label": "Measurement" }, ...MEASURE_KINDS.map((k) => h("option", { value: k }, MEASURE_INFO[k].title)));
    const chSel = h("select", { class: "ctl-select narrow", "aria-label": "Channel" }, h("option", { value: "0" }, "CH1"), h("option", { value: "1" }, "CH2"), h("option", { value: "2" }, "Math"));
    const addBtn = h("button", { class: "btn-small", type: "button" }, "Add");
    addBtn.addEventListener("click", () => {
      const kind = kindSel.value as MeasureKind;
      const channel = Number(chSel.value) as MeasureChannel;
      app.update((s) => {
        if (s.measurements.length >= 8) return;
        if (!s.measurements.some((m) => m.kind === kind && m.channel === channel)) s.measurements.push({ kind, channel });
      });
    });
    const stats = this.add(toggle("Statistics", () => app.settings.measureStats, (v) => app.update((s) => (s.measureStats = v))));
    const full = h("p", { class: "ctl-note" }, "Eight measurements at most. Remove one to add another.");
    this.dynamic.push(() => {
      const ms = app.settings.measurements;
      const k = JSON.stringify(ms);
      addBtn.disabled = ms.length >= 8;
      full.hidden = ms.length < 8;
      if (k === key) return;
      key = k;
      list.replaceChildren(
        ...ms.map((m, i) =>
          h(
            "li",
            { class: `meas-item c${m.channel}` },
            h("span", { class: "meas-dot" }),
            h("span", { class: "meas-name" }, MEASURE_INFO[m.kind].title),
            h("span", { class: "meas-ch" }, m.channel === 2 ? "Math" : `CH${m.channel + 1}`),
            h(
              "button",
              { class: "icon-btn", type: "button", "aria-label": `Remove ${MEASURE_INFO[m.kind].title}`, onclick: () => app.update((s) => s.measurements.splice(i, 1)) },
              icon(ICONS.close, 12),
            ),
          ),
        ),
      );
      if (ms.length === 0) list.append(h("li", { class: "meas-empty" }, "No measurements. Pick one below."));
    });
    return h("div", { class: "ctl-list" }, list, h("div", { class: "meas-add" }, kindSel, chSel, addBtn), full, stats.el);
  }

  private display(): HTMLElement {
    const app = this.app;
    const d = () => app.settings.display;
    const fft = () => app.settings.display.fft;
    const fftBox = group("sub-list", [
      this.add(
        segmented(
          "Source",
          [
            { value: 0, label: "CH1" },
            { value: 1, label: "CH2" },
            { value: 2, label: "Math" },
          ],
          () => fft().source,
          (v) => app.update((s) => (s.display.fft.source = v)),
        ),
      ),
      this.add(
        select(
          "Window",
          [
            { value: "hann", label: "Hann" },
            { value: "hamming", label: "Hamming" },
            { value: "blackman", label: "Blackman" },
            { value: "flattop", label: "Flat top" },
            { value: "rect", label: "Rectangular" },
          ],
          () => fft().window,
          (v) => app.update((s) => (s.display.fft.window = v)),
        ),
      ),
      this.add(segmented("Scale", [{ value: "db", label: "dBV" }, { value: "linear", label: "Linear" }], () => fft().scale, (v) => app.update((s) => (s.display.fft.scale = v)))),
      this.add(stepper(app, "fftavg", "Averages")),
    ]);
    const c = group("ctl-list", [
      this.add(
        segmented(
          "Interpolation",
          [
            { value: "sinc", label: "Sinc" },
            { value: "linear", label: "Linear" },
            { value: "dots", label: "Dots" },
          ],
          () => d().interpolation,
          (v) => app.update((s) => (s.display.interpolation = v)),
        ),
      ),
      this.add(stepper(app, "persistence", "Persistence")),
      this.add(toggle("XY mode", () => d().xy, (v) => app.update((s) => (s.display.xy = v)))),
      this.add(toggle("FFT", () => fft().enabled, (v) => app.update((s) => (s.display.fft.enabled = v)))),
    ]);
    c.el.append(fftBox.el);
    this.dynamic.push(() => (fftBox.el.hidden = !fft().enabled));
    c.el.append(
      this.add(segmented("Theme", [{ value: "dark", label: "Dark" }, { value: "light", label: "Light" }], () => app.settings.theme, (v) => app.setTheme(v))).el,
      this.add(stepper(app, "calhz", "Cal output")).el,
    );
    return c.el;
  }

  private math(): HTMLElement {
    const app = this.app;
    const m = () => app.settings.math;
    const cutoff = this.add(stepper(app, "cutoff", "Cutoff"));
    const b = this.add(segmented("B", [{ value: 0, label: "CH1" }, { value: 1, label: "CH2" }], () => m().b, (v) => app.update((s) => (s.math.b = v))));
    const label = h("p", { class: "ctl-note math-label" });
    const c = group("ctl-list", [
      this.add(toggle("Math on", () => m().enabled, (v) => app.update((s) => (s.math.enabled = v)))),
      this.add(
        select(
          "Operation",
          [
            { value: "add", label: "A + B" },
            { value: "sub", label: "A − B" },
            { value: "mul", label: "A × B" },
            { value: "div", label: "A ÷ B" },
            { value: "integrate", label: "∫ A dt" },
            { value: "differentiate", label: "dA/dt" },
            { value: "lowpass", label: "Low-pass A" },
            { value: "highpass", label: "High-pass A" },
          ],
          () => m().op,
          (v) => app.update((s) => (s.math.op = v)),
        ),
      ),
      this.add(segmented("A", [{ value: 0, label: "CH1" }, { value: 1, label: "CH2" }], () => m().a, (v) => app.update((s) => (s.math.a = v)))),
      b,
      cutoff,
      this.add(stepper(app, "vpd:2", "Scale")),
      this.add(stepper(app, "offset:2", "Position")),
    ]);
    c.el.prepend(label);
    this.dynamic.push(() => {
      const op = m().op;
      b.el.hidden = !(op === "add" || op === "sub" || op === "mul" || op === "div");
      cutoff.el.hidden = !(op === "lowpass" || op === "highpass");
      setText(label, m().enabled ? mathLabel(app.settings) : "Off. Combine or filter the channels.");
      toggleClass(label, "off", !m().enabled);
    });
    return c.el;
  }

  private refs(): HTMLElement {
    const app = this.app;
    const rows: HTMLElement[] = [];
    for (let slot = 0; slot < REF_SLOTS; slot++) {
      const info = h("span", { class: "ref-info" });
      const btn = (ch: 0 | 1 | 2, text: string) =>
        h("button", { class: "btn-small", type: "button", title: `Copy ${text} into R${slot + 1}`, onclick: () => this.act(`ref-${slot}-${ch}`)?.run() }, text);
      const mathBtn = btn(2, "M");
      const clear = h("button", { class: "icon-btn", type: "button", "aria-label": `Clear R${slot + 1}`, onclick: () => this.act(`ref-${slot}-clear`)?.run() }, icon(ICONS.close, 12));
      rows.push(h("div", { class: "ref-row" }, h("span", { class: "ref-name" }, `R${slot + 1}`), info, btn(0, "CH1"), btn(1, "CH2"), mathBtn, clear));
      this.dynamic.push(() => {
        const r = app.view.refs[slot];
        setText(info, r ? `${r.label} · ${formatScale(r.voltsPerDiv, "V")}/div` : "Empty");
        toggleClass(info, "empty", !r);
        clear.hidden = !r;
        mathBtn.toggleAttribute("disabled", !app.settings.math.enabled);
      });
    }
    return h("div", { class: "ctl-list" }, ...rows);
  }
}

