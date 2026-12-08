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
  | "delay"
  // v2
  | "power"
  | "overshoot"
  | "preshoot"
  | "thd"
  | "snr"
  | "sinad"
  | "enob"
  // v3
  | "settle"
  | "ringfreq"
  | "jitter"
  | "jitterpp";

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
  "overshoot",
  "preshoot",
  "power",
  "thd",
  "snr",
  "sinad",
  "enob",
  "settle",
  "ringfreq",
  "jitter",
  "jitterpp",
];

/**
 * What the measurement table (v3) shows for each source, in order. Mirrors
 * the engine's TABLE_KINDS.
 */
export const TABLE_KINDS: readonly MeasureKind[] = [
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
  "pwidth",
  "nwidth",
  "rise",
  "fall",
  "overshoot",
  "preshoot",
];

export type MeasureUnit = "V" | "s" | "Hz" | "%" | "°" | "W" | "dB" | "bits";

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
  | "rate-limited"
  // v2
  | "ets"
  | "mask-fail"
  | "logger"
  | "decode-error";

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
  /** v3: changes whenever another record is shown. */
  recordSeq: number;
  activeChannels: 1 | 2;
  hardwareGain: [number, number];
  digitalZoom: [boolean, boolean];
  clipping: [boolean, boolean];
  calibrated: boolean;
  measurements: MeasurementValue[];
  /**
   * v3: the measurement table, source by source in TABLE_KINDS order; with
   * both channels in it, CH1→CH2 delay and phase follow on channel 0.
   */
  measureTable?: MeasurementValue[];
  history: { count: number; index: number | null };
  perf: PerfInfo;
  messages: Badge[];
  // v2 (absent from a v1 engine; treat undefined like null)
  mask?: { tested: number; failed: number } | null;
  eye?: { bitRate: number; ui: number } | null;
  logger?: LoggerStatus | null;
  bode?: BodeStatus | null;
  /** v3: null unless the component tester is on. */
  curve?: CurveStatus | null;
}

export interface LoggerStatus {
  path: string;
  bytes: number;
  samples: number;
  seconds: number;
}

export interface BodePoint {
  freq: number;
  gainDb: number;
  phaseDeg: number;
}

