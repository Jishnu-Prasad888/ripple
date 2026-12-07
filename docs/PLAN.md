# Ripple — Build Plan for an Agent

## 1. Mission

Build Ripple, **the best possible desktop oscilloscope app for one device: the Hantek 6022BE**, running on Linux, written in Rust with a Slint UI and a custom wgpu waveform renderer. It does not need to support any other scope. Every design choice should squeeze the most usefulness out of this specific hardware.

**Goals, in priority order**

1. **Never drop samples.** The USB stream must stay gap-free at every supported sample rate.
2. **Feel instant.** Smooth 60+ FPS display and under 50 ms from signal to screen.
3. **Be honest.** Calibrated readings, clipping warnings, and a clear indicator when a V/div setting is a digital zoom rather than real hardware gain.
4. **Look polished.** A dark, instrument-grade UI that is pleasant to use for hours.
5. **Do more than the hardware suggests.** Software triggers, deep memory, high-resolution mode and analysis features that stock software lacks.

**Definition of done for the whole project:** every Milestone in section 7 meets its acceptance criteria, the performance targets in section 8 are met on real hardware, and the test suite in section 10 passes in CI.

## 2. Hardware facts the software must respect

The 6022BE is a USB front end with no trigger logic and no onboard memory; the app does all of the processing. Advertised specs are optimistic, so design around the *practical* column.

| Property | Advertised | Practical value to design for |
| --- | --- | --- |
| Channels | 2 | 2, but the fastest rates are CH1-only |
| Analog bandwidth | 20 MHz | Usable display of signals up to about 10 MHz |
| Sample rate | 48 MS/s | 100 S/s to 30 MS/s; 24 and 30 MS/s only in CH1-only mode; 48 MS/s is unreliable over USB |
| ADC | 8-bit | 8-bit raw; more effective bits possible through oversampling and averaging |
| Input | 1 MΩ ∥ 25 pF, DC coupled | AC coupling only with a small hardware mod (firmware supports it) |
| Hardware gain steps | "20 mV–5 V, 8 steps" | Only 4 real gains: x1 (±5 V), x2 (±2.5 V), x5 (±1 V), x10 (±0.5 V). Every other V/div is digital zoom |
| Trigger | Auto/Normal/Single | None in hardware. All triggering is done in software |
| Memory | "1 M per channel" | None onboard. Data streams continuously, so memory depth = PC RAM |
| Calibration output | Square wave | 32 Hz to 100 kHz, set by firmware; can double as a basic test signal |
| EEPROM | — | Holds startup USB IDs and offset calibration. Can store your own calibration |
| Controller | — | Cypress FX2LP (CY7C68013A). Firmware is uploaded to RAM on every plug-in, so the device cannot be bricked |
| DC accuracy | ±3% | Factory zero offset is poor; a calibration wizard is required |

