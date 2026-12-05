// Data logger and setups: record the raw stream to disk; save and recall
// named instrument setups.

import type { SetupInfo } from "../ipc/types";
import type { App } from "../state/app";
import { formatBytes, formatCount } from "../util/si";
import type { Action } from "./actions";
import { h, icon, ICONS, setText } from "./dom";
import { Sheet } from "./sheet";
import { formatElapsed } from "./statusbar";

const LIMITS: { value: number | null; label: string }[] = [
  { value: null, label: "No limit" },
  { value: 100 * 2 ** 20, label: "100 MiB" },
  { value: 2 ** 30, label: "1 GiB" },
  { value: 10 * 2 ** 30, label: "10 GiB" },
  { value: 100 * 2 ** 30, label: "100 GiB" },
];

export class LoggerSheet {
  private sheet: Sheet;
  private path: HTMLInputElement;
  private limit: HTMLSelectElement;
  private btn: HTMLButtonElement;
  private stats: HTMLElement;
  private vals: { bytes: HTMLElement; samples: HTMLElement; seconds: HTMLElement };

  constructor(private app: App) {
    this.sheet = new Sheet("Data logger", { cls: "logger" });
    this.path = h("input", { class: "field", type: "text", placeholder: "Captures folder, ripple_log_<time>.ripple", spellcheck: "false", "aria-label": "File" });
    const pick = h("button", { class: "btn-ghost", type: "button" }, icon(ICONS.folder, 14), "Choose…");
    pick.addEventListener("click", async () => {
      const p = await app.run("Save dialog", () => app.backend.pickSavePath("ripple", "ripple_log.ripple"));
      if (p) this.path.value = p;
    });
    this.limit = h("select", { class: "ctl-select", "aria-label": "Size limit" }, ...LIMITS.map((l, i) => h("option", { value: String(i) }, l.label)));
    this.limit.value = "2";
    this.btn = h("button", { class: "btn-primary", type: "button" }, "Start recording");
    this.btn.addEventListener("click", () => void this.toggleRun());
    const stat = (k: string) => {
      const v = h("span", { class: "lg-v" }, "—");
      return [h("div", { class: "lg-stat" }, h("span", { class: "lg-k" }, k), v), v] as const;
    };
    const [b, bv] = stat("Written");
    const [s, sv] = stat("Samples");
    const [t, tv] = stat("Elapsed");
    this.vals = { bytes: bv, samples: sv, seconds: tv };
    this.stats = h("div", { class: "lg-stats" }, b, s, t);
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "Records every sample of the live stream at full rate to a chunked .ripple file you can open later."),
      h("label", { class: "field-label" }, "File", h("div", { class: "cap-tools" }, this.path, pick)),
      h("label", { class: "field-label" }, "Stop at", this.limit),
      this.stats,
      h("div", { class: "sheet-actions" }, h("span", { class: "sheet-hint" }, "Shift+R starts and stops"), this.btn),
    );
    app.on((c) => {
      if (c === "status" && this.sheet.isOpen) this.update();
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) this.sheet.close();
    else {
      this.sheet.show();
      this.update();
    }
  }

  async toggleRun(): Promise<void> {
    const app = this.app;
    if (app.status.logger) {
      const ok = await app.run("Stop logger", async () => {
        await app.backend.loggerStop();
        return true;
      });
      if (ok) app.toast("Logger stopped", "info");
      return;
    }
    const lim = LIMITS[Number(this.limit.value)]?.value ?? null;
    const p = await app.run("Start logger", () => app.backend.loggerStart(this.path.value.trim() || null, lim));
    if (p) app.toast(`Recording to ${p}`, "ok");
  }

  private update(): void {
    const lg = this.app.status.logger ?? null;
    setText(this.btn, lg ? "Stop recording" : "Start recording");
    this.btn.classList.toggle("danger", !!lg);
    this.path.disabled = this.limit.disabled = !!lg;
    if (lg) this.path.value = lg.path;
    this.stats.classList.toggle("on", !!lg);
    setText(this.vals.bytes, lg ? formatBytes(lg.bytes) : "—");
    setText(this.vals.samples, lg ? formatCount(lg.samples) : "—");
    setText(this.vals.seconds, lg ? formatElapsed(lg.seconds) : "—");
  }
}

