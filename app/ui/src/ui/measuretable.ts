// Measurement table above the measurement strip: every single-channel
// measurement for each source switched on in the Measure section (CH1, CH2,
// Math), one row per source, like a bench scope's "measure all" view. With
// both channels in it, a last line gives the CH1→CH2 delay and phase.

import { MEASURE_INFO } from "../ipc/defaults";
import { TABLE_KINDS, type MeasureChannel, type MeasureKind, type MeasurementValue } from "../ipc/types";
import type { App } from "../state/app";
import { formatSI } from "../util/si";
import { h, setText, toggleClass } from "./dom";

const SOURCE = ["CH1", "CH2", "Math"] as const;

/** How often the table changes, ms. Values in between are averaged. */
export const TABLE_REFRESH_MS = 500;

/**
 * Averages the readings that arrive between two refreshes, per measurement,
 * so the shown digits change calmly. A measurement with no value in the
 * whole interval shows as unavailable.
 */
export class Averager {
  private sums = new Map<string, { sum: number; n: number; unit: string }>();

  add(values: readonly MeasurementValue[]): void {
    for (const m of values) {
      const k = `${m.kind}:${m.channel}`;
      const e = this.sums.get(k) ?? { sum: 0, n: 0, unit: m.unit };
      if (m.value !== null && Number.isFinite(m.value)) {
        // Phase wraps at ±180°: an average across the wrap means nothing,
        // so it shows the latest reading.
        if (m.kind === "phase") {
          e.sum = m.value;
          e.n = 1;
        } else {
          e.sum += m.value;
          e.n++;
        }
      }
      e.unit = m.unit;
      this.sums.set(k, e);
    }
  }

  /** The averages since the last take, as measurement values; then start over. */
  take(): MeasurementValue[] {
    const out: MeasurementValue[] = [];
    for (const [k, e] of this.sums) {
      const [kind, ch] = k.split(":");
      out.push({ kind: kind as MeasureKind, channel: Number(ch) as MeasureChannel, value: e.n ? e.sum / e.n : null, unit: e.unit as MeasurementValue["unit"], stats: null });
    }
    this.sums.clear();
    return out;
  }

  clear(): void {
    this.sums.clear();
  }
}

interface Row {
  ch: MeasureChannel;
  el: HTMLTableRowElement;
  cells: Map<MeasureKind, HTMLTableCellElement>;
}

export class MeasureTable {
  readonly el: HTMLElement;
  private body: HTMLTableSectionElement;
  private rows: Row[] = [];
  private pair: HTMLElement;
  private delay: HTMLElement;
  private phase: HTMLElement;
  private key = "";
  private rowsKey = "";
  private avg = new Averager();
  private shown: MeasurementValue[] = [];
  private lastSeq = -1;
  private timer: ReturnType<typeof setInterval> | null = null;

  constructor(private app: App) {
    const head = h(
      "tr",
      {},
      h("th", { class: "mt-src", scope: "col", "aria-label": "Source" }),
      ...TABLE_KINDS.map((k) => h("th", { scope: "col", title: MEASURE_INFO[k].title }, MEASURE_INFO[k].label)),
    );
    this.body = h("tbody") as HTMLTableSectionElement;
    const table = h("table", { class: "mt" }, h("thead", {}, head), this.body);
    this.delay = h("span", { class: "mt-pv" });
    this.phase = h("span", { class: "mt-pv" });
    this.pair = h(
      "div",
      { class: "mt-pair" },
      h("span", { class: "mt-pk" }, "CH1 → CH2"),
      h("span", { class: "mt-pn" }, "Delay"),
      this.delay,
      h("span", { class: "mt-pn" }, "Phase"),
      this.phase,
    );
    this.el = h("section", { class: "mtable", "aria-label": "Measurement table", hidden: true }, h("div", { class: "mt-scroll" }, table), this.pair);
    app.on((c) => {
      if (c === "status") this.collect();
      if (c === "settings") this.update();
    });
    this.update();
  }

  /** Average each new reading; the table itself changes on the timer. */
  private collect(): void {
    if (this.el.hidden) return;
    const st = this.app.status;
    // A stopped scope keeps sending the same record: nothing new to average.
    if (st.recordSeq === this.lastSeq && this.shown.length) return;
    this.lastSeq = st.recordSeq;
    this.avg.add(st.measureTable ?? []);
    // The first values after a change show at once.
    if (!this.shown.length) this.refresh();
  }

  private refresh(): void {
    const next = this.avg.take();
    if (next.length) this.shown = next;
    this.render();
  }

  /** Rebuild the rows when the sources change. */
  private rebuild(on: readonly boolean[]): void {
    this.rows = [];
    this.body.replaceChildren();
    for (const ch of [0, 1, 2] as const) {
      if (!on[ch]) continue;
      const cells = new Map<MeasureKind, HTMLTableCellElement>();
      const tds = TABLE_KINDS.map((k) => {
        const td = h("td", { title: `${MEASURE_INFO[k].title}, ${SOURCE[ch]}` }) as HTMLTableCellElement;
        cells.set(k, td);
        return td;
      });
      const el = h("tr", { "data-ch": String(ch) }, h("th", { class: "mt-src", scope: "row" }, h("span", { class: "ms-ch" }, ch === 2 ? "M" : String(ch + 1)), SOURCE[ch]), ...tds) as HTMLTableRowElement;
      this.body.append(el);
      this.rows.push({ ch, el, cells });
    }
  }

  /** Sources or anything that changes the readings: start the averages over. */
  private update(): void {
    const s = this.app.settings;
    const on = s.measureTable ?? [false, false, false];
    this.el.hidden = !on.includes(true);
    if (this.el.hidden) {
      if (this.timer !== null) clearInterval(this.timer);
      this.timer = null;
      return;
    }
    this.timer ??= setInterval(() => this.refresh(), TABLE_REFRESH_MS);
    const rows = on.join();
    if (rows !== this.rowsKey) {
      this.rowsKey = rows;
      this.rebuild(on);
    }
    const key = JSON.stringify([on, s.channels, s.timebase, s.math, s.measureGate, s.acquisition]);
    if (key !== this.key) {
      this.key = key;
      this.avg.clear();
      this.shown = [];
    }
    this.render();
  }

  private render(): void {
    const on = this.app.settings.measureTable ?? [false, false, false];
    if (!on.includes(true)) return;
    const values = this.shown;
    const find = (kind: MeasureKind, ch: MeasureChannel): MeasurementValue | undefined => values.find((m) => m.kind === kind && m.channel === ch);
    for (const r of this.rows) {
      for (const [kind, td] of r.cells) {
        const m = find(kind, r.ch);
        setText(td, formatSI(m?.value ?? null, m?.unit ?? MEASURE_INFO[kind].unit));
        toggleClass(td, "na", m?.value == null);
      }
    }
    const both = on[0] && on[1];
    this.pair.hidden = !both;
    if (both) {
      const d = find("delay", 0);
      const p = find("phase", 0);
      setText(this.delay, formatSI(d?.value ?? null, "s"));
      setText(this.phase, formatSI(p?.value ?? null, "°"));
      toggleClass(this.delay, "na", d?.value == null);
      toggleClass(this.phase, "na", p?.value == null);
    }
  }
}
