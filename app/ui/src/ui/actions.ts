// Every user action, with its shortcut. The keyboard handler, the command
// palette and the shortcut sheet all read this one list.

import { REF_SLOTS, type ExportFormat, type MeasureChannel, type TriggerMode } from "../ipc/types";
import type { App } from "../state/app";
import { field } from "../state/fields";
import { CURSOR_ORDER } from "../state/view";

export interface UiHooks {
  screenshot(opts: { copy: boolean; waveformOnly?: boolean; theme?: "dark" | "light" }): void;
  openPalette(): void;
  openHelp(): void;
  openSave(): void;
  openCaptures(): void;
  openCalibration(): void;
  openCapture(): void;
  exportCapture(fmt: ExportFormat): void;
  closeAllPanels(): boolean;
  clearPersistence(): void;
}

export interface Action {
  id: string;
  title: string;
  group: "Acquisition" | "Channels" | "Trigger" | "Display" | "Analysis" | "Files" | "View" | "Help";
  /** Display form of the shortcut, e.g. "Ctrl+Shift+C". */
  keys?: string[];
  run(): void;
  /** Hidden from the palette when it does not apply. */
  enabled?(): boolean;
}

export function buildActions(app: App, ui: UiHooks): Action[] {
  const upd = app.update.bind(app);
  const s = () => app.settings;
  const toggleChannel = (ch: 0 | 1) => {
    upd((st) => (st.channels[ch].enabled = !st.channels[ch].enabled));
    if (app.settings.channels[ch].enabled) app.updateView((v) => (v.selected = ch));
  };
  const selectCh = (ch: MeasureChannel) => app.updateView((v) => (v.selected = ch));
  const stepVdiv = (dir: number) => {
    const f = field(`vpd:${app.view.selected}`);
    if (f) upd((st) => f.step(st, dir));
  };
  const setTrigMode = (m: TriggerMode) => {
    upd((st) => (st.trigger.mode = m));
    if (m === "single") app.runControl("single");
  };
  const history = (delta: number) => {
    if (app.status.state === "paused" && app.status.history.count > 0) {
      void app.run("History", () => app.backend.historyStep(delta));
    } else {
      const f = field("delay");
      if (f) upd((st) => f.step(st, -delta));
    }
  };
  const setRef = (slot: number, ch: MeasureChannel | null) => {
    void app.run("Reference", async () => {
      await app.backend.setReference(slot, ch);
      app.updateView((v) => {
        if (ch === null) v.refs[slot] = null;
        else {
          const sc = ch === 2 ? { voltsPerDiv: app.settings.math.voltsPerDiv, offset: app.settings.math.offset } : app.settings.channels[ch];
          v.refs[slot] = { channel: ch, voltsPerDiv: sc.voltsPerDiv, offset: sc.offset, label: ch === 2 ? "Math" : `CH${ch + 1}` };
        }
      });
    });
  };

  const actions: Action[] = [
    {
      id: "run-stop",
      title: "Run / stop",
      group: "Acquisition",
      keys: ["R"],
      run: () => app.runControl(app.status.state === "stopped" || app.status.state === "paused" ? "run" : "stop"),
    },
    { id: "pause", title: "Pause / resume (freeze the screen)", group: "Acquisition", keys: ["Space"], run: () => app.runControl("toggle_pause") },
    { id: "single", title: "Single acquisition", group: "Acquisition", run: () => app.runControl("single") },
    {
      id: "autoset",
      title: "Auto-set",
      group: "Acquisition",
      keys: ["A"],
      run: () =>
        void app.run("Auto-set", async () => {
          const r = await app.backend.autoset();
          app.replaceSettings(r);
          app.toast("Auto-set done", "ok");
        }),
    },
    { id: "history-back", title: "Older capture (paused) / nudge delay", group: "Acquisition", keys: ["←"], run: () => history(-1) },
    { id: "history-fwd", title: "Newer capture (paused) / nudge delay", group: "Acquisition", keys: ["→"], run: () => history(1) },

    { id: "ch1", title: "Toggle CH1", group: "Channels", keys: ["1"], run: () => toggleChannel(0) },
    { id: "ch2", title: "Toggle CH2", group: "Channels", keys: ["2"], run: () => toggleChannel(1) },
    { id: "vdiv-up", title: "Bigger: V/div down (selected channel)", group: "Channels", keys: ["↑"], run: () => stepVdiv(-1) },
    { id: "vdiv-down", title: "Smaller: V/div up (selected channel)", group: "Channels", keys: ["↓"], run: () => stepVdiv(1) },
    { id: "sel-ch1", title: "Select CH1", group: "Channels", run: () => selectCh(0) },
    { id: "sel-ch2", title: "Select CH2", group: "Channels", run: () => selectCh(1) },
    { id: "sel-math", title: "Select Math", group: "Channels", run: () => selectCh(2), enabled: () => s().math.enabled },
    { id: "ch1-ac", title: "CH1 coupling AC / DC", group: "Channels", run: () => upd((st) => (st.channels[0].coupling = st.channels[0].coupling === "ac" ? "dc" : "ac")) },
    { id: "ch2-ac", title: "CH2 coupling AC / DC", group: "Channels", run: () => upd((st) => (st.channels[1].coupling = st.channels[1].coupling === "ac" ? "dc" : "ac")) },
    { id: "ch1-probe", title: "CH1 probe ×1 / ×10", group: "Channels", run: () => upd((st) => (st.channels[0].probe = st.channels[0].probe === 10 ? 1 : 10)) },
    { id: "ch2-probe", title: "CH2 probe ×1 / ×10", group: "Channels", run: () => upd((st) => (st.channels[1].probe = st.channels[1].probe === 10 ? 1 : 10)) },
    { id: "zero-offsets", title: "Centre all channels (position 0)", group: "Channels", run: () => upd((st) => st.channels.forEach((c) => (c.offset = 0))) },

    {
      id: "trig-mode",
      title: "Cycle trigger mode (auto, normal, single)",
      group: "Trigger",
      keys: ["T"],
      run: () => setTrigMode(s().trigger.mode === "auto" ? "normal" : s().trigger.mode === "normal" ? "single" : "auto"),
    },
    { id: "trig-auto", title: "Trigger mode: auto", group: "Trigger", run: () => setTrigMode("auto") },
    { id: "trig-normal", title: "Trigger mode: normal", group: "Trigger", run: () => setTrigMode("normal") },
    { id: "trig-single", title: "Trigger mode: single", group: "Trigger", run: () => setTrigMode("single") },
    { id: "trig-edge", title: "Trigger edge rising / falling", group: "Trigger", run: () => upd((st) => (st.trigger.edge = st.trigger.edge === "rising" ? "falling" : "rising")) },
    { id: "trig-source", title: "Trigger source CH1 / CH2", group: "Trigger", run: () => upd((st) => (st.trigger.source = st.trigger.source === 0 ? 1 : 0)) },
    { id: "trig-zero", title: "Trigger level to 0 V", group: "Trigger", run: () => upd((st) => (st.trigger.level = 0)) },
    { id: "trig-centre", title: "Trigger position to centre, delay 0", group: "Trigger", run: () => upd((st) => ((st.trigger.position = 0.5), (st.timebase.delay = 0))) },

    { id: "math", title: "Toggle math channel", group: "Analysis", keys: ["M"], run: () => upd((st) => (st.math.enabled = !st.math.enabled)) },
    { id: "fft", title: "Toggle FFT", group: "Analysis", keys: ["F"], run: () => upd((st) => (st.display.fft.enabled = !st.display.fft.enabled)) },
    { id: "fft-scale", title: "FFT scale dB / linear", group: "Analysis", run: () => upd((st) => (st.display.fft.scale = st.display.fft.scale === "db" ? "linear" : "db")) },
    {
      id: "cursors",
      title: "Cycle cursors (time, voltage, tracking, off)",
      group: "Analysis",
      keys: ["C"],
      run: () =>
        app.updateView((v) => {
          const i = CURSOR_ORDER.indexOf(v.cursors.mode);
          v.cursors.mode = CURSOR_ORDER[(i + 1) % CURSOR_ORDER.length] ?? "off";
          if (v.cursors.mode !== "off") placeCursors(app);
        }),
    },
    { id: "cursors-off", title: "Cursors off", group: "Analysis", run: () => app.updateView((v) => (v.cursors.mode = "off")) },
    { id: "stats", title: "Toggle measurement statistics", group: "Analysis", run: () => upd((st) => (st.measureStats = !st.measureStats)) },
    { id: "meas-clear", title: "Remove all measurements", group: "Analysis", run: () => upd((st) => (st.measurements = [])) },

    { id: "xy", title: "Toggle XY mode", group: "Display", keys: ["X"], run: () => upd((st) => (st.display.xy = !st.display.xy)) },
    {
      id: "persistence",
      title: "Cycle persistence (off, 0.5 s, 2 s, infinite)",
      group: "Display",
      run: () =>
        upd((st) => {
          const p = st.display.persistence;
          st.display.persistence = p === 0 ? 0.5 : p === 0.5 ? 2 : p > 0 ? -1 : 0;
        }),
    },
    { id: "persist-clear", title: "Clear persistence", group: "Display", run: () => ui.clearPersistence() },
    { id: "interp-sinc", title: "Interpolation: sinc", group: "Display", run: () => upd((st) => (st.display.interpolation = "sinc")) },
    { id: "interp-linear", title: "Interpolation: linear", group: "Display", run: () => upd((st) => (st.display.interpolation = "linear")) },
    { id: "interp-dots", title: "Interpolation: dots", group: "Display", run: () => upd((st) => (st.display.interpolation = "dots")) },
    { id: "theme", title: "Toggle light / dark theme", group: "Display", run: () => app.setTheme(s().theme === "dark" ? "light" : "dark") },

    { id: "screenshot", title: "Screenshot (PNG)", group: "Files", keys: ["S"], run: () => ui.screenshot({ copy: false }) },
    { id: "screenshot-copy", title: "Copy screenshot to clipboard", group: "Files", keys: ["Ctrl+Shift+C"], run: () => ui.screenshot({ copy: true }) },
    { id: "screenshot-wave", title: "Screenshot: waveform only", group: "Files", run: () => ui.screenshot({ copy: false, waveformOnly: true }) },
    { id: "screenshot-light", title: "Screenshot: light, print-friendly", group: "Files", run: () => ui.screenshot({ copy: false, theme: "light" }) },
    { id: "save", title: "Save capture…", group: "Files", keys: ["Ctrl+S"], run: () => ui.openSave() },
    { id: "open", title: "Open capture…", group: "Files", keys: ["Ctrl+O"], run: () => ui.openCapture() },
    {
      id: "close-capture",
      title: "Close capture, back to live",
      group: "Files",
      run: () => void app.run("Close capture", () => app.backend.closeCapture()),
      enabled: () => app.status.source.kind === "file",
    },
    { id: "captures", title: "Browse captures", group: "Files", run: () => ui.openCaptures() },
    { id: "export-csv", title: "Export CSV…", group: "Files", run: () => ui.exportCapture("csv") },
    { id: "export-npy", title: "Export NumPy .npy…", group: "Files", run: () => ui.exportCapture("npy") },
    { id: "export-wav", title: "Export WAV…", group: "Files", run: () => ui.exportCapture("wav") },

    { id: "panel", title: "Show / hide control panel", group: "View", keys: ["Ctrl+B"], run: () => app.updateView((v) => (v.panelOpen = !v.panelOpen)) },
    { id: "overlay", title: "Performance overlay", group: "View", keys: ["F12", "Ctrl+D"], run: () => app.updateView((v) => (v.overlay = !v.overlay)) },
    { id: "palette", title: "Command palette", group: "View", keys: ["Ctrl+K"], run: () => ui.openPalette() },
    { id: "calibration", title: "Calibration wizard", group: "Acquisition", run: () => ui.openCalibration() },
    { id: "demo", title: "Use the demo signal source", group: "Acquisition", run: () => void app.run("Connect demo", () => app.backend.connectDemo()) },
    { id: "hardware", title: "Connect to the Hantek 6022BE", group: "Acquisition", run: () => void app.run("Connect", () => app.backend.connectHardware()) },
    { id: "help", title: "Keyboard shortcuts", group: "Help", keys: ["?"], run: () => ui.openHelp() },
  ];

  for (let slot = 0; slot < REF_SLOTS; slot++) {
    for (const ch of [0, 1, 2] as const) {
      actions.push({
        id: `ref-${slot}-${ch}`,
        title: `Copy ${ch === 2 ? "Math" : `CH${ch + 1}`} to reference R${slot + 1}`,
        group: "Analysis",
        run: () => setRef(slot, ch),
        enabled: () => ch !== 2 || app.settings.math.enabled,
      });
    }
    actions.push({
      id: `ref-${slot}-clear`,
      title: `Clear reference R${slot + 1}`,
      group: "Analysis",
      run: () => setRef(slot, null),
      enabled: () => app.view.refs[slot] !== null,
    });
  }
  return actions;
}

