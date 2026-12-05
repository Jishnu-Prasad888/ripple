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
    this.el = h("footer", { class: "measstrip", "aria-label": "Measurements" }, row, this.empty);
    app.on((c) => {
      if (c === "status" || c === "settings") this.update();
    });
    this.update();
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
  }
}
