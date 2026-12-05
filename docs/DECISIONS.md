# Decisions

One entry per non-obvious choice: what was decided and why. Newest at the
bottom. New dependencies also get an entry here (PLAN.md §11 rule 7).

## D1: Rust edition 2024, stable toolchain, MSRV 1.85 (M0)

Edition 2024 is the current edition and stable since Rust 1.85, so that is the
declared `rust-version`. `rust-toolchain.toml` tracks `stable` rather than a
pinned version: CI and the developer machine both use the latest stable, and
the lockfile pins the dependencies. If a toolchain upgrade ever breaks the
build, pin the channel to a specific version here.

## D2: Inter-crate edges added on first use (M0)

The target dependency graph is in ARCHITECTURE.md. Current Cargo warns about
unused dependencies, and CI treats warnings as errors, so placeholder crates
don't declare edges they don't yet use. The boundary rule (pure crates never
reach USB, Slint or wgpu) is checked by `scripts/check-deps.sh` against the
resolved tree, so it holds as edges appear.

## D3: Lints (M0)

`clippy::unwrap_used` and `clippy::expect_used` are on for the whole workspace
and become errors under `clippy -D warnings`. Tests and start-up code that
legitimately need them opt out locally with `#[allow(...)]` and a comment,
which keeps the "no `unwrap()` in the acquisition path" rule mechanical rather
than a matter of review.

## D4: CI on GitHub Actions, ubuntu-24.04 (M0)

Steps: `fmt --check`, `clippy --all-targets -D warnings`, `test`, the crate
boundary check, release build, all with `--locked` so the committed
`Cargo.lock` is what gets tested. `Swatinem/rust-cache` keeps runs fast. M1
will add `libusb-1.0-0-dev` to the runner (or use rusb's `vendored` feature,
decided then).

## D5: Licence GPL-3.0-or-later (owner decision)

The owner chose GPL-3.0. It is also compatible with the firmware: its source
headers are LGPL-2.1+ / GPL-2.0+ and its repository is GPL-3.0, so embedding
the `.hex` in a GPL-3.0 binary raises no conflict. The full text is in `LICENSE`.

## D6: Tauri + WebGL UI instead of Slint + wgpu (owner decision)

