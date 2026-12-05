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
