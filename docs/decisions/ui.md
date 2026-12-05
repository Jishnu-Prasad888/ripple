# UI decisions (app/ui)

The web frontend that Tauri loads. It follows `docs/IPC.md` exactly; where
the contract is silent, the assumption made is listed at the end.

## Stack

- **Vite 8.4.1, TypeScript 7.0.2 (strict), vitest 5.1.2.** Exact versions,
  lockfile committed. `npm run typecheck` (`tsc --noEmit`), `npm test`, `npm run build`.
- **Dev server on 127.0.0.1:1420 (`strictPort`)**, build output in `app/ui/dist`,
  as Tauri expects. `vite preview` uses 1421.
- **@tauri-apps/api 2.13.0** (`invoke`, `Channel`) and
  **@tauri-apps/plugin-dialog 2.9.0** (open/save pickers). The Rust side must
  register the plugin and allow `dialog:allow-open` and `dialog:allow-save`.
- **Fonts are bundled** (offline desktop app, OFL-1.1): Barlow Semi Condensed
  (UI text) and IBM Plex Mono (every number, tabular). Only the latin subsets
  and the weights in use are imported.

## Vanilla TypeScript, no framework

The waveform is a WebGL2 canvas drawn on `requestAnimationFrame`. That loop
must never wait for a framework's diffing or scheduling. The rest of the UI
is about a dozen small panels that change at about 10 Hz (status) or when the
user acts. Small classes that own their DOM nodes and update text and
attributes in place (`setText` writes only when the text changed) cover that
with no runtime and no build plugins. Svelte 5 or Solid would also keep the
canvas out of any diffing, but they would add a compiler and a second way of
holding state, and they would gain little at this size. State lives in one
`App` object (`src/state/app.ts`) with a small change-event bus.

## Layout and look (PLAN section 9)

The waveform takes most of the window. Everything else stays quiet: low-contrast
chrome, and colour only for channels (CH1 yellow, CH2 cyan, Math magenta,
Ref grey) and for run state.

- Top: a 36 px status bar. It shows the run state as a pill (green when
  running, blue when paused, amber when waiting or armed, red when stopped),
  the transport buttons (Run/Stop, Single, Pause, Auto-set), rate, record
  length, trigger, the history position, non-blocking badges, a FILE chip,
  the source and firmware, and tool buttons. Nothing in it shrinks or is cut:
  when the bar is too narrow it drops content by priority (Rate/Record
  labels, then the badges collapse into one chip with a count and the worst
  severity colour that opens a popover, then the Trigger label and source
  name, then the Rate/Record values, then the brand name). The run state,
  transport buttons and trigger readout always stay.
- Centre: the canvas. The scale readouts are drawn on the canvas as chips
  along the bottom gutter (V/div per channel with DC/AC, ×10, inv,
  "zoom ×N" and "clip" tags; time/div; delay; trigger). Digital zoom is
  worded from `Status.hardwareGain` and the V/div, e.g. "CH1 digital zoom
  ×2.5: hardware range ±5.12 V", whatever text the backend sends. Ground markers sit
  in the left gutter, the trigger level marker in the right gutter and the
  trigger-position marker along the top. Off-screen markers turn into arrows.
- Right: a collapsible 300 px panel: Channels (one card per channel with a
  colour key), Timebase, Trigger, Measure, Display, Math, References.
- Bottom: the measurement strip. Up to 8 cells, each with a channel key and a
  large tabular value, plus optional μ/min/max/σ. One column per active
  slot. Values are never cut: the statistics stack, then the value font drops
  one step, then the cells wrap onto two rows.
- Defaults start on native hardware ranges (CH1 1 V/div at +2 V, CH2 1 V/div
  at −2 V), so the first screen has no digital zoom. In Tauri mode
  `get_settings` is authoritative.
- Dark theme by default; the light theme is print-friendly (white screen,
  darker channel colours, no glow). Theme and the panel/section open state
  are the only things kept in `localStorage`.
- Motion: 130 ms ease-out, only on panels, sections, sheets, toasts and
  switches. Off under `prefers-reduced-motion`. The waveform never animates.

Design tokens live in `src/render/theme.ts`. CSS custom properties are
generated from them, so the canvas and the DOM can't drift apart.

## Rendering

- **WebGL2 for the signal, a 2D canvas for text.** Graticule, traces,
  persistence, XY and spectrum are drawn in WebGL. Readouts, markers, cursors
  and peak labels go on a 2D canvas stacked above it. WebGL text would need a
  glyph atlas for no visible gain. Both canvases are part of the waveform view
  and are composed together for screenshots.
