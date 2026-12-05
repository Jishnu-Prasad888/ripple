// Bottom measurement strip: up to 8 live values, optional statistics.

import { MEASURE_INFO } from "../ipc/defaults";
import type { MeasurementValue } from "../ipc/types";
import type { App } from "../state/app";
import { formatSI } from "../util/si";
import { h, setText, toggleClass } from "./dom";

interface Cell {
  el: HTMLElement;
  name: HTMLElement;
  ch: HTMLElement;
  value: HTMLElement;
  stats: HTMLElement;
  mean: HTMLElement;
  min: HTMLElement;
  max: HTMLElement;
  std: HTMLElement;
}

export class MeasureStrip {
  readonly el: HTMLElement;
  private cells: Cell[] = [];
  private empty: HTMLElement;
  private row: HTMLElement;
  private fitKey = "";

  constructor(private app: App) {
    this.empty = h(
      "button",
      { class: "ms-empty", type: "button", onclick: () => this.openMeasure() },
      "No measurements. Add them in the Measure section.",
    );
    const row = h("div", { class: "ms-row", role: "list" });
    for (let i = 0; i < 8; i++) {
      const stat = (k: string) => {
        const v = h("span", { class: "ms-sv" });
        return [h("span", { class: "ms-stat" }, h("span", { class: "ms-sk" }, k), v), v] as const;
      };
      const [meanEl, mean] = stat("μ");
      const [minEl, min] = stat("min");
      const [maxEl, max] = stat("max");
      const [stdEl, std] = stat("σ");
      const name = h("span", { class: "ms-name" });
      const ch = h("span", { class: "ms-ch" });
      const value = h("span", { class: "ms-value" });
      const stats = h("div", { class: "ms-stats" }, meanEl, minEl, maxEl, stdEl);
      const el = h("div", { class: "ms-cell", role: "listitem", hidden: true }, h("div", { class: "ms-head" }, ch, name), value, stats);
      row.append(el);
      this.cells.push({ el, name, ch, value, stats, mean, min, max, std });
    }
    this.row = row;
    this.el = h("footer", { class: "measstrip", "aria-label": "Measurements" }, row, this.empty);
    app.on((c) => {
      if (c === "status" || c === "settings") this.update();
    });
    new ResizeObserver(() => this.fit(true)).observe(this.el);
    this.update();
  }

  /**
   * Values and statistics must never be cut. One column per slot; when
   * something does not fit, stack the statistics in one column, then drop the
   * value font one step, then wrap onto two rows. Re-checked only when the
   * strip resizes or a text's length changes.
   */
  private fit(force = false): void {
    const shown = this.cells.filter((c) => !c.el.hidden);
    const key = shown.map((c) => `${c.value.textContent?.length ?? 0}:${c.stats.hidden ? "" : c.stats.textContent?.length}`).join(",");
    if (!force && key === this.fitKey) return;
    if (!this.el.clientWidth) return;
    this.fitKey = key;
    const cut = (e: Element) => e.scrollWidth > e.clientWidth + 0.5;
    const statsCut = () => shown.some((c) => !c.stats.hidden && [...c.stats.children].some(cut));
    const valueCut = () => shown.some((c) => cut(c.value));
    const stages = ["ms-stack", "ms-tight", "ms-wrap"] as const;
    for (const s of stages) toggleClass(this.el, s, false);
    if (statsCut()) toggleClass(this.el, "ms-stack", true);
    if (valueCut()) toggleClass(this.el, "ms-tight", true);
    if (valueCut() || statsCut()) toggleClass(this.el, "ms-wrap", true);
  }

  private openMeasure(): void {
    this.app.updateView((v) => {
      v.panelOpen = true;
      v.collapsed.measure = false;
    });
  }

  private update(): void {
    const s = this.app.settings;
    const ms = this.app.status.measurements;
    const slots = s.measurements;
    const showStats = s.measureStats;
    this.empty.hidden = slots.length > 0;
    this.row.style.setProperty("--n", String(Math.max(1, Math.min(8, slots.length))));
    toggleClass(this.el, "with-stats", showStats && slots.length > 0);
    this.cells.forEach((c, i) => {
      const slot = slots[i];
      if (!slot) {
        c.el.hidden = true;
        return;
      }
      c.el.hidden = false;
      // Status may lag a settings change by one update; match by kind+channel.
      const m: MeasurementValue | undefined = ms.find((x) => x.kind === slot.kind && x.channel === slot.channel);
      const info = MEASURE_INFO[slot.kind];
      setText(c.name, info.label);
      c.el.title = `${info.title}, ${slot.channel === 2 ? "Math" : `CH${slot.channel + 1}`}`;
      setText(c.ch, slot.channel === 2 ? "M" : String(slot.channel + 1));
      c.el.dataset.ch = String(slot.channel);
      const unit = m?.unit ?? info.unit;
      setText(c.value, formatSI(m?.value ?? null, unit));
      toggleClass(c.value, "na", m?.value === null || m === undefined);
      const st = m?.stats;
      c.stats.hidden = !showStats;
      if (showStats) {
        setText(c.mean, st ? formatSI(st.mean, unit) : "—");
        setText(c.min, st ? formatSI(st.min, unit) : "—");
        setText(c.max, st ? formatSI(st.max, unit) : "—");
        setText(c.std, st ? formatSI(st.std, unit === "%" || unit === "°" ? unit : unit, { sig: 3 }) : "—");
      }
    });
    this.fit();
  }
}
