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

Channels: 0 = CH1, 1 = CH2, 2 = MATH, 3 + n = reference n.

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
  activeChannels: 1 | 2;
  hardwareGain: [number, number]; // 1, 2, 5 or 10
  digitalZoom: [boolean, boolean];// V/div is not a native hardware range
  clipping: [boolean, boolean];   // raw 0 or 255 seen in the last record
  calibrated: boolean;            // calibration loaded for this device
  measurements: MeasurementValue[];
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
          op: "add" | "sub" | "mul" | "div" | "integrate" | "differentiate" | "lowpass" | "highpass";
          a: 0 | 1; b: 0 | 1; cutoffHz: number; voltsPerDiv: number; offset: number };
  measurements: { kind: MeasureKind; channel: 0 | 1 | 2 }[];   // up to 8
  measureStats: boolean;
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
| `subscribe` | `{ frames: Channel<ArrayBuffer>, status: Channel<Status> }` | `void` | Call once at start-up |
| `get_settings` | — | `Settings` | Persisted settings from the last session |
| `apply_settings` | `{ settings }` | `Settings` | Normalised |
| `run_control` | `{ action: "run" \| "stop" \| "single" \| "toggle_pause" }` | `void` | `toggle_pause` = Space |
| `autoset` | — | `Settings` | |
| `history_step` | `{ delta: number }` | `void` | While paused: −1 older, +1 newer |
| `set_reference` | `{ slot: number, channel: 0 \| 1 \| 2 \| null }` | `void` | Copy a channel into a reference slot; null clears |
| `save_capture` | `{ path: string \| null, note: string, tags: string[] }` | `string` | null path = default `~/Documents/Ripple/ripple_<timestamp>.ripple`; returns path |
| `open_capture` | `{ path: string }` | `void` | Switches the source to file replay |
| `close_capture` | — | `void` | Back to live (or demo) |
| `export_capture` | `{ path: string, format: "csv" \| "npy" \| "wav" }` | `void` | Current record |
| `list_captures` | — | `CaptureInfo[]` | Files in the captures directory |
| `save_screenshot` | `{ pngBase64: string, copy: boolean }` | `string` | `copy: false` saves to `~/Pictures/Ripple/ripple_<timestamp>.png` and returns the path. `copy: true` copies the image to the clipboard instead and returns the literal string `"clipboard"` |
| `calibration_measure` | `{ step: "zero" \| "gain", channel: 0 \| 1 }` | `CalibrationResult` | Wizard steps; uses the scope's own calibration output for gain |
| `calibration_commit` | `{ toEeprom: boolean }` | `void` | Save to config file (always) and optionally to EEPROM |
| `calibration_reset` | — | `void` | Back to factory/EEPROM values |
| `connect_demo` | — | `void` | Use the simulator as the source |
| `connect_hardware` | — | `void` | Try the real scope |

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