- **Traces from min/max columns.** One instanced draw per pass, 4 vertices
  per column, generated from `gl_VertexID`. Two attribute pairs point into
  the same buffer one column apart, so the shader sees column `i` and `i+1`
  with no CPU work. Passes: an envelope bar `[min, max]` at reduced alpha; a
  connecting line through column mid-points with a fixed half-thickness
  scaled by `devicePixelRatio`; and on dark screens an additive glow pass.
  NaN (or non-finite) columns are culled in the shader, which leaves gaps.
  Quads are at least 1 device pixel wide, so no column vanishes.
- **Zero-copy uploads.** The decoder exposes section payloads as offsets into
  one `Float32Array` view of the IPC `ArrayBuffer` (the format keeps every
  payload 4-byte aligned). The renderer calls
  `bufferSubData(target, 0, data, srcOffset, count)` into preallocated buffers.
  Buffers only grow, with slack so the "next column" attribute never reads
  out of range. The draw path allocates nothing.
- **Optimistic mapping.** Vertical scale and offset are uniforms taken from
  the local settings. Horizontal placement is
  `x = (t_start - left)/span + i * t_step/span`, computed in double on the CPU
  from the frame header and the local timebase. A V/div, position, time/div,
  delay or trigger-position change shows on the next animation frame,
  before the engine replies.
- **Render on demand.** A redraw is requested only by a new frame, a
  settings/status/view change or a resize. The overlay redraws only when what
  it shows changes. Per frame it redraws only when it shows frame-dependent
  values (tracking cursors, spectrum peaks).
- **Persistence.** An accumulation texture the size of the plot (RGBA16F
  when `EXT_color_buffer_float` is available, else RGBA8 with a small
  subtractive nibble so values do not stall). On each new frame it is
  multiplied by `exp(-dt/τ)` through blending (`ZERO, SRC_ALPHA`, with no
  texture read-back), the new traces are drawn on top, and the result is
  composited. `τ = display.persistence`; `-1` means no decay. Anything that
  moves traces (scale, offset, timebase, size, channels) clears it.
- **Dots** come from `Samples` sections, drawn as round points. In "dots"
  interpolation they replace the line; otherwise they mark where the real
  samples are.
- **FFT pane** sits below the YT plot (10 × 6 div): +20 to −100 dBV at
  20 dB/div, or a linear axis that grows at once and shrinks slowly. The
  CPU finds up to 6 spread-out peaks, sorts them into preallocated arrays and
  labels the top 3.
- **XY** uses a square 8 × 8 plot (CH1 = x, CH2 = y) drawn as a line strip
  plus points. Persistence works there too.
- **Debug overlay** (F12 / Ctrl+D) shows UI fps, mean and worst draw time
  (5 s), the largest gap between frames (5 s), engine fps, frames received
  per second, processing time, buffer fill, lost blocks and frame size. The
  statistics use ring buffers.

## Interaction

- Wheel over the plot changes time/div; Shift+wheel changes the selected
  channel's V/div (1-2-5). Trackpad pixel deltas accumulate before a step.
  Wheel over a readout chip steps that value.
- Drag in the plot: the axis locks after 4 px. Vertical drags the selected
  channel's position; horizontal drags the delay. In XY mode a drag moves
  CH1 (x) or CH2 (y).
- Drag the `T` marker on the right to set the level; a dashed level line and
  a value label show while dragging. Drag the top marker to set the trigger
  position. Drag a ground marker to move that channel (this also selects it).
- Double-click any numeric value (canvas readouts, markers, panel steppers)
  to type an exact number. `parseSI` accepts `2.5m`, `10k`, `1u`/`1µ`,
  units (`500 mV`, `2 ms/div`) and exponents.
- Every action is defined once in `ui/actions.ts`; the keyboard map, the
  `?` sheet and the Ctrl+K palette (fuzzy subsequence match that favours
  word starts) all read it. Every shortcut from IPC.md is bound. The UI adds
  Ctrl+B (panel) and F12 / Ctrl+D (overlay).
- Badges and toasts never block. The save panel, captures browser,
  calibration wizard, palette and shortcut sheet are floating panels the
  user opens. They have no backdrop and acquisition keeps running.

## Settings flow

`App.update(mutator)` changes the local copy, emits `settings` (so the
renderer redraws at once) and schedules `apply_settings` with the whole
object. Only one request is in flight. Later edits are coalesced and sent
when it returns. A reply is adopted only if nothing changed locally in the
meantime, so a stale normalised result never overwrites a newer edit.
`display.columns` (the plot width in device pixels) and `theme` are always
the frontend's values.

