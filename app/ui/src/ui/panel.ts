// Right-hand control panel: Channels, Timebase, Trigger, Measure, Display,
// Math, References, Decoders, Analysis, Calibration output.

import { MEASURE_INFO, MEMORY_DEPTHS, SAMPLE_RATES, zoomWording } from "../ipc/defaults";
import { MEASURE_KINDS, REF_SLOTS, type CurveDrive, type DecoderSettings, type DemoPart, type MeasureChannel, type MeasureKind, type TriggerType } from "../ipc/types";
import { mathLabel } from "../render/overlay";
import type { App } from "../state/app";
import { curveText, decoderChannels, decoderColorChannel, decoderName, decoderSummary, sourceName, triggerTypeName } from "../state/describe";
import { Formula, FORMULA_MAX_LEN } from "../state/formula";
import { formatPoints, formatRate, formatScale, formatSI } from "../util/si";
import type { Action } from "./actions";
import { group, segmented, select, stepper, toggle, type Control } from "./controls";
import { sigrokControls } from "./sigrokpanel";
import { h, icon, ICONS, setAttr, setText, toggleClass } from "./dom";

/** Panel pages, in rail order; each holds one or more sections. */
export const PANEL_TABS = [
  { id: "vertical", title: "Vertical", icon: ICONS.vertical, sections: ["channels"] },
  { id: "math", title: "Math", icon: ICONS.sigma, sections: ["math", "refs"] },
  { id: "horizontal", title: "Horizontal", icon: ICONS.horizontal, sections: ["timebase"] },
  { id: "trigger", title: "Trigger", icon: ICONS.trigger, sections: ["trigger"] },
  { id: "measure", title: "Measure", icon: ICONS.measure, sections: ["measure"] },
  { id: "display", title: "Display", icon: ICONS.display, sections: ["display"] },
  { id: "analysis", title: "Analysis", icon: ICONS.analysis, sections: ["analysis"] },
  { id: "decode", title: "Decode", icon: ICONS.decode, sections: ["decoders"] },
  { id: "tools", title: "Tools", icon: ICONS.tools, sections: ["calout", "curve"] },
] as const;

const SECTION_TITLES: Record<string, string> = {
  channels: "Channels",
  math: "Math",
  refs: "References",
  timebase: "Timebase and acquisition",
  trigger: "Trigger",
  measure: "Measurements",
  display: "Display",
  analysis: "Analysis",
  decoders: "Protocol decoders",
  calout: "Calibration output",
  curve: "Component tester",
};

export class ControlPanel {
  readonly el: HTMLElement;
  private controls: Control[] = [];
  private dynamic: (() => void)[] = [];
  private pages = new Map<string, HTMLElement>();
  private tabs = new Map<string, HTMLButtonElement>();
  private title: HTMLElement;
  private body: HTMLElement;

  constructor(
    private app: App,
    private act: (id: string) => Action | undefined,
  ) {
    const content: Record<string, () => HTMLElement> = {
      channels: () => this.channels(),
      math: () => this.math(),
      refs: () => this.refs(),
      timebase: () => this.timebase(),
      trigger: () => this.trigger(),
      measure: () => this.measure(),
      display: () => this.display(),
      analysis: () => this.analysis(),
      decoders: () => this.decoders(),
      calout: () => this.calOutput(),
      curve: () => this.curve(),
    };
    const accents: Record<string, string> = { math: "var(--math)", refs: "var(--ref)" };

    const rail = h("nav", { class: "panel-rail", role: "tablist", "aria-label": "Control pages", "aria-orientation": "vertical" });
    this.title = h("h2", { class: "panel-title" });
    this.body = h("div", { class: "panel-scroll" });
    for (const tab of PANEL_TABS) {
      const page = h("div", { class: "panel-page", role: "tabpanel", id: `page-${tab.id}`, "aria-label": tab.title });
      // The Tools page leads with its tool list; sections are titled when a page holds several blocks.
      if (tab.id === "tools") page.append(this.tools());
      const titled = tab.sections.length > 1 || tab.id === "tools";
      for (const id of tab.sections) page.append(this.section(id, titled ? SECTION_TITLES[id] ?? id : null, (content[id] as () => HTMLElement)(), accents[id]));
      this.pages.set(tab.id, page);
      this.body.append(page);
      const b = h(
        "button",
        { class: "rail-tab", type: "button", role: "tab", "aria-controls": `page-${tab.id}`, "aria-label": tab.title, title: tab.title, onclick: () => this.select(tab.id, true) },
        icon(tab.icon, 18),
        h("span", { class: "rail-label" }, tab.title),
      );
      this.tabs.set(tab.id, b);
      rail.append(b);
    }
    rail.addEventListener("keydown", (e) => this.railKey(e));
    const sheet = h("div", { class: "panel-sheet" }, h("header", { class: "panel-head" }, this.title), this.body);
    this.el = h("aside", { class: "panel", "aria-label": "Controls" }, sheet, rail);
    app.on((c) => {
      if (c === "settings" || c === "status" || c === "view" || c === "theme") this.update();
    });
    this.update();
  }

  private tab(): (typeof PANEL_TABS)[number] {
    return PANEL_TABS.find((t) => t.id === this.app.view.panelTab) ?? PANEL_TABS[0];
  }

  /** Show page `id`; clicking the open page's tab again folds the panel down to its rail. */
  private select(id: string, fromRail = false): void {
    this.app.updateView((v) => {
      if (fromRail && v.panelOpen && v.panelTab === id) v.panelOpen = false;
      else {
        v.panelOpen = true;
        v.panelTab = id;
      }
    });
  }

