# Ripple architecture

Ripple is a desktop oscilloscope for exactly one device, the Hantek 6022BE,
on Linux. The full build plan and milestone list live in [PLAN.md](PLAN.md);
non-obvious choices are recorded in [DECISIONS.md](DECISIONS.md).

Status: **M0 skeleton.** Every crate is a placeholder; this document describes
the target design and is updated as each milestone lands.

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
  │      UI thread       │  Slint event loop; before each render takes the
  │ (app / ripple-render)│  newest frame, draws traces with wgpu into a
  └──────────────────────┘  texture that Slint composes into the window

  Commands (settings changes) flow upward on crossbeam channels, never
  through the sample path.
```

## Crates

| Crate | Role | May depend on |
| --- | --- | --- |
| `ripple-core` | Shared types (`SampleBlock`, `ChannelConfig`, `Calibration`, `Frame`), the `Device` trait, trigger engine, history buffer | — |
| `ripple-dsp` | Measurements, FFT, filters, math, hi-res, interpolation, decoders | `ripple-core` |
| `ripple-file` | `.ripple` capture format; CSV, WAV, NumPy export | `ripple-core` |
| `ripple-sim` | Simulated 6022BE and `.ripple` replay, both via `Device` | `ripple-core` (see DECISIONS open questions) |
| `hantek-usb` | Discovery, firmware upload, control requests, streaming | `ripple-core` |
| `ripple-render` | wgpu pipelines: traces, persistence, decimation, offscreen snapshots | `ripple-core` |
| `app` (`ripple`) | Slint UI, wiring, settings, screenshots | `ripple-render`, `ripple-dsp`, `ripple-file`, `ripple-core` (see DECISIONS open questions) |
| `tools/ripple-cli` | Headless capture, calibrate, bench, convert | `ripple-core`, `hantek-usb`, `ripple-sim`, `ripple-file` |

**Hard rule:** `ripple-core`, `ripple-dsp` and `ripple-file` never depend on
USB, Slint or wgpu. `scripts/check-deps.sh` enforces this in CI by walking the
resolved dependency tree.

Inter-crate dependencies are added when code first uses them (Cargo warns on
unused ones), so at M0 the manifests have no edges yet.

## The `Device` trait

The seam between hardware and everything else. `hantek-usb` implements it for
the real scope; `ripple-sim` implements it for synthetic signals and for replay
of saved `.ripple` files, so a saved capture behaves exactly like a live scope.
Operations: open, set sample rate, set per-channel gain, set channel count,
set coupling, set calibration output, start/stop streaming, read/write
calibration. Defined in M2.