## Mock backend

Used when `window.__TAURI_INTERNALS__` is absent (`npm run dev` in a
browser). It is loaded through a dynamic import, so it is a separate chunk.

- Signals: CH1 is a 1 kHz sine at 1.6 Vpp with a 2 % third harmonic. CH2 is
  the calibration square wave (0–2 V, RC edges, at `calOutputHz`, 90° after
  CH1).
- Deterministic hashed Gaussian noise, and 8-bit quantisation and clipping
  at the hardware gain the engine would pick. A paused record therefore
  regenerates identically when you zoom or pan it.
- Software trigger with sub-sample bisection; auto/normal/single;
  roll at ≥ 100 ms/div.
- Rate and record length follow the timebase and the two-channel cap.
- History of 64 records; references; math; XY; an FFT over a deeper record;
  measurements with Welford statistics.
- Captures in memory, with a few seeded ones. Real CSV/NPY/WAV downloads.
  Screenshots download (or go to the clipboard for `copy`).
- Frames are encoded with a TypeScript `FrameWriter` that mirrors the Rust
  one byte for byte (tested), so mock frames take exactly the real decode path.

## Screenshots

These are not screen grabs. A fresh WebGL2 context renders the current frame
at 2× the CSS size. Persistence is off, because a still shows the current
frame. The overlay redraws in print mode, without drag affordances. A 2D
canvas then composes the result: waveform only, or a window-like layout with
a status band and a measurement band. Below that goes an info strip: V/div
per channel, time/div and delay, rate, trigger, every active measurement,
date/time, and the file name when replaying. Either theme can be chosen
(light is the print-friendly one). The PNG goes out as base64 through
`save_screenshot`.

## Assumptions where IPC.md is silent (proposed additions)

1. **Invert.** The UI assumes the engine applies `invert` (like the probe
   factor) to every section it sends: traces, samples, XY, measurements.
   *Now in IPC.md* (frame section notes).
2. **Reference scaling.** `set_reference` copies a channel, but nothing
   reports what a slot holds or at what scale it should be drawn. The UI
   remembers the source channel's V/div and offset at copy time (in memory
   only). *Proposed:* add to `Status`
   `references: ({ channel: 0|1|2; voltsPerDiv: number; offset: number } | null)[]`.
   Ref trace sections (channel 3+n) should also be re-rendered against the
   current timebase from the stored full-resolution copy, as the live
   channels are.
3. **Roll frames.** The UI assumes that with `ROLL` set, column 0 is the
   oldest data and the last column is "now". The UI then ignores
   `delay`/`position` for horizontal placement. *Now in IPC.md* (frame
   section notes).
4. **Probe change.** Toggling ×1/×10 in the UI multiplies V/div and offset by
   the same factor, so the picture stays put. The engine should not rescale
   them a second time.
5. **`save_screenshot` with `copy: true`** is assumed to return the literal
   string `"clipboard"`. *Now in IPC.md* (commands table).
6. **Spectrum span.** The UI draws bins from `f0` up to `f0 + df * bins` across
   the full pane width. It has no zoom or centre-frequency setting; if one is
   wanted, add `display.fft.{start,stop}` to `Settings`.

## v2 (M7–M11)

The main view stays as it was until a v2 feature is turned on: the new
panel sections (Decoders, Analysis, Calibration output) start collapsed,
and nothing new is drawn on the screen by default. No new npm dependencies.

**Layout.** With the zoom window on, the plot splits: the overview takes 30 %
(at least 40 px) with the zoom region framed and the rest dimmed, a title
strip, then the magnified view. Decoder lanes (22 px each) sit under the
detail view (the zoom view when zoomed, else the main view). The eye diagram
shares the lower band with the FFT (FFT 58 %) when both are on. Cursors,
markers, pan and the trigger flag all work on the detail view; the trigger
point arrow stays on the overview.

**Zoom interaction.** Drag the region to move it, its edges to resize it
symmetrically (factor 2–1000); wheel over the zoom view or a lane changes
the factor; drag in the zoom view moves the centre. `Z` toggles, `[`/`]`
step the factor (and turn the zoom on).

**Decoder lanes.** Boxes are hexagons (data), filled stronger for I²C
addresses, error red for codes 1, 2, 3, 16, 21, and grey for start / stop /
ACK. Text tries the longest form first ("0x41" → "41", "'A'" → "A",
errors keep a "!") and is hidden when nothing fits; text centres on the
visible part of a box. The lane takes the colour of its data channel.

