# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

(A Tauri 2 desktop app on Linux: the UI is a web page in WebKitGTK, drawn with WebGL2. It ships as a desktop window, not a website.)

## Users

A mix of three audiences, with the electronics maker as the core:

- **Makers and hobbyists** at a home bench (Arduino, ESP32, audio, power projects), laptop beside a Hantek 6022BE, often in the evening.
- **Students** learning what signals look like, who need clarity and guidance as much as power.
- **Embedded engineers** debugging firmware, buses and power rails, who want density, speed and precision.

Design for the maker; keep the professional depth reachable without making it the first thing everyone sees.

## Product Purpose

Ripple turns a cheap two-channel USB oscilloscope (the Hantek 6022BE) into an instrument that feels like a high-end bench scope: gap-free streaming, calibrated and honest readings, deep memory, and analysis tools, on a Linux laptop. Success is a user trusting what they see and finding the tool they need without hunting.

## Positioning

Built for one specific, popular, inexpensive scope and honest about its limits: it says when a V/div is digital zoom rather than a real hardware range, when samples are lost, and when the input clips. Existing software for this scope is either the vendor's dated Windows tool or general-purpose open-source software; Ripple aims to be the polished, fast, Linux-native choice.

## Operating Context

- The scope sits on a bench next to the laptop; the user's hands are often on probes, so the keyboard and quick glances matter. Every action has a shortcut.
- Typical sessions: probe a signal, auto-set, read measurements, pause to inspect, save a capture or screenshot to share.
- Works with no scope attached (demo signals) and switches to the scope when it is plugged in.
- Hardware facts the UI must respect: 2 channels, 8-bit ADC, four real gain steps (others are digital zoom), up to 30 MS/s on one channel, 15 MS/s on two.

## Capabilities and Constraints

- **Display:** live dual-channel display with WebGL traces, persistence, sinc/linear/dots interpolation, XY, references, and a zoom window.
- **Triggers:** edge, pulse width, runt, timeout, slope and decoded-data triggers; HF/LF reject; trigger on math; auto/normal/single/roll.
- **Measurements and analysis:** measurements with statistics, cursors, FFT, math channels, histogram, eye diagram, mask testing, ETS, THD/SNR/SINAD/ENOB, power.
- **Decoders:** UART, I²C and SPI, shown as annotation lanes and in a table.
- **Storage:** pause with history, `.ripple` captures with notes, tags and thumbnails, the data logger, CSV/NumPy/WAV/SVG/PNG export, setups.
- **Tools:** calibration wizard, calibration output as a generator, probe-compensation helper, Bode plot through the sound card, command palette.
- **Fixed by implementation:** frames arrive as binary sections over IPC (docs/IPC.md), at most 60 per second. The frontend does vertical mapping, so control changes show on the next animation frame. The graticule is 10 × 8 divisions.

## Brand Commitments

- Name: **Ripple**.
- The waveform is the hero: the plot keeps most of the window and everything else stays secondary.
- Dark theme by default, with a light theme option.
- Controls live in a right-hand panel.
- Every function and every keyboard shortcut stays.
- **Visual direction (owner's choice, 2026-12-05):** the category standard, executed at full professional polish rather than reinvented. Quality bar: Keysight InfiniiVision and Rohde & Schwarz MXO scope UIs, Saleae Logic 2, Linear/Raycast, Figma/Ableton. Conventions are embraced, not played with ironically.
- Channel trace colours are **not** fixed to the bench convention (yellow/cyan/magenta) and may be redesigned, as long as channels stay clearly distinguishable.

## Evidence on Hand

- Real behaviour from the engine and the simulator (demo signals: 1 kHz sine, 5 kHz square, UART text, I²C/SPI traffic).
- Measured performance: 0 lost samples in a 40 s soak test at 30 MS/s; 60 fps; decimating 1 M samples takes 68 µs.
- No users, testimonials or real-hardware results yet; none may be invented.

## Product Principles

1. **Honest instrument:** never show a number or trace more precise or more certain than the hardware delivers; make limits visible, not alarming.
2. **Signal first:** the waveform and its readings carry the screen; controls appear when needed and recede otherwise.
3. **Glanceable at the bench:** state (running, triggered, paused, clipping) readable from arm's length in one look.
4. **Depth without clutter:** advanced tools (decoders, eye, mask, Bode) are one keystroke away but invisible until used.
5. **Fast is a feature:** no animation or chrome may cost frame rate or delay a control's response.

## Accessibility & Inclusion

Channels must stay distinguishable without relying on hue alone (for colour-blind users): line style, labels or markers carry identity too. Readouts use tabular numerals and stay legible at arm's length.
