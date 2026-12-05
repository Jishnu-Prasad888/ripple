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

## D15: Acceptance criteria for M12–M18 (owner asked for the feature list)

The owner approved the post-redesign feature list except 6022BL logic
channels, other FX2 scopes and an "explain this signal" card.

**M12 (workflow):** The toolbar shows FFT, XY, Zoom, Math and Cursors as
pressed/unpressed switches that follow the settings. Math and References
have their own panel page. `Settings.measureGate` selects the samples
measurements use: the screen, the span between the time cursors (either
order; the gate follows the cursors as they move), or the zoom window
(falling back to the screen when zoom is off). A 1 kHz sine gated to 2.5
periods measures 1 kHz within 0.5 %; a gate shorter than one period
reports no frequency rather than a wrong one. Ctrl+Z / Ctrl+Shift+Z (and
Ctrl+Y) undo and redo settings changes, changes less than 600 ms apart
form one step, 100 steps are kept, and plot width and theme are never
part of the history. Text fields keep their own undo. "Changed settings"
lists every setting that differs from the defaults with its default and a
reset per row and for all; resets are themselves undoable.

**M13 (analysis):** Formulas accept `+ - * / ^`, parentheses, numbers with
SI suffixes, `CH1`, `CH2`, `t` and `abs sqrt sin cos exp log min max`;
a bad formula shows the error position and never stops acquisition.
Step response on a simulated second-order step reports overshoot within
1 percentage point and 2 % settling time within 5 %. Period jitter of a
clock with known Gaussian jitter is within 10 % of the true RMS value.
The trend plot keeps the last 10 000 values of a chosen measurement. The
spectrogram scrolls one FFT per frame without lowering the frame rate.

**M14 (search):** Search finds every rising/falling edge, runt and
glitch (pulse narrower than a width) in the record and every decoded
byte matching a value; the table lists time and detail, and selecting a
row centres the view (or the zoom window) on the event.

**M15 (decoders):** 1-Wire (reset, presence, bytes), WS2812 (GRB per
LED), NEC IR (address, command, repeat), PWM (frequency and duty; servo
pulse width in µs) and CAN (standard and extended IDs, DLC, data, CRC
check at a set bit rate) decode simulated streams exactly. sigrok
decoders load `libsigrokdecode` with `dlopen` at run time: without the
library the option says how to install it and nothing else changes.

**M16 (reports):** One action writes a self-contained HTML report
(screenshot, settings, measurements with statistics, notes) that prints
cleanly to PDF. `.sr` files open in PulseView; VCD files open in GTKWave,
with analog channels as `real` variables.

**M17 (remote):** An opt-in TCP server on localhost answers `*IDN?`,
`:RUN`, `:STOP`, `:SINGLE`, settings get/set, `:MEASure?` and waveform
fetch; the Python module wraps them and has a test against the simulator.
Event actions run on trigger or on mask failure with a minimum interval,
and running a command is off until the user enables it.

**M18 (component tester):** With the calibration output driving a
component through a series resistor, the XY view shows its I–V curve,
and a resistor, a diode and a capacitor give their textbook shapes on
the simulator.


## D16: libsigrokdecode through dlopen (engine)

sigrok decoders run in libsigrokdecode, a C library embedding Python.
Linking it would make it a hard dependency of every build and package,
so the engine loads it at run time with `libloading` (=0.9.1, already in
the tree through Tauri) and degrades to a message with the install
command when it is missing. The C structs are read by the layouts in
0.5's `libsigrokdecode.h`; 0.6 inserts one list (`tags`) into
`struct srd_decoder`, so the version is checked first and other versions
are refused rather than misread. The library and its interpreter live on
one worker thread; the annotation callback, called from decoder threads,
only appends under a mutex. Results travel as JSON from a command rather
than in frames: they are text, and a slow Python decoder must never hold
up acquisition. The engine test that runs a real decoder is `#[ignore]`d
and was run against the Ubuntu 24.04 package (0.5.3, extracted without
installing): UART, MIDI stacked on UART, and a missing-channel error.

## D17: Interchange files without a ZIP crate (file)

A sigrok session is a ZIP. The entries are written stored (no
compression) by a ~70-line writer over `crc32fast`, which was already in
the tree; a ZIP crate would add a dependency tree for one file type, and
libsigrok reads stored entries like any other. The cost is size (an
uncompressed 8-bit record per logic byte and 4 bytes per analog sample)
and a 4 GiB limit. Logic levels come from each channel's own levels
rather than a user threshold: exports must work on any record without
another dialog, and the analog data travels alongside for anyone who
wants a different cut. Both writers were checked against sigrok-cli
0.7.2 (Ubuntu 24.04 package, extracted without installing): UART
decodes from the `.sr` and from the `.vcd`, which reads back at the true
sample rate.

## D18: Remote control in the engine, automation outside Settings (engine, app)

The SCPI server is in the engine behind a small `Host` trait, so the app
and `ripple-cli serve` share it and the Python module can be tested
against the simulator without a window. It listens on 127.0.0.1 only,
is off until turned on, and every change it makes goes through the same
normalisation as the UI's and is pushed to the UI as an event, so the
screen never disagrees with the engine. The protocol is SCPI-shaped
rather than full SCPI (no `;` chains, no `*ESR` status model): the
headers people expect from bench scopes work, and anything else is
reachable as JSON by settings path, which needs no new header for each
future setting. A query that fails still answers one line (`ERR …`), so
a client never hangs waiting for a reply that will not come.

Event actions live in the app, which owns the captures directory, and
read events from the status stream (a new triggered record, a rise in
mask failures). Their configuration is in its own file, changed only by
UI commands: if it were part of `Settings`, a remote client, a saved
setup or a capture's stored view could turn on running a shell command.
Commands run through `sh -c`, are off by default, are skipped while the
previous run is still going, and all actions honour a minimum interval
of at least 0.5 s.


## D19: The component tester's drive (engine, app)

D15 has the calibration output drive the tester. On the 6022BE that is
a unipolar 0–2 V square, which never sweeps a part through its curve: a
resistor still draws its line (two end points joined by the edges) and
a capacitor its charge and discharge, but a diode shows only two
operating points and nothing reverse-biased. So the tester also takes a
sine from the sound card's line output, played by the app (about ±1 V,
enough to pass a silicon diode's knee behind 100–1000 Ω), or from any
external generator. The calibration output stays the default because it
needs no extra wiring; the panel says what it cannot show. The
simulator's acceptance test drives the resistor, diode and capacitor
with a sine for the textbook shapes, and also checks the resistor and
capacitor with the calibration square.

Wiring is two probes, not one with a current sense: CH1 across the
part, CH2 on the drive side of the series resistor, current
`(CH2 − CH1) / R`. Both probes ground to the part's grounded leg. The
part is recognised from the trace: open or short if one voltage stays
under 3 % of the drive; a resistor if a line through the origin fits
(r² > 0.97); a capacitor if the voltage fits the integrated current
(`v = q/C + b`; integrating averages the 8-bit quantisation where a
derivative would amplify it); a diode if current flows one way only,
after a knee, reported as the forward voltage at the peak current.