**Histogram** draws on the right 16 % of the detail view, with μ and σ
computed from the bins. **Mask**: a translucent ref-grey band with edges, and
full-height error bars on columns where the source leaves it (computed in the
UI from the source trace and the channel-10 envelope); the readout plate
shows tested / failed / rate. **Eye**: an R16F texture of the density,
normalised to its peak, log-mapped onto the channel colour, brightening to
white (dark) or ink (light) where hot; it is stretched over the pane from the
payload's `w`, `h`, `t0`, `dt`, `v0`, `dv`, so any width works.

**Kept sections.** Histogram and eye density arrive at the measure rate; the
UI keeps the last one until a newer one comes or the feature is turned off.
Decoder annotations come with each frame and are kept 1.5 s.

**Sheets.** Decoded data (lane switch, filter over name / hex / dec / ASCII /
"error", errors only, click or Enter on a row to centre that item: the zoom
centre when zoomed, else the delay; only while paused or stopped). Bode plot
(2D canvas, log frequency, gain in CH1 yellow on the left axis, phase in CH2
cyan on the right, −3 dB marker relative to the first point, nearest-point
cursor readout, CSV to the clipboard). Probe compensation (see below). Data
logger (path or default, size limit, live bytes / samples / elapsed; a REC
pill in the status bar replaces the `logger` badge while recording). Setups
(save as, load, delete; each saved setup is also a palette entry).

**Probe compensation.** Overshoot alone cannot tell "under-compensated" from
"good", so the helper reads the square wave's plateaus: it compares each
plateau just after its edge (4–20 % in) with its settled end (last 30 %),
signed so a peaky start is positive. Over +2.5 % of the amplitude is
"over", under −2.5 % "under". It asks for a wave at least 2 divisions tall,
smooths over a few frames, and "Set up the scope" picks 1 kHz cal output,
×10 probe, 0.5 V/div, 200 µs/div, triggers on the channel and adds an
overshoot measurement.

**SVG export** (`Shift+S`, button next to the screenshot) is built as a
string in `render/svg.ts`: graticule, each trace as its min/max envelope path
plus a midline, references dashed, mask band, zoom view, decoder lanes, scale
readouts and an info strip. It covers the time-domain view only; the
spectrum, eye and XY panes stay in the PNG screenshot.

**Trigger readout** in the status bar and on the screen uses one summary
("CH1 pulse < 2.00 µs", "Math runt 500 mV–1.50 V", "Lane 2 = 0x41") and the
mode with the reject ("Auto · HF rej"). Runt and slope show H and L flags
instead of the T level flag.

**v2 shortcuts.** `Z` zoom, `[` `]` zoom factor, `D` / `Shift+D` lanes,
`L` decoded data, `Shift+T` trigger type, `H` histogram, `E` eye,
`Shift+M` mask, `Shift+N` reset mask counts, `Shift+E` ETS, `B` Bode,
`P` probe compensation, `G` calibration output section, `Shift+L` logger,
`Shift+R` logger start/stop, `Ctrl+Shift+S` save setup as, `Ctrl+Shift+O`
setups, `Shift+S` SVG export.

### v2 contract readings

1. **Mask reset.** There is no command to reset the tested / failed counts.
   The UI keeps a baseline and subtracts it (reset also when `Status.mask`
   goes null or the count drops). *Proposed:* `mask_reset`.
2. **Mask reference slots.** The engine keeps two, so the mask offers R1 and
   R2 only. The References section still shows four slots (v1 contract,
   `REF_SLOTS = 4`); if the engine has two in general, set `REF_SLOTS` to 2.
3. **v1 engines.** All v2 `Settings` and `Status` fields are read through a
   deep-merge with defaults, so a v1 engine (or old setup) still works.
   `CaptureInfo.thumbnail` is optional; a capture without one shows an
   empty thumbnail box.
4. **Decoder thresholds** apply to the raw signal; the panel says so when the
   channel is inverted. `null` = Auto, shown as "Auto" with a switch.
5. **SPI incomplete words**: the value is taken as the bits read so far.
6. **ETS.** The screen tags the time readout "ETS ×N" from the settings; the
   badge shows the engine's fill percentage while it is filling (parsed
   from the badge text). *Proposed:* a numeric `Status.etsFill`.
7. **Power measurement** ignores its channel; the panel disables the channel
   picker for it and labels it "1×2".
