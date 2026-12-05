// Application state and the settings round-trip with the backend.
//
// Settings are applied optimistically: the local copy changes at once (the
// renderer maps volts and time with it on the next animation frame), the
// whole object is sent with apply_settings, and the normalised result
// replaces the local copy unless the user has changed something since.

import { SigrokStore } from "./sigrok";
import type { Backend } from "../ipc/backend";
import { cloneSettings, defaultSettings, emptyStatus, withDefaults } from "../ipc/defaults";
import { decodeFrame, type Frame } from "../ipc/frame";
import { REF_SLOTS, type AppEvent, type RunAction, type Settings, type Status, type Theme } from "../ipc/types";
import { beep } from "../util/beep";
import { palette, applyThemeCss, type Palette } from "../render/theme";
import { Extras } from "./extras";
import type { ViewState } from "./view";

export type Change = "settings" | "status" | "frame" | "view" | "theme";

const LS = "ripple.ui.";

function loadPref<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(LS + key);
    return v === null ? fallback : (JSON.parse(v) as T);
  } catch {
    return fallback;
  }
}

function savePref(key: string, v: unknown): void {
  try {
    localStorage.setItem(LS + key, typeof v === "string" ? v : JSON.stringify(v));
  } catch {
    // Storage may be unavailable; prefs are optional.
  }
}

export interface Toast {
  text: string;
  level: "info" | "ok" | "warn" | "error";
}

/** Changes closer together than this form one undo step. */
const UNDO_COALESCE_MS = 600;
const UNDO_LIMIT = 100;

export class App {
  settings: Settings = defaultSettings();
  status: Status = emptyStatus();
  frame: Frame | null = null;
  framesReceived = 0;
  lastFrameAt = 0;
  decodeErrors = 0;
  palette: Palette;
  view: ViewState;
  /** Latest decoder, histogram and eye sections (kept briefly between frames). */
  readonly extras = new Extras();
  /** sigrok decoder list and lane results (v3). */
  readonly sigrok: SigrokStore;
  /** Mask counts at the last reset; the display shows counts since then. */
  private maskBase = { tested: 0, failed: 0 };

  private listeners = new Set<(c: Change) => void>();
  private toastListeners = new Set<(t: Toast) => void>();
  private localRev = 0;
  private inflight = false;
  private pending = false;
  private sendScheduled = false;

  constructor(readonly backend: Backend) {
    this.sigrok = new SigrokStore(backend, () => this.emit("view"));
    const theme = loadThemePref();
    this.settings.theme = theme;
    this.palette = palette(theme);
    this.view = {
      selected: 0,
      cursors: { mode: "off", t: [-2e-4, 2e-4], v: [-0.5, 0.5], channel: 0 },
      overlay: false,
      panelOpen: loadPref("panelOpen", true),
      collapsed: loadPref<Record<string, boolean>>("collapsed", {}),
      panelTab: loadPref("panelTab", "vertical"),
      searchMarks: [],
      searchCurrent: -1,
      refs: new Array(REF_SLOTS).fill(null),
      dragging: null,
    };
  }

