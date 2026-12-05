# Ripple architecture

Ripple is a desktop oscilloscope for exactly one device, the Hantek 6022BE,
on Linux. The full build plan and milestone list live in [PLAN.md](PLAN.md);
non-obvious choices are recorded in [DECISIONS.md](DECISIONS.md).

The UI is Tauri 2 (HTML/CSS/TypeScript) with WebGL2 trace rendering; see
DECISIONS.md D6.

## Threads and data flow

The 6022BE has no trigger logic and no onboard memory: it streams raw 8-bit
samples continuously and the PC does everything else. A slow UI frame must
never stall USB acquisition, so the work is split across three threads joined
by lock-free buffers.

```
  ┌──────────────────────┐
  │  Acquisition thread  │  high priority; owns the USB handle;
  │  (hantek-usb / sim)  │  keeps 4–8 bulk transfers in flight; no processing
  └──────────┬───────────┘
             │ raw u8 blocks          rtrb SPSC ring buffer
             ▼                        (overflow counted and shown, never silent)
  ┌──────────────────────┐
  │  Processing thread   │  calibration, software trigger, frame assembly,
  │  (ripple-core / dsp) │  measurements, FFT, min/max decimation to screen
  └──────────┬───────────┘  width; feeds history buffer and disk recorder
             │ decimated Frame (≈2 points per pixel column per channel)
             ▼
  ┌──────────────────────┐
  │   Tauri webview UI   │  receives binary frames over an IPC channel
  │  (app, app/ui)       │  (docs/IPC.md) and draws traces with WebGL2 on
  └──────────────────────┘  requestAnimationFrame; DOM for everything else

  Commands (settings changes) flow upward: Tauri command → crossbeam
  channel → engine, never through the sample path.
```

While the data logger records, the processing thread also copies every raw
block into a fixed pool of buffers for a **logger thread** that compresses
and writes them (`ripple-engine/src/logger.rs`); a full pool stops the
logger, never acquisition. The Bode plot runs as a capture task in the
processing thread and drives the sound card through the `ToneOutput` trait
(the app implements it with `cpal` on its own audio thread).

## Crates

| Crate | Role | Depends on |
| --- | --- | --- |
| `ripple-core` | Hardware types, calibration, `Device` trait, lock-free sample stream, trigger, IPC frame encoding | — |
| `ripple-dsp` | Decimation, measurements, FFT, filters, math, interpolation, auto-set | `ripple-core` |
| `ripple-file` | `.ripple` capture format; CSV, WAV, NumPy export | `ripple-core` |
| `ripple-sim` | Simulated 6022BE and `.ripple` replay, both via `Device` | `ripple-core`, `ripple-file` |
| `hantek-usb` | Discovery, firmware upload, control requests, streaming (nusb) | `ripple-core` |
| `ripple-engine` | Acquisition + processing threads, trigger modes, pause, history, frames | core, dsp, file, sim |
| `app` (`ripple`) | Tauri shell: commands, IPC, settings; `app/ui` is the web frontend | engine, hantek-usb, sim, file |
| `tools/ripple-cli` | Headless capture, calibrate, bench, convert | core, hantek-usb, sim, file, engine |

**Hard rule:** `ripple-core`, `ripple-dsp` and `ripple-file` never depend on
USB, UI or GPU crates. `scripts/check-deps.sh` enforces this in CI.

## The `Device` trait

The seam between hardware and everything else. `hantek-usb` implements it for
the real scope; `ripple-sim` implements it for synthetic signals and for replay
of saved `.ripple` files, so a saved capture behaves exactly like a live scope.
See `crates/ripple-core/src/device.rs`.
