// Decoded data table: every item of a lane in the current record, filterable,
// click (or Enter) to bring an item to the middle of the view while paused.

import { readAnnotations, type Annotation } from "../ipc/frame";
import type { App } from "../state/app";
import { Ann, type DecoderSettings } from "../ipc/types";
import { annotationLong, annotationName, annotationStyle, decoderBits, decoderName, formatValue, isAnnotationError } from "../state/describe";
import { centreOn } from "../state/tools";
import { formatSI } from "../util/si";
import { h, setText, toggleClass } from "./dom";
import { Sheet } from "./sheet";

const MAX_ROWS = 1000;

/** Text a row is matched against: its name, value in every format, and "error". */
export function rowSearchText(a: Annotation, bits: number): string {
  const v = a.value;
  const parts = [annotationName(a.code), formatValue(v, "hex", bits), formatValue(v, "dec", bits), formatValue(v, "ascii", bits)];
  if (isAnnotationError(a.code)) parts.push("error");
  return parts.join(" ").toLowerCase();
}

export class DecodeTable {
  private sheet: Sheet;
  private lane: 0 | 1 = 0;
  private filter: HTMLInputElement;
  private errorsOnly: HTMLInputElement;
  private body: HTMLElement;
  private info: HTMLElement;
  private laneBtns: HTMLButtonElement[];
  private rev = -1;
  private last = 0;

  constructor(private app: App) {
    this.sheet = new Sheet("Decoded data", { cls: "decode-table" });
    this.filter = h("input", { class: "field", type: "search", placeholder: "Filter: 0x41, 'A', NACK, error…", "aria-label": "Filter decoded items" });
    this.errorsOnly = h("input", { type: "checkbox" });
    this.filter.addEventListener("input", () => this.render(true));
    this.errorsOnly.addEventListener("change", () => this.render(true));
    this.laneBtns = ([0, 1] as const).map((l) =>
      h("button", { class: "seg-btn", type: "button", role: "radio", onclick: () => ((this.lane = l), this.render(true)) }, `Lane ${l + 1}`),
    );
    this.body = h("tbody", {});
    this.info = h("span", { class: "sheet-hint" });
    this.sheet.body.append(
      h("div", { class: "dt-tools" }, h("div", { class: "seg", role: "radiogroup", "aria-label": "Lane" }, ...this.laneBtns), this.filter),
      h("label", { class: "dt-check" }, this.errorsOnly, "Errors only"),
      h(
        "div",
        { class: "dt-scroll" },
        h("table", { class: "dt" }, h("thead", {}, h("tr", {}, h("th", {}, "Time"), h("th", {}, "Item"), h("th", {}, "Value"), h("th", {}, ""))), this.body),
      ),
      h("div", { class: "sheet-actions" }, this.info),
    );
    app.on((c) => {
      if (!this.sheet.isOpen) return;
      if (c === "frame") {
        // Live data moves on quickly; a few refreshes a second are plenty to read.
        const now = performance.now();
        if (now - this.last < 250) return;
        this.render(false);
      } else if (c === "settings" || c === "status" || c === "view") this.render(false);
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(lane?: 0 | 1): void {
    if (this.sheet.isOpen && lane === undefined) {
      this.sheet.close();
      return;
    }
    if (lane !== undefined) this.lane = lane;
    else if (!this.app.settings.decoders[0]?.enabled && this.app.settings.decoders[1]?.enabled) this.lane = 1;
    this.sheet.show();
    this.render(true);
    this.filter.focus();
  }

  private sigrokRev: unknown = null;

  private renderSigrok(force: boolean, dec: DecoderSettings): void {
    const app = this.app;
    const l = app.sigrok.lanes[this.lane];
    const r = l.result;
    if (!force && r === this.sigrokRev) return;
    this.sigrokRev = r;
    this.rev = -2;
    this.last = performance.now();
    if (!r) {
      const why = l.error ?? (app.sigrok.status && !app.sigrok.status.available ? app.sigrok.status.error : null) ?? (dec.sigrok.decoder ? "Decoding…" : "Choose a sigrok decoder under Decoders.");
      this.body.replaceChildren(h("tr", {}, h("td", { class: "dt-empty", colspan: "4" }, why ?? "")));
      setText(this.info, decoderName(dec));
      return;
    }
    const q = this.filter.value.trim().toLowerCase();
    const errs = this.errorsOnly.checked;
    const rowName = (i: number) => r.rows[i]?.desc ?? "";
    const rows = r.items.filter((it) => (!errs || it.error) && (!q || `${rowName(it.row)} ${it.texts.join(" ")}${it.error ? " error" : ""}`.toLowerCase().includes(q)));
    const paused = app.status.state === "paused" || app.status.state === "stopped";
    const nErr = r.items.filter((it) => it.error).length;
    setText(
      this.info,
      `${decoderName(dec)} · ${rows.length === r.items.length ? `${r.items.length} items` : `${rows.length} of ${r.items.length}`}${r.truncated ? " (first 20 000)" : ""}${nErr ? ` · ${nErr} error${nErr === 1 ? "" : "s"}` : ""}${paused ? " · click a row to centre it" : " · pause (Space) to jump to an item"}`,
    );
    if (!rows.length) {
      this.body.replaceChildren(h("tr", {}, h("td", { class: "dt-empty", colspan: "4" }, r.items.length ? "Nothing matches the filter." : "No items decoded in this record.")));
      return;
    }
    this.body.replaceChildren(...rows.slice(0, MAX_ROWS).map((it) => tableRow(app, it.t0, it.t1, rowName(it.row), it.texts[0] ?? "", it.error, paused)));
  }

  private render(force: boolean): void {
    const app = this.app;
    const dec = app.settings.decoders[this.lane];
    if (dec?.enabled && dec.kind === "sigrok") {
      this.renderSigrok(force, dec);
      return;
    }
    const ref = app.extras.lanes[this.lane];
    const rev = ref ? app.extras.rev : -1;
    this.laneBtns.forEach((b, i) => {
      toggleClass(b, "on", i === this.lane);
      b.setAttribute("aria-checked", i === this.lane ? "true" : "false");
    });
    if (!force && rev === this.rev) return;
    this.rev = rev;
    this.last = performance.now();
    if (!dec?.enabled) {
      this.body.replaceChildren(h("tr", {}, h("td", { class: "dt-empty", colspan: "4" }, `Lane ${this.lane + 1} is off. Turn it on under Decoders (D / Shift+D).`)));
      setText(this.info, "");
      return;
    }
    const items = ref ? readAnnotations(ref.frame, ref.sec) : [];
    const bits = decoderBits(dec);
    const q = this.filter.value.trim().toLowerCase();
    const errs = this.errorsOnly.checked;
    const rows = items.filter((a) => (!errs || isAnnotationError(a.code)) && (!q || rowSearchText(a, bits).includes(q)));
    const paused = app.status.state === "paused" || app.status.state === "stopped";
    const nErr = items.filter((a) => isAnnotationError(a.code)).length;
    setText(
      this.info,
      `${decoderName(dec)} · ${rows.length === items.length ? `${items.length} items` : `${rows.length} of ${items.length}`}${nErr ? ` · ${nErr} error${nErr === 1 ? "" : "s"}` : ""}${paused ? " · click a row to centre it" : " · pause (Space) to jump to an item"}`,
    );
    if (!rows.length) {
      this.body.replaceChildren(h("tr", {}, h("td", { class: "dt-empty", colspan: "4" }, items.length ? "Nothing matches the filter." : "No items decoded in this record.")));
      return;
    }
    this.body.replaceChildren(
      ...rows.slice(0, MAX_ROWS).map((a) => tableRow(app, a.t0, a.t1, annotationName(a.code), valueText(a, dec, bits), isAnnotationError(a.code), paused)),
    );
  }
}

/** A row of the table: time, item name, value text, error. */
function tableRow(app: App, t0: number, t1: number, name: string, value: string, err: boolean, paused: boolean): HTMLElement {
  const tr = h(
    "tr",
    { class: err ? "err" : "", tabindex: paused ? "0" : "-1" },
    h("td", { class: "num" }, formatSI(t0, "s", { sig: 4 })),
    h("td", {}, name),
    h("td", { class: "num" }, value),
    h("td", { class: "dt-flag" }, err ? "error" : ""),
  );
  if (paused) {
    const go = () => app.update((s) => centreOn(s, (t0 + t1) / 2));
    tr.addEventListener("click", go);
    tr.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        go();
      }
    });
  }
  return tr;
}

