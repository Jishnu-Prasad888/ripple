# Ripple

A fast, honest desktop oscilloscope for the **Hantek 6022BE** on Linux.
Rust core, Tauri 2 shell, and a WebGL2 waveform renderer.

- Gap-free streaming over USB (nusb, 8 bulk transfers in flight), software
  triggering with sub-sample alignment, deep memory and history.
- Calibrated readings, clipping warnings, and an explicit digital-zoom
  indicator: the 6022BE has only four real gains.
- Measurements with statistics, cursors, FFT, math channels, XY,
  persistence, references, auto-set, a calibration wizard.
- Pause keeps the full-resolution record; save `.ripple` captures and reopen
  them with every feature working; export CSV, NumPy and WAV; 2× PNG
  screenshots to file or clipboard.

![Ripple showing a sine on CH1 and a square on CH2, with the measurement table for both channels below the waveform](docs/images/overview.png)

## Screenshots

| | |
|---|---|
| ![FFT of a 1 kHz sine with peak markers below the time-domain traces](docs/images/fft.png) | ![UART decoding on CH1, with decoded bytes along the bottom and the Decode panel open](docs/images/decode.png) |
| **FFT** with peak markers | **Protocol decoding** (UART shown) |
| ![Component tester drawing a diode's I-V curve in XY mode](docs/images/component-tester.png) | ![Measure panel with the measurement table switched on for CH1 and CH2](docs/images/measure.png) |
| **Component tester**: a diode's I–V curve | **Measurements**: the table and the Measure panel |

Screenshots are from the browser preview (`npm --prefix app/ui run dev`), which uses simulated signals.

## Install the udev rule (once)

So the scope works without root:

```sh
sudo cp udev/60-hantek6022.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger
```

Then replug the scope. See [docs/HARDWARE.md](docs/HARDWARE.md).

## Build and run

Needs Rust (stable), Node 22, and these system packages (Debian, Ubuntu,
Pop!_OS names): the Tauri libraries and ALSA headers for the sound-card
output used by the Bode plot.

```sh
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev \
  librsvg2-dev libayatana-appindicator3-dev libxdo-dev libasound2-dev pkg-config
```

The `.deb` package pulls in the runtime libraries by itself.

```sh
npm --prefix app/ui ci && npm --prefix app/ui run build   # frontend → app/ui/dist
cargo run --release -p ripple
```

Ripple connects to the scope by itself. With none attached it opens a
**No oscilloscope found** dialog. The dialog:

- keeps looking every two seconds;
- says what is likely wrong (a missing udev rule, no permission, another
  program's firmware, a power-only cable);
- has a ready-to-paste command that installs the udev rule;
- lists every USB device, so you can pick the scope by hand when
  discovery does not recognise it (a clone, for example). Ripple loads
  its firmware into the device you pick.

Saved captures open without a scope.

**Frontend development** (hot reload): run `npm --prefix app/ui run dev`
in one terminal and `cargo run -p ripple --no-default-features` in another.
`npm --prefix app/ui run dev` alone also works in a browser, with an
in-browser mock engine.

**Packages:** `cargo install tauri-cli --version 2.13.0` then
`cd app && cargo tauri build` produces `.deb` and AppImage bundles (the
`.deb` installs the udev rule).

## Command line

```sh
cargo run --release -p ripple-cli -- info          # firmware, serial, calibration
cargo run --release -p ripple-cli -- bench --secs 60   # zero-loss check at every rate
cargo run --release -p ripple-cli -- capture --rate 10M --ch 2 --secs 10 out.bin
```

## Tests

```sh
cargo test --workspace
npm --prefix app/ui test
scripts/check-deps.sh                           # crate boundaries
RIPPLE_SOAK_SECS=600 cargo test --release -p ripple-engine --test pipeline soak -- --ignored
```

## Documents

[PLAN](docs/PLAN.md) · [ARCHITECTURE](docs/ARCHITECTURE.md) ·
[DECISIONS](docs/DECISIONS.md) · [IPC](docs/IPC.md) ·
[PROTOCOL](docs/PROTOCOL.md) · [FILE_FORMAT](docs/FILE_FORMAT.md) ·
[HARDWARE](docs/HARDWARE.md)

Licence: GPL-3.0-or-later. The bundled 6022BE firmware keeps its own
licences (see `firmware/`).