Sources: [OpenHantek6022 README](https://github.com/OpenHantek/OpenHantek6022), [Hantek6022API](https://github.com/Ho-Ro/Hantek6022API), [sigrok wiki](https://sigrok.org/wiki/Hantek_6022BE), [protocol notes](https://github.com/litospain/Hantek6022API/blob/master/docs/README.md).

## 3. Tech stack

Rust (stable, edition 2021 or later) for everything; Slint for the UI; a custom wgpu renderer for the waveform. Pin every dependency to an exact version in `Cargo.lock` and commit it.

| Concern | Crate / tool | Notes |
| --- | --- | --- |
| USB | `rusb` | libusb-1.0 bindings. Use async-style bulk transfers with several in flight |
| Firmware image | `ihex` | Parse the Intel HEX firmware; embed it with `include_bytes!` |
| UI | `slint` with the `unstable-wgpu-*` feature | Declarative `.slint` files, custom dark theme |
| GPU rendering | `wgpu` (the version Slint re-exports, e.g. `slint::wgpu_NN`) | Must share Slint's `wgpu::Device` and `Queue` |
| GPU data | `bytemuck` | Zero-copy upload of sample buffers |
| Sample pipeline | `rtrb` | Lock-free single-producer/single-consumer ring buffer |
| Thread messaging | `crossbeam-channel` | Commands and small events between threads |
| FFT | `rustfft` (+ `realfft`) | Plan once, reuse buffers |
| Settings | `serde` + `toml`, `directories` | Settings and presets in `~/.config/ripple/` |
| Capture files | `zstd` + `serde_json` | Compressed `.ripple` files: raw samples plus JSON metadata |
| Export | `csv`, `hound` (WAV), `npyz` (NumPy `.npy`), `png` | Data export for analysis in other tools; screenshots |
| Clipboard | `arboard` | Copy screenshots straight to the clipboard |
| Sound card (Bode plots) | `cpal` | Later milestone only |
| Errors and logs | `thiserror`, `anyhow`, `tracing` | No `unwrap()` in the acquisition path |
| Testing | `proptest`, `criterion`, `insta` | Property tests, benchmarks, snapshot tests |

**Version rule:** the Slint–wgpu bridge is still marked unstable. The `wgpu` version must match the one Slint exposes. Upgrade Slint and wgpu together, deliberately, never as part of another change.

**Firmware:** use the prebuilt open-source custom firmware for the 6022BE from [Hantek6022API](https://github.com/Ho-Ro/Hantek6022API) (the version OpenHantek6022 ships). Do not write new firmware unless a later milestone proves it necessary. Keep its licence file alongside it.

## 4. Architecture

Three threads connected by lock-free buffers, so a slow frame in the UI can never stall USB acquisition and lose samples.

See the thread diagram in [ARCHITECTURE.md](ARCHITECTURE.md).

Samples only ever flow downward; settings flow back through a separate command channel (dashed lines).

- **Acquisition thread** (high priority): owns the USB handle, keeps bulk transfers queued, and pushes raw blocks into the ring buffer. It does no processing.
- **Processing thread:** applies calibration, runs the software trigger, assembles display frames, computes measurements and FFT, and decimates to screen width. It also feeds the history buffer and the disk recorder.
- **UI thread:** Slint's event loop. Before each render it takes the newest frame, uploads it to the GPU, draws the traces into a texture and lets Slint compose the rest of the UI around it.
- **Overflow policy:** if the ring buffer ever fills, the dropped amount is counted and shown in the status bar. A silent gap is a bug.
- **Frame data** sent to the UI is already decimated (roughly 2 points per pixel column per channel), so GPU uploads stay small whatever the record length.

## 5. Repository layout

One Cargo workspace. Hardware, signal processing, rendering and UI live in separate crates, so each can be tested without the others and without a scope plugged in.

```
ripple/
├─ Cargo.toml              # workspace
├─ crates/
│  ├─ hantek-usb/          # discovery, firmware upload, control requests, streaming
│  ├─ ripple-core/         # shared types, Device trait, trigger engine, history buffer
│  ├─ ripple-dsp/          # measurements, FFT, filters, math, hi-res, interpolation, decoders
│  ├─ ripple-render/       # wgpu pipelines: traces, persistence, decimation, offscreen snapshots
│  ├─ ripple-file/         # .ripple capture format: save, load, export (CSV, WAV, NumPy)
│  └─ ripple-sim/          # simulated 6022BE + capture-file replay, both via the Device trait
├─ app/                    # Slint UI, wiring, settings, screenshots
│  └─ ui/                  # .slint files and theme
├─ tools/ripple-cli/       # headless capture, calibrate, benchmark, convert commands
├─ firmware/               # 6022BE custom firmware (.hex) + its LICENSE
├─ udev/60-hantek6022.rules
└─ docs/                   # ARCHITECTURE.md, PROTOCOL.md, DECISIONS.md, FILE_FORMAT.md
```

**Dependency direction:** `app` → `ripple-render`, `ripple-dsp`, `ripple-file`, `ripple-core`; `hantek-usb`, `ripple-file` and `ripple-sim` → `ripple-core`. `ripple-core`, `ripple-dsp` and `ripple-file` must never depend on USB, Slint or wgpu.

**The `Device` trait** in `ripple-core` is the seam between hardware and everything else. `hantek-usb` and `ripple-sim` implement it; `ripple-sim` can also replay a saved `.ripple` file, so a saved capture behaves exactly like a live scope. It covers: open, set sample rate, set gain per channel, set channel count, set coupling, set calibration output, start and stop streaming, read and write calibration.

## 6. USB protocol and firmware

The device is controlled with vendor control requests and streams samples over one bulk endpoint. The table below comes from published reverse-engineering notes. **The custom firmware may differ in detail (IDs, extra commands), so the agent's first job in Milestone 1 is to confirm every value against the firmware source in Hantek6022API and OpenHantek6022, then record the verified protocol in `docs/PROTOCOL.md`.**

| Request | Purpose | Parameter |
| --- | --- | --- |
| `0xA0` | Firmware read/write (FX2 RAM load) | Cypress firmware-load protocol |
| `0xA2` | EEPROM read/write | Calibration lives from offset `0x08` |
| `0xE0` / `0xE1` | Gain for CH1 / CH2 | 1, 2, 5 or 10 |
| `0xE2` | Sample rate | Rate ID (verify the table in firmware source) |
| `0xE3` | Start capture; clears the FIFO | — |
| `0xE4` | Number of active channels | 1 or 2 |
| `0xE5` | AC/DC coupling per channel (needs HW mod) | Bit-coded per channel |
| `0xE6` | Calibration output frequency | Frequency ID |
| Bulk IN `0x86` | Sample stream | Interleaved bytes when both channels are on |

**Connection sequence**

1. Find the device by its unconfigured USB ID. Copy the exact vendor and product IDs from the project's udev rules; do not guess them.
2. If the firmware is not yet loaded, upload the embedded `.hex` through the FX2 CPU-reset / RAM-write / CPU-run sequence. The device then re-enumerates with new IDs.
3. Wait for re-enumeration (poll with a timeout of about 5 s), open it, claim the interface.
4. Read the firmware version and the EEPROM calibration. Refuse to run with an unknown firmware version and show a clear error.
5. Apply settings, then send start capture and begin streaming.

**Streaming rules**

- Keep 4–8 bulk transfers in flight at all times, each 64–256 KiB, sized to the sample rate so that one transfer covers about 5–20 ms.
  - Hot-unplug must not crash the app: report "disconnected", stop cleanly, and reconnect automatically when the scope comes back.
- Ship `udev/60-hantek6022.rules` and document installing it, so the app never needs root.

## 7. Milestones

Build in this order. **Do not start a milestone until the previous one meets its acceptance criteria.** Milestones 0–6 are the MVP; 7–11 build the full feature set on top.

### M0 — Skeleton and CI

- [ ] Create the workspace and crates from section 5, each compiling with a placeholder
- [ ] CI: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, release build
- [ ] `docs/ARCHITECTURE.md` and `docs/DECISIONS.md` started

**Done when:** CI is green on an empty project.

### M1 — Device bring-up (no UI)

- [ ] Verify the protocol against firmware source; write `docs/PROTOCOL.md`
- [ ] `hantek-usb`: discovery, firmware upload, re-enumeration, open, read EEPROM
- [ ] Control requests for gain, sample rate, channel count, coupling, calibration output
- [ ] Streaming with multiple bulk transfers in flight
- [ ] `ripple-cli capture --rate 10M --ch 2 --secs 10 out.bin` and `ripple-cli bench`
- [ ] udev rule + install instructions

**Done when:** `ripple-cli bench` streams 60 s at every supported rate with zero lost or gapped samples (verified with a sequence check or a known signal), and replugging the scope mid-run recovers without a crash.

### M2 — Core pipeline and simulator

- [ ] Core types: `SampleBlock`, `ChannelConfig`, `Calibration`, `Frame`
- [ ] The `Device` trait; `ripple-sim` produces sine, square, noise, glitches, at any supported rate, in real time
- [ ] Thread layout from section 4: acquisition → ring buffer → processing → UI hand-off
- [ ] Raw-byte to volts conversion using calibration

**Done when:** the pipeline runs 10 min against the simulator at 30 MS/s with no overruns and steady memory use.

### M3 — First light (live display)

- [ ] Slint main window, dark theme, layout from section 9
- [ ] wgpu trace renderer embedded via Slint's wgpu texture import
- [ ] Min/max decimation so any record length draws as at most \~2 points per pixel column
- [ ] Controls: V/div, time/div, vertical position, horizontal position, channel on/off, Run/Stop/Single
- [ ] Pause with `Space`: freezes the screen and keeps the full-resolution record, so zoom and pan still work (section 12)
- [ ] Graticule with live scale readouts; demo mode flag `--demo`

**Done when:** live signal from the real scope draws at 60+ FPS with no visible tearing or stutter, and every control responds within one frame.

### M4 — Triggering and acquisition modes

- [ ] Software edge trigger: source CH1/CH2, rising/falling, level, hysteresis
- [ ] Auto / Normal / Single modes; pre-trigger position adjustable 0–100%
- [ ] Sub-sample trigger interpolation so repeated sweeps line up without jitter
- [ ] Roll mode for slow time bases (≥ 100 ms/div)

**Done when:** a 1 kHz square wave and a 1 MHz sine both display rock-steady; Single captures one event reliably.

### M5 — Calibration and honesty

- [ ] Calibration wizard: zero offset (inputs grounded), then gain using the scope's own calibration output, per gain step and per channel
- [ ] Store results in EEPROM and in a config file, keyed by device serial
- [ ] Clipping detection (raw 0 or 255) with a clear on-screen warning
- [ ] "Digital zoom" indicator when V/div is not a real hardware gain; auto-pick the best hardware gain for each V/div
- [ ] Probe x1/x10 per channel

**Done when:** after calibration, a known DC voltage reads within ±2% at every gain step.

### M6 — Measurements, cursors, auto-set (MVP complete)

- [ ] Measurements: Vpp, Vmax, Vmin, mean, RMS, frequency, period, duty cycle, rise time, fall time
- [ ] Time and voltage cursors, plus tracking cursors
- [ ] Auto-set: finds gain, time base and trigger level for the current signal
- [ ] Screenshots: PNG to `~/Pictures/Ripple/` and to the clipboard, with the info strip (section 12)
- [ ] Save and open `.ripple` captures; replay through `ripple-sim` so all analysis works on saved files; CSV and NumPy export (section 12)
- [ ] Keyboard shortcuts; settings persist across restarts

**Done when:** measurements match a reference (signal generator or simulator ground truth) within stated tolerances; auto-set locks onto signals from 50 Hz to 5 MHz.

### M7 — Display upgrades

- [ ] Digital phosphor / persistence (GPU accumulation texture with decay)
- [ ] Sinc interpolation for fast time bases; linear and dots as options
- [ ] Zoom window (overview + magnified region), XY mode, reference waveforms

### M8 — Analysis

- [ ] FFT view: window choice, dB/linear, peak markers, averaging
- [ ] Math channels: add, subtract, multiply, divide, integrate, differentiate, filters
- [ ] Measurement statistics; two-channel phase, delay and power
- [ ] Waveform averaging; high-resolution mode (oversample and decimate); software AC coupling

### M9 — Capture and storage

- [ ] Deep memory bounded by a user-set RAM budget
- [ ] History buffer: while paused, step back through the last N triggered captures
- [ ] Data logger: long recordings to disk in the chunked `.ripple` format
- [ ] Captures browser with thumbnails, notes and tags
- [ ] WAV and SVG export; save and load setups

### M10 — Advanced triggers and decoders

- [ ] Pulse width, runt, timeout, slope triggers; trigger on a math channel; HF/LF reject
- [ ] UART and I²C decoders with an annotation lane; SPI with the limits of two channels documented
- [ ] Trigger on decoded data

### M11 — Extras

- [ ] Bode plot using the laptop sound card (`cpal`) as the signal source
- [ ] Calibration output as a square-wave generator; probe compensation helper
- [ ] Equivalent-time sampling for repetitive signals
- [ ] Eye diagram, histogram, mask testing, THD/SNR/SINAD
- [ ] Command palette

### M12 — Workflow

- [ ] View switches in the toolbar (FFT, XY, Zoom, Math, Cursors); Math and References get their own panel page
- [ ] Measurement gating: whole screen, between the time cursors, or inside the zoom window
- [ ] Undo/redo for settings; a "Changed settings" list with per-item reset

### M13 — Analysis

- [ ] Custom math formulas over CH1/CH2 (e.g. `(CH1-CH2)*10`)
- [ ] Step-response readout (overshoot, settling time, ringing)
- [ ] Jitter: period jitter and a timing histogram
- [ ] Trend plot of any measurement over time
- [ ] Spectrogram / waterfall under the FFT

### M14 — Search and navigate

- [ ] Search for edges, runts, glitches and decoded bytes; an event table that jumps the view to each hit

### M15 — More decoders

- [ ] Native 1-Wire, WS2812, NEC IR, PWM/servo and CAN decoders
- [ ] sigrok protocol decoders through libsigrokdecode, loaded at run time when installed

### M16 — Reports and interchange

- [x] One-click report (HTML, printable to PDF) with screenshot, settings, measurements and notes
- [x] Export to sigrok `.sr` and VCD

### M17 — Remote control and automation

- [x] SCPI-style commands over a local TCP socket, with a small Python module
- [x] Actions on events: save, beep or run a command on trigger or mask failure

### M18 — Component tester

- [x] I–V curve tracer driven by the calibration output, a sound-card sine or a generator, shown in XY (D19)

M7–M11 each need written acceptance criteria in `docs/DECISIONS.md` before work starts, in the same style as M0–M6.

## 8. Performance targets

These are hard requirements, measured on the user's laptop with the real scope. `ripple-cli bench` and an in-app debug overlay (FPS, frame time, buffer fill, dropped blocks) must report them.

| Metric | Target |
| --- | --- |
| Lost or gapped samples | 0 at every supported rate, over 60 min |
| Display frame rate | ≥ 60 FPS, steady (no frame > 33 ms during normal use) |
| Signal-to-screen latency | < 50 ms at fast time bases |
| Control response | Visible within 1 frame |
| CPU use, 2 channels at max 2-channel rate | < 25% of one core for acquisition + processing |
| Memory | Steady state; no growth over 60 min beyond the configured history budget |
| Start-up to live trace | < 2 s with the scope already plugged in |

**Hot-path rules**

- No heap allocation, locks or logging per sample block in the acquisition and processing threads. Allocate buffers up front and reuse them.
- Process raw `u8` samples as long as possible; convert to volts only where needed, with lookup tables.
- Decimate to the screen's pixel width before uploading to the GPU; never send more points than the display can show.
- Use SIMD-friendly loops (plain slices, `chunks_exact`) for trigger search and min/max decimation, and benchmark them with `criterion`.

## 9. UI and UX guidelines

The waveform is the hero: it gets most of the window, and everything else stays quiet until needed. The target feel is a modern high-end bench scope, not a generic desktop app.

**Layout**

- Centre: the waveform view with graticule, trigger marker, channel ground markers and scale readouts drawn on the canvas.
- Right: a collapsible control panel with sections for Channels, Timebase, Trigger, Measure, Display.
- Bottom: a measurement strip showing up to 8 live values, each with optional statistics.
- Top: a slim status bar with Run/Stop state, sample rate, record length, trigger state, connection and firmware status.

**Visual style**

- Dark theme by default, with a light theme option. One accent colour per channel (CH1 yellow, CH2 cyan, Math magenta, Ref grey) used consistently everywhere.
- One typeface for UI text and a tabular monospaced font for numbers, so values don't jitter as they change.
- Engineering units with SI prefixes everywhere (`12.5 mV`, `3.300 kHz`), with sensible significant figures.
- Subtle animations (100–150 ms) for panels and menus only. Never animate the waveform itself.

**Interaction**

- Mouse wheel over the waveform changes time/div; with Shift, V/div of the selected channel. Drag to move position. Drag the trigger marker to set level.
- Every action has a keyboard shortcut; `?` shows them all.
- Double-click any value to type an exact number.
- Errors and warnings (clipping, disconnect, digital zoom) appear as small, non-blocking badges, never modal dialogs during acquisition.

**Review step:** at the end of M3 and M6, take screenshots of the app in common states and compare them against these rules before moving on.

## 10. Testing and verification

Most of the app is tested without hardware, using the simulator and recorded captures; a short hardware checklist covers the rest.

| Layer | How it's tested |
| --- | --- |
| DSP and measurements | Unit and property tests against synthetic signals with known answers (e.g. a 1 kHz sine at 1 Vpp must measure 1.000 kHz and 1.00 Vpp within tolerance) |
| Trigger engine | Property tests: random signals, check every reported trigger point actually crosses the level in the right direction |
| Pipeline | 10 min soak test against `ripple-sim` at max rate in CI (shorter run in CI, full run nightly or on demand) |
| USB layer | Recorded real captures replayed through a fake transport; protocol commands checked byte-for-byte against `PROTOCOL.md` |
| Rendering | Offscreen wgpu render of fixed inputs, compared to golden images with a small tolerance |
| UI | Snapshot tests of Slint components where practical; manual screenshot review (section 9) |
| Performance | `criterion` benchmarks for decimation, trigger search, FFT; CI fails on > 10% regression |

**Hardware checklist (run at the end of every milestone from M1 on)**

- [ ] Plug in cold: firmware loads, trace appears in < 2 s
- [ ] Calibration output at 1 kHz on both probes: clean, stable square wave, correct frequency and amplitude
- [ ] Every sample rate streams with zero dropped blocks for 60 s
- [ ] Unplug and replug while running: no crash, automatic recovery
- [ ] Overdrive an input: clipping warning appears

**Golden captures:** save raw `.bin` recordings of real signals (calibration output, a sine, a UART line) in `tests/data/`. They let every later milestone be tested against real 6022BE data without the scope attached.

## 11. Rules for the agent

1. **Work one milestone at a time**, in order. At the end of each, report what was done, show the acceptance results, and stop for the owner's review before starting the next.
2. **Verify, don't guess.** Any hardware fact (USB IDs, request codes, rate tables, EEPROM layout) must come from the firmware source or a real capture, and be written into `docs/PROTOCOL.md` with where it came from.
3. **Ask the owner when you need the hardware.** You may not have the scope attached. Write the test or CLI command needed, and ask the owner to run it and paste the output.
4. **Record decisions.** Any non-obvious choice (buffer sizes, algorithm, crate swap) goes into `docs/DECISIONS.md` with one paragraph of reasoning.
5. **Keep `main` green.** Small commits, each building and passing tests. No `unwrap()` or `expect()` outside tests and start-up code.
6. **Respect the crate boundaries** in section 5. If a feature seems to need breaking one, stop and propose the change first.
7. **Don't add dependencies casually.** Each new crate needs a line in `DECISIONS.md`. Prefer small, well-maintained crates.
8. **Measure performance claims** with `criterion` or the debug overlay; never assert something is fast without a number.
9. **Don't change scope.** No features from later milestones early, no support for other oscilloscopes, no rewrite of the firmware unless the owner approves.
10. **Licences:** the custom firmware and OpenHantek6022 are GPL. Reading their code for protocol details is fine; copying their code into this project makes the project GPL. Keep firmware licence files intact.

## 12. Pause, screenshots and saved captures

Freezing the screen, taking pictures of it, and saving waveforms to analyse later are everyday features, so they are part of the MVP (M3 and M6), not extras.

### Pause (freeze the screen)

- `Space` or the Pause button freezes the display instantly on the current frame. A clear PAUSED badge shows in the status bar.
- The **full-resolution record** behind the frozen frame is kept, not just the decimated screen copy. Zoom, pan, cursors, measurements and FFT all keep working on paused data, and zooming in shows the real samples.
- Pause stops acquisition after the current record, so new data can't overwrite it. `Space` again resumes live.
- Single mode ends in the same paused state after it triggers.
- Once the history buffer exists (M9), pausing also lets you step back through the last N captures with the arrow keys.

### Screenshots

- `S` or the camera button saves a PNG; `Ctrl+Shift+C` copies it to the clipboard instead.
- Rendered offscreen at a chosen resolution (default 2× the window), so images are crisp rather than a screen grab.
- Options: waveform only or whole window; dark or light (print-friendly) theme; an info strip with V/div, time/div, sample rate, trigger, active measurements, date and time.
- Saved to `~/Pictures/Ripple/` with a timestamped name such as `ripple_2026-12-04_22-41-07.png`. Works live (current frame) or paused. SVG export comes in M9.

### Saved captures for later analysis

- `Ctrl+S` saves the current record (paused, or the latest live one) as a `.ripple` file; `Ctrl+O` opens one. An optional note and tags can be typed when saving.
- **File format** (specified in `docs/FILE_FORMAT.md`): magic bytes and a version number; JSON metadata with every channel setting, sample rate, the calibration values used, probe factors, trigger position, timestamp, device serial and firmware version, and the note; then the raw `u8` samples per channel, `zstd`-compressed. Storing raw bytes plus calibration means results can always be recomputed later.
- Files are versioned; every newer app version must still open older files.
- Opening a file replays it through `ripple-sim`, so every feature (measurements, cursors, FFT, math channels, decoders, screenshots) works on it exactly as on live data. The UI shows clearly that it is a file, not live.
- Export a capture as CSV (time and volts per channel), WAV, or NumPy `.npy` for analysis in Python or Jupyter.
- Long recordings from the data logger (M9) use the same format, written in chunks, so a multi-hour recording opens the same way.
- A captures browser (M9) lists saved files with a thumbnail, date, note and settings; click one to open it.

**Done when:** a capture saved, closed and reopened gives identical measurements; a 1 M-sample record saves in under 0.5 s; a golden `.ripple` file from the first format version still opens in every later build.
