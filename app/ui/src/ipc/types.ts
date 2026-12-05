// Typed mirror of docs/IPC.md. Keep in sync with ripple-engine's settings.rs /
// status.rs. JSON field names are camelCase, enum values lowercase strings.

export type ChannelIndex = 0 | 1;
export type MeasureChannel = 0 | 1 | 2;

export type RunState =
  | "stopped"
  | "running"
  | "waiting"
  | "triggered"
  | "auto"
  | "roll"
  | "paused"
  | "single-armed"
  | "disconnected";

export type SourceKind = "hantek" | "simulator" | "file" | "none";

export interface SourceInfo {
  kind: SourceKind;
  name: string;
  serial: string | null;
  firmware: string | null;
  connected: boolean;
  file: string | null;
}

export type MeasureKind =
  | "vpp"
  | "vmax"
  | "vmin"
  | "vmean"
  | "vrms"
  | "vamp"
  | "vtop"
  | "vbase"
  | "freq"
  | "period"
  | "duty"
  | "rise"
  | "fall"
  | "pwidth"
  | "nwidth"
  | "phase"
  | "delay";

export const MEASURE_KINDS: readonly MeasureKind[] = [
  "vpp",
  "vmax",
  "vmin",
  "vmean",
  "vrms",
  "vamp",
  "vtop",
  "vbase",
  "freq",
  "period",
  "duty",
  "rise",
  "fall",
  "pwidth",
  "nwidth",
  "phase",
  "delay",
];

export type MeasureUnit = "V" | "s" | "Hz" | "%" | "°" | "W";

export interface MeasureStats {
  min: number;
  max: number;
  mean: number;
  std: number;
  count: number;
}

export interface MeasurementValue {
  kind: MeasureKind;
  channel: MeasureChannel;
  value: number | null;
  unit: MeasureUnit;
  stats: MeasureStats | null;
}

export type BadgeLevel = "info" | "warn" | "error";
export type BadgeCode =
  | "clip-ch1"
  | "clip-ch2"
  | "zoom-ch1"
  | "zoom-ch2"
  | "lost-samples"
  | "disconnected"
  | "no-device"
  | "uncalibrated"
  | "file-replay"
  | "rate-limited";

export interface Badge {
  level: BadgeLevel;
  // Typed as string: the backend may add codes before the UI knows them.
  code: BadgeCode | (string & {});
  text: string;
}

export interface PerfInfo {
  bufferFill: number;
  lostBlocks: number;
  lostBytes: number;
  processingMs: number;
  engineFps: number;
}

export interface Status {
  state: RunState;
  source: SourceInfo;
  sampleRate: number;
  recordLength: number;
  activeChannels: 1 | 2;
  hardwareGain: [number, number];
  digitalZoom: [boolean, boolean];
  clipping: [boolean, boolean];
  calibrated: boolean;
  measurements: MeasurementValue[];
  history: { count: number; index: number | null };
  perf: PerfInfo;
  messages: Badge[];
}

export type Coupling = "dc" | "ac";
export type Probe = 1 | 10;

export interface ChannelSettings {
  enabled: boolean;
  voltsPerDiv: number;
  offset: number;
  coupling: Coupling;
  probe: Probe;
  invert: boolean;
}

export type TriggerMode = "auto" | "normal" | "single";
export type TriggerEdge = "rising" | "falling";
export type AcquisitionMode = "normal" | "average" | "hires" | "peak";
export type Interpolation = "sinc" | "linear" | "dots";
export type FftWindow = "hann" | "hamming" | "blackman" | "flattop" | "rect";
export type FftScale = "db" | "linear";
export type MathOp =
  | "add"
  | "sub"
  | "mul"
  | "div"
  | "integrate"
  | "differentiate"
  | "lowpass"
  | "highpass";
export type Theme = "dark" | "light";

export interface TriggerSettings {
  mode: TriggerMode;
  source: ChannelIndex;
  edge: TriggerEdge;
  level: number;
  hysteresis: number;
  position: number;
}

export interface AcquisitionSettings {
  mode: AcquisitionMode;
  averages: number;
  sampleRate: number | null;
  memoryDepth: number | null;
  historyBudgetMb: number;
}

export interface FftSettings {
  enabled: boolean;
  source: MeasureChannel;
  window: FftWindow;
  scale: FftScale;
  averages: number;
}

export interface DisplaySettings {
  columns: number;
  interpolation: Interpolation;
  persistence: number;
  xy: boolean;
  fft: FftSettings;
}

export interface MathSettings {
  enabled: boolean;
  op: MathOp;
  a: ChannelIndex;
  b: ChannelIndex;
  cutoffHz: number;
  voltsPerDiv: number;
  offset: number;
}

export interface MeasurementSlot {
  kind: MeasureKind;
  channel: MeasureChannel;
}

export interface Settings {
  channels: [ChannelSettings, ChannelSettings];
  timebase: { secPerDiv: number; delay: number };
  trigger: TriggerSettings;
  acquisition: AcquisitionSettings;
  display: DisplaySettings;
  math: MathSettings;
  measurements: MeasurementSlot[];
  measureStats: boolean;
  calOutputHz: number;
  theme: Theme;
}

export type RunAction = "run" | "stop" | "single" | "toggle_pause";
export type ExportFormat = "csv" | "npy" | "wav";

export interface CaptureInfo {
  path: string;
  name: string;
  timestamp: string;
  note: string;
  tags: string[];
  sampleRate: number;
  recordLength: number;
  channels: number;
}

export interface CalibrationGainResult {
  gain: number;
  offset: number;
  gainFactor: number;
  ok: boolean;
}

export interface CalibrationResult {
  channel: number;
  step: string;
  perGain: CalibrationGainResult[];
  message: string;
}

export type CalibrationStep = "zero" | "gain";

// Binary frame constants (ripple-core/src/frame.rs).
export const FRAME_MAGIC = 0x464c5052;
export const FRAME_VERSION = 1;
export const FRAME_HEADER_LEN = 64;
export const SECTION_HEADER_LEN = 8;

export const FrameFlag = {
  PAUSED: 1 << 0,
  TRIGGERED: 1 << 1,
  ROLL: 1 << 2,
  FILE: 1 << 3,
  SINGLE: 1 << 4,
} as const;

export const SectionKind = {
  Trace: 1,
  Spectrum: 2,
  Xy: 3,
  Samples: 4,
} as const;
export type SectionKindValue = (typeof SectionKind)[keyof typeof SectionKind];

export const Chan = {
  CH1: 0,
  CH2: 1,
  MATH: 2,
  REF_BASE: 3,
} as const;

export const SPECTRUM_DB = 1;

/** Number of reference slots the UI offers. */
export const REF_SLOTS = 4;
