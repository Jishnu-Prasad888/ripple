// Search: find edges, runts and glitches in the whole record (the engine
// searches; frame section 10) or decoded bytes in a decoder lane, list
// them, mark them on the plot and step through them.

import { findSection } from "../ipc/frame";
import { SectionKind, type MeasureChannel, type SearchKind } from "../ipc/types";
import type { App } from "../state/app";
import { annotationName } from "../state/describe";
import { byteHits, goToEvent, parseByte, signalHits, stepHit, type ByteMatch, type SearchHit } from "../state/search";
import { formatSI, parseSI } from "../util/si";
import { h, setText } from "./dom";
import { Sheet } from "./sheet";

type Mode = SearchKind | "byte";
const MAX_ROWS = 500;

function seg<T>(label: string, opts: { value: T; label: string }[], get: () => T, set: (v: T) => void) {
  const btns = opts.map((o) => h("button", { class: "seg-btn", type: "button", role: "radio", onclick: () => set(o.value) }, o.label));
  const el = h("div", { class: "seg", role: "radiogroup", "aria-label": label }, ...btns);
  const sync = () =>
    btns.forEach((b, i) => {
      const on = opts[i]?.value === get();
      b.classList.toggle("on", on);
      b.setAttribute("aria-checked", String(on));
    });
  return { el, sync };
}

/** A labelled text field holding an SI value; commits on Enter or blur. */
function siField(label: string, unit: string, get: () => number, set: (v: number) => void) {
  const input = h("input", { class: "field srch-num", type: "text", spellcheck: "false", "aria-label": label });
  const commit = () => {
    const v = parseSI(input.value);
    if (v === null || !Number.isFinite(v)) input.value = formatSI(get(), unit, { sig: 4 });
    else set(v);
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      commit();
      input.select();
    }
  });
  input.addEventListener("blur", commit);
  const el = h("label", { class: "srch-field" }, h("span", {}, label), input);
  const sync = () => {
    if (document.activeElement !== input) input.value = formatSI(get(), unit, { sig: 4 });
  };
  return { el, sync };
}

/** Lowest and highest value of a channel's trace in the current frame. */
function traceSpan(app: App, ch: MeasureChannel): [number, number] | null {
  const f = app.frame;
  const sec = f && findSection(f, SectionKind.Trace, ch);
  if (!f || !sec) return null;
  let lo = Infinity;
  let hi = -Infinity;
  for (let i = sec.offset; i < sec.offset + sec.count; i++) {
    const v = f.data[i] as number;
    if (Number.isFinite(v)) (lo = Math.min(lo, v)), (hi = Math.max(hi, v));
  }
  return hi > lo ? [lo, hi] : null;
}

export class SearchSheet {
  private sheet: Sheet;
  private mode: Mode = "edge";
  private lane: 0 | 1 = 0;
  private byteText = "";
  private errors = false;
  private hits: SearchHit[] = [];
  private more = false;
  private current = -1;
  private key = "";
  private last = 0;
  private body: HTMLElement;
  private info: HTMLElement;
  private hint: HTMLElement;
  private syncs: (() => void)[] = [];
  private rows: Record<Mode, HTMLElement>;
  private sourceRow: HTMLElement;
  private laneRow: HTMLElement;

