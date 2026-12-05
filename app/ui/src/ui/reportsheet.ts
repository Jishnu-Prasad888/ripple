// "Report": a title and notes, then one self-contained HTML file with the
// screen (light theme, for paper), measurements, setup and changed
// settings. The file has its own Print button for PDF.

import { version as APP_VERSION } from "../../package.json";
import { defaultSettings } from "../ipc/defaults";
import type { App } from "../state/app";
import { changedSettings } from "../state/changes";
import { buildReport } from "../state/report";
import { h } from "./dom";
import { stamp } from "./files";
import { renderScreenshot } from "./screenshot";
import { Sheet } from "./sheet";

export class ReportSheet {
  private sheet: Sheet;
  private title: HTMLInputElement;
  private notes: HTMLTextAreaElement;
  private dark: HTMLInputElement;
  private saveBtn: HTMLButtonElement;

  constructor(
    private app: App,
    private screenSize: () => { width: number; height: number },
  ) {
    this.sheet = new Sheet("Report", { cls: "report" });
    this.title = h("input", { class: "field", type: "text", placeholder: "e.g. Motor PWM at 40 % load", "aria-label": "Title" });
    this.notes = h("textarea", { class: "field", rows: 5, placeholder: "What you measured, how it was connected, what you concluded (optional)", "aria-label": "Notes" });
    this.dark = h("input", { type: "checkbox" });
    this.saveBtn = h("button", { class: "btn-primary", type: "button", onclick: () => void this.save(false) }, "Save report");
    const asBtn = h("button", { class: "btn-ghost", type: "button", onclick: () => void this.save(true) }, "Save as…");
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
        e.preventDefault();
        void this.save(false);
      }
    };
    this.title.addEventListener("keydown", onKey);
    this.notes.addEventListener("keydown", onKey);
    this.sheet.body.append(
      h("p", { class: "sheet-lede" }, "One HTML file with the screen, the measurements and their statistics, the setup and your notes. Open it in a browser and print to PDF."),
      h("label", { class: "field-label" }, "Title", this.title),
      h("label", { class: "field-label" }, "Notes", this.notes),
      h("label", { class: "dt-check" }, this.dark, "Keep the dark screen (uses more ink)"),
      h("div", { class: "sheet-actions" }, h("span", { class: "sheet-hint" }, "Ctrl+Enter saves to ~/Documents/Ripple"), asBtn, this.saveBtn),
    );
  }

  toggle(): void {
    if (this.sheet.isOpen) this.sheet.close();
    else {
      this.sheet.show();
      this.title.focus();
    }
  }

  /** The report for what is on screen now. */
  build(): string {
    const { width, height } = this.screenSize();
    let image: string | null = null;
    try {
      // Waveform only: the tables below carry the readouts. renderScreenshot gives bare base64.
      image = width > 0 && height > 0 ? `data:image/png;base64,${renderScreenshot(this.app, width, height, { theme: this.dark.checked ? "dark" : "light", waveformOnly: true })}` : null;
    } catch {
      // No WebGL (or a lost context): the report goes out without the picture.
      image = null;
    }
    return buildReport({
      title: this.title.value,
      notes: this.notes.value,
      image,
      settings: this.app.settings,
      status: this.app.status,
      changes: changedSettings(this.app.settings, defaultSettings()),
      date: new Date(),
      appVersion: APP_VERSION,
    });
  }

  private async save(pick: boolean): Promise<void> {
    let path: string | null = null;
    if (pick) {
      path = (await this.app.run("Save dialog", () => this.app.backend.pickSavePath("html", `ripple_report_${stamp()}.html`))) ?? null;
      if (!path) return;
    }
    this.saveBtn.disabled = true;
    const html = this.build();
    const where = await this.app.run("Report", () => this.app.backend.saveReport(html, path));
    this.saveBtn.disabled = false;
    if (where) {
      this.app.toast(`Report saved to ${where}`, "ok");
      this.sheet.close();
    }
  }
}
