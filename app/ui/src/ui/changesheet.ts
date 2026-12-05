// "Changed settings": every setting that differs from the defaults, with a
// reset per row and one for all. Resets are undoable like any change.

import { defaultSettings } from "../ipc/defaults";
import type { App } from "../state/app";
import { changedSettings, resetPath } from "../state/changes";
import { h, icon, ICONS } from "./dom";
import { Sheet } from "./sheet";

export class ChangeSheet {
  private sheet: Sheet;
  private list: HTMLElement;
  private empty: HTMLElement;
  private resetAll: HTMLButtonElement;
  private key = "";

  constructor(private app: App) {
    this.sheet = new Sheet("Changed settings", { cls: "changes" });
    this.list = h("ul", { class: "chg-list" });
    this.empty = h("p", { class: "sheet-lede" }, "Everything is at its default.");
    this.resetAll = h("button", { class: "btn-ghost", type: "button", onclick: () => this.reset(null) }, "Reset all");
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "Settings that differ from a fresh start. Ctrl+Z undoes a reset."),
      this.list,
      this.empty,
      h("div", { class: "sheet-actions" }, h("span", { class: "sheet-hint" }, "Plot width and theme are not listed."), this.resetAll),
    );
    app.on((c) => {
      if (c === "settings" && this.sheet.isOpen) this.render();
    });
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  toggle(): void {
    if (this.sheet.isOpen) this.sheet.close();
    else {
      this.key = "";
      this.render();
      this.sheet.show();
    }
  }

  private reset(path: string | null): void {
    const defs = defaultSettings();
    this.app.update((s) => {
      for (const c of path ? [{ path }] : changedSettings(s, defs)) resetPath(s, defs, c.path);
    });
  }

  private render(): void {
    const rows = changedSettings(this.app.settings, defaultSettings());
    const key = JSON.stringify(rows);
    if (key === this.key) return;
    this.key = key;
    this.empty.hidden = rows.length > 0;
    this.resetAll.disabled = rows.length === 0;
    this.list.replaceChildren(
      ...rows.map((r) =>
        h(
          "li",
          { class: "chg-row" },
          h("span", { class: "chg-name" }, r.label),
          h("span", { class: "chg-val" }, r.value),
          h("span", { class: "chg-def", title: "Default" }, r.def),
          h("button", { class: "icon-btn", type: "button", title: `Reset to ${r.def}`, "aria-label": `Reset ${r.label}`, onclick: () => this.reset(r.path) }, icon(ICONS.history, 14)),
        ),
      ),
    );
  }
}
