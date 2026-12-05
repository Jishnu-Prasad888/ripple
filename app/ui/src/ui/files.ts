// Captures: save panel (note + tags), open, export, captures browser.

import type { CaptureInfo, ExportFormat } from "../ipc/types";
import type { App } from "../state/app";
import { thumbnailPath } from "../state/tools";
import { formatPoints, formatRate } from "../util/si";
import { h, icon, ICONS } from "./dom";
import { Sheet } from "./sheet";

/** Local timestamp for file names, e.g. `2026-12-05_22-41-07`. */
export function stamp(d = new Date()): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}_${p(d.getHours())}-${p(d.getMinutes())}-${p(d.getSeconds())}`;
}

export function parseTags(text: string): string[] {
  return [...new Set(text.split(/[,\s]+/).map((t) => t.trim().replace(/^#/, "")).filter(Boolean))].slice(0, 16);
}

export class SavePanel {
  private sheet: Sheet;
  private note: HTMLTextAreaElement;
  private tags: HTMLInputElement;
  private saveBtn: HTMLButtonElement;

  constructor(private app: App) {
    this.sheet = new Sheet("Save capture", { cls: "save-panel" });
    this.note = h("textarea", { class: "field", rows: 3, placeholder: "What is this signal? (optional)", "aria-label": "Note" });
    this.tags = h("input", { class: "field", type: "text", placeholder: "e.g. pwm, motor, ringing", "aria-label": "Tags" });
    this.saveBtn = h("button", { class: "btn-primary", type: "button" }, "Save");
    const asBtn = h("button", { class: "btn-ghost", type: "button" }, "Save as…");
    this.saveBtn.addEventListener("click", () => void this.save(false));
    asBtn.addEventListener("click", () => void this.save(true));
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        void this.save(false);
      }
    };
    this.note.addEventListener("keydown", onKey);
    this.tags.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        void this.save(false);
      }
    });
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "Saves the full-resolution record behind the screen, with every setting and the calibration used."),
      h("label", { class: "field-label" }, "Note", this.note),
      h("label", { class: "field-label" }, "Tags", this.tags),
      h("div", { class: "sheet-actions" }, h("span", { class: "sheet-hint" }, "Ctrl+Enter saves to ~/Documents/Ripple"), asBtn, this.saveBtn),
    );
  }

  open(): void {
    this.sheet.show();
    this.note.focus();
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  private async save(pick: boolean): Promise<void> {
    let path: string | null = null;
    if (pick) {
      path = (await this.app.run("Save dialog", () => this.app.backend.pickSavePath("ripple", `ripple_${stamp()}.ripple`))) ?? null;
      if (!path) return;
    }
    this.saveBtn.disabled = true;
    const saved = await this.app.run("Save", () => this.app.backend.saveCapture(path, this.note.value.trim(), parseTags(this.tags.value)));
    this.saveBtn.disabled = false;
    if (saved) {
      this.app.toast(`Saved ${saved}`, "ok");
      this.note.value = "";
      this.tags.value = "";
      this.sheet.close();
    }
  }
}

export async function openCaptureFlow(app: App): Promise<void> {
  const path = await app.run("Open dialog", () => app.backend.pickOpenCapture());
  if (!path) return;
  const ok = await app.run("Open", async () => {
    await app.backend.openCapture(path);
    // The capture carries the view it was saved with.
    app.replaceSettings(await app.backend.getSettings());
    return true;
  });
  if (ok) app.toast(`Replaying ${path.split(/[\\/]/).pop()}`, "info");
}

export async function exportFlow(app: App, fmt: ExportFormat): Promise<void> {
  const path = await app.run("Export dialog", () => app.backend.pickSavePath(fmt, `ripple_${stamp()}.${fmt}`));
  if (!path) return;
  const ok = await app.run("Export", async () => {
    await app.backend.exportCapture(path, fmt);
    return true;
  });
  if (ok) app.toast(`Exported ${path.split(/[\\/]/).pop()}`, "ok");
}

const SVG_NS = "http://www.w3.org/2000/svg";

/** Sparkline of the capture's channels from its stored thumbnail; empty box when the file has none. */
function thumbnail(c: CaptureInfo): SVGSVGElement {
  const w = 96;
  const ht = 34;
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("class", "cap-thumb");
  svg.setAttribute("viewBox", `0 0 ${w} ${ht}`);
  svg.setAttribute("width", String(w));
  svg.setAttribute("height", String(ht));
  svg.setAttribute("aria-hidden", "true");
  const th = (c.thumbnail ?? []).slice(0, 2);
  // Fit the codes actually used, so small signals still read.
  let lo = 255;
  let hi = 0;
  for (const t of th) for (const v of [...t.min, ...t.max]) ((lo = Math.min(lo, v)), (hi = Math.max(hi, v)));
  const pad = Math.max(4, (hi - lo) * 0.1);
  th.forEach((t, i) => {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", thumbnailPath(t, w, ht, hi > lo ? [lo - pad, hi + pad] : [0, 255]));
    p.setAttribute("class", `ch${i + 1}`);
    svg.append(p);
  });
  return svg;
}

export class CapturesBrowser {
  private sheet: Sheet;
  private list: HTMLElement;
  private filter: HTMLInputElement;
  private items: CaptureInfo[] = [];

  constructor(private app: App) {
    this.sheet = new Sheet("Captures", { cls: "captures" });
    this.filter = h("input", { class: "field", type: "search", placeholder: "Filter by note, tag or name", "aria-label": "Filter captures" });
    this.filter.addEventListener("input", () => this.render());
    this.list = h("ul", { class: "cap-list" });
    const openFile = h("button", { class: "btn-ghost", type: "button", onclick: () => void openCaptureFlow(app) }, icon(ICONS.open, 14), "Open file…");
    const TITLES: Partial<Record<ExportFormat, string>> = { sr: "sigrok session: opens in PulseView", vcd: "Value Change Dump: opens in GTKWave" };
    const exp = (fmt: ExportFormat) => h("button", { class: "btn-small", type: "button", title: TITLES[fmt] ?? "", onclick: () => void exportFlow(app, fmt) }, fmt === "sr" ? ".sr" : fmt.toUpperCase());
    this.sheet.body.append(
      h("div", { class: "cap-tools" }, this.filter, openFile),
      this.list,
      h("div", { class: "cap-export" }, h("span", { class: "sheet-hint" }, "Export the current record as"), exp("csv"), exp("npy"), exp("wav"), exp("sr"), exp("vcd")),
    );
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  async open(): Promise<void> {
    this.sheet.show();
    this.list.replaceChildren(h("li", { class: "cap-empty" }, "Loading…"));
    this.items = (await this.app.run("List captures", () => this.app.backend.listCaptures())) ?? [];
    this.render();
  }

  private render(): void {
    const q = this.filter.value.trim().toLowerCase();
    const items = this.items.filter((c) => !q || `${c.name} ${c.note} ${c.tags.join(" ")}`.toLowerCase().includes(q));
    if (!items.length) {
      this.list.replaceChildren(h("li", { class: "cap-empty" }, this.items.length ? "No capture matches the filter." : "No captures yet. Press Ctrl+S to save the current record."));
      return;
    }
    this.list.replaceChildren(
      ...items.map((c) => {
        const d = new Date(c.timestamp);
        const when = Number.isNaN(d.getTime()) ? c.timestamp : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
        const li = h(
          "li",
          { class: "cap-item" },
          h(
            "button",
            { class: "cap-open", type: "button", title: c.path },
            thumbnail(c),
            h("span", { class: "cap-when" }, when),
            h("span", { class: "cap-note" }, c.note || c.name),
            h(
              "span",
              { class: "cap-meta" },
              `${formatRate(c.sampleRate)} · ${formatPoints(c.recordLength)} · ${c.channels === 2 ? "CH1 + CH2" : "CH1"}`,
            ),
            c.tags.length ? h("span", { class: "cap-tags" }, ...c.tags.map((t) => h("span", { class: "tag" }, t))) : null,
          ),
        );
        li.querySelector("button")?.addEventListener("click", async () => {
          const ok = await this.app.run("Open", async () => {
            await this.app.backend.openCapture(c.path);
            this.app.replaceSettings(await this.app.backend.getSettings());
            return true;
          });
          if (ok) {
            this.app.toast(`Replaying ${c.name}`, "info");
            this.sheet.close();
          }
        });
        return li;
      }),
    );
  }
}