  private railKey(e: KeyboardEvent): void {
    const keys = ["ArrowDown", "ArrowUp", "Home", "End"];
    if (!keys.includes(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    const ids = PANEL_TABS.map((t) => t.id as string);
    const cur = Math.max(0, ids.indexOf((document.activeElement as HTMLElement | null)?.getAttribute("aria-controls")?.slice(5) ?? this.tab().id));
    const next = e.key === "Home" ? 0 : e.key === "End" ? ids.length - 1 : (cur + (e.key === "ArrowDown" ? 1 : -1) + ids.length) % ids.length;
    const id = ids[next] as string;
    this.select(id);
    this.tabs.get(id)?.focus();
  }

  private update(): void {
    const open = this.app.view.panelOpen;
    const tab = this.tab();
    toggleClass(this.el, "closed", !open);
    for (const [id, page] of this.pages) page.hidden = id !== tab.id;
    for (const [id, b] of this.tabs) {
      const on = open && id === tab.id;
      toggleClass(b, "on", on);
      setAttr(b, "aria-selected", on ? "true" : "false");
      setAttr(b, "tabindex", id === tab.id ? "0" : "-1");
    }
    setText(this.title, tab.title);
    this.body.parentElement?.toggleAttribute("inert", !open);
    for (const c of this.controls) c.update();
    for (const d of this.dynamic) d();
  }

  /** Open the page holding section `id`, scroll the section into view and focus its first control. */
  reveal(id: string): void {
    const tab = PANEL_TABS.find((t) => (t.sections as readonly string[]).includes(id)) ?? PANEL_TABS.find((t) => t.id === id);
    if (!tab) return;
    this.select(tab.id);
    const sec = this.el.querySelector<HTMLElement>(`[data-sec="${id}"]`);
    if (!sec) return;
    sec.scrollIntoView({ block: "start", behavior: "smooth" });
    sec.querySelector<HTMLElement>("[tabindex='0'], button, select")?.focus({ preventScroll: true });
  }

  private add<T extends Control>(c: T): T {
    this.controls.push(c);
    return c;
  }

  /** A section of a page; titled only when the page holds several. */
  private section(id: string, title: string | null, content: HTMLElement, accent?: string): HTMLElement {
    const sec = h("section", { class: "sec", "data-sec": id }, title ? h("h3", { class: "sec-title" }, title) : null, h("div", { class: "sec-body" }, content));
    if (accent) sec.style.setProperty("--sec-accent", accent);
    return sec;
  }

  /** Tools page: the dialogs and sheets that are not settings. */
  private tools(): HTMLElement {
    const item = (id: string, label: string, ic: string, note: string) => {
      const keys = this.act(id)?.keys;
      return h(
        "button",
        { class: "tool-item", type: "button", onclick: () => this.act(id)?.run() },
        h("span", { class: "tool-icon" }, icon(ic, 16)),
        h("span", { class: "tool-text" }, h("span", { class: "tool-name" }, label), h("span", { class: "tool-note" }, note)),
        keys?.length ? h("kbd", {}, keys[0] as string) : null,
      );
    };
    return h(
      "section",
      { class: "sec", "data-sec": "tools" },
      h(
        "div",
        { class: "tool-list" },
        item("calibration", "Calibrate", ICONS.wand, "Measure offsets and gains with the wizard"),
        item("probe-comp", "Probe compensation", ICONS.single, "Adjust a ×10 probe against the square wave"),
        item("bode", "Bode plot", ICONS.bode, "Frequency response through the sound card"),
        item("search", "Search", ICONS.search, "Find edges, runts, glitches and decoded bytes"),
        item("jitter", "Jitter", ICONS.jitter, "Timing histogram of single periods"),
        item("trend", "Trend", ICONS.trend, "Any measurement plotted over time"),
        item("spectrogram", "Spectrogram", ICONS.waterfall, "FFT waterfall, newest at the top"),
        item("logger", "Data logger", ICONS.rec, "Record measurements over time"),
        item("captures", "Captures", ICONS.folder, "Browse saved .ripple captures"),
        item("setups", "Setups", ICONS.layers, "Save and recall instrument settings"),
        item("changes", "Changed settings", ICONS.history, "What differs from the defaults, with reset"),
        item("help", "Keyboard shortcuts", ICONS.keyboard, "Every action and its key"),
      ),
    );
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
    const ets = this.add(stepper(app, "ets", "ETS factor"));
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
            { value: "ets", label: "ETS", title: "Equivalent-time sampling (Shift+E): repetitive signals only" },
          ],
          () => acq().mode,
          (v) => app.update((s) => (s.acquisition.mode = v)),
        ),
      ),
      avg,
      ets,
    ]);
    const etsNote = h("p", { class: "ctl-note" }, "Repetitive signals only: records are interleaved by trigger phase. Needs a stable edge trigger.");
    c.el.append(etsNote);
    const rateNote = h("p", { class: "ctl-note" });
    this.dynamic.push(() => {
      avg.el.hidden = acq().mode !== "average";
      ets.el.hidden = etsNote.hidden = acq().mode !== "ets";
      const st = app.status;
      setText(rateNote, st.sampleRate ? `Running at ${formatRate(st.sampleRate)}, ${formatPoints(st.recordLength)} per record` : "");
    });
    c.el.append(rateNote);
    return c.el;
  }

  private trigger(): HTMLElement {
    const app = this.app;
    const t = () => app.settings.trigger;
    const types: { value: TriggerType; label: string }[] = (["edge", "pulse", "runt", "timeout", "slope", "decode"] as const).map((v) => ({ value: v, label: triggerTypeName(v) }));
    const polarity = (get: () => "positive" | "negative", set: (v: "positive" | "negative") => void) =>
      this.add(segmented("Polarity", [{ value: "positive", label: "+ Positive" }, { value: "negative", label: "− Negative" }], get, set));

    // Fields per type; only the current type's rows are shown.
    const edge = this.add(segmented("Edge", [{ value: "rising", label: "Rising", icon: ICONS.rising }, { value: "falling", label: "Falling", icon: ICONS.falling }], () => t().edge, (v) => app.update((s) => (s.trigger.edge = v))));
    const level = this.add(stepper(app, "level", "Level"));
    const hyst = this.add(stepper(app, "hysteresis", "Hysteresis"));
    const t2 = this.add(stepper(app, "pulse-t2", "Width t2"));
    const pulse = group("sub-list", [
      polarity(() => t().pulse.polarity, (v) => app.update((s) => (s.trigger.pulse.polarity = v))),
      this.add(
        select(
          "Width",
          [
            { value: "lt", label: "Shorter than t1" },
            { value: "gt", label: "Longer than t1" },
            { value: "within", label: "Between t1, t2" },
            { value: "outside", label: "Outside t1, t2" },
          ],
          () => t().pulse.condition,
          (v) => app.update((s) => (s.trigger.pulse.condition = v)),
        ),
      ),
      this.add(stepper(app, "pulse-t1", "Width t1")),
      t2,
    ]);
    const runt = group("sub-list", [
      polarity(() => t().runt.polarity, (v) => app.update((s) => (s.trigger.runt.polarity = v))),
      this.add(stepper(app, "runt-low", "Low threshold")),
      this.add(stepper(app, "runt-high", "High threshold")),
    ]);
    const timeout = group("sub-list", [
      this.add(segmented("Stays", [{ value: "high", label: "High" }, { value: "low", label: "Low" }], () => t().timeout.polarity, (v) => app.update((s) => (s.trigger.timeout.polarity = v)))),
      this.add(stepper(app, "timeout", "For longer than")),
    ]);
    const slope = group("sub-list", [
      this.add(segmented("Edge", [{ value: "rising", label: "Rising", icon: ICONS.rising }, { value: "falling", label: "Falling", icon: ICONS.falling }], () => t().slope.edge, (v) => app.update((s) => (s.trigger.slope.edge = v)))),
      this.add(stepper(app, "slope-low", "Low threshold")),
      this.add(stepper(app, "slope-high", "High threshold")),
      this.add(segmented("Transition", [{ value: "lt", label: "Faster than" }, { value: "gt", label: "Slower than" }], () => t().slope.condition, (v) => app.update((s) => (s.trigger.slope.condition = v)))),
      this.add(stepper(app, "slope-time", "Time")),
    ]);
    const decValue = this.add(stepper(app, "decode-value", "Value"));
    const decNote = h("p", { class: "ctl-note" });
    const decode = group(
      "sub-list",
      [
        this.add(segmented("Lane", [{ value: 0, label: "Lane 1" }, { value: 1, label: "Lane 2" }], () => t().decode.lane, (v) => app.update((s) => (s.trigger.decode.lane = v)))),
        this.add(
          segmented(
            "Match",
            [
              { value: "any", label: "Any item" },
              { value: "value", label: "Value" },
              { value: "error", label: "Error" },
            ],
            () => t().decode.match,
            (v) => app.update((s) => (s.trigger.decode.match = v)),
          ),
        ),
        decValue,
      ],
      [decNote],
    );
    const source = this.add(
      segmented(
        "Source",
        [
          { value: 0, label: "CH1" },
          { value: 1, label: "CH2" },
          { value: 2, label: "Math", title: "Trigger on the math trace" },
        ],
        () => t().source,
        (v) => app.update((s) => (s.trigger.source = v)),
      ),
    );
    const c = group(
      "ctl-list",
      [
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
        this.add(select("Type", types, () => t().type, (v) => app.update((s) => (s.trigger.type = v)))),
        source,
        edge,
        level,
        hyst,
      ],
      [pulse.el, runt.el, timeout.el, slope.el, decode.el],
    );
    this.controls.push(pulse, runt, timeout, slope, decode);
    c.el.append(
      this.add(
        select(
          "Reject",
          [
            { value: "none", label: "None" },
            { value: "hf", label: "HF reject" },
            { value: "lf", label: "LF reject" },
          ],
          () => t().reject,
          (v) => app.update((s) => (s.trigger.reject = v)),
        ),
      ).el,
      this.add(stepper(app, "position", "Position")).el,
    );
    this.dynamic.push(() => {
      const ty = t().type;
      edge.el.hidden = ty !== "edge";
      // Pulse and timeout qualify crossings of the main level; runt and slope have two thresholds of their own.
      level.el.hidden = hyst.el.hidden = !(ty === "edge" || ty === "pulse" || ty === "timeout");
      pulse.el.hidden = ty !== "pulse";
      runt.el.hidden = ty !== "runt";
      timeout.el.hidden = ty !== "timeout";
      slope.el.hidden = ty !== "slope";
      decode.el.hidden = ty !== "decode";
      source.el.hidden = ty === "decode";
      const pc = t().pulse.condition;
      t2.el.hidden = !(pc === "within" || pc === "outside");
      decValue.el.hidden = t().decode.match !== "value";
      const lane = app.settings.decoders[t().decode.lane];
      setText(
        decNote,
        !lane?.enabled
          ? `Lane ${t().decode.lane + 1} is off: turn it on under Decoders.`
          : lane.kind === "sigrok"
            ? `Lane ${t().decode.lane + 1} runs a sigrok decoder, which decodes after capture and cannot trigger. Use a built-in protocol for decode triggers.`
            : `On ${decoderSummary(lane)}`,
      );
      toggleClass(decNote, "warn", !lane?.enabled);
      (source.el.querySelectorAll(".seg-btn")[2] as HTMLButtonElement).disabled = !app.settings.math.enabled;
    });
    return c.el;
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
    // The table at the bottom: every measurement, for each source switched on.
    const tableToggle = (ch: MeasureChannel, label: string) =>
      this.add(
        toggle(
          label,
          () => app.settings.measureTable[ch],
          (v) =>
            app.update((s) => {
              s.measureTable[ch] = v;
              // A source in the table should be on screen too.
              if (v && ch < 2) s.channels[ch as 0 | 1].enabled = true;
              if (v && ch === 2) s.math.enabled = true;
            }),
        ),
      );
    const table = h(
      "div",
      { class: "meas-table-ctl" },
      h("p", { class: "mt-ctl-title" }, "Measurement table"),
      tableToggle(0, "CH1").el,
      tableToggle(1, "CH2").el,
      tableToggle(2, "Math").el,
      h("p", { class: "ctl-note" }, "All of Vpp, max, min, mean, RMS, amplitude, top, base, frequency, period, duty, widths, rise, fall and overshoot for each source, in a table below the waveform. With CH1 and CH2 both on, it adds their delay and phase."),
    );
    const full = h("p", { class: "ctl-note" }, "Eight measurements at most. Remove one to add another.");
    const kindNote = h("p", { class: "ctl-note" });
    const syncNote = () => {
      const k = kindSel.value as MeasureKind;
      setText(kindNote, k === "power" ? "Mean of CH1 × CH2, reading CH2 as a current at 1 V/A." : "");
      kindNote.hidden = k !== "power";
      chSel.disabled = k === "power";
    };
    kindSel.addEventListener("change", syncNote);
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
            h("span", { class: "meas-ch" }, m.kind === "power" ? "1×2" : m.channel === 2 ? "Math" : `CH${m.channel + 1}`),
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
    syncNote();
    const gate = this.add(
      segmented(
        "Measure over",
        [
          { value: "screen", label: "Screen", title: "The whole visible record" },
          { value: "cursors", label: "Cursors", title: "Between the two time cursors" },
          { value: "zoom", label: "Zoom", title: "Inside the zoom window" },
        ],
        () => app.settings.measureGate.mode,
        (v) => this.act(`gate-${v}`)?.run(),
      ),
    );
    const gateNote = h("p", { class: "ctl-note" });
    this.dynamic.push(() => {
      const g = app.settings.measureGate;
      const text =
        g.mode === "cursors"
          ? `Between the time cursors: ${formatSI(Math.abs(g.t1 - g.t0), "s", { sig: 3 })} wide. Drag them to move the gate.`
          : g.mode === "zoom"
            ? app.settings.display.zoom.enabled
              ? "Inside the zoom window. Move it to measure another part."
              : "The zoom window is off, so the whole screen is measured."
            : "";
      setText(gateNote, text);
      gateNote.hidden = !text;
    });
    return h("div", { class: "ctl-list" }, table, list, h("div", { class: "meas-add" }, kindSel, chSel, addBtn), kindNote, full, stats.el, gate.el, gateNote);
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
      this.add(toggle("Zoom window", () => d().zoom.enabled, (v) => app.update((s) => (s.display.zoom.enabled = v)))),
    ]);
    const zoomBox = group("sub-list", [this.add(stepper(app, "zoom-factor", "Factor")), this.add(stepper(app, "zoom-center", "Centre"))]);
    c.el.append(zoomBox.el, this.add(toggle("FFT", () => fft().enabled, (v) => app.update((s) => (s.display.fft.enabled = v)))).el, fftBox.el);
    this.dynamic.push(() => {
      fftBox.el.hidden = !fft().enabled;
      zoomBox.el.hidden = !d().zoom.enabled;
    });
    c.el.append(this.add(segmented("Theme", [{ value: "dark", label: "Dark" }, { value: "light", label: "Light" }], () => app.settings.theme, (v) => app.setTheme(v))).el);
    return c.el;
  }

  private math(): HTMLElement {
    const app = this.app;
    const m = () => app.settings.math;
    const cutoff = this.add(stepper(app, "cutoff", "Cutoff"));
    const b = this.add(segmented("B", [{ value: 0, label: "CH1" }, { value: 1, label: "CH2" }], () => m().b, (v) => app.update((s) => (s.math.b = v))));
    const label = h("p", { class: "ctl-note math-label" });
    const formula = this.add(formulaField(app));
    const a = this.add(segmented("A", [{ value: 0, label: "CH1" }, { value: 1, label: "CH2" }], () => m().a, (v) => app.update((s) => (s.math.a = v))));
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
            { value: "formula", label: "Formula" },
          ],
          () => m().op,
          (v) => app.update((s) => (s.math.op = v)),
        ),
      ),
      formula,
      a,
      b,
      cutoff,
      this.add(stepper(app, "vpd:2", "Scale")),
      this.add(stepper(app, "offset:2", "Position")),
    ]);
    c.el.prepend(label);
    this.dynamic.push(() => {
      const op = m().op;
      formula.el.hidden = op !== "formula";
      a.el.hidden = op === "formula";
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

  private decoders(): HTMLElement {
    const app = this.app;
    const lanes = ([0, 1] as const).map((lane) => this.decoderLane(lane));
    const table = h("button", { class: "btn-small wide", type: "button", onclick: () => this.act("decode-table")?.run() }, "Decoded data…");
    return h("div", { class: "ctl-list" }, ...lanes, h("div", { class: "ctl-actions" }, table), this.note(() => (app.settings.decoders.some((d) => d.enabled) ? "" : "Two lanes of UART, I²C, SPI, 1-Wire, WS2812, NEC IR, PWM or CAN under the waveform.")));
  }

  private decoderLane(lane: 0 | 1): HTMLElement {
    const app = this.app;
    const d = () => app.settings.decoders[lane] as DecoderSettings;
    const upd = (fn: (x: DecoderSettings) => void) => app.update((s) => fn(s.decoders[lane] as DecoderSettings));
    const chOpts = [
      { value: 0 as const, label: "CH1" },
      { value: 1 as const, label: "CH2" },
    ];
    const on = this.add(toggle(`Lane ${lane + 1} on`, () => d().enabled, (v) => upd((x) => (x.enabled = v)), { compact: true }));
    const summary = h("span", { class: "lane-sum" });
    const head = h("div", { class: "ch-head" }, h("span", { class: "ch-name" }, h("span", { class: "ch-key" }), `Lane ${lane + 1}`), summary, on.el);

    const uart = group("sub-list", [
      this.add(segmented("Channel", chOpts, () => d().uart.channel, (v) => upd((x) => (x.uart.channel = v)))),
      this.add(stepper(app, `baud:${lane}`, "Baud rate")),
      this.add(
        select("Data bits", ([5, 6, 7, 8, 9] as const).map((b) => ({ value: b, label: `${b} bits` })), () => d().uart.dataBits, (v) => upd((x) => (x.uart.dataBits = v))),
      ),
      this.add(
        segmented(
          "Parity",
          [
            { value: "none", label: "None" },
            { value: "even", label: "Even" },
            { value: "odd", label: "Odd" },
          ],
          () => d().uart.parity,
          (v) => upd((x) => (x.uart.parity = v)),
        ),
      ),
      this.add(
        segmented(
          "Stop bits",
          [
            { value: 1, label: "1" },
            { value: 1.5, label: "1.5" },
            { value: 2, label: "2" },
          ],
          () => d().uart.stopBits,
          (v) => upd((x) => (x.uart.stopBits = v)),
        ),
      ),
      this.add(segmented("Idle level", [{ value: "high", label: "High" }, { value: "low", label: "Low (inverted)" }], () => (d().uart.idleLow ? "low" : "high"), (v) => upd((x) => (x.uart.idleLow = v === "low")))),
    ]);
    // Two-wire buses: picking one line puts the other on the remaining channel.
    const i2c = group("sub-list", [
      this.add(
        segmented("SCL", chOpts, () => d().i2c.scl, (v) =>
          upd((x) => {
            x.i2c.scl = v;
            x.i2c.sda = v === 0 ? 1 : 0;
          }),
        ),
      ),
      this.add(
        segmented("SDA", chOpts, () => d().i2c.sda, (v) =>
          upd((x) => {
            x.i2c.sda = v;
            x.i2c.scl = v === 0 ? 1 : 0;
          }),
        ),
      ),
    ]);
    const spi = group(
      "sub-list",
      [
        this.add(
          segmented("CLK", chOpts, () => d().spi.clk, (v) =>
            upd((x) => {
              x.spi.clk = v;
              x.spi.data = v === 0 ? 1 : 0;
            }),
          ),
        ),
        this.add(
          segmented("Data", chOpts, () => d().spi.data, (v) =>
            upd((x) => {
              x.spi.data = v;
              x.spi.clk = v === 0 ? 1 : 0;
            }),
          ),
        ),
        this.add(segmented("CPOL", [{ value: 0, label: "0 idle low" }, { value: 1, label: "1 idle high" }], () => d().spi.cpol, (v) => upd((x) => (x.spi.cpol = v)))),
        this.add(segmented("CPHA", [{ value: 0, label: "0 lead" }, { value: 1, label: "1 trail" }], () => d().spi.cpha, (v) => upd((x) => (x.spi.cpha = v)))),
        this.add(stepper(app, `spibits:${lane}`, "Word bits")),
        this.add(segmented("Bit order", [{ value: "msb", label: "MSB first" }, { value: "lsb", label: "LSB first" }], () => (d().spi.msbFirst ? "msb" : "lsb"), (v) => upd((x) => (x.spi.msbFirst = v === "msb")))),
        this.add(stepper(app, `gap:${lane}`, "Word gap")),
      ],
      [h("p", { class: "ctl-note" }, "Two channels leave no chip select: a word starts at the first clock edge after an idle gap of at least the word gap.")],
    );
    // Single-line protocols (v3).
    const onewire = group("sub-list", [this.add(segmented("Channel", chOpts, () => d().onewire.channel, (v) => upd((x) => (x.onewire.channel = v))))], [
      h("p", { class: "ctl-note" }, "Standard speed. Needs at least 1 MS/s: a 1 bit is a low pulse under 15 µs."),
    ]);
    const ws = group("sub-list", [this.add(segmented("Channel", chOpts, () => d().ws2812.channel, (v) => upd((x) => (x.ws2812.channel = v))))], [
      h("p", { class: "ctl-note" }, "Shows each LED as #RRGGBB. Bits are 1.25 µs long: use 16 MS/s or more."),
    ]);
    const nec = group("sub-list", [
      this.add(segmented("Channel", chOpts, () => d().nec.channel, (v) => upd((x) => (x.nec.channel = v)))),
      this.add(segmented("Marks", [{ value: "low", label: "Low (IR receiver)" }, { value: "high", label: "High" }], () => (d().nec.activeLow ? "low" : "high"), (v) => upd((x) => (x.nec.activeLow = v === "low")))),
    ]);
    const pwm = group("sub-list", [
      this.add(segmented("Channel", chOpts, () => d().pwm.channel, (v) => upd((x) => (x.pwm.channel = v)))),
      this.add(segmented("Pulses", [{ value: "high", label: "High" }, { value: "low", label: "Low" }], () => (d().pwm.activeLow ? "low" : "high"), (v) => upd((x) => (x.pwm.activeLow = v === "low")))),
      this.add(segmented("Show", [{ value: "duty", label: "Duty & frequency" }, { value: "servo", label: "Pulse µs (servo)" }], () => (d().pwm.servo ? "servo" : "duty"), (v) => upd((x) => (x.pwm.servo = v === "servo")))),
    ]);
    const can = group(
      "sub-list",
      [
        this.add(segmented("Channel", chOpts, () => d().can.channel, (v) => upd((x) => (x.can.channel = v)))),
        this.add(stepper(app, `canrate:${lane}`, "Bit rate")),
        this.add(segmented("Dominant", [{ value: "low", label: "Low (RX pin)" }, { value: "high", label: "High" }], () => (d().can.invert ? "high" : "low"), (v) => upd((x) => (x.can.invert = v === "high")))),
      ],
      [h("p", { class: "ctl-note" }, "Probe a transceiver's RX pin, or CAN-H with the ground clip on CAN-L. The CRC is checked; at least 10 samples per bit decode reliably.")],
    );
    const sg = this.add(sigrokControls(app, lane));
    let fmt: Control | null = null;
    // Logic thresholds per channel the lane reads; Auto = midway between levels.
    const thr = ([0, 1] as const).map((ch) => {
      const st = this.add(stepper(app, `thr:${lane}:${ch}`, `CH${ch + 1} threshold`));
      const auto = this.add(
        toggle(`Auto CH${ch + 1} threshold`, () => d().threshold[ch] === null, (v) => upd((x) => (x.threshold[ch] = v ? null : -app.settings.channels[ch].offset)), { compact: true }),
      );
      const inv = h("p", { class: "ctl-note" }, `Applies to the raw CH${ch + 1} signal: Invert does not change decoding.`);
      const row = h("div", { class: "thr-row" }, st.el, h("span", { class: "thr-auto" }, "Auto", auto.el), inv);
      return { ch, row, inv };
    });
    const body = group(
      "ch-body",
      [
        this.add(
          select(
            "Protocol",
            [
              { value: "uart", label: "UART" },
              { value: "i2c", label: "I²C" },
              { value: "spi", label: "SPI" },
              { value: "onewire", label: "1-Wire" },
              { value: "ws2812", label: "WS2812 LEDs" },
              { value: "nec", label: "NEC infrared" },
              { value: "pwm", label: "PWM / servo" },
              { value: "can", label: "CAN" },
              { value: "sigrok", label: "sigrok decoder…" },
            ],
            () => d().kind,
            (v) => upd((x) => (x.kind = v)),
          ),
        ),
        (fmt = this.add(
          segmented(
            "Show as",
            [
              { value: "hex", label: "Hex" },
              { value: "dec", label: "Dec" },
              { value: "ascii", label: "ASCII" },
              { value: "bin", label: "Bin" },
            ],
            () => d().format,
            (v) => upd((x) => (x.format = v)),
          ),
        )),
      ],
      [uart.el, i2c.el, spi.el, onewire.el, ws.el, nec.el, pwm.el, can.el, sg.el, ...thr.map((t) => t.row)],
    );
    this.controls.push(uart, i2c, spi, onewire, ws, nec, pwm, can);
    const card = h("div", { class: "ch-card lane-card" }, head, body.el);
    this.dynamic.push(() => {
      const x = d();
      card.style.setProperty("--ch", `var(--ch${decoderColorChannel(x) + 1})`);
      toggleClass(card, "off", !x.enabled);
      const name = decoderName(x);
      const sum = decoderSummary(x);
      setText(summary, x.enabled ? (sum.startsWith(`${name} `) ? sum.slice(name.length + 1) : sum) : "");
      uart.el.hidden = x.kind !== "uart";
      i2c.el.hidden = x.kind !== "i2c";
      spi.el.hidden = x.kind !== "spi";
      onewire.el.hidden = x.kind !== "onewire";
      ws.el.hidden = x.kind !== "ws2812";
      nec.el.hidden = x.kind !== "nec";
      pwm.el.hidden = x.kind !== "pwm";
      can.el.hidden = x.kind !== "can";
      sg.el.hidden = x.kind !== "sigrok";
      // sigrok decoders format their own text.
      if (fmt) fmt.el.hidden = x.kind === "sigrok";
      const used: number[] = decoderChannels(x);
      for (const t of thr) {
        t.row.hidden = !used.includes(t.ch);
        toggleClass(t.row, "auto", x.threshold[t.ch] === null);
        t.inv.hidden = !app.settings.channels[t.ch].invert;
      }
    });
    return card;
  }

  private analysis(): HTMLElement {
    const app = this.app;
    const a = () => app.settings.analysis;
    const src3 = [
      { value: 0 as const, label: "CH1" },
      { value: 1 as const, label: "CH2" },
      { value: 2 as const, label: "Math" },
    ];
    const src2 = src3.slice(0, 2) as { value: 0 | 1; label: string }[];
    const hist = group("sub-list", [
      this.add(segmented("Source", src3, () => a().histogram.source, (v) => app.update((s) => (s.analysis.histogram.source = v)))),
      this.add(stepper(app, "hbins", "Bins")),
    ]);
    const rate = this.add(stepper(app, "eyerate", "Bit rate"));
    const eye = group("sub-list", [
      this.add(segmented("Source", src2, () => a().eye.source, (v) => app.update((s) => (s.analysis.eye.source = v)))),
      this.add(
        segmented(
          "Clock",
          [
            { value: "auto", label: "Recover" },
            { value: "set", label: "Set rate" },
          ],
          () => (a().eye.bitRate === null ? "auto" : "set"),
          (v) => app.update((s) => (s.analysis.eye.bitRate = v === "auto" ? null : (app.status.eye?.bitRate ?? 9600))),
        ),
      ),
      rate,
    ]);
    const eyeNote = h("p", { class: "ctl-note" });
    eye.el.append(eyeNote);
    const readout = h("p", { class: "ctl-note mask-readout" });
    const copy = h("button", { class: "btn-small", type: "button" });
    copy.addEventListener("click", () => this.act("mask-from-source")?.run());
    const reset = h("button", { class: "btn-small", type: "button", title: "Reset the tested / failed counts (Shift+N)", onclick: () => this.act("mask-reset")?.run() }, "Reset counts");
    const mask = group(
      "sub-list",
      [
        this.add(segmented("Source", src2, () => a().mask.source, (v) => app.update((s) => (s.analysis.mask.source = v)))),
        this.add(
          // The engine keeps two reference slots for masks.
          segmented("Reference", [{ value: 0 as const, label: "R1" }, { value: 1 as const, label: "R2" }], () => a().mask.reference, (v) => app.update((s) => (s.analysis.mask.reference = v))),
        ),
        this.add(stepper(app, "mask-ty", "Tolerance V")),
        this.add(stepper(app, "mask-tx", "Tolerance T")),
        this.add(toggle("Stop on fail", () => a().mask.stopOnFail, (v) => app.update((s) => (s.analysis.mask.stopOnFail = v)))),
      ],
      [h("div", { class: "ctl-actions" }, copy, reset), readout],
    );
    const c = group(
      "ctl-list",
      [this.add(toggle("Histogram", () => a().histogram.enabled, (v) => app.update((s) => (s.analysis.histogram.enabled = v))))],
      [hist.el],
    );
    c.el.append(
      this.add(toggle("Eye diagram", () => a().eye.enabled, (v) => app.update((s) => (s.analysis.eye.enabled = v)))).el,
      eye.el,
      this.add(toggle("Mask test", () => a().mask.enabled, (v) => app.update((s) => (s.analysis.mask.enabled = v)))).el,
      mask.el,
    );
    this.controls.push(hist, eye, mask);
    this.dynamic.push(() => {
      const x = a();
      hist.el.hidden = !x.histogram.enabled;
      eye.el.hidden = !x.eye.enabled;
      mask.el.hidden = !x.mask.enabled;
      rate.el.hidden = x.eye.bitRate === null;
      const st = app.status.eye;
      setText(eyeNote, x.eye.bitRate === null ? (st ? `Recovered ${formatSI(st.bitRate, "b/s", { sig: 4 })}` : "Recovering the bit clock…") : "");
      eyeNote.hidden = x.eye.bitRate !== null;
      setText(copy, `Use current ${sourceName(x.mask.source)} as R${x.mask.reference + 1}`);
      const m = app.maskCounts;
      const ref = app.view.refs[x.mask.reference];
      if (!ref) setText(readout, `R${x.mask.reference + 1} is empty: copy a good trace into it to test against.`);
      else if (!m) setText(readout, "Waiting for records…");
      else {
        const pct = m.tested ? (m.failed / m.tested) * 100 : 0;
        setText(readout, `${m.tested} tested · ${m.failed} failed · ${pct.toFixed(pct >= 10 ? 1 : 2)} %`);
      }
      toggleClass(readout, "warn", !!m && m.failed > 0);
    });
    return c.el;
  }

  private calOutput(): HTMLElement {
    const app = this.app;
    const presets = [100, 1000, 10000, 100000].map((hz) =>
      h("button", { class: "btn-small", type: "button", onclick: () => app.update((s) => (s.calOutputHz = hz)) }, formatSI(hz, "Hz", { sig: 3, trim: true })),
    );
    return h(
      "div",
      { class: "ctl-list" },
      this.add(stepper(app, "calhz", "Frequency")).el,
      h("div", { class: "ctl-actions presets" }, ...presets),
      h("p", { class: "ctl-note" }, "Square wave on the scope's calibration terminal, 32 Hz to 100 kHz. Use 1 kHz to compensate ×10 probes."),
      h("div", { class: "ctl-actions" }, h("button", { class: "btn-small wide", type: "button", onclick: () => this.act("probe-comp")?.run() }, "Probe compensation…")),
    );
  }

  /** Component tester: a part behind a series resistor, its I–V curve in XY. */
  private curve(): HTMLElement {
    const app = this.app;
    const c = () => app.settings.analysis.curve;
    const on = this.add(
      toggle(
        "I–V curve",
        () => c().enabled,
        (v) =>
          app.update((s) => {
            s.analysis.curve.enabled = v;
            s.display.xy = v;
            if (!v) return;
            // Both channels, centred, triggered on the drive.
            for (const ch of s.channels) {
              ch.enabled = true;
              ch.offset = 0;
            }
            s.trigger.source = 1;
            s.trigger.level = s.analysis.curve.drive === "calibration" ? 1 : 0;
          }),
      ),
    );
    const OHMS = [100, 220, 470, 1000, 2200, 4700, 10_000, 22_000, 47_000, 100_000];
    const ohms = this.add(
      select(
        "Series resistor",
        OHMS.map((r) => ({ value: r, label: formatSI(r, "Ω", { sig: 3, trim: true }) })),
        () => (OHMS.includes(c().ohms) ? c().ohms : 1000),
        (v) => app.update((s) => (s.analysis.curve.ohms = v)),
      ),
    );
    const drive = this.add(
      segmented<CurveDrive>(
        "Drive",
        [
          { value: "calibration", label: "Cal out", title: "The scope's calibration output: 0–2 V square" },
          { value: "sound", label: "Sound card", title: "A sine from the sound card's line output" },
          { value: "external", label: "External", title: "A generator you connect" },
        ],
        () => c().drive,
        (v) =>
          app.update((s) => {
            s.analysis.curve.drive = v;
            s.trigger.level = v === "calibration" ? 1 : 0;
          }),
      ),
    );
    const toneHz = this.add(
      select(
        "Tone",
        [50, 100, 200, 500, 1000].map((f) => ({ value: f, label: formatSI(f, "Hz", { sig: 3, trim: true }) })),
        () => c().toneHz,
        (v) => app.update((s) => (s.analysis.curve.toneHz = v)),
      ),
    );
    const toneLevel = this.add(
      select(
        "Level",
        [0.1, 0.25, 0.5, 0.75, 1].map((l) => ({ value: l, label: `${l * 100} %` })),
        () => c().toneLevel,
        (v) => app.update((s) => (s.analysis.curve.toneLevel = v)),
      ),
    );
    let demoPart: DemoPart | "" = "";
    const demo = this.add(
      select<DemoPart | "">(
        "Demo part",
        [
          { value: "", label: "None" },
          { value: "resistor", label: "Resistor" },
          { value: "diode", label: "Diode" },
          { value: "capacitor", label: "Capacitor" },
          { value: "open", label: "Open" },
          { value: "short", label: "Short" },
        ],
        () => demoPart,
        (v) => {
          demoPart = v;
          void app.run("Demo part", () => app.backend.curveDemo(v || null)).then((name) => name && v && app.toast(`Simulating a ${name}`, "info"));
        },
      ),
    );
    const readout = h("p", { class: "curve-readout", role: "status", "aria-live": "polite" });
    const wiring = h(
      "p",
      { class: "ctl-note" },
      "Drive → series resistor → CH2. CH1 on the node between the resistor and the part; the part's other leg and both probe grounds to ground. The XY view plots the part's voltage against its current.",
    );
    const driveNote = h("p", { class: "ctl-note" });
    const body = group("sub-list", [ohms, drive, toneHz, toneLevel, demo], [readout, driveNote, wiring]);
    this.controls.push(body);
    this.dynamic.push(() => {
      const x = c();
      body.el.hidden = !x.enabled;
      toneHz.el.hidden = toneLevel.el.hidden = x.drive !== "sound";
      demo.el.hidden = app.status.source.kind !== "simulator";
      setText(readout, x.enabled ? curveText(app.status.curve) : "");
      setText(
        driveNote,
        x.drive === "calibration"
          ? "The calibration output is a 0–2 V square: a resistor shows its line and a capacitor charges and discharges, but a diode only shows its two operating points. Use a sine for full curves."
          : x.drive === "sound"
            ? "A sine from the sound card's line output (about ±1 V). Turn the volume up; set the level here."
            : "Any generator, ideally a sine of a few volts. Keep the current within the part's rating.",
      );
    });
    return h("div", { class: "ctl-list" }, on.el, body.el);
  }

  /** A note whose text comes from the settings; hidden when empty. */
  private note(text: () => string): HTMLElement {
    const el = h("p", { class: "ctl-note" });
    this.dynamic.push(() => {
      const t = text();
      setText(el, t);
      el.hidden = !t;
    });
    return el;
  }
}

/** The formula editor: checked as it is typed, sent only when it compiles. */
function formulaField(app: App): Control {
  const examples = ["(CH1-CH2)*10", "CH1*CH2", "abs(CH1)", "sqrt(CH1^2+CH2^2)"];
  const input = h("input", { class: "field formula-input", type: "text", spellcheck: "false", autocomplete: "off", "aria-label": "Formula", maxlength: String(FORMULA_MAX_LEN) });
  const msg = h("p", { class: "ctl-note formula-msg", role: "status", "aria-live": "polite" });
  const check = () => {
    const err = Formula.check(input.value);
    toggleClass(input, "invalid", !!err);
    input.setAttribute("aria-invalid", err ? "true" : "false");
    setText(msg, err ? `${err.message} (character ${err.pos + 1})` : "CH1, CH2, t (s), + − × ÷ ^, abs sqrt sin cos exp log min max, SI suffixes like 10k.");
    toggleClass(msg, "error", !!err);
    return !err;
  };
  input.addEventListener("input", () => {
    if (check() && input.value !== app.settings.math.formula) app.update((s) => (s.math.formula = input.value));
  });
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") input.blur();
  });
  input.addEventListener("blur", () => {
    // An unfinished formula goes back to the last one that worked.
    if (!check()) {
      input.value = app.settings.math.formula;
      check();
    }
  });
  const chips = h(
    "div",
    { class: "formula-examples" },
    ...examples.map((x) =>
      h("button", { class: "chip-btn", type: "button", onclick: () => ((input.value = x), check(), app.update((s) => (s.math.formula = x))) }, x),
    ),
  );
  const el = h("div", { class: "formula-box" }, input, msg, chips);
  return {
    el,
    update() {
      if (document.activeElement !== input && input.value !== app.settings.math.formula) {
        input.value = app.settings.math.formula;
        check();
      }
    },
  };
}