/** Codes whose text carries no value of their own. */
const NO_VALUE: readonly number[] = [Ann.UART_BREAK, Ann.I2C_NACK, Ann.CAN_NACK, Ann.CAN_STUFF_ERROR, Ann.CAN_CRC];

function valueText(a: Annotation, dec: DecoderSettings, bits: number): string {
  const fmt = dec.format;
  const st = annotationStyle(a.code);
  if (a.code === Ann.I2C_ADDRESS) return `${formatValue(a.value >> 1, fmt === "ascii" || fmt === "bin" ? "hex" : fmt, 7)} ${a.value & 1 ? "R" : "W"}`;
  if (a.code === Ann.CAN_DLC) return String(a.value & 0xf) + (a.value & 0x100 ? " remote" : "");
  if (st === "ack" || NO_VALUE.includes(a.code) || (st === "frame" && a.code !== Ann.CAN_DLC)) return "";
  if (a.code >= Ann.OW_RESET && a.code !== Ann.OW_DATA && a.code !== Ann.CAN_DATA) {
    // Strip the label the lane shows ("Cmd 0x08" → "0x08").
    const t = annotationLong(a.code, a.value, fmt, bits, { span: a.t1 - a.t0, servo: dec.kind === "pwm" && dec.pwm.servo });
    return t.replace(/^(Addr|Cmd|ID|ExtID|CRC) /, "");
  }
  return formatValue(a.value, fmt, bits);
}