The Slint–wgpu bridge is marked unstable and had open freeze and blending bugs
(Slint #15336, #13203). The owner chose a Rust core with a Tauri 2 UI: the
interface is HTML/CSS/TypeScript (highest polish ceiling, mature animation and
typography) and traces are drawn with WebGL2 in a canvas. Consequences:
`ripple-render` is removed; min/max decimation moves to `ripple-dsp`; the
engine sends already-decimated frames (a few KB) over a Tauri IPC channel in
the binary format in `docs/IPC.md`. Main risk: WebKitGTK's WebGL performance
on Linux; the frame-time overlay must prove 60 FPS on the owner's laptop.

## D7: `nusb` instead of `rusb` (owner decision)

`rusb` 0.9.4 only offers blocking transfers, so keeping several bulk transfers
queued would need unsafe libusb callbacks. `nusb` 0.2.9 is pure Rust (usbfs on
Linux, no C dependency), queues transfers on an `Endpoint` with in-order
completion, works from a plain thread via `.wait()`, and reports hot-plug
events and in-flight `Disconnected` errors. It is pre-1.0, so it is pinned
and used only inside `hantek-usb`. This supersedes the libusb note in D4.

## D8: Crate boundary changes (owner approved)

- `ripple-sim` → `ripple-file`, so it can replay `.ripple` captures.
- New crate `ripple-engine` (core, dsp, file, sim; no UI): owns the
  acquisition and processing threads, trigger modes, pause/history and frame
  output. Both the Tauri app and `ripple-cli` use it, so the whole pipeline is
  testable headless.
- `app` → `hantek-usb` and `ripple-sim` only to construct a `Box<dyn Device>`.
- `ripple-core`, `ripple-dsp` and `ripple-file` stay free of USB, UI and GPU
  crates; `scripts/check-deps.sh` now also forbids tauri, wry and nusb.

## D9: Per-area decision logs

Areas developed on parallel branches record their decisions in
`docs/decisions/<area>.md` to avoid merge conflicts; this file is the index.

Area logs: [usb](decisions/usb.md) · [dsp](decisions/dsp.md) ·
[file-sim](decisions/file-sim.md) · [ui](decisions/ui.md) · engine and app
below.

## D10: Engine design (engine)

Triggers are found by scanning the source channel incrementally as data
arrives (hysteresis state spans blocks); at each display refresh the
*newest* trigger whose whole window is in memory is shown, which keeps
latency to one window plus one frame. Auto mode free-runs after
max(2 × window, 100 ms) without a trigger. Pause and Stop stop the device
rather than discard data, so the loss counters stay meaningful. The history
buffer recycles record buffers once it reaches its RAM budget, so memory is
flat after warm-up (verified by the soak test). Measurements run at 10 Hz,
not every frame. Auto-set and calibration run as capture tasks that take
over the stream and then restore the previous configuration and run state.

## D11: Digital zoom threshold (core)

A V/div counts as native when ±4 divisions use at least 70 % of the chosen
gain's ADC range (under half a bit lost). The common 100 mV, 200 mV, 500 mV
and 1 V/div then map exactly onto the four real gains at 78 % of range. The
gain is chosen from the whole visible span, including the position offset,
because the 6022BE has no hardware offset: moving a trace off-centre can
force a less sensitive gain, and the badge says so.

## D12: App shell (app)

If no scope is found at start-up the app runs the simulator and watches for
the scope every 2 s, switching automatically when it appears, so "plug in
later" just works. Opening a capture displays the saved record exactly
(identical measurements) and installs a looping `FileReplay`, so Run
replays it through the pipeline like a live scope. Settings persist to
`~/.config/ripple/settings.toml` at most once a second; calibration to
`~/.config/ripple/calibration/<serial>.toml`, optionally also to EEPROM.
Frames reach the webview as raw `ArrayBuffer`s on a Tauri channel (one
copy per frame, at most 60 per second, never per sample block).

New dependencies (app only): `tauri` 2.13.0, `tauri-build` 2.8.0,
`tauri-plugin-dialog` 2.9.0 (file pickers); `toml` and `directories`
(settings and standard folders, as planned); `chrono` (local timestamps for
file names); `base64` and `png` (decode screenshots from the webview for the
clipboard); `arboard` (clipboard, as planned). Engine: `crossbeam-channel`,
`serde`, `serde_json`, `thiserror`, `tracing` (all planned).

## D13: Acceptance criteria for M7–M11 (owner asked for the complete app)

The plan requires written criteria before M7–M11 start. The contract for
all of them is the "v2" part of [IPC.md](IPC.md). Everything below is
checked against `ripple-sim` signals with known answers (unit, property or
pipeline tests) unless marked *hardware*.

**M7 (display):** the zoom window shows the selected region at up to
1000× with real samples, updated every frame, while the main view keeps
showing the whole record; the zoom region's bounds are drawn on the main
view. (Persistence, interpolation, XY and references were done earlier.)

**M8 (analysis):** two-channel power `mean(v1·v2)` within 1 % on a known
product; overshoot/preshoot within 1 percentage point on a simulated
square wave with a known overshoot. (FFT, math, statistics, phase, delay,
averaging, hi-res and AC coupling were done earlier.)

**M9 (storage):** the data logger records continuously to a chunked
`.ripple` file for 10 min at 1 MS/s × 2 with zero lost samples and memory
flat, and the file opens in the app like any capture; a logger file cut
off by a crash still opens up to the last whole chunk. The captures
browser shows a thumbnail per capture, read from metadata without loading
the samples. SVG export opens in a browser and matches the screen. Setups
save, list, load and delete, and a loaded setup reproduces the view.

**M10 (triggers and decoders):** each trigger type fires on exactly the
qualifying events of a synthetic signal and never on the others (property
tests with random pulse trains): pulse width (<, >, within, outside),
runt, timeout, slope; trigger on math works; HF reject stops triggering on
a 1 MHz burst riding on a 1 kHz signal, LF reject the reverse. UART
(5–9 bits, none/even/odd parity, 1/1.5/2 stop, idle-low option), I²C
(start, stop, address with R/W, data, ACK/NACK) and SPI (CPOL/CPHA,
4–16 bits, MSB/LSB first) decode random simulated traffic with zero
errors at ≥ 10 samples per bit; framing and parity errors are reported.
SPI uses only two channels (clock + one data line) and has no chip select,
so words are framed by a configurable idle gap; this limit is documented
in the UI. Trigger on decoded data fires on the matching byte or on an
error.

**M11 (extras):** THD within 0.1 percentage point and SNR/SINAD within
0.5 dB on synthetic tones with known harmonics and noise; ENOB derived
from SINAD. Histogram counts sum to the samples shown. The eye diagram of
a random NRZ stream at 10 samples per bit shows an open eye centred on
the unit interval, with the bit rate found automatically within 1 %.
Mask testing flags every column outside a reference ± tolerance envelope
and counts failed acquisitions. ETS reconstructs a repetitive 1 MHz sine
at 10× the real sample rate with < 2 % RMS error. Bode plot sweeps through
the sound card (`cpal`) from 20 Hz to 20 kHz and measures a simulated RC
low-pass within 0.5 dB and 5° (simulated device; real sound card is
*hardware*). The calibration output works as a 32 Hz–100 kHz square-wave
generator, and the probe-compensation helper reports overshoot live with
a clear "under / good / over" verdict.

## D14: cpal for the Bode plot (app)

The Bode plot (M11) needs a signal generator, and the 6022BE has none
besides the fixed square-wave calibration output, so the sound card plays
the test tones. `cpal` 0.18.2 (app only) is the standard pure-Rust audio
output crate, maintained by RustAudio, with ALSA/PulseAudio/PipeWire
support on Linux. The engine only sees a `ToneOutput` trait, so the
engine stays testable with a simulated generator and has no audio
dependency. On Linux it links `libasound`: building needs `libasound2-dev`
(CI must install it next to the webkit packages); at run time only the
ALSA library that every desktop already has.
