# Decisions: `ripple-file` and `ripple-sim`

Per-area log (see DECISIONS.md D9). One paragraph per non-obvious choice.

## Record-based file layout, index optional

A `.ripple` file is a 16-byte header followed by length-prefixed records
(META, DATA, INDX, TAIL); see FILE_FORMAT.md. A plain "header + JSON + one
zstd blob" layout would not let the M9 data logger append, and anything that
relies on a trailing index breaks the moment a writer crashes. With
self-delimiting records the reader needs nothing from the end of the file: an
incomplete final record just marks the end of the data. The INDX/TAIL footer
is only an accelerator, so the captures browser can get the final metadata and
sample count from a finished multi-gigabyte recording in a few small reads.
Unknown record tags are skipped, which gives later versions room to add
records without breaking older readers. The final metadata is a second META
record ("last one wins"), not an in-place rewrite of the first, so the writer
never seeks and a crash can never leave a half-rewritten metadata block.

## Chunk size: 1 Mi samples per channel

At 1 Mi samples per channel a normal capture (PLAN.md's 1 M-sample record) is
exactly one chunk, and the largest chunk is 2 MiB raw, small enough to
decompress into a reused buffer. For the logger, one chunk is 35–70 ms at
15–30 MS/s, so a crash loses very little. At slow rates a chunk covers more
time (52 s at 20 kS/s), so `ChunkWriter::flush` writes a short chunk on
demand: the logger should call it on a timer (e.g. once a second). Larger
chunks barely improve compression (zstd's window is already smaller than 2
MiB at level 3).

## Compression: zstd level 3, checksum on, planar layout

Measured in release on 1 M samples × 2 channels of a noisy sine (a hard case;
real 6022BE noise is similar), 2 MB raw:

| level | time | ratio |
| --- | --- | --- |
| 1 | 2.7 ms | 1.09 |
| 3 | 12.9 ms | 1.45 |
| 6 | 27.9 ms | 1.84 |
| 9 | 45.6 ms | 1.85 |

A clean square compresses about 400:1 at any level. Level 3 (zstd's default)
runs at about 155 MB/s on one core, so the logger keeps up with the 30 MB/s
maximum stream using about 20 % of a core. Level 6 compresses better but would
need about 43 % of a core at 30 MB/s. `WriteOptions::level` lets a one-shot save
use a higher level if that ever matters (the 0.5 s budget allows level 19).
Samples are stored planar (all CH1, then all CH2) because each channel is
smooth on its own and the interleaved stream is not, which helps the
compressor. zstd's frame checksum is turned on so a damaged chunk is detected
rather than silently decoded into wrong samples.

## Timestamps as Unix milliseconds

`created_unix_ms: i64` from `SystemTime`, no date/time crate. It is
unambiguous (UTC), trivially sortable, readable from any language, and the UI
formats it locally. Milliseconds are more than enough for a capture time.

## Simulator pacing: wall-clock budget, sleep until due

The simulator keeps `start` (an `Instant`) and the bytes it has emitted. At
any moment `elapsed × bytes_per_sec` bytes are due. `read` returns as soon as
one simulated USB transfer (10 ms of data, or the caller's buffer if that is
smaller) is due. If none is, it calls `thread::sleep` until it is or until the
timeout, then hands out everything due. The budget is computed from absolute
time, not by adding up sleeps, so sleep overshoot never builds up into drift.
This gives a byte rate within 0.2 % at 20 MB/s, debug or release. If the
reader falls more than 250 ms behind (`SimOptions::lag_limit`), the backlog is
dropped and reported as `Overrun`, as the real FIFO would overflow. Without
that, a slow pipeline would look healthy against the simulator. Unpaced mode
exists for tests and benchmarks.

## Simulator generation: phase accumulators in ADC counts

Each channel has a 64-bit phase accumulator (2^64 = one period, so any
frequency is exact to about 1e-19 relative and phase never drifts). A
4096-entry sine table is shared. Triangle and sawtooth come straight from the
phase, square and pulse from a compare. Levels are precomputed in ADC counts,
with gain and fake calibration error folded in, so each sample is a lookup or
compare, a multiply-add, optional noise, a round and a clamp (real clipping).
Noise is xorshift64 plus a sum of four 16-bit uniforms (Irwin–Hall), which is
close to Gaussian with no transcendental functions. The inner loop is
monomorphised per waveform and per noise on/off, so there is no per-sample
dispatch. Measured in release, generation alone for 2 channels: sine+noise
368 MB/s, square 991 MB/s, UART 738 MB/s, pulse train 422 MB/s, AM+noise
338 MB/s. That is 11–33× the 30 MB/s the real scope can deliver. An earlier
version with a per-sample `match` managed only 126–535 MB/s.

## Runtime control: crossbeam channel drained in `read`

`SimHandle` sends `SimCommand`s over an unbounded crossbeam channel, and the
simulator drains it with `try_recv` at the top of `read`, `configure` and
`start`. The read path takes no locks, and only command handling allocates (for
example building a UART bit pattern), never `read`. Disconnect and overrun
injection go through the same channel, so tests drive failures from another
thread just as a real unplug arrives.

## FileReplay streams chunks; configure rejects changes to the recording

FileReplay reads one DATA chunk at a time through `ChunkReader` (reused
buffers), so multi-hour logger files replay without loading them into RAM.
`from_capture` covers in-memory captures. `configure` returns `Unsupported` if
the rate, channel count or gains differ from the file. The rate and channel
count cannot be changed after the fact. Gains are rejected too because they
decide how the stored codes map to volts (the engine builds its `VoltLut`
from `config()`). Coupling and calibration-output frequency do not affect
recorded data, so they are accepted and reflected in `config()`. Callers
should read `config()` after opening a file instead of pushing their own.
`start` resumes from the current position, and `seek(0)` starts over.

## Dependencies

- `zstd =0.14.5` (default features off): chunk compression, as specified in
  PLAN.md §3; bulk API with a reusable compressor/decompressor.
- `serde =1.0.229`, `serde_json =1.0.154`: the JSON metadata block.
- `csv =1.4.0`: CSV export (quoting and escaping done right).
- `hound =3.5.1`: WAV export (float32).
- `npyz =0.9.1`: NumPy `.npy` export.
- `thiserror =2.0.21`: `FileError`.
- `crossbeam-channel =0.5.17`: `SimHandle` → `Simulator` commands.
- `proptest =1.12.0` (dev): property test that any data round-trips.
- `tempfile =3.27.0` (dev): latest release at the time of writing. Gives
  self-cleaning temporary directories so the tests never write into the
  source tree or collide when run in parallel.
