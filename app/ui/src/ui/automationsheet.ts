// "Remote control and actions": the SCPI server switch and port, and what
// happens on a trigger or a mask failure. Changes apply at once. Running a
// command needs its own switch, which only this sheet can turn on.

import type { ActionEvent, ActionsConfig, AutomationState } from "../ipc/types";
import type { App } from "../state/app";
import { segmented, toggle, type Control } from "./controls";
import { h, setText, toggleClass } from "./dom";
import { Sheet } from "./sheet";

const PY_EXAMPLE = `from ripple_remote import Ripple
with Ripple() as scope:
    print(scope.measure("freq", 1))`;

export class AutomationSheet {
  private sheet: Sheet;
  private state: AutomationState | null = null;
  private controls: Control[] = [];
  private remoteNote: HTMLElement;
  private actionsNote: HTMLElement;
  private port: HTMLInputElement;
  private command: HTMLInputElement;
  private interval: HTMLInputElement;
  private commandRow: HTMLElement;
  private actionsBody: HTMLElement;
  private timer: ReturnType<typeof setInterval> | null = null;

  constructor(private app: App) {
    this.sheet = new Sheet("Remote control and actions", { cls: "automation", onClose: () => this.stopPolling() });
    const st = () => this.state;
    const act = () => this.state?.actions;
    const setActions = (f: (a: ActionsConfig) => void) => {
      const a = act();
      if (!a) return;
      const next = { ...a };
      f(next);
      void this.apply(() => this.app.backend.setActions(next));
    };

    const remoteOn = toggle(
      "Listen on 127.0.0.1",
      () => st()?.remote.enabled ?? false,
      (v) => {
        const r = st()?.remote;
        if (r) void this.apply(() => this.app.backend.setRemote({ ...r, enabled: v }));
      },
    );
    this.port = h("input", { class: "field auto-num", type: "number", min: "1", max: "65535", step: "1", "aria-label": "Port" });
    this.port.addEventListener("change", () => {
      const r = st()?.remote;
      const p = Math.round(Number(this.port.value));
      if (!r || !(p >= 1 && p <= 65535)) {
        toggleClass(this.port, "invalid", true);
        return;
      }
      toggleClass(this.port, "invalid", false);
      if (p !== r.port) void this.apply(() => this.app.backend.setRemote({ ...r, port: p }));
    });
    this.remoteNote = h("p", { class: "ctl-note", role: "status", "aria-live": "polite" });

    const actionsOn = toggle("Run actions", () => act()?.enabled ?? false, (v) => setActions((a) => (a.enabled = v)));
    const on = segmented<ActionEvent>(
      "When",
      [
        { value: "trigger", label: "Trigger" },
        { value: "mask-fail", label: "Mask failure" },
      ],
      () => act()?.on ?? "trigger",
      (v) => setActions((a) => (a.on = v)),
    );
    const save = toggle("Save the record", () => act()?.save ?? false, (v) => setActions((a) => (a.save = v)));
    const beep = toggle("Beep", () => act()?.beep ?? false, (v) => setActions((a) => (a.beep = v)));
    const run = toggle("Run a command", () => act()?.runCommand ?? false, (v) => setActions((a) => (a.runCommand = v)));
    this.command = h("input", { class: "field auto-cmd", type: "text", spellcheck: "false", autocomplete: "off", placeholder: "e.g. notify-send Ripple \"$RIPPLE_EVENT\"", "aria-label": "Command" });
    this.command.addEventListener("change", () => setActions((a) => (a.command = this.command.value)));
    this.interval = h("input", { class: "field auto-num", type: "number", min: "0.5", step: "0.5", "aria-label": "Minimum interval in seconds" });
    this.interval.addEventListener("change", () => {
      const v = Number(this.interval.value);
      toggleClass(this.interval, "invalid", !(v >= 0.5));
      if (v >= 0.5) setActions((a) => (a.minInterval = v));
    });
    this.actionsNote = h("p", { class: "ctl-note", role: "status", "aria-live": "polite" });
    this.commandRow = h(
      "div",
      { class: "auto-cmd-row" },
      this.command,
      h("p", { class: "ctl-note warn" }, "Runs through sh with your permissions. RIPPLE_EVENT is trigger or mask-fail; RIPPLE_FILE is the saved record, if any. A run still going when the next event comes is skipped."),
    );
    this.actionsBody = h(
      "div",
      { class: "auto-actions" },
      on.el,
      save.el,
      beep.el,
      run.el,
      this.commandRow,
      h("div", { class: "ctl-row" }, h("span", { class: "ctl-label" }, "At most every"), h("span", { class: "auto-unit" }, this.interval, "s")),
    );
    this.controls = [remoteOn, actionsOn, on, save, beep, run];

    this.sheet.body.append(
      h("h3", { class: "auto-head" }, "Remote control"),
      h("p", { class: "sheet-lede" }, "SCPI-style commands over TCP, from this computer only. The Python module ripple_remote wraps them."),
      remoteOn.el,
      h("div", { class: "ctl-row" }, h("label", { class: "ctl-label" }, "Port"), this.port),
      this.remoteNote,
      h("pre", { class: "auto-example" }, PY_EXAMPLE),
      h("h3", { class: "auto-head" }, "Actions on events"),
      actionsOn.el,
      this.actionsBody,
      this.actionsNote,
    );
    app.actionListeners.add(() => {
      if (this.sheet.isOpen) void this.refresh();
    });
  }

  toggle(): void {
    if (this.sheet.isOpen) {
      this.sheet.close();
      return;
    }
    this.sheet.show();
    void this.refresh();
    // Client count and errors change on their own.
    this.timer = setInterval(() => void this.refresh(), 2000);
  }

  private stopPolling(): void {
    if (this.timer !== null) clearInterval(this.timer);
    this.timer = null;
  }

  private async refresh(): Promise<void> {
    try {
      this.show(await this.app.backend.getAutomation());
    } catch (e) {
      setText(this.remoteNote, `Not available: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  private async apply(f: () => Promise<AutomationState>): Promise<void> {
    const r = await this.app.run("Automation", f);
    if (r) this.show(r);
  }

  private show(s: AutomationState): void {
    this.state = s;
    for (const c of this.controls) c.update();
    if (document.activeElement !== this.port) this.port.value = String(s.remote.port);
    if (document.activeElement !== this.command) this.command.value = s.actions.command;
    if (document.activeElement !== this.interval) this.interval.value = String(s.actions.minInterval);
    this.port.disabled = false;
    this.commandRow.hidden = !s.actions.runCommand;
    toggleClass(this.actionsBody, "off", !s.actions.enabled);

    let remote = "Off. Nothing listens until you turn it on.";
    if (s.remoteError) remote = s.remoteError;
    else if (s.listening) remote = `Listening on ${s.listening} · ${s.clients} ${s.clients === 1 ? "client" : "clients"}`;
    setText(this.remoteNote, remote);
    toggleClass(this.remoteNote, "error", !!s.remoteError);

    let note = s.actions.enabled ? `Ran ${s.fired} ${s.fired === 1 ? "time" : "times"} since Ripple started.` : "Off.";
    if (s.actions.enabled && s.actions.save) note += " Records go to ~/Documents/Ripple.";
    if (s.lastError) note = `Last run: ${s.lastError}`;
    setText(this.actionsNote, note);
    toggleClass(this.actionsNote, "error", !!s.lastError);
  }
}