export interface BodeStatus {
  running: boolean;
  progress: number;
  points: BodePoint[];
  error: string | null;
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
export type AcquisitionMode = "normal" | "average" | "hires" | "peak" | "ets";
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
  | "highpass"
  | "formula";
export type Theme = "dark" | "light";

/** 0 CH1, 1 CH2, 2 MATH. */
export type TriggerSource = 0 | 1 | 2;
export type TriggerType = "edge" | "pulse" | "runt" | "timeout" | "slope" | "decode";
export type TriggerReject = "none" | "hf" | "lf";
export type Polarity = "positive" | "negative";

export interface PulseTrigger {
  polarity: Polarity;
  condition: "lt" | "gt" | "within" | "outside";
  t1: number;
  t2: number;
}

export interface RuntTrigger {
  polarity: Polarity;
  low: number;
  high: number;
}

export interface TimeoutTrigger {
  polarity: "high" | "low";
  time: number;
}

export interface SlopeTrigger {
  edge: TriggerEdge;
  low: number;
  high: number;
  condition: "lt" | "gt";
  time: number;
}

export interface DecodeTrigger {
  lane: 0 | 1;
  match: "any" | "value" | "error";
  value: number;
}

export interface TriggerSettings {
  mode: TriggerMode;
  type: TriggerType;
  source: TriggerSource;
  edge: TriggerEdge;
  level: number;
  hysteresis: number;
  position: number;
  reject: TriggerReject;
  pulse: PulseTrigger;
  runt: RuntTrigger;
  timeout: TimeoutTrigger;
  slope: SlopeTrigger;
  decode: DecodeTrigger;
}

export interface AcquisitionSettings {
  mode: AcquisitionMode;
  averages: number;
  sampleRate: number | null;
  memoryDepth: number | null;
  historyBudgetMb: number;
  /** ETS interleave factor, 2..64. */
  etsFactor: number;
}

export interface ZoomSettings {
  enabled: boolean;
  /** Seconds from the trigger. */
  center: number;
  /** 2..1000. */
  factor: number;
}

/** v3 adds onewire, ws2812, nec, pwm and can. */
export type DecoderKind = "uart" | "i2c" | "spi" | "onewire" | "ws2812" | "nec" | "pwm" | "can" | "sigrok";
export type DecoderFormat = "hex" | "dec" | "ascii" | "bin";

export interface UartSettings {
  channel: ChannelIndex;
  baud: number;
  dataBits: 5 | 6 | 7 | 8 | 9;
  parity: "none" | "even" | "odd";
  stopBits: 1 | 1.5 | 2;
  idleLow: boolean;
}

export interface I2cSettings {
  scl: ChannelIndex;
  sda: ChannelIndex;
}

export interface SpiSettings {
  clk: ChannelIndex;
  data: ChannelIndex;
  cpol: 0 | 1;
  cpha: 0 | 1;
  bits: number;
  msbFirst: boolean;
  /** Idle gap (seconds) that frames a word: there is no chip select. */
  gap: number;
}

/** One-line decoders: 1-Wire and WS2812 (v3). */
export interface LineDecoderSettings {
  channel: ChannelIndex;
}

export interface NecSettings {
  channel: ChannelIndex;
  /** Marks are low (an IR receiver module's output). */
  activeLow: boolean;
}

export interface PwmSettings {
  channel: ChannelIndex;
  activeLow: boolean;
  /** Show pulse widths in µs (hobby servos). Frontend only. */
  servo: boolean;
}

export interface CanSettings {
  channel: ChannelIndex;
  /** Bits per second, 1 k–1 M. */
  bitrate: number;
  /** Dominant is high. */
  invert: boolean;
}

/** A sigrok option value; the decoder's default fixes its type. */
export type SigrokValue = number | string;

/** A lane running a sigrok decoder through libsigrokdecode (v3). */
export interface SigrokSettings {
  /** Decoder id, e.g. "uart"; "" = none chosen. */
  decoder: string;
  /** Decoder channel id → scope channel; unmapped optional channels are left out. */
  channels: Record<string, ChannelIndex>;
  /** Option id → value; missing options keep the decoder's default. */
  options: Record<string, SigrokValue>;
  /** Decoder stacked on the first; "" = none. */
  stack: string;
  stackOptions: Record<string, SigrokValue>;
  /** Annotation row shown in the lane (frontend only); "" = the first. */
  row: string;
}

export interface SigrokChannelInfo {
  id: string;
  name: string;
  desc: string;
}

export interface SigrokDecoderInfo {
  id: string;
  name: string;
  longname: string;
  desc: string;
  inputs: string[];
  outputs: string[];
  channels: SigrokChannelInfo[];
  optionalChannels: SigrokChannelInfo[];
  options: { id: string; desc: string; default: SigrokValue; values: SigrokValue[] }[];
  rows: { id: string; desc: string }[];
}

export interface SigrokStatus {
  available: boolean;
  version: string | null;
  /** Why the library could not be used, with how to install it. */
  error: string | null;
  decoders: SigrokDecoderInfo[];
}

/** `sigrok_decode` result: one lane of the record on screen. */
export interface SigrokDecoded {
  /** Status.recordSeq of the decoded record. */
  seq: number;
  rows: { decoder: 0 | 1; id: string; desc: string }[];
  /** Seconds from the trigger; `texts` longest first. */
  items: { t0: number; t1: number; row: number; texts: string[]; error: boolean }[];
  truncated: boolean;
}

export interface DecoderSettings {
  enabled: boolean;
  kind: DecoderKind;
  /** Volts per channel; null = auto (midway between levels). */
  threshold: [number | null, number | null];
  /** Frontend only. */
  format: DecoderFormat;
  uart: UartSettings;
  i2c: I2cSettings;
  spi: SpiSettings;
  onewire: LineDecoderSettings;
  ws2812: LineDecoderSettings;
  nec: NecSettings;
  pwm: PwmSettings;
  can: CanSettings;
  sigrok: SigrokSettings;
}

export interface AnalysisSettings {
  histogram: { enabled: boolean; source: MeasureChannel; bins: number };
  /** Timing histogram of single periods (v3). */
  jitter: { enabled: boolean; source: MeasureChannel; bins: number };
  eye: { enabled: boolean; source: ChannelIndex; bitRate: number | null };
  mask: { enabled: boolean; source: ChannelIndex; reference: 0 | 1 | 2 | 3; toleranceX: number; toleranceY: number; stopOnFail: boolean };
  /** Component tester (v3). */
  curve: CurveSettings;
}

/** What drives the component tester's series resistor (v3). */
export type CurveDrive = "calibration" | "sound" | "external";

/**
 * Component tester (v3): CH1 across the part, CH2 on the drive side of the
 * series resistor `ohms`. XY plots CH1 against CH2 − CH1 (∝ current).
 */
export interface CurveSettings {
  enabled: boolean;
  /** 1 Ω – 10 MΩ. */
  ohms: number;
  drive: CurveDrive;
  /** Sound-card drive: 20 Hz – 20 kHz. */
  toneHz: number;
  /** Sound-card drive: 0–1 of full scale. */
  toneLevel: number;
}

export type CurvePart = "open" | "short" | "resistor" | "capacitor" | "diode" | "unknown";

export interface CurveStatus {
  part: CurvePart;
  /** Ohms, farads, or the diode's forward voltage (negative = reversed). */
  value: number | null;
  /** Diode: amperes at that voltage. */
  at: number | null;
  vPp: number;
  iPp: number;
}

/** Demo parts the browser mock can put on the tester (development only). */
export type DemoPart = "resistor" | "diode" | "capacitor" | "open" | "short";

/** What Ripple makes of a USB device (v3). */
export type UsbDeviceKind = "scope" | "scope-no-firmware" | "scope-other-firmware" | "fx2" | "hub" | "other";

/** A device on the bus, for picking the scope by hand (v3). */
export interface UsbDevice {
  bus: string;
  address: number;
  /** "04b5:6022". */
  id: string;
  manufacturer: string | null;
  product: string | null;
  serial: string | null;
  kind: UsbDeviceKind;
  /** Ripple may open it (udev rule or permissions). */
  accessible: boolean;
}

/** The "No scope" dialog's view of the bus (v3). */
export interface UsbScan {
  devices: UsbDevice[];
  /** Where the udev rule is installed, or null. */
  udevRule: string | null;
  udevRuleText: string;
  /** Why the last attempt to open the scope failed. */
  lastError: string | null;
  /** No scope is connected and Ripple looks for one every two seconds. */
  searching: boolean;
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
  zoom: ZoomSettings;
}

export interface MathSettings {
  enabled: boolean;
  op: MathOp;
  /** Used when op is "formula" (v3), e.g. "(CH1-CH2)*10". */
  formula: string;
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

export type GateMode = "screen" | "cursors" | "zoom";

export interface MeasureGate {
  mode: GateMode;
  t0: number;
  t1: number;
}

export type SearchKind = "edge" | "runt" | "glitch";

/** Event search over the whole record (v3); hits arrive as frame section 10. */
export interface SearchSettings {
  enabled: boolean;
  kind: SearchKind;
  source: MeasureChannel;
  edge: "rising" | "falling" | "either";
  /** Volts: edge/glitch level, or the runt's lower threshold. */
  level: number;
  /** Volts: the runt's upper threshold. */
  level2: number;
  /** Seconds: glitches are pulses narrower than this. */
  width: number;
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
  /** v3: sources in the measurement table: CH1, CH2, Math. */
  measureTable: [boolean, boolean, boolean];
  /** Where measurements look (v3): whole screen, between t0 and t1 (s from trigger), or the zoom window. */
  measureGate: MeasureGate;
  search: SearchSettings;
  calOutputHz: number;
  theme: Theme;
  decoders: [DecoderSettings, DecoderSettings];
  analysis: AnalysisSettings;
}

export type RunAction = "run" | "stop" | "single" | "toggle_pause";
/** v3 adds sigrok sessions (`sr`) and Value Change Dumps (`vcd`). */
export type ExportFormat = "csv" | "npy" | "wav" | "sr" | "vcd";

// ---- v3: remote control and event actions ----

export interface RemoteConfig {
  enabled: boolean;
  port: number;
}

export type ActionEvent = "trigger" | "mask-fail";

export interface ActionsConfig {
  enabled: boolean;
  on: ActionEvent;
  save: boolean;
  beep: boolean;
  /** Off until the user turns it on; never reachable remotely. */
  runCommand: boolean;
  command: string;
  /** Seconds, at least 0.5. */
  minInterval: number;
}

export interface AutomationState {
  remote: RemoteConfig;
  actions: ActionsConfig;
  /** "127.0.0.1:5025" while listening. */
  listening: string | null;
  clients: number;
  remoteError: string | null;
  fired: number;
  lastError: string | null;
}

/** Pushed by the backend on the events channel. */
export type AppEvent =
  | { kind: "settings"; settings: Settings }
  | { kind: "action"; event: ActionEvent; beep: boolean; saved: string | null; command: boolean; error: string | null };

export interface CaptureInfo {
  path: string;
  name: string;
  timestamp: string;
  note: string;
  tags: string[];
  sampleRate: number;
  recordLength: number;
  channels: number;
  /** v2: one entry per channel, 160 columns of raw ADC codes (0..255, 128 = 0 V). */
  thumbnail?: { min: number[]; max: number[] }[];
}

export interface SetupInfo {
  name: string;
  modified: string;
}

export interface BodeRequest {
  startHz: number;
  stopHz: number;
  points: number;
  amplitude: number;
  device: string | null;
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
  // v2
  Annotations: 5,
  Histogram: 6,
  Density: 7,
  ZoomTrace: 8,
  // v3
  PeriodHistogram: 9,
  SearchHits: 10,
} as const;
export type SectionKindValue = (typeof SectionKind)[keyof typeof SectionKind];

export const Chan = {
  CH1: 0,
  CH2: 1,
  MATH: 2,
  REF_BASE: 3,
  /** Mask envelope: a Trace whose min/max are the lower/upper bounds. */
  MASK: 10,
} as const;

/** Decoder annotation codes (section 5 tuples `[t0, t1, code, value]`). */
export const Ann = {
  UART_DATA: 0,
  UART_FRAMING: 1,
  UART_PARITY: 2,
  UART_BREAK: 3,
  I2C_START: 10,
  I2C_RESTART: 11,
  I2C_STOP: 12,
  I2C_ADDRESS: 13,
  I2C_DATA: 14,
  I2C_ACK: 15,
  I2C_NACK: 16,
  SPI_DATA: 20,
  SPI_INCOMPLETE: 21,
  OW_RESET: 30,
  OW_PRESENCE: 31,
  OW_DATA: 32,
  WS_LED: 40,
  WS_RESET: 41,
  NEC_ADDRESS: 50,
  NEC_COMMAND: 51,
  NEC_REPEAT: 52,
  NEC_ERROR: 53,
  /** Value: duty cycle in 0.01 %. */
  PWM_PERIOD: 60,
  CAN_ID: 70,
  CAN_EXT_ID: 71,
  /** Value: DLC, bit 8 set for a remote frame. */
  CAN_DLC: 72,
  CAN_DATA: 73,
  CAN_CRC: 74,
  CAN_CRC_ERROR: 75,
  CAN_ACK: 76,
  CAN_NACK: 77,
  CAN_STUFF_ERROR: 78,
} as const;

/** Codes that count as errors for `decode` triggers. */
export const ANN_ERRORS: readonly number[] = [1, 2, 3, 16, 21, 53, 75, 77, 78];

/** Codes that carry a data value (matched by `decode` triggers on a value). */
export const ANN_DATA: readonly number[] = [0, 13, 14, 20, 32, 40, 50, 51, 70, 71, 73];

export const SPECTRUM_DB = 1;

/** Number of reference slots the UI offers. */
export const REF_SLOTS = 2;
