# Decisions: `ripple-engine` (M7–M11)

Per-area log (see DECISIONS.md D9). One paragraph per non-obvious choice.

## Data logger: what it records and when

The logger records the device's raw stream, every sample, from the
processing thread's copy of the stream, independent of triggering. It is
also independent of the display's Run/Stop/Pause: while recording, the
device keeps streaming even if the display is stopped or paused (the
display simply does not consume the data), and starting the logger from a
stopped display starts the device for the logger alone. The hardware
configuration is pinned for the length of the recording, because any
change (rate, gain, channel count, even the calibration-output frequency)
restarts the device and would leave a gap the format cannot represent;
settings that need another configuration apply as soon as the recording
stops, and the display keeps working on the pinned configuration (V/div
changes become digital zoom). For the same reason auto-set and the
calibration wizard refuse to run while recording. A recording ends on
`logger_stop`, at `maxBytes`, when the source disconnects, ends or is
replaced, and with an error badge on lost samples, a device restart, a
write error (disk full) or a writer that cannot keep up. In every case the
file holds a contiguous run of samples: it never contains a gap.

## Logger buffering: a fixed pool, never blocking

The processing thread copies each stream block into a 512 KiB buffer from a
pool of 64 (32 MiB, allocated once when recording starts) and hands full
buffers to the writer thread through a bounded queue; the writer returns
them after `ChunkWriter::append_interleaved`. The hot path is a memcpy plus
a lock-free channel operation per 512 KiB: no allocation, lock or blocking.
If the pool runs dry the writer is more than about 1 s (at 30 MB/s) or 16 s
(at 1 MS/s × 2) behind, and the logger stops with an error instead of
stalling acquisition. The writer finishes the file (final META with
thumbnails, INDX, TAIL) on a normal stop; after a write error it writes
nothing more, and the file opens up to its last whole chunk. Chunks hold
0.25 s of samples (4 Ki–1 Mi per channel), so a crash loses at most about a
quarter of a second.

## Bode sweep: a capture task with its own gain ranging

The sweep is a capture task like auto-set: it takes over the stream,
reconfigures the device per frequency, and restores the previous
configuration and run state at the end (or on `bode_stop`, keeping the
points measured so far). At each frequency it plays the tone, skips
`settle_secs` (default 0.25 s, for sound-card latency), and fits the tone on
at least 10 periods and 20 000 samples per channel at about 250 samples per
period (100 kS/s–1 MS/s), so the 3-parameter least-squares fit
(`ripple_dsp::tone`) is far below the 0.5 dB / 5° target even with 8-bit
codes (0.002 dB / 0.02° in the RC test). Both channels start on the gains
the user's V/div selects; a clipped channel steps to a less sensitive gain
and one using under a fifth of the range to a more sensitive one, and the
point is re-measured (at most three times). Gains carry over to the next
frequency, which follows a low-pass's falling output. `ToneOutput::play`
is called on the processing thread, so implementations hand the work to an
audio thread and return at once. The sweep refuses to run while the logger
records, during another task, or on a replayed file.

## Integration of the v2 triggers, decoders and analysis

- **Trigger on MATH** evaluates add, sub, mul and div per sample pair
  through a 64 K table (`table[a << 8 | b]` → a code on the math channel's
  V/div scale), so it costs one lookup per sample. Integrate,
  differentiate and the filters need history, so with them the trigger
  falls back to math input `a`.
- **Inverted channels**: the trigger mirrors the shape (level negated,
  edge and polarity flipped, low/high swapped). Decoders work on the raw
  signal polarity and ignore `invert`; UART has its own `idleLow`.
- **Automatic decoder thresholds** for the decode trigger use the last
  64 K samples of the recorder (bounded by the ring), and are re-placed
  once that much signal has arrived after a settings change. The display
  lanes place them per record.
- **Eye and histogram** update at the measurement rate (10 Hz). The eye
  density is capped at 512 × 256 cells (512 KB per update) to keep IPC
  small; the frontend keeps the last one until a new one arrives.
- **Mask** uses reference slot 0 or 1 (the engine keeps two) and counts
  each new record once, whatever the frame rate. Stop-on-fail pauses, so
  the failing record stays on screen with its full resolution.
- **ETS** interleaves triggered records of each enabled channel by the
  sub-sample trigger phase. Until half the phase bins hold data the frame
  shows the plain record at the real rate; the `ets` badge shows the fill.