  constructor(private app: App) {
    this.sheet = new Sheet("Search", { cls: "search", onClose: () => this.closed() });
    const s = () => app.settings.search;
    const upd = (f: (q: ReturnType<typeof s>) => void) => app.update((st) => f(st.search));

    const mode = seg<Mode>(
      "Find",
      [
        { value: "edge", label: "Edges" },
        { value: "runt", label: "Runts" },
        { value: "glitch", label: "Glitches" },
        { value: "byte", label: "Bytes" },
      ],
      () => this.mode,
      (m) => this.setMode(m),
    );
    const source = seg<MeasureChannel>(
      "Source",
      [
        { value: 0, label: "CH1" },
        { value: 1, label: "CH2" },
        { value: 2, label: "Math" },
      ],
      () => s().source,
      (v) => upd((q) => (q.source = v)),
    );
    const lane = seg<0 | 1>(
      "Lane",
      [
        { value: 0, label: "Lane 1" },
        { value: 1, label: "Lane 2" },
      ],
      () => this.lane,
      (v) => ((this.lane = v), this.refresh(true)),
    );
    const dir = seg<"rising" | "falling" | "either">(
      "Edge",
      [
        { value: "rising", label: "Rising" },
        { value: "falling", label: "Falling" },
        { value: "either", label: "Either" },
      ],
      () => s().edge,
      (v) => upd((q) => (q.edge = v)),
    );
    const level = siField("Level", "V", () => s().level, (v) => upd((q) => (q.level = v)));
    const lo = siField("Low", "V", () => s().level, (v) => upd((q) => (q.level = v)));
    const hi = siField("High", "V", () => s().level2, (v) => upd((q) => (q.level2 = v)));
    const glevel = siField("Level", "V", () => s().level, (v) => upd((q) => (q.level = v)));
    const width = siField("Narrower than", "s", () => s().width, (v) => upd((q) => (q.width = Math.max(1e-9, v))));
    const byte = h("input", { class: "field srch-num", type: "text", spellcheck: "false", placeholder: "0x41, 'A' or 65", "aria-label": "Byte value" });
    byte.addEventListener("input", () => {
      this.byteText = byte.value;
      byte.classList.toggle("invalid", byte.value.trim() !== "" && parseByte(byte.value) === null);
      this.refresh(true);
    });
    const errs = h("input", { type: "checkbox" });
    errs.addEventListener("change", () => ((this.errors = errs.checked), this.refresh(true)));

    this.syncs.push(mode.sync, source.sync, lane.sync, dir.sync, level.sync, lo.sync, hi.sync, glevel.sync, width.sync);
    this.rows = {
      edge: h("div", { class: "srch-row" }, dir.el, level.el),
      runt: h("div", { class: "srch-row" }, lo.el, hi.el),
      glitch: h("div", { class: "srch-row" }, glevel.el, width.el),
      byte: h("div", { class: "srch-row" }, h("label", { class: "srch-field" }, h("span", {}, "Value"), byte), h("label", { class: "dt-check" }, errs, "Errors instead")),
    };
    this.sourceRow = h("div", { class: "srch-row" }, source.el);
    this.laneRow = h("div", { class: "srch-row" }, lane.el);

    const prev = h("button", { class: "btn-ghost", type: "button", title: "Previous hit (,)", onclick: () => this.step(-1) }, "‹ Prev");
    const next = h("button", { class: "btn-ghost", type: "button", title: "Next hit (.)", onclick: () => this.step(1) }, "Next ›");
    this.info = h("span", { class: "sheet-hint", role: "status", "aria-live": "polite" });
    this.hint = h("p", { class: "ctl-note srch-hint" }, "The record changes while the scope runs: stop (R) or pause (Space) to step through one record.");
    this.body = h("tbody", {});
    this.sheet.body.append(
      h("div", { class: "dt-tools" }, mode.el),
      this.sourceRow,
      this.laneRow,
      ...Object.values(this.rows),
      h(
        "div",
        { class: "dt-scroll" },
        h("table", { class: "dt" }, h("thead", {}, h("tr", {}, h("th", {}, "#"), h("th", {}, "Time"), h("th", {}, "Event"), h("th", {}, "Detail"))), this.body),
      ),
      this.hint,
      h("div", { class: "sheet-actions" }, this.info, h("div", { class: "srch-nav" }, prev, next)),
    );

    app.on((c) => {
      if (!this.sheet.isOpen) return;
      if (c === "settings") this.syncAll();
      if (c === "frame") {
        const now = performance.now();
        if (now - this.last < 200) return;
        this.last = now;
        this.refresh(false);
      }
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) return this.sheet.close();
    const app = this.app;
    const ch = app.view.selected;
    const t = app.settings.trigger;
    // Start from the trigger level when searching the trigger source, else
    // halfway between the trace's extremes on screen.
    const sc = ch === 2 ? app.settings.math : app.settings.channels[ch];
    const span = traceSpan(app, ch);
    const level = t.source === ch ? t.level : span ? (span[0] + span[1]) / 2 : -sc.offset;
    if (this.mode !== "byte") {
      app.update((s) => {
        s.search.enabled = true;
        s.search.kind = this.mode as SearchKind;
        s.search.source = ch;
        s.search.level = level;
        s.search.level2 = span && t.source !== ch ? span[0] + 0.9 * (span[1] - span[0]) : level + sc.voltsPerDiv;
        if (span && t.source !== ch) s.search.level = this.mode === "runt" ? span[0] + 0.1 * (span[1] - span[0]) : level;
      });
    }
    this.current = -1;
    this.key = "";
    this.syncAll();
    this.sheet.show();
    this.refresh(true);
  }

  /** Step to the next (1) or previous (−1) hit from the zoom centre. */
  step(dir: 1 | -1): void {
    if (!this.sheet.isOpen) this.toggle();
    if (!this.hits.length) return;
    const z = this.app.settings.display.zoom;
    const from = this.current >= 0 ? (this.hits[this.current]?.t ?? 0) : z.enabled ? z.center : dir > 0 ? -Infinity : Infinity;
    this.go(stepHit(this.hits, from, dir));
  }

  private go(i: number): void {
    const hit = this.hits[i];
    if (!hit) return;
    this.current = i;
    this.app.view.searchCurrent = i;
    this.app.update((s) => goToEvent(s, hit.t + hit.width / 2));
    this.renderRows();
    this.body.querySelector<HTMLElement>(`tr[data-i="${i}"]`)?.scrollIntoView({ block: "nearest" });
  }

  private setMode(m: Mode): void {
    this.mode = m;
    this.current = -1;
    this.app.update((s) => {
      s.search.enabled = m !== "byte";
      if (m !== "byte") s.search.kind = m;
    });
    this.syncAll();
    this.refresh(true);
  }

  private closed(): void {
    this.app.view.searchMarks = [];
    this.app.view.searchCurrent = -1;
    if (this.app.settings.search.enabled) this.app.update((s) => (s.search.enabled = false), { undoable: false });
  }

  private syncAll(): void {
    this.syncs.forEach((f) => f());
    for (const [k, el] of Object.entries(this.rows)) el.hidden = k !== this.mode;
    this.sourceRow.hidden = this.mode === "byte";
    this.laneRow.hidden = this.mode !== "byte";
  }

  private match(): ByteMatch {
    if (this.errors) return { kind: "errors" };
    const v = parseByte(this.byteText);
    return v === null ? { kind: "any" } : { kind: "value", value: v };
  }

  private refresh(force: boolean): void {
    const app = this.app;
    if (this.mode === "byte") {
      this.hits = byteHits(app.frame, this.lane, this.match());
      this.more = false;
    } else {
      const r = signalHits(app.frame, app.settings);
      this.hits = r.hits;
      this.more = r.more;
    }
    app.view.searchMarks = this.hits.map((h) => h.t);
    const key = `${this.hits.length}:${this.hits[0]?.t}:${this.hits[this.hits.length - 1]?.t}`;
    if (!force && key === this.key) return;
    this.key = key;
    if (this.current >= this.hits.length) this.current = -1;
    app.view.searchCurrent = this.current;
    this.renderRows();
  }

  private label(hit: SearchHit): [string, string] {
    if (this.mode === "byte") {
      const v = hit.value ?? 0;
      const ch = v >= 32 && v < 127 ? ` '${String.fromCharCode(v)}'` : "";
      return [annotationName(hit.code ?? 0), `0x${v.toString(16).padStart(2, "0").toUpperCase()}${ch}`];
    }
    const src = this.app.settings.search.source;
    const name = src === 2 ? "Math" : `CH${src + 1}`;
    if (this.mode === "edge") return [`${hit.rising ? "Rising" : "Falling"} edge`, name];
    const kind = this.mode === "runt" ? "runt" : "glitch";
    return [`${hit.rising ? "Positive" : "Negative"} ${kind}`, formatSI(hit.width, "s", { sig: 3 })];
  }

  private renderRows(): void {
    const n = this.hits.length;
    const shown = Math.min(n, MAX_ROWS);
    setText(
      this.info,
      n === 0
        ? "No hits in this record."
        : `${n}${this.more ? "+" : ""} hit${n === 1 ? "" : "s"}${this.current >= 0 ? ` · ${this.current + 1} of ${n}` : ""}${n > shown ? ` · first ${shown} listed` : ""}`,
    );
    const st = this.app.status.state;
    this.hint.hidden = st === "stopped" || st === "paused";
    if (n === 0) {
      const what = this.mode === "byte" ? `Nothing decoded matches in lane ${this.lane + 1}.` : "No hits. Adjust the level or widen the time base.";
      this.body.replaceChildren(h("tr", {}, h("td", { class: "dt-empty", colspan: "4" }, what)));
      return;
    }
    this.body.replaceChildren(
      ...this.hits.slice(0, shown).map((hit, i) => {
        const [ev, detail] = this.label(hit);
        const tr = h(
          "tr",
          { tabindex: "0", "data-i": String(i), class: i === this.current ? "cur" : "" },
          h("td", { class: "num" }, String(i + 1)),
          h("td", { class: "num" }, formatSI(hit.t, "s", { sig: 5 })),
          h("td", {}, ev),
          h("td", { class: "num" }, detail),
        );
        tr.addEventListener("click", () => this.go(i));
        tr.addEventListener("keydown", (e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            this.go(i);
          }
        });
        return tr;
      }),
    );
  }
}
