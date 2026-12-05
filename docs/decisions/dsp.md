# DSP decisions (`ripple-dsp`)

Per-area log (see DECISIONS.md D9). One entry per non-obvious algorithm
choice, then dependencies and benchmark results.

## Decimation column boundaries

The view `[start, start + len)` (fractional sample indices) is split into
`columns` equal columns; column `i` owns every integer sample index in
`[start + i·len/columns, start + (i+1)·len/columns)`. Every sample lands in
exactly one column (a property test checks this against a brute-force
scan), so a single-sample glitch is never lost or drawn twice. Each column's
min/max is taken on raw `u8` codes and only the two results go through the
`VoltLut`, so the inner loop is a plain `u8` min/max over 32-byte lanes that
LLVM vectorises. Columns with no samples are NaN, as IPC.md specifies.
Below one sample per column the trace switches to interpolation evaluated
at column centres (`min == max`), so the frontend draws one line.

## Sinc kernel: 16-tap Lanczos (a = 8)

Reconstruction uses a Lanczos-windowed sinc with `a = 8` (16 taps),
normalised by the sum of the weights so DC is reproduced exactly and the
record edges degrade gracefully (taps outside the record are dropped and the
rest renormalised). Eight lobes each side keep the passband ripple well
below one 8-bit LSB for signals up to about 0.4·fs, which is what the
6022BE's front end delivers; the test reconstructs a 0.1 cycles/sample sine
to within 1 % of full scale where linear interpolation is several times
worse. Lanczos over Kaiser because it has no shape parameter to tune and the
`sin(π(f−j)/a)` terms come from one angle-subtraction per tap, so a column
costs one `sin_cos` pair plus 16 multiply-adds instead of 32 transcendental
calls.

## Top and base: histogram mode

`vtop`/`vbase` are the modes of a 256-bin histogram of the upper and lower
halves of the `[min, max]` range, reported as the mean of the samples in the
mode bin (for 8-bit data that is exactly the dominant code's voltage). This
is the method bench scopes use: overshoot and ringing on a square wave do
not move the top, unlike max. A mode is accepted only if it holds at least
5 % of its half's samples and 1.5× the average occupied-bin count;
otherwise the half has no flat level (triangle, sawtooth) and max/min are
used. For a sine the extreme bin wins anyway, so top ≈ max. The histogram
uses four interleaved sub-histograms so runs of equal samples do not stall
on store-to-load forwarding.

## Frequency and edge timing: hysteretic crossings, averaged

Period comes from crossings of the mid level `(top + base) / 2` with a
hysteresis band of ±10 % of the amplitude: a rising edge is only counted once
the signal has been below `mid − h` and then goes above `mid + h`, and its
time is the last interpolated mid crossing in between, so noise around the
mid level produces neither extra edges nor jitter. The period is
`(last − first) / (count − 1)` over rising and falling edges pooled, i.e.
averaged over every complete period in the record; with fewer than two
edges of either direction it is `None`. Duty is mean positive width over
the period. Rise/fall run the same state machine on the 10 % and 90 %
levels: the time from the last 10 % crossing to the first 90 % crossing,
averaged over all complete edges. Zero-crossing counting beats an FFT peak
here because it is exact for non-sinusoidal waveforms, needs no window and
resolves frequency to a small fraction of a sample over a long record (the
1 kHz test reads within 0.1 %). The state machine skips runs of samples that
cannot cause an event with a vectorised range check; a property test checks
it reports exactly what per-sample stepping does.

## Phase and delay: circular mean

`phase(a, b)` takes `a`'s first rising edge and averaged period as the
reference, maps every rising edge of `b` to an angle, and returns the angle
of the mean unit vector. A plain average would cancel near ±180° (+179° and
−179° averaging to 0°); the circular mean does not. `delay = phase / 360° ·
T`, in `(−T/2, T/2]`; positive means `b` lags `a`. The engine should show
"phase CH1" as `phase(ch1, ch2)`.

## FFT: power averaging, coherent-gain correction

Magnitudes are corrected by the window's sum (`N` × coherent gain), so a
sine's peak reads its RMS amplitude in every window (flat-top within
0.02 dB at the worst-case half-bin offset; Hann within the 1.4 dB scalloping
loss, recovered by peak interpolation). Averaging is done on power, not
magnitude: magnitude averaging biases noise upwards, power averaging
converges to the true noise floor and leaves stable tones unchanged.
Exponential averaging uses weight `1/min(frames, N)`, i.e. an exact mean
for the first `N` frames, so the display does not start near zero; `Frames(N)`
is an exact moving mean over a ring of `N` spectra (allocated when the
setting changes, never per frame). Peak frequencies use a parabola through
the log power of the peak bin and its neighbours, which is nearly exact for
the Gaussian-like main lobes of Hann/Blackman.

