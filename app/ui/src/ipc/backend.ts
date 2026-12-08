// Backend abstraction: the real Tauri engine, or an in-browser mock so the UI
// runs (and can be demoed) with plain `npm run dev`.

import type {
  ActionsConfig,
  AppEvent,
  AutomationState,
  BodeRequest,
  CalibrationResult,
  CalibrationStep,
  CaptureInfo,
  ChannelIndex,
  ExportFormat,
  MeasureChannel,
  RemoteConfig,
  RunAction,
  SigrokDecoded,
  SigrokStatus,
  Settings,
  SetupInfo,
  Status,
  UsbScan,
} from "./types";

/** Kinds of file the save picker knows. */
export type SaveKind = ExportFormat | "ripple" | "svg" | "html";

export interface Backend {
  readonly kind: "tauri" | "mock";
  /** Start receiving frames (raw ArrayBuffers) and status objects. */
  subscribe(onFrame: (buf: ArrayBuffer) => void, onStatus: (s: Status) => void, onEvent?: (e: AppEvent) => void): Promise<void>;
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
  /** Find the scope by its USB IDs and switch to it. */
  connectHardware(): Promise<void>;
  /** v3: every USB device, the udev rule and the last error, for the "No scope" dialog. */
  listUsbDevices(): Promise<UsbScan>;
  /** v3: open the device at bus/address as the scope, loading the firmware if needed. */
  connectUsb(bus: string, address: number): Promise<void>;
  // v2
  saveSvg(svg: string, path: string | null): Promise<string>;
  /** Write an HTML report (v3); null = the captures directory. */
  saveReport(html: string, path: string | null): Promise<string>;
  /** v3: remote control and event actions. */
  getAutomation(): Promise<AutomationState>;
  setRemote(remote: RemoteConfig): Promise<AutomationState>;
  setActions(actions: ActionsConfig): Promise<AutomationState>;
  /** v3: the component tester's sound-card sine; level 0–1. */
  curveTone(on: boolean, freq: number, level: number, device: string | null): Promise<void>;
  listSetups(): Promise<SetupInfo[]>;
  saveSetup(name: string): Promise<void>;
  loadSetup(name: string): Promise<Settings>;
  deleteSetup(name: string): Promise<void>;
  loggerStart(path: string | null, maxBytes: number | null): Promise<string>;
  loggerStop(): Promise<void>;
  listAudioOutputs(): Promise<string[]>;
  bodeStart(req: BodeRequest): Promise<void>;
  bodeStop(): Promise<void>;
  /** libsigrokdecode state and decoder list (v3). */
  sigrokStatus(): Promise<SigrokStatus>;
  /** Decode lane `lane` (a sigrok lane) over the record on screen. */
  sigrokDecode(lane: 0 | 1): Promise<SigrokDecoded>;
  /** File pickers (dialog plugin in Tauri, file input / fake paths in the mock). */
  pickOpenCapture(): Promise<string | null>;
  pickSavePath(kind: SaveKind, defaultName: string): Promise<string | null>;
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
