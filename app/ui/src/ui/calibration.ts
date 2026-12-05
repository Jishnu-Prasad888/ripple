// Calibration wizard: zero (inputs grounded) then gain (probes on the cal output), per channel.

import type { CalibrationResult, ChannelIndex } from "../ipc/types";
import type { App } from "../state/app";
import { formatSI } from "../util/si";
import { h } from "./dom";
import { Sheet } from "./sheet";

type Step = "intro" | "zero" | "gain" | "done";

const STEPS: { id: Step; title: string; text: string }[] = [
  { id: "intro", title: "Before you start", text: "Let the scope warm up for a few minutes. Calibration is stored per device serial and works on both channels." },
  { id: "zero", title: "Zero offset", text: "Disconnect the probes or short both inputs to ground, then measure. Ripple records the offset at every hardware gain." },
  { id: "gain", title: "Gain", text: "Connect both probe tips to the calibration output (and their ground clips to ground), then measure." },
  { id: "done", title: "Save", text: "Save the calibration. It always goes to the config file; writing the EEPROM keeps it with the scope." },
];

export class CalibrationWizard {
  private sheet: Sheet;
  private step: Step = "intro";
  private results: Record<"zero" | "gain", (CalibrationResult | null)[]> = { zero: [null, null], gain: [null, null] };
  private content: HTMLElement;
  private rail: HTMLElement;
  private busy = false;
  private eeprom = false;

  constructor(private app: App) {
    this.sheet = new Sheet("Calibration", { cls: "calib" });
    this.rail = h("ol", { class: "cal-rail" });
    this.content = h("div", { class: "cal-content" });
    this.sheet.body.append(this.rail, this.content);
  }

  get isOpen(): boolean {
    return this.sheet.isOpen;
  }

  open(): void {
    this.step = "intro";
    this.results = { zero: [null, null], gain: [null, null] };
    this.render();
    this.sheet.show();
  }

  private go(s: Step): void {
    this.step = s;
    this.render();
  }

  private async measure(kind: "zero" | "gain"): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    this.render();
    for (const ch of [0, 1] as ChannelIndex[]) {
      const r = await this.app.run(`Measure CH${ch + 1}`, () => this.app.backend.calibrationMeasure(kind, ch));
      this.results[kind][ch] = r ?? null;
      this.render();
    }
    this.busy = false;
    this.render();
  }

  private render(): void {
    const idx = STEPS.findIndex((s) => s.id === this.step);
    this.rail.replaceChildren(
      ...STEPS.map((s, i) => h("li", { class: `cal-step ${i < idx ? "done" : i === idx ? "on" : ""}`, "aria-current": i === idx ? "step" : null }, h("span", { class: "cal-num" }, String(i + 1)), s.title)),
    );
    const step = STEPS[idx] ?? STEPS[0]!;
    const nodes: Node[] = [h("h3", { class: "cal-title" }, step.title), h("p", { class: "cal-text" }, step.text)];
    if (this.step === "gain") nodes.push(h("p", { class: "cal-text dim" }, `Calibration output is set to ${formatSI(this.app.settings.calOutputHz, "Hz", { sig: 4, trim: true })}.`));
    if (this.step === "zero" || this.step === "gain") {
      const kind = this.step;
      nodes.push(this.table(kind));
      const measure = h("button", { class: "btn-primary", type: "button", disabled: this.busy }, this.busy ? "Measuring…" : this.results[kind][0] ? "Measure again" : "Measure");
      measure.addEventListener("click", () => void this.measure(kind));
      const ok = this.results[kind].every((r) => r && r.perGain.every((g) => g.ok));
      const next = h("button", { class: "btn-ghost", type: "button", disabled: !ok || this.busy }, "Next");
      next.addEventListener("click", () => this.go(kind === "zero" ? "gain" : "done"));
      nodes.push(h("div", { class: "sheet-actions" }, measure, next));
    } else if (this.step === "intro") {
      const reset = h("button", { class: "btn-ghost", type: "button" }, "Restore factory values");
      reset.addEventListener("click", async () => {
        const ok = await this.app.run("Reset calibration", async () => {
          await this.app.backend.calibrationReset();
          return true;
        });
        if (ok) this.app.toast("Calibration reset to factory/EEPROM values", "ok");
      });
      const start = h("button", { class: "btn-primary", type: "button" }, "Start");
      start.addEventListener("click", () => this.go("zero"));
      nodes.push(h("div", { class: "sheet-actions" }, reset, start));
    } else {
      const eeprom = h("input", { type: "checkbox" });
      eeprom.checked = this.eeprom;
      eeprom.addEventListener("change", () => (this.eeprom = eeprom.checked));
      const save = h("button", { class: "btn-primary", type: "button" }, "Save calibration");
      save.addEventListener("click", async () => {
        const ok = await this.app.run("Save calibration", async () => {
          await this.app.backend.calibrationCommit(this.eeprom);
          return true;
        });
        if (ok) {
          this.app.toast(this.eeprom ? "Calibration saved to the config file and EEPROM" : "Calibration saved to the config file", "ok");
          this.sheet.close();
        }
      });
      nodes.push(h("label", { class: "check" }, eeprom, "Also write to the scope's EEPROM"), h("div", { class: "sheet-actions" }, save));
    }
    this.content.replaceChildren(...nodes);
  }

  private table(kind: "zero" | "gain"): HTMLElement {
    const gains = [1, 2, 5, 10];
    const head = h("tr", {}, h("th", {}, "Gain"), h("th", { class: "c1" }, "CH1"), h("th", { class: "c2" }, "CH2"));
    const rows = gains.map((g) =>
      h(
        "tr",
        {},
        h("td", {}, `×${g}`),
        ...([0, 1] as const).map((ch) => {
          const r = this.results[kind][ch]?.perGain.find((x) => x.gain === g);
          if (!r) return h("td", { class: "na" }, this.busy ? "…" : "—");
          const text = kind === "zero" ? formatSI(r.offset, "V", { sig: 3, sign: true }) : `${(r.gainFactor * 100 - 100 >= 0 ? "+" : "−")}${Math.abs(r.gainFactor * 100 - 100).toFixed(2)} %`;
          return h("td", { class: r.ok ? "ok" : "bad" }, text);
        }),
      ),
    );
    const msgs = this.results[kind].filter(Boolean).map((r) => h("p", { class: "cal-text dim" }, (r as CalibrationResult).message));
    return h("div", {}, h("table", { class: "cal-table" }, h("thead", {}, head), h("tbody", {}, ...rows)), ...msgs);
  }
}