  on(fn: (c: Change) => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  onToast(fn: (t: Toast) => void): () => void {
    this.toastListeners.add(fn);
    return () => this.toastListeners.delete(fn);
  }

  emit(c: Change): void {
    for (const fn of this.listeners) fn(c);
  }

  toast(text: string, level: Toast["level"] = "info"): void {
    for (const fn of this.toastListeners) fn({ text, level });
  }

  /** True until start() has read the engine's saved settings. */
  private loading = false;

  /** Hold settings changes locally until start() completes. */
  holdSends(): void {
    this.loading = true;
  }

  async start(): Promise<void> {
    this.loading = true;
    applyThemeCss(this.palette);
    try {
      const s = withDefaults(await this.backend.getSettings());
      const columns = this.settings.display.columns;
      this.settings = s;
      // The UI owns the plot width; keep ours if it is already measured.
      if (columns !== defaultSettings().display.columns) this.settings.display.columns = columns;
      this.setTheme(s.theme ?? this.settings.theme, false);
      this.emit("settings");
    } catch (e) {
      this.toast(`Could not load settings: ${String(e)}`, "error");
    }
    this.loading = false;
    await this.backend.subscribe(
      (buf) => this.onFrame(buf),
      (st) => this.onStatus(st),
      (e) => this.onEvent(e),
    );
    this.sendSoon();
  }

  /** Listeners for event actions (the automation sheet counts them). */
  readonly actionListeners = new Set<(e: Extract<AppEvent, { kind: "action" }>) => void>();

  private onEvent(e: AppEvent): void {
    if (e.kind === "settings") {
      // A remote client changed the scope: show it (undoable like any change).
      this.replaceSettings(e.settings);
      return;
    }
    if (e.beep) beep();
    if (e.error) this.toast(`Event action: ${e.error}`, "error");
    else if (e.saved) this.toast(`Saved ${e.saved.split(/[\\/]/).pop()} on ${e.event === "trigger" ? "trigger" : "mask failure"}`, "info");
    for (const l of this.actionListeners) l(e);
  }

  private onFrame(buf: ArrayBuffer): void {
    try {
      this.frame = decodeFrame(buf);
    } catch {
      this.decodeErrors++;
      return;
    }
    this.framesReceived++;
    this.lastFrameAt = performance.now();
    this.extras.update(this.frame, this.settings, this.lastFrameAt);
    this.sigrok.tick(this.settings.decoders, this.status.recordSeq);
    this.emit("frame");
  }

  private onStatus(st: Status): void {
    this.status = st;
    // The engine restarted its count (settings changed): follow it.
    const m = st.mask;
    if (!m || m.tested < this.maskBase.tested) this.maskBase = { tested: 0, failed: 0 };
    this.sigrok.tick(this.settings.decoders, st.recordSeq);
    this.emit("status");
  }

  /**
   * Change settings optimistically and send them to the backend. Each change
   * is undoable (Ctrl+Z); changes within UNDO_COALESCE_MS of each other (a
   * wheel spin, a drag) form one step. `undoable: false` for layout-only
   * changes such as the plot width.
   */
  update(mut: (s: Settings) => void, opts: { undoable?: boolean } = {}): void {
    if (opts.undoable !== false) this.remember();
    mut(this.settings);
    this.extras.prune(this.settings);
    this.localRev++;
    this.emit("settings");
    this.sendSoon();
  }

  private sendSoon(): void {
    if (this.sendScheduled) return;
    this.sendScheduled = true;
    queueMicrotask(() => {
      this.sendScheduled = false;
      void this.send();
    });
  }

  private async send(): Promise<void> {
    // Nothing goes to the engine before its saved settings are loaded, or
    // an early layout change would overwrite them with our defaults.
    if (this.loading) return;
    if (this.inflight) {
      this.pending = true;
      return;
    }
    this.inflight = true;
    const rev = this.localRev;
    try {
      const res = withDefaults(await this.backend.applySettings(cloneSettings(this.settings)));
      if (rev === this.localRev) {
        // Frontend-only fields are ours.
        res.theme = this.settings.theme;
        res.display.columns = this.settings.display.columns;
        this.settings = res;
        this.emit("settings");
      }
    } catch (e) {
      this.toast(`Settings rejected: ${String(e)}`, "error");
    } finally {
      this.inflight = false;
    }
    if (this.pending) {
      this.pending = false;
      void this.send();
    }
  }

  private past: Settings[] = [];
  private future: Settings[] = [];
  private lastChangeAt = -Infinity;

  /** Snapshot the settings before a change, unless it continues the last one. */
  private remember(): void {
    const now = performance.now();
    if (now - this.lastChangeAt > UNDO_COALESCE_MS) {
      this.past.push(cloneSettings(this.settings));
      if (this.past.length > UNDO_LIMIT) this.past.shift();
      this.future = [];
    }
    this.lastChangeAt = now;
  }

  get canUndo(): boolean {
    return this.past.length > 0;
  }

  get canRedo(): boolean {
    return this.future.length > 0;
  }

  /** Step back to the settings before the last change. */
  undo(): boolean {
    return this.travel(this.past, this.future);
  }

  /** Re-apply a change undone with undo(). */
  redo(): boolean {
    return this.travel(this.future, this.past);
  }

  private travel(from: Settings[], to: Settings[]): boolean {
    const next = from.pop();
    if (!next) return false;
    to.push(cloneSettings(this.settings));
    // The plot width and theme belong to the window, not the history.
    next.display.columns = this.settings.display.columns;
    next.theme = this.settings.theme;
    this.lastChangeAt = -Infinity;
    this.update((s) => Object.assign(s, next), { undoable: false });
    return true;
  }

  /** Replace settings wholesale with a backend result (autoset). Undoable. */
  replaceSettings(raw: Settings): void {
    this.lastChangeAt = -Infinity;
    this.remember();
    const s = withDefaults(raw);
    s.theme = this.settings.theme;
    s.display.columns = this.settings.display.columns;
    this.settings = s;
    this.localRev++;
    this.emit("settings");
  }

  setColumns(cols: number): void {
    if (cols === this.settings.display.columns || cols < 16) return;
    this.update((s) => (s.display.columns = cols), { undoable: false });
  }

  setTheme(theme: Theme, send = true): void {
    savePref("theme", theme);
    this.palette = palette(theme);
    applyThemeCss(this.palette);
    if (send) this.update((s) => (s.theme = theme));
    else this.settings.theme = theme;
    this.emit("theme");
  }

  updateView(mut: (v: ViewState) => void): void {
    mut(this.view);
    // Measurements gated to the cursors follow the time cursors.
    const g = this.settings.measureGate;
    const [t0, t1] = this.view.cursors.t;
    if (g.mode === "cursors" && (g.t0 !== t0 || g.t1 !== t1)) {
      this.update(
        (s) => {
          s.measureGate.t0 = t0;
          s.measureGate.t1 = t1;
        },
        { undoable: false },
      );
    }
    savePref("panelOpen", this.view.panelOpen);
    savePref("collapsed", this.view.collapsed);
    savePref("panelTab", this.view.panelTab);
    this.emit("view");
  }

  /** Run a backend command, reporting failures as a toast. */
  async run<T>(what: string, fn: () => Promise<T>): Promise<T | undefined> {
    try {
      return await fn();
    } catch (e) {
      this.toast(`${what} failed: ${e instanceof Error ? e.message : String(e)}`, "error");
      return undefined;
    }
  }

  runControl(action: RunAction): void {
    void this.run("Run control", () => this.backend.runControl(action));
  }

  /** Mask test counts since the last reset (null while no mask test runs). */
  get maskCounts(): { tested: number; failed: number } | null {
    const m = this.status.mask;
    if (!m) return null;
    return { tested: Math.max(0, m.tested - this.maskBase.tested), failed: Math.max(0, m.failed - this.maskBase.failed) };
  }

  /** Restart the mask counts from zero (client side: the contract has no reset command). */
  resetMask(): void {
    const m = this.status.mask;
    this.maskBase = m ? { tested: m.tested, failed: m.failed } : { tested: 0, failed: 0 };
    this.emit("status");
  }

  get paused(): boolean {
    return this.status.state === "paused" || this.status.state === "stopped";
  }
}

function loadThemePref(): Theme {
  try {
    const t = localStorage.getItem(LS + "theme");
    return t === "light" ? "light" : "dark";
  } catch {
    return "dark";
  }
}
