# UI ↔ engine contract

The Tauri backend (`app/`) and the web frontend (`app/ui/`) talk through
Tauri commands (frontend → backend) and two IPC channels (backend → frontend).
This document is the contract; both sides must match it. Rust types live in
`ripple-engine` (`settings.rs`, `status.rs`) and `ripple-core::frame`;
TypeScript mirrors them in `app/ui/src/ipc/`.

JSON field names are camelCase (`#[serde(rename_all = "camelCase")]`).
Enum values are lowercase strings.

## Screen conventions

- The graticule is **10 divisions wide and 8 divisions tall**.
- Frames carry exactly `columns` columns spanning the full plot width, left to
  right. The frontend sets `columns` (plot width in device pixels) in
  `Settings.display.columns` and draws column `i` at x = `i`.
- Vertical mapping is done in the frontend, so a V/div or position change is
  visible on the next animation frame even before the engine responds:
  `y_div = (volts + channel.offset) / channel.voltsPerDiv` (0 = centre,
  +4 = top edge). Volts are at the probe tip (probe factor already applied).
- `trigger.position` (0–1) is where the trigger point sits horizontally,
  as a fraction of the screen width from the left. `timebase.delay` (seconds)
  shifts the window further: the time at the screen's left edge is
  `delay - position * 10 * secPerDiv` relative to the trigger.

## Binary frames (backend → frontend)

Sent as raw `ArrayBuffer`s on the frame channel, at most once per display
refresh. Format: `ripple-core/src/frame.rs`. Little-endian throughout.

Header, 64 bytes:

| Offset | Type | Field |
| --- | --- | --- |
| 0 | u32 | magic `0x464C5052` (bytes `R P L F`) |
| 4 | u16 | version = 1 |
| 6 | u16 | flags: bit0 PAUSED, bit1 TRIGGERED, bit2 ROLL, bit3 FILE, bit4 SINGLE |
| 8 | u64 | seq (increments per frame) |
| 16 | f64 | t_start: seconds from trigger to the centre of column 0 |
| 24 | f64 | t_step: seconds per column |
| 32 | u32 | columns |
| 36 | u32 | section_count |
| 40 | f64 | sample_rate (Hz, per channel) |
| 48 | u64 | record_len: samples per channel in the full record |
| 56 | 8 bytes | reserved (0) |

Then `section_count` sections, each: `kind` u8, `channel` u8, `flags` u16,
`count` u32, then `count` × f32.

| kind | Name | Payload |
| --- | --- | --- |
| 1 | Trace | `min[columns]` then `max[columns]`, volts. NaN = no data in that column. When min == max for every column the trace is a plain line (zoomed in past the sample rate, already interpolated per `display.interpolation`). |
| 2 | Spectrum | `[f0_hz, df_hz, m0, m1, …]`; flag bit0 = values are dBV, else V RMS |
| 3 | Xy | `[x0, y0, x1, y1, …]` volts (CH1 = x, CH2 = y) |
| 4 | Samples | `[t0, v0, t1, v1, …]`: real sample points (seconds from trigger, volts), sent only when fewer samples than columns are visible; for the "dots" display and for showing where real samples are |
| 5 | Annotations | decoder output for lane `channel`: tuples `[t0, t1, code, value]` (seconds from trigger, see v2) |
| 6 | Histogram | `[v0, dv, n0, n1, …]`: bin `i` counts samples in `[v0 + i·dv, v0 + (i+1)·dv)` |
| 7 | Density | eye diagram: `[w, h, t0, dt, v0, dv, c0, c1, …]`, `w·h` counts, row-major, row 0 = lowest voltage |
| 8 | ZoomTrace | zoom window trace: `[t_start, t_step, min[columns], max[columns]]` |
| 10 | SearchHits | v3, when `search.enabled`: triples `[t, width, dir]` over the whole valid record (not just the screen), at most 2000: seconds from the trigger, pulse width in seconds (0 for edges), 1 = rising edge or positive pulse. Flag bit0 = more hits than sent. Channel = source |
| 9 | PeriodHistogram | v3, when `analysis.jitter.enabled`: `[p0, dp, mean, rms, n0, n1, …]`; bin `i` counts single periods (s) in `[p0 + i·dp, p0 + (i+1)·dp)`; `mean` and `rms` over every period in the measurement gate. Channel = source |