/** Put cursors somewhere sensible on screen the first time they appear. */
export function placeCursors(app: App): void {
  const s = app.settings;
  const v = app.view.cursors;
  const left = s.timebase.delay - s.trigger.position * 10 * s.timebase.secPerDiv;
  const span = 10 * s.timebase.secPerDiv;
  const onScreen = (t: number) => t >= left && t <= left + span;
  if (!onScreen(v.t[0]) || !onScreen(v.t[1])) v.t = [left + span * 0.3, left + span * 0.7];
  if (app.view.selected !== v.channel) v.channel = app.view.selected;
  const sc = v.channel === 2 ? { voltsPerDiv: s.math.voltsPerDiv, offset: s.math.offset } : s.channels[v.channel];
  const top = 4 * sc.voltsPerDiv - sc.offset;
  const bottom = -4 * sc.voltsPerDiv - sc.offset;
  const onY = (x: number) => x <= top && x >= bottom;
  if (!onY(v.v[0]) || !onY(v.v[1])) v.v = [-sc.offset - sc.voltsPerDiv, -sc.offset + sc.voltsPerDiv];
}

/** Normalised key id for an event: "ctrl+shift+c", "space", "arrowleft", "?". */
export function keyId(e: KeyboardEvent): string {
  const parts: string[] = [];
  if (e.ctrlKey || e.metaKey) parts.push("ctrl");
  if (e.altKey) parts.push("alt");
  let k = e.key;
  if (k === " ") k = "space";
  k = k.toLowerCase();
  // Shift is implied by the character for printable symbols like "?".
  if (e.shiftKey && (k.length > 1 || /[a-z0-9]/.test(k))) parts.push("shift");
  parts.push(k);
  return parts.join("+");
}

