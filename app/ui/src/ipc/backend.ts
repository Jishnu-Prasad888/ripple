// Backend abstraction: the real Tauri engine, or an in-browser mock so the UI
// runs (and can be demoed) with plain `npm run dev`.

import type {
  CalibrationResult,
  CalibrationStep,
  CaptureInfo,
  ChannelIndex,
  ExportFormat,
  MeasureChannel,
  RunAction,
  Settings,
  Status,
} from "./types";

export interface Backend {
  readonly kind: "tauri" | "mock";
  /** Start receiving frames (raw ArrayBuffers) and status objects. */
  subscribe(onFrame: (buf: ArrayBuffer) => void, onStatus: (s: Status) => void): Promise<void>;
  getSettings(): Promise<Settings>;
  applySettings(settings: Settings): Promise<Settings>;
  runControl(action: RunAction): Promise<void>;
  autoset(): Promise<Settings>;
  historyStep(delta: number): Promise<void>;
  setReference(slot: number, channel: MeasureChannel | null): Promise<void>;
  saveCapture(path: string | null, note: string, tags: string[]): Promise<string>;
  openCapture(path: string): Promise<void>;
  closeCapture(): Promise<void>;
  exportCapture(path: string, format: ExportFormat): Promise<void>;
  listCaptures(): Promise<CaptureInfo[]>;
  saveScreenshot(pngBase64: string, copy: boolean): Promise<string>;
  calibrationMeasure(step: CalibrationStep, channel: ChannelIndex): Promise<CalibrationResult>;
  calibrationCommit(toEeprom: boolean): Promise<void>;
  calibrationReset(): Promise<void>;
  connectDemo(): Promise<void>;
  connectHardware(): Promise<void>;
  /** File pickers (dialog plugin in Tauri, file input / fake paths in the mock). */
  pickOpenCapture(): Promise<string | null>;
  pickSavePath(kind: ExportFormat | "ripple", defaultName: string): Promise<string | null>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function inTauri(): boolean {
  return typeof window !== "undefined" && window.__TAURI_INTERNALS__ !== undefined;
}

/** Pick the backend for this environment. The mock is code-split out of Tauri builds' hot path. */
export async function createBackend(): Promise<Backend> {
  if (inTauri()) {
    const { TauriBackend } = await import("./tauri");
    return new TauriBackend();
  }
  const { MockBackend } = await import("./mock/backend");
  return new MockBackend();
}