Channels: 0 = CH1, 1 = CH2, 2 = MATH, 3 + n = reference n (n < 4),
10 = MASK (a Trace whose min/max are the mask's lower/upper envelope).

Notes:

- Section values are final volts at the probe tip: the probe factor and
  `invert` are already applied. The frontend only adds `offset` and divides by
  `voltsPerDiv`; it never multiplies by the probe or flips the sign.
- In ROLL frames (flag bit2) the screen scrolls right to left: column 0 is the
  oldest data and the last column (`columns - 1`) is now.

## Status (backend → frontend)

JSON objects on the status channel at about 10 Hz, plus immediately on any
state change.

```ts
interface Status {
  state: "stopped" | "running" | "waiting" | "triggered" | "auto" | "roll"
       | "paused" | "single-armed" | "disconnected";
  source: {
    kind: "hantek" | "simulator" | "file" | "none";
    name: string;
    serial: string | null;
    firmware: string | null;
    connected: boolean;
    file: string | null;          // path when kind == "file"
  };
  sampleRate: number;             // Hz per channel
  recordLength: number;           // samples per channel
  recordSeq: number;              // v3: changes whenever another record is shown
  activeChannels: 1 | 2;
  hardwareGain: [number, number]; // 1, 2, 5 or 10
  digitalZoom: [boolean, boolean];// V/div is not a native hardware range
  clipping: [boolean, boolean];   // raw 0 or 255 seen in the last record
  calibrated: boolean;            // calibration loaded for this device
  measurements: MeasurementValue[];
  measureTable: MeasurementValue[];  // v3: see "Measurement table"; [] when off, stats always null
  history: { count: number; index: number | null }; // index set while browsing
  perf: {
    bufferFill: number;           // 0..1
    lostBlocks: number;           // since start; must stay 0
    lostBytes: number;
    processingMs: number;         // last frame
    engineFps: number;            // frames produced per second
  };
  messages: Badge[];              // non-blocking notices
}

interface MeasurementValue {
  kind: MeasureKind;
  channel: 0 | 1 | 2;
  value: number | null;           // SI base unit; null = not measurable
  unit: "V" | "s" | "Hz" | "%" | "°" | "W";
  stats: { min: number; max: number; mean: number; std: number; count: number } | null;
}

type MeasureKind = "vpp" | "vmax" | "vmin" | "vmean" | "vrms" | "vamp" | "vtop" | "vbase"
  | "freq" | "period" | "duty" | "rise" | "fall" | "pwidth" | "nwidth"
  | "phase" | "delay";            // phase/delay: channel vs the other channel

interface Badge { level: "info" | "warn" | "error"; code: string; text: string }
```

Badge codes: `clip-ch1`, `clip-ch2`, `zoom-ch1`, `zoom-ch2`, `lost-samples`,
`disconnected`, `no-device`, `uncalibrated`, `file-replay`, `rate-limited`
(two-channel rate cap applied).

## Settings

The frontend owns a `Settings` object, sends the whole thing with
`apply_settings` on every change, and replaces its copy with the normalised
result (the backend may adjust values, e.g. snap a rate or clamp a level).

```ts
interface Settings {
  channels: [ChannelSettings, ChannelSettings];
  timebase: { secPerDiv: number; delay: number };
  trigger: {
    mode: "auto" | "normal" | "single";
    source: 0 | 1;
    edge: "rising" | "falling";
    level: number;                // volts at the probe tip
    hysteresis: number;           // volts
    position: number;             // 0..1, default 0.5
  };
  acquisition: {
    mode: "normal" | "average" | "hires" | "peak";
    averages: number;             // 2..256 for "average"
    sampleRate: number | null;    // Hz; null = automatic from timebase
    memoryDepth: number | null;   // samples per channel; null = automatic
    historyBudgetMb: number;      // RAM for the history buffer
  };
  display: {
    columns: number;              // plot width in device pixels
    interpolation: "sinc" | "linear" | "dots";
    persistence: number;          // seconds; 0 = off, -1 = infinite (frontend only)
    xy: boolean;
    fft: { enabled: boolean; source: 0 | 1 | 2; window: "hann" | "hamming" | "blackman" | "flattop" | "rect";
           scale: "db" | "linear"; averages: number };
  };
  math: { enabled: boolean;
          op: "add" | "sub" | "mul" | "div" | "integrate" | "differentiate" | "lowpass" | "highpass"
            | "formula";                                 // v3
          formula: string;   // v3, used by "formula": e.g. "(CH1-CH2)*10", ≤ 256 bytes,
                             // grammar in crates/ripple-dsp/src/formula.rs
          a: 0 | 1; b: 0 | 1; cutoffHz: number; voltsPerDiv: number; offset: number };
  measurements: { kind: MeasureKind; channel: 0 | 1 | 2 }[];   // up to 8
  measureStats: boolean;
  measureTable: [boolean, boolean, boolean];            // v3: CH1, CH2, Math in the measurement table; default all false
  measureGate: { mode: "screen" | "cursors" | "zoom";   // v3; default "screen"
                 t0: number; t1: number };              // s from trigger, ±1e4, for "cursors"
  search: { enabled: boolean;                           // v3: hits in section 10
            kind: "edge" | "runt" | "glitch";
            source: 0 | 1 | 2;
            edge: "rising" | "falling" | "either";      // for "edge"
            level: number;     // V: edge/glitch level, runt lower threshold (hysteresis 0.1 div)
            level2: number;    // V: runt upper threshold
            width: number };   // s, 1e-9..1e3: glitches are pulses narrower than this
  calOutputHz: number;            // 32..100000
  theme: "dark" | "light";        // frontend only
}

interface ChannelSettings {
  enabled: boolean;
  voltsPerDiv: number;            // at the probe tip
  offset: number;                 // volts added before display (vertical position)
  coupling: "dc" | "ac";          // "ac" = hardware mod if present, else software
  probe: 1 | 10;
  invert: boolean;
}
```

The backend chooses the hardware gain for each channel from `voltsPerDiv /
probe` (most sensitive gain whose range covers ±4 div) and reports it in
`Status.hardwareGain` / `digitalZoom`. Full scale at a gain is ±5.12 V / gain
at the BNC, of which 78 % is used for ±4 div; the frontend words a digital
zoom as factor = (full scale × 0.78) / (4 × voltsPerDiv / probe). It turns CH2 off in hardware when
disabled, which unlocks the single-channel rates (16, 24, 30 MS/s).

## Commands (frontend → backend)

All are Tauri commands (`invoke("name", args)`). Errors are returned as a
rejected promise with a string message.

| Command | Args | Returns | Notes |
| --- | --- | --- | --- |
| `subscribe` | `{ frames: Channel<ArrayBuffer>, status: Channel<Status>, events: Channel<AppEvent> }` | `void` | Call once at start-up. `events` is v3 (see "Remote control and event actions") |
| `get_settings` | — | `Settings` | Persisted settings from the last session |
| `apply_settings` | `{ settings }` | `Settings` | Normalised |
| `run_control` | `{ action: "run" \| "stop" \| "single" \| "toggle_pause" }` | `void` | `toggle_pause` = Space |
| `autoset` | — | `Settings` | |
| `history_step` | `{ delta: number }` | `void` | While paused: −1 older, +1 newer |
| `set_reference` | `{ slot: number, channel: 0 \| 1 \| 2 \| null }` | `void` | Copy a channel into a reference slot; null clears |
| `save_capture` | `{ path: string \| null, note: string, tags: string[] }` | `string` | null path = default `~/Documents/Ripple/ripple_<timestamp>.ripple`; returns path |
| `open_capture` | `{ path: string }` | `void` | Switches the source to file replay |
| `close_capture` | — | `void` | Back to live: the scope, or "no scope" (`source.kind: "none"`) if none is found |
| `export_capture` | `{ path: string, format: "csv" \| "npy" \| "wav" \| "sr" \| "vcd" }` | `void` | Current record. `sr` and `vcd` are v3; see "Interchange exports" |
| `list_captures` | — | `CaptureInfo[]` | Files in the captures directory |
| `save_screenshot` | `{ pngBase64: string, copy: boolean }` | `string` | `copy: false` saves to `~/Pictures/Ripple/ripple_<timestamp>.png` and returns the path. `copy: true` copies the image to the clipboard instead and returns the literal string `"clipboard"` |
| `calibration_measure` | `{ step: "zero" \| "gain", channel: 0 \| 1 }` | `CalibrationResult` | Wizard steps; uses the scope's own calibration output for gain |
| `calibration_commit` | `{ toEeprom: boolean }` | `void` | Save to config file (always) and optionally to EEPROM |
| `calibration_reset` | — | `void` | Back to factory/EEPROM values |
| `connect_hardware` | — | `void` | Find the scope by its USB IDs and switch to it; rejects with the reason when none opens |
| `list_usb_devices` | — | `UsbScan` | v3: every USB device, the udev rule and the last open error, for the "No oscilloscope found" dialog |
| `connect_usb` | `{ bus: string, address: number }` | `void` | v3: open the device picked by hand. A 6022BE running firmware 2.10 is used as is; anything else gets Ripple's firmware loaded and must re-appear as 04b5:6022 |

With no scope the source is `kind: "none"` (name "No scope"), the state is
`disconnected`, and the app looks for the scope every two seconds. There
is no simulator source in the app.

```ts
type UsbDeviceKind = "scope" | "scope-no-firmware" | "scope-other-firmware" | "fx2" | "hub" | "other";
interface UsbDevice { bus: string; address: number; id: string /* "04b5:6022" */;
                      manufacturer: string | null; product: string | null; serial: string | null;
                      kind: UsbDeviceKind; accessible: boolean }
interface UsbScan { devices: UsbDevice[]; udevRule: string | null /* installed path */;
                    udevRuleText: string; lastError: string | null; searching: boolean }
```

`kind` is `scope` for 04b5:6022, `scope-no-firmware` for 04b4:6022,
`scope-other-firmware` for 1d50:608e (sigrok's fx2lafw, loaded by
OpenHantek or PulseView), `fx2` for a blank Cypress FX2 (04b4:8613),
`hub` for class 9. `accessible` is false when Ripple may not open the
device node (no udev rule). Likely scopes come first.

```ts
interface CaptureInfo { path: string; name: string; timestamp: string; note: string; tags: string[];
                        sampleRate: number; recordLength: number; channels: number }
interface CalibrationResult { channel: number; step: string; perGain: { gain: number; offset: number; gainFactor: number; ok: boolean }[]; message: string }
```

## Keyboard shortcuts (frontend)

`Space` pause/resume · `R` run/stop · `S` screenshot · `Ctrl+Shift+C` copy
screenshot · `Ctrl+S` save capture · `Ctrl+O` open capture · `A` auto-set ·
`1`/`2` toggle CH1/CH2 · `M` math · `F` FFT · `X` XY · `C` cursors ·
`T` trigger mode · `←`/`→` history (paused) or nudge delay · `↑`/`↓` V/div of
selected channel · `Ctrl+K` command palette · `?` shortcut help.

## v2 additions (M7–M11)

Every new field has a default (`#[serde(default)]`), so settings files from
v1 load unchanged. New measurement units: `"dB"` and `"bits"`.

### Settings

```ts
interface Settings {
  // … all v1 fields, plus:
  trigger: TriggerSettings;             // extended below
  decoders: [DecoderSettings, DecoderSettings];   // two lanes
  analysis: AnalysisSettings;
  display: { /* v1 fields */ zoom: { enabled: boolean; center: number; factor: number } };
  acquisition: { /* v1 fields */ mode: "normal" | "average" | "hires" | "peak" | "ets"; etsFactor: number };
}

interface TriggerSettings {
  // v1: mode, edge, level, hysteresis, position
  type: "edge" | "pulse" | "runt" | "timeout" | "slope" | "decode";   // default "edge"
  source: 0 | 1 | 2;                    // 2 = MATH (new)
  reject: "none" | "hf" | "lf";         // 50 kHz low-/high-pass on the trigger path only
  pulse:   { polarity: "positive" | "negative"; condition: "lt" | "gt" | "within" | "outside"; t1: number; t2: number };
  runt:    { polarity: "positive" | "negative"; low: number; high: number };
  timeout: { polarity: "high" | "low"; time: number };
  slope:   { edge: "rising" | "falling"; low: number; high: number; condition: "lt" | "gt"; time: number };
  decode:  { lane: 0 | 1; match: "any" | "value" | "error"; value: number };
}
```

Trigger types (times in seconds, levels in volts at the probe tip; every
crossing uses `level` and `hysteresis` unless the type has its own
thresholds). The **trigger point**, the moment placed at `position`, is:

| Type | Fires when | Trigger point |
| --- | --- | --- |
| `pulse` | a positive (rise→fall) or negative (fall→rise) pulse's width w meets the condition: `lt` w < t1, `gt` w > t1, `within` t1 ≤ w ≤ t2, `outside` w < t1 or w > t2 | the pulse's ending edge |
| `runt` | positive: crosses `low` upwards, then back below `low` without reaching `high` (negative: mirror) | the return crossing of `low` (`high` for negative) |
| `timeout` | the signal stays above (`high`) or below (`low`) `level` for longer than `time` | crossing + `time` |
| `slope` | the transition between `low` and `high` in direction `edge` takes less (`lt`) or more (`gt`) than `time` | the crossing of the second threshold |
| `decode` | decoder `lane` emits an item: any item, a data item equal to `value`, or an error | the item's start `t0` |

```ts
interface DecoderSettings {
  enabled: boolean;
  kind: "uart" | "i2c" | "spi" | "onewire" | "ws2812" | "nec" | "pwm" | "can" | "sigrok";   // v3 adds the last six
  threshold: [number | null, number | null];   // volts per channel; null = auto (midway between levels)
  format: "hex" | "dec" | "ascii" | "bin";     // frontend only
  uart: { channel: 0 | 1; baud: number; dataBits: 5 | 6 | 7 | 8 | 9; parity: "none" | "even" | "odd";
          stopBits: 1 | 1.5 | 2; idleLow: boolean };
  i2c:  { scl: 0 | 1; sda: 0 | 1 };
  spi:  { clk: 0 | 1; data: 0 | 1; cpol: 0 | 1; cpha: 0 | 1; bits: number; msbFirst: boolean; gap: number };
  // v3
  onewire: { channel: 0 | 1 };
  ws2812:  { channel: 0 | 1 };
  nec:     { channel: 0 | 1; activeLow: boolean };                // default true (IR receiver output)
  pwm:     { channel: 0 | 1; activeLow: boolean; servo: boolean }; // servo: frontend only
  can:     { channel: 0 | 1; bitrate: number; invert: boolean };   // 1 k..1 M b/s, default 500 k
  sigrok:  { decoder: string;                          // sigrok decoder id, "" = none
             channels: Record<string, 0 | 1>;          // decoder channel id → scope channel
             options: Record<string, number | string>; // missing = the decoder's default
             stack: string;                            // decoder stacked on the first, "" = none
             stackOptions: Record<string, number | string>;
             row: string };                            // frontend only: "<0|1>:<row id>" shown, "" = first
}
```

**sigrok lanes** (v3) run a decoder from libsigrokdecode, which Ripple
loads with `dlopen` on first use (`libsigrokdecode.so.4`, 0.5 or 0.6;
`RIPPLE_SRD_LIB` may name another path). A sigrok lane sends no
`Annotations` section: the frontend asks for a decode of the record on
screen with `sigrok_decode` whenever the lane's settings or
`Status.recordSeq` change, one request at a time. Logic levels come from
the lane's thresholds with 2 codes of hysteresis. A decode trigger on a
sigrok lane never fires.

The single-line protocols (v3) work from pulse widths or a bit clock:

- **1-Wire** (standard speed): a low pulse ≥ 380 µs is a reset; a 50–300 µs
  low within 80 µs of it is the presence pulse; other slots are 1 when
  shorter than 30 µs. Bytes are LSB first.
- **WS2812:** high pulses longer than 0.6 µs are 1s; 24 bits per LED in
  G, R, B order are reported as `0xRRGGBB`; a low gap over 50 µs is a reset.
- **NEC IR:** 9 ms leader, 4.5 ms space, 32 bits LSB first (pulse-distance),
  timings ±30 %. A 9 ms + 2.25 ms leader is a repeat code. An address whose
  inverse does not match is extended NEC (16-bit address).
- **PWM:** one annotation per period, active edge to active edge.
- **CAN:** classic 2.0A/B at a set bit rate, sampled at 60 % of the bit
  and resynchronised on every edge; stuff bits are removed and the CRC-15
  is checked. Extended IDs come as the 11-bit base and the 18-bit rest.

The 6022BE has two channels, so SPI decodes clock plus one data line and
has no chip select: a word starts at the first clock edge after an idle
gap of at least `gap` seconds (default 10 µs).

**Annotation codes** (section 5, `[t0, t1, code, value]`):

| Decoder | code: meaning (value) |
| --- | --- |
| UART | 0 data (byte), 1 framing error (byte as read), 2 parity error (byte), 3 break |
| I²C | 10 start, 11 repeated start, 12 stop, 13 address (`addr7 << 1 \| rw`), 14 data (byte), 15 ACK, 16 NACK |
| SPI | 20 data (word), 21 incomplete word (bits read so far) |
| 1-Wire | 30 reset, 31 presence, 32 data (byte) |
| WS2812 | 40 LED (`0xRRGGBB`), 41 reset |
| NEC IR | 50 address (8 or 16 bits), 51 command, 52 repeat, 53 command whose inverse did not match (command) |
| PWM | 60 period (duty cycle in 0.01 %) |
| CAN | 70 ID (11-bit base), 71 extended ID (low 18 bits), 72 DLC (bit 8 = remote frame), 73 data, 74 CRC ok (CRC), 75 CRC error (CRC as received), 76 ACK, 77 no ACK, 78 stuff error |

Codes 1, 2, 3, 16, 21, 53, 75, 77 and 78 count as errors for `decode`
triggers. Codes 0, 13, 14, 20, 32, 40, 50, 51, 70, 71 and 73 carry a value
that `match: "value"` compares.

```ts
interface AnalysisSettings {
  histogram: { enabled: boolean; source: 0 | 1 | 2; bins: number };              // 16..1024
  jitter: { enabled: boolean; source: 0 | 1 | 2; bins: number };                 // v3, 16..1024: section 9
  eye:       { enabled: boolean; source: 0 | 1; bitRate: number | null };        // null = auto
  mask:      { enabled: boolean; source: 0 | 1; reference: 0 | 1 | 2 | 3;
               toleranceX: number; toleranceY: number; stopOnFail: boolean };   // divisions
  curve: CurveSettings;                                                          // v3
}
type CurveDrive = "calibration" | "sound" | "external";
interface CurveSettings {
  enabled: boolean;
  ohms: number;        // series resistor, 1 Ω – 10 MΩ (default 1000)
  drive: CurveDrive;   // default "calibration"
  toneHz: number;      // sound-card drive, 20 Hz – 20 kHz (default 100)
  toneLevel: number;   // sound-card drive, 0–1 of full scale (default 0.5)
}
```

- **Zoom window:** `center` is seconds from the trigger, `factor` 2–1000.
  The engine adds one `ZoomTrace` section per visible channel (and math)
  spanning `10·secPerDiv/factor` around `center`, at the same `columns`.
- **Histogram:** voltage histogram of the visible part of the record,
  spanning ±4 div of the source's scale, sent as section 6 at the measure
  rate (10 Hz).
- **Eye:** accumulates each record folded on the recovered bit clock into
  a 2-unit-interval-wide density (section 7, w = `columns`, h = 256,
  t0 = −1 UI). Reset when settings change; decays like persistence.
- **Mask:** the envelope is the reference trace ± `toleranceY` divisions,
  widened by ± `toleranceX` divisions, sent as a Trace on channel 10.
  `stopOnFail` stops acquisition on the first failing record.
- **Component tester** (v3, `analysis.curve.enabled`): CH1 is across the
  part, CH2 on the drive side of the series resistor. The XY section
  (5) then carries `[CH1, CH2 − CH1]` pairs instead of `[CH1, CH2]`: the
  part's voltage against the resistor's, which is its current × `ohms`.
  The XY section is sent whenever the tester is on, even if
  `display.xy` is off. `Status.curve` says what the trace looks like.
  The UI turns on XY, both channels at offset 0 and a CH2 trigger with
  the tester; with the `sound` drive it plays the sine with `curve_tone`.
- **ETS** (`acquisition.mode = "ets"`): for repetitive signals only;
  records are interleaved by their sub-sample trigger phase to an
  effective rate of `sampleRate × etsFactor` (2–64, default 10), reported
  as the frame header's sample rate. Needs a stable edge trigger.

New measurement kinds: `power` (W, `mean(v1 · v2)` with CH2 read as a
current at 1 V/A; channel ignored), `overshoot` and `preshoot` (%),
`thd` (%), `snr` and `sinad` (dB), `enob` (bits).

v3 kinds: `settle` (s, 2 % settling time after each edge, from its 50 %
crossing; only edges that then stay settled for a tenth of the time to
the next edge count), `ringfreq` (Hz, from the crossings of the final
level while settling; none if the edge does not ring), `jitter` (s, RMS
of single periods between rising mid-level crossings) and `jitterpp`
(s, longest − shortest period).

### Status additions

```ts
interface Status {
  // … v1 fields, plus:
  mask: { tested: number; failed: number } | null;          // while mask testing
  eye: { bitRate: number; ui: number } | null;              // recovered clock
  logger: { path: string; bytes: number; samples: number; seconds: number } | null;
  bode: { running: boolean; progress: number; points: BodePoint[]; error: string | null } | null;
  curve: CurveStatus | null;                                 // v3, while the tester is on
}
interface BodePoint { freq: number; gainDb: number; phaseDeg: number }
type CurvePart = "open" | "short" | "resistor" | "capacitor" | "diode" | "unknown";
interface CurveStatus {
  part: CurvePart;
  value: number | null;  // Ω, F, or the diode's forward voltage at its peak current (negative = conducts backwards)
  at: number | null;     // diode: that peak current, A
  vPp: number;           // peak-to-peak volts across the part
  iPp: number;           // peak-to-peak amperes through it
}
```

New badge codes: `ets`, `mask-fail`, `logger`, `decode-error`.

### Commands

| Command | Args | Returns | Notes |
| --- | --- | --- | --- |
| `save_svg` | `{ svg: string, path: string \| null }` | `string` | null = `~/Pictures/Ripple/ripple_<timestamp>.svg` |
| `list_setups` | — | `{ name: string; modified: string }[]` | `~/.config/ripple/setups/*.toml`, newest first |
| `save_setup` | `{ name: string }` | `void` | Current settings, without `display.columns` and `theme` |
| `load_setup` | `{ name: string }` | `Settings` | Normalised and applied |
| `delete_setup` | `{ name: string }` | `void` | |
| `logger_start` | `{ path: string \| null, maxBytes: number \| null }` | `string` | Records the full-rate raw stream to a chunked `.ripple`; null path = captures directory `ripple_log_<timestamp>.ripple` |
| `logger_stop` | — | `void` | Also stops on `maxBytes`, on disconnect, or when the disk is full |
| `list_audio_outputs` | — | `string[]` | Sound-card outputs for the Bode plot; the first is the default |
| `bode_start` | `{ startHz, stopHz, points, amplitude, device: string \| null }` | `void` | amplitude 0–1 of the sound card's full scale; progress in `Status.bode` |
| `bode_stop` | — | `void` | |
| `sigrok_status` | — | `SigrokStatus` | v3. Loads libsigrokdecode on the first call |
| `sigrok_decode` | `{ lane: 0 \| 1 }` | `SigrokDecoded` | v3. The lane's sigrok decoder over the whole record on screen; at most 20 000 items |
| `save_report` | `{ html: string, path: string \| null }` | `string` | v3. Writes a report the UI built; must start with `<!DOCTYPE html>`. null = `~/Documents/Ripple/ripple_report_<timestamp>.html` |

```ts
interface SigrokStatus {
  available: boolean; version: string | null;
  error: string | null;                       // why not, with the install command
  decoders: { id: string; name: string; longname: string; desc: string;
              inputs: string[]; outputs: string[];          // "logic" = reads channels; others stack
              channels: { id: string; name: string; desc: string }[];
              optionalChannels: { id: string; name: string; desc: string }[];
              options: { id: string; desc: string; default: number | string; values: (number | string)[] }[];
              rows: { id: string; desc: string }[] }[];
}
interface SigrokDecoded {
  seq: number;                                 // Status.recordSeq of the decoded record
  rows: { decoder: 0 | 1; id: string; desc: string }[];   // 1 = the stacked decoder
  items: { t0: number; t1: number; row: number; texts: string[]; error: boolean }[];  // seconds from the trigger, longest text first
  truncated: boolean;
}
```

### Interchange exports (v3)

Both formats hold every stored channel twice: as analog volts at the
probe tip (`CH1`, `CH2`) and as a logic signal (`D1`, `D2`) cut midway
between the channel's 2nd and 98th percentile codes, with 2 codes of
hysteresis. A channel with less than 8 codes between those levels is
cut at code 144 (just above 0 V), so a flat line reads steadily 0 or 1.

- **`.sr`**: sigrok session format 2, a ZIP of stored entries: `version`
  (`2`), `metadata` (INI: `samplerate`, `total probes`, `probe1..`,
  `total analog`, `analog3..`, `unitsize=1`, `capturefile=logic-1`),
  `logic-1-1` (one byte per sample, bit k = `D(k+1)`) and
  `analog-1-<n>-1` (float32 little-endian volts). Opens in PulseView and
  `sigrok-cli -i`. Limited to 4 GiB (no ZIP64).
- **`.vcd`**: `$var real 64` for the analog channels and `$var wire 1`
  for the logic ones, changes only. The timescale is the coarsest of
  100 ms … 1 ps that divides the sample period exactly (1 µs at 1 MS/s),
  else 1 ps with rounded times. Time 0 is the first sample; the trigger
  time and the capture note are in the `$comment`.

### Report (v3)

The UI builds the report (`app/ui/src/state/report.ts`) and saves it
with `save_report`: one HTML file with no external resources: the
waveform as a PNG data URL (light theme unless asked otherwise), notes,
the measurements (with mean, min, max, σ and count when statistics are
on), the setup, and the settings that differ from the defaults. A print
stylesheet sets A4 and keeps figures, tables and rows whole; the file's
own "Print / PDF" button is hidden on paper.

### Remote control and event actions (v3)

Both are set up from the UI only, with the commands below, and kept in
`~/.config/ripple/automation.toml`, not in `Settings`: a remote client
can change the scope, but it cannot turn on running a command.

| Command | Args | Returns | Notes |
| --- | --- | --- | --- |
| `get_automation` | — | `AutomationState` | |
| `set_remote` | `{ remote: RemoteConfig }` | `AutomationState` | Starts, stops or moves the server; a port in use shows in `remoteError` |
| `set_actions` | `{ actions: ActionsConfig }` | `AutomationState` | `minInterval` is clamped to ≥ 0.5 s |

```ts
interface RemoteConfig { enabled: boolean; port: number }            // default off, 5025
type ActionEvent = "trigger" | "mask-fail";
interface ActionsConfig {
  enabled: boolean; on: ActionEvent;
  save: boolean;          // record to ~/Documents/Ripple/ripple_<event>_<timestamp>.ripple, tagged "action"
  beep: boolean;          // the UI beeps
  runCommand: boolean;    // default false
  command: string;        // sh -c, with RIPPLE_EVENT and RIPPLE_FILE set; skipped while the last run is still going
  minInterval: number;    // seconds between actions; events in between are dropped
}
interface AutomationState { remote: RemoteConfig; actions: ActionsConfig;
  listening: string | null; clients: number; remoteError: string | null;
  fired: number; lastError: string | null }
type AppEvent =
  | { kind: "settings"; settings: Settings }   // a remote client changed them; the UI shows them
  | { kind: "action"; event: ActionEvent; beep: boolean; saved: string | null; command: boolean; error: string | null };
```

A trigger event is a new record that a trigger made: one shown while
the state is `triggered`, or the single shot the engine pauses on.
Records from Auto without a trigger, roll mode and history browsing are
not events. A mask failure is any rise in `Status.mask.failed`.

#### Remote commands

The server listens on 127.0.0.1 only (`ripple-cli serve` runs it
without a window). One command per line. Headers are case-insensitive
and take the short or the long form; the leading colon is optional. A
query always gets one reply line, or `ERR <code>,"<message>"` if it
failed. A command without `?` sends no reply; its error queues for
`SYSTem:ERRor?` (`0,"No error"` when empty; at most 16 are kept).
Numbers come back in NR3 form (`5.000000E-1`); `9.91E37` means "cannot
be measured".

| Header | Form | Meaning |
| --- | --- | --- |
| `*IDN?` | query | `Ripple,<model>,<serial>,<version>` |
| `*OPC?` | query | `1` |
| `*RST`, `*CLS` | command | Default settings; clear the error queue |
| `:RUN`, `:STOP`, `:SINGle`, `:AUToscale` (`:AUTOSET`) | command | Run control and autoset |
| `:TRIGger:STATus?` | query | Run state in capitals, e.g. `TRIGGERED`, `PAUSED` (a held single shot) |
| `:ACQuire:SRATe?`, `:ACQuire:POINts?` | query | Sample rate; samples per channel (the expected length before the first record) |
| `:ACQuire:COUNt?` | query | `Status.recordSeq`: 0 until the first record, then changes with every record shown |
| `:CHANnel<n>:SCALe`, `:OFFSet`, `:COUPling DC\|AC`, `:PROBe`, `:DISPlay ON\|OFF`, `:INVert ON\|OFF` | both | `channels[n-1]` |
| `:TIMebase:SCALe`, `:TIMebase:DELay` (`:POSition`) | both | `timebase` |
| `:TRIGger:MODE AUTO\|NORMal\|SINGle`, `:SOURce CHAN1\|CHAN2`, `:LEVel`, `:SLOPe POS\|NEG`, `:POSition` | both | `trigger`; `:TRIGger:EDGE:…` works too |
| `:SETTings? [path]` | query | All settings as JSON, or one value by dotted path (`channels.0.voltsPerDiv`) |
| `:SETTings <path> <json>` / `:SETTings {…}` | command | One value (a bare word is a string) or all settings; normalised like `apply_settings` |
| `:MEASure? <kind>[,CHAN<n>]` | query | A measurement kind from "Measurements" over the whole record on screen; phase, delay and power compare with the other channel |
| `:WAVeform:PREamble?` | query | JSON `{ channels, points, rate, dt, triggerIndex, t0, format: "float32le", units: "V" }`; `t0` is the first sample's time from the trigger |
| `:WAVeform:DATA? [CHAN<n>]` | query | IEEE 488.2 block `#<digits><length>` of float32 LE volts at the probe tip, then a newline |

Changes made remotely reach the UI as a `settings` event and can be
undone there. `python/ripple_remote.py` wraps all of this (standard
library only); `python/tests` runs it against `ripple-cli serve --demo`.

`error` marks annotation classes whose id contains "err" or "warn".

`CaptureInfo` gains `thumbnail: { min: number[]; max: number[] }[]`: one
entry per channel in the file, 160 columns of raw ADC codes (0–255, 128 =
0 V), stored in the file's metadata at save time.

The Bode plot wires the sound card's output to the device under test's
input **and** CH1, and the device's output to CH2. Gain is
`20·log10(A2/A1)`, phase is CH2 relative to CH1, measured by a single-tone
fit at each frequency, so the sound card's own level and latency cancel.
Frequencies are log-spaced; the useful range is about 20 Hz to 0.4 × the
sound card's sample rate.

### Component tester (v3)

| Command | Args | Returns | Notes |
| --- | --- | --- | --- |
| `curve_tone` | `{ on: boolean, freq: number, level: number, device: string \| null }` | `void` | Starts, retunes or stops the sound-card sine; `level` 0–1; `device` null = default output |

The browser mock (development only) can put a part on its tester for UI
work: a 2.2 kΩ resistor, a silicon diode, a 1 µF capacitor, nothing or a
short. The desktop app has no simulated parts.

### Measurement table (v3)

`Settings.measureTable` switches CH1, CH2 and Math into a table of every
single-channel measurement, separate from the eight `measurements` slots.
For each source switched on, in CH1, CH2, Math order, `Status.measureTable`
carries one `MeasurementValue` per kind in this order:

`vpp vmax vmin vmean vrms vamp vtop vbase freq period duty pwidth nwidth
rise fall overshoot preshoot`

With CH1 and CH2 both in the table and both enabled, `delay` and `phase`
of CH2 relative to CH1 follow, on channel 0. The table uses the same gate
(`measureGate`) and rate (10 Hz) as the slots, keeps no statistics, and a
source that is off (or Math while `math.enabled` is false) still has its
entries, with `value: null`. The frontend mirrors the kind list as
`TABLE_KINDS`.