export class SetupsSheet {
  private sheet: Sheet;
  private name: HTMLInputElement;
  private list: HTMLElement;
  private items: SetupInfo[] = [];

  constructor(private app: App) {
    this.sheet = new Sheet("Setups", { cls: "setups" });
    this.name = h("input", { class: "field", type: "text", placeholder: "Name this setup", spellcheck: "false", "aria-label": "Setup name" });
    const save = h("button", { class: "btn-primary", type: "button" }, "Save");
    save.addEventListener("click", () => void this.save());
    this.name.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        void this.save();
      }
    });
    this.list = h("ul", { class: "cap-list" });
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "A setup stores every channel, timebase, trigger, decoder and analysis setting under a name."),
      h("div", { class: "cap-tools" }, this.name, save),
      this.list,
    );
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  /** Last listed setups, for the command palette. */
  get cached(): readonly SetupInfo[] {
    return this.items;
  }

  async open(focusName = false): Promise<void> {
    this.sheet.show();
    if (focusName) this.name.focus();
    await this.refresh();
  }

  toggle(): void {
    if (this.sheet.isOpen) this.sheet.close();
    else void this.open();
  }

  async refresh(): Promise<void> {
    this.items = (await this.app.run("List setups", () => this.app.backend.listSetups())) ?? this.items;
    if (this.sheet.isOpen) this.render();
  }

  async load(name: string): Promise<void> {
    const s = await this.app.run("Load setup", () => this.app.backend.loadSetup(name));
    if (!s) return;
    this.app.replaceSettings(s);
    this.app.toast(`Loaded setup “${name}”`, "ok");
  }

  private async save(): Promise<void> {
    const n = this.name.value.trim();
    if (!n) {
      this.name.focus();
      return;
    }
    const exists = this.items.some((i) => i.name === n);
    const ok = await this.app.run("Save setup", async () => {
      await this.app.backend.saveSetup(n);
      return true;
    });
    if (!ok) return;
    this.app.toast(exists ? `Replaced setup “${n}”` : `Saved setup “${n}”`, "ok");
    this.name.value = "";
    await this.refresh();
  }

  private render(): void {
    if (!this.items.length) {
      this.list.replaceChildren(h("li", { class: "cap-empty" }, "No setups yet. Name the current one above to save it."));
      return;
    }
    this.list.replaceChildren(
      ...this.items.map((it) => {
        const d = new Date(it.modified);
        const when = Number.isNaN(d.getTime()) ? it.modified : d.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
        const del = h("button", { class: "icon-btn", type: "button", "aria-label": `Delete setup ${it.name}`, title: "Delete" }, icon(ICONS.close, 12));
        del.addEventListener("click", async () => {
          const ok = await this.app.run("Delete setup", async () => {
            await this.app.backend.deleteSetup(it.name);
            return true;
          });
          if (ok) {
            this.app.toast(`Deleted setup “${it.name}”`, "info");
            await this.refresh();
          }
        });
        const open = h("button", { class: "cap-open", type: "button", title: `Load ${it.name}` }, h("span", { class: "cap-note" }, it.name), h("span", { class: "cap-when" }, when));
        open.addEventListener("click", () => void this.load(it.name));
        return h("li", { class: "setup-item" }, open, del);
      }),
    );
  }

  /** Palette entries: one "Load setup" per known setup. */
  paletteActions(): Action[] {
    return this.items.map((it) => ({ id: `setup:${it.name}`, title: `Load setup: ${it.name}`, group: "Files" as const, run: () => void this.load(it.name) }));
  }
}