const KEY_MAP: Record<string, string> = {
  space: "pause",
  r: "run-stop",
  s: "screenshot",
  "ctrl+shift+c": "screenshot-copy",
  "ctrl+s": "save",
  "ctrl+o": "open",
  a: "autoset",
  "1": "ch1",
  "2": "ch2",
  m: "math",
  f: "fft",
  x: "xy",
  c: "cursors",
  t: "trig-mode",
  arrowleft: "history-back",
  arrowright: "history-fwd",
  arrowup: "vdiv-up",
  arrowdown: "vdiv-down",
  "ctrl+k": "palette",
  "?": "help",
  "shift+?": "help",
  f12: "overlay",
  "ctrl+d": "overlay",
  "ctrl+b": "panel",
};

export function installKeyboard(actions: Action[], ui: UiHooks): void {
  const byId = new Map(actions.map((a) => [a.id, a]));
  window.addEventListener("keydown", (e) => {
    const t = e.target as HTMLElement | null;
    const typing = !!t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable);
    if (e.key === "Escape") {
      if (ui.closeAllPanels()) e.preventDefault();
      return;
    }
    const id = keyId(e);
    if (typing && !id.startsWith("ctrl+")) return;
    // Let buttons keep Space/Enter for activation.
    if (id === "space" && t && (t.tagName === "BUTTON" || t.getAttribute("role") === "switch")) {
      t.blur();
    }
    const actionId = KEY_MAP[id];
    if (!actionId) return;
    const a = byId.get(actionId);
    if (!a) return;
    e.preventDefault();
    a.run();
  });
}
