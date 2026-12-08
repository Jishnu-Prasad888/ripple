// Real backend: Tauri commands plus two IPC channels (docs/IPC.md).

import { Channel, invoke } from "@tauri-apps/api/core";
import type { Backend, SaveKind } from "./backend";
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

const FILTERS: Record<SaveKind, { name: string; extensions: string[] }> = {
  ripple: { name: "Ripple capture", extensions: ["ripple"] },
  svg: { name: "SVG image", extensions: ["svg"] },
  csv: { name: "CSV", extensions: ["csv"] },
  npy: { name: "NumPy array", extensions: ["npy"] },
  wav: { name: "WAV audio", extensions: ["wav"] },
  sr: { name: "sigrok session", extensions: ["sr"] },
  vcd: { name: "Value Change Dump", extensions: ["vcd"] },
  html: { name: "HTML report", extensions: ["html"] },
};

export class TauriBackend implements Backend {
  readonly kind = "tauri" as const;
  // Kept alive for the lifetime of the app: dropping them would unregister the callbacks.
  private frames: Channel<ArrayBuffer | number[]> | null = null;
  private status: Channel<Status> | null = null;
  private events: Channel<AppEvent> | null = null;

  async subscribe(onFrame: (buf: ArrayBuffer) => void, onStatus: (s: Status) => void, onEvent?: (e: AppEvent) => void): Promise<void> {
    this.frames = new Channel<ArrayBuffer | number[]>((msg) => {
      // Raw bodies arrive as ArrayBuffer; tolerate a JSON byte array too.
      if (msg instanceof ArrayBuffer) onFrame(msg);
      else if (ArrayBuffer.isView(msg)) onFrame((msg as unknown as Uint8Array).slice().buffer as ArrayBuffer);
      else if (Array.isArray(msg)) onFrame(new Uint8Array(msg).buffer);
    });
    this.status = new Channel<Status>(onStatus);
    this.events = new Channel<AppEvent>(onEvent ?? (() => {}));
    await invoke("subscribe", { frames: this.frames, status: this.status, events: this.events });
  }

  getSettings(): Promise<Settings> {
    return invoke<Settings>("get_settings");
  }
  applySettings(settings: Settings): Promise<Settings> {
    return invoke<Settings>("apply_settings", { settings });
  }
  runControl(action: RunAction): Promise<void> {
    return invoke("run_control", { action });
  }
  autoset(): Promise<Settings> {
    return invoke<Settings>("autoset");
  }
  historyStep(delta: number): Promise<void> {
    return invoke("history_step", { delta });
  }
  setReference(slot: number, channel: MeasureChannel | null): Promise<void> {
    return invoke("set_reference", { slot, channel });
  }
  saveCapture(path: string | null, note: string, tags: string[]): Promise<string> {
    return invoke<string>("save_capture", { path, note, tags });
  }
  openCapture(path: string): Promise<void> {
    return invoke("open_capture", { path });
  }
  closeCapture(): Promise<void> {
    return invoke("close_capture");
  }
  exportCapture(path: string, format: ExportFormat): Promise<void> {
    return invoke("export_capture", { path, format });
  }
  listCaptures(): Promise<CaptureInfo[]> {
    return invoke<CaptureInfo[]>("list_captures");
  }
  saveScreenshot(pngBase64: string, copy: boolean): Promise<string> {
    return invoke<string>("save_screenshot", { pngBase64, copy });
  }
  calibrationMeasure(step: CalibrationStep, channel: ChannelIndex): Promise<CalibrationResult> {
    return invoke<CalibrationResult>("calibration_measure", { step, channel });
  }
  calibrationCommit(toEeprom: boolean): Promise<void> {
    return invoke("calibration_commit", { toEeprom });
  }
  calibrationReset(): Promise<void> {
    return invoke("calibration_reset");
  }
  connectHardware(): Promise<void> {
    return invoke("connect_hardware");
  }
  listUsbDevices(): Promise<UsbScan> {
    return invoke<UsbScan>("list_usb_devices");
  }
  connectUsb(bus: string, address: number): Promise<void> {
    return invoke("connect_usb", { bus, address });
  }

  getAutomation(): Promise<AutomationState> {
    return invoke<AutomationState>("get_automation");
  }
  setRemote(remote: RemoteConfig): Promise<AutomationState> {
    return invoke<AutomationState>("set_remote", { remote });
  }
  setActions(actions: ActionsConfig): Promise<AutomationState> {
    return invoke<AutomationState>("set_actions", { actions });
  }
  curveTone(on: boolean, freq: number, level: number, device: string | null): Promise<void> {
    return invoke("curve_tone", { on, freq, level, device });
  }
  saveReport(html: string, path: string | null): Promise<string> {
    return invoke<string>("save_report", { html, path });
  }
  saveSvg(svg: string, path: string | null): Promise<string> {
    return invoke<string>("save_svg", { svg, path });
  }
  listSetups(): Promise<SetupInfo[]> {
    return invoke<SetupInfo[]>("list_setups");
  }
  saveSetup(name: string): Promise<void> {
    return invoke("save_setup", { name });
  }
  loadSetup(name: string): Promise<Settings> {
    return invoke<Settings>("load_setup", { name });
  }
  deleteSetup(name: string): Promise<void> {
    return invoke("delete_setup", { name });
  }
  loggerStart(path: string | null, maxBytes: number | null): Promise<string> {
    return invoke<string>("logger_start", { path, maxBytes });
  }
  loggerStop(): Promise<void> {
    return invoke("logger_stop");
  }
  listAudioOutputs(): Promise<string[]> {
    return invoke<string[]>("list_audio_outputs");
  }
  bodeStart(req: BodeRequest): Promise<void> {
    return invoke("bode_start", { startHz: req.startHz, stopHz: req.stopHz, points: req.points, amplitude: req.amplitude, device: req.device });
  }
  bodeStop(): Promise<void> {
    return invoke("bode_stop");
  }
  sigrokStatus(): Promise<SigrokStatus> {
    return invoke<SigrokStatus>("sigrok_status");
  }
  sigrokDecode(lane: 0 | 1): Promise<SigrokDecoded> {
    return invoke<SigrokDecoded>("sigrok_decode", { lane });
  }

  async pickOpenCapture(): Promise<string | null> {
    const { open } = await import("@tauri-apps/plugin-dialog");
    const r = await open({ multiple: false, directory: false, filters: [FILTERS.ripple], title: "Open capture" });
    return typeof r === "string" ? r : null;
  }

  async pickSavePath(kind: SaveKind, defaultName: string): Promise<string | null> {
    const { save } = await import("@tauri-apps/plugin-dialog");
    const title = kind === "ripple" ? "Save capture" : kind === "svg" ? "Save SVG" : `Export ${kind.toUpperCase()}`;
    return save({ filters: [FILTERS[kind]], defaultPath: defaultName, title });
  }
}