## Waveform averaging: stable exponential

"Average N" is an exact cumulative mean for the first `N` records and then an
exponential average with weight `1/N`. A true N-record moving mean would
need `N` full records in memory (256 × 1 M samples = 1 GB); the stable
exponential form has the same noise reduction and settling time scale and
costs one record.

## High resolution: boxcar decimation

Averaging `k` consecutive samples and outputting one gains `½·log2(k)` bits
(k = 4: 9 bits, k = 16: 10 bits, k = 256: 12 bits) provided the noise is at
least about one LSB and uncorrelated between samples, which holds for the
6022BE's front end. It also low-passes the signal to roughly `fs / k`. The
`u8` path sums codes in `u32` and maps the mean through the LUT's linear
slope, so it is exact and costs no float work per sample.

## Auto-set

Recommendations are pure functions of one capture per channel. V/div is the
smallest 1-2-5 step for which `vpp / vdiv ≤ 7` (so the signal spans 2.8–7 of
the 8 divisions; the 1-2-5 steps are too coarse to always hit 6), centred
with `offset = −(max + min) / 2`. s/div is the 1-2-5 value nearest (in log)
to `0.3·T`, giving about 2–5 periods on screen. The trigger source is the
periodic channel with the largest span in ADC codes (a proxy for
signal-to-noise). When no complete period was captured, or the signal had
fewer than 5 samples per period, `retry_rate` asks the engine for a second
capture; the module docs list the captures to make so 50 Hz to 5 MHz lock in
at most two passes.

## Dependencies

- `ripple-core` (path): `VoltLut`, `Gain` and the trigger for benches.
- `realfft =3.5.1`: real-input FFT (half the work of a complex FFT), built
  on `rustfft`; plans once and runs with caller scratch, so no allocation per
  frame. `rustfft` comes in transitively and is not declared directly
  (nothing here uses its API, and unused deps warn).
- `serde =1.0.229` (derive): serialisation of the settings enums
  (`Interpolation`, `MeasureKind`, `Window`, `Scale`, `MathOp`, filter kinds)
  with the lowercase names IPC.md uses.
- dev: `proptest =1.12.0` for property tests; `criterion =0.8.2` (default
  features off, `cargo_bench_support` only, so no plotting dependencies) for
  benchmarks. `approx` was not needed.

## Benchmarks

`cargo bench -p ripple-dsp`, release profile, default target (x86-64
baseline, SSE2 only; no `target-cpu=native`). Machine: 13th Gen Intel Core
i5-13450HX (10 cores / 16 threads, AVX2 capable, 20 MB L3), Linux 7.2.15,
rustc 1.100.1, laptop on mains power. Input: 8-bit sine with noise. Mean
times; run-to-run variation is about ±10 % (turbo and thermals), worse for
the f32 decimation (470–700 µs across runs).

| Benchmark | Time | Throughput |
| --- | --- | --- |
| `minmax_u8` 1 M samples → 2000 columns | 68 µs | 14.7 Gsamples/s |
| `minmax_u8` 10 M samples → 2000 columns | 373 µs | 26.8 Gsamples/s |
| `minmax_f32` 1 M samples → 2000 columns | 694 µs | 1.44 Gsamples/s |
| Lanczos interpolation, 500 samples → 2000 columns | 127 µs | 15.8 Mcolumns/s |
| `ripple_core::EdgeTrigger::scan`, 1 M samples, no trigger | 1.28 ms | 781 Msamples/s |
| `EdgeTrigger::scan` repeatedly, 1 M samples, 100 triggers | 1.08 ms | 925 Msamples/s |
| `Spectrum::process`, 64 k points, Hann, dBV | 311 µs | 211 Msamples/s |
| `Analysis::new`, 1 M samples (every single-channel measurement) | 3.41 ms | 293 Msamples/s |
| of which `levels` (min/max/mean/rms/top/base) | 2.30 ms | |
| of which `timing` (period, widths, rise/fall) | 1.08 ms | |

Decimation of 1 M samples is 15× under the 1 ms target. Measurements started
at 9.2 ms per million samples and were brought to 3.4 ms (lane-parallel
sums, branch-free histogram with i32 bin conversion, skipping state
machine). `EdgeTrigger::scan` (in `ripple-core`) runs at about 0.8 GS/s
scalar; at 30 MS/s that is about 4 % of a core, so it was left alone, but it
could be made branch-free in the same way if the CPU budget gets tight.
