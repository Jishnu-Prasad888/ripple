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

## v2: advanced triggers (`ripple-core::trigger`)

- **One protocol for all triggers.** `Trigger::scan(&[u8]) -> Option<(index,
  position)>` keeps `EdgeTrigger`'s contract: `index` is the sample at which
  the event was recognised, the caller continues with `&data[index + 1..]`,
  and `position` is the trigger point relative to `data[0]`. Unlike the edge
  trigger, `position` may lie several samples before `index` (a hysteretic
  transition is confirmed after its level crossing, and a timeout's trigger
  point is `crossing + time`); it is always `≤ index` and may be negative.
  The engine already adds positions to the absolute block base, so this
  needs no change there. Each trigger counts absolute samples internally,
  so a pulse may span any number of blocks.
- **Schmitt detector for pulse, runt and timeout.** A transition is
  confirmed when the signal leaves the band `level ± hysteresis` on the far
  side; its time is the last crossing of `level` before that (interpolated).
  This makes high/low states strictly alternate, so pulse widths and "stays
  high" are unambiguous, and the reported times are not biased by the
  hysteresis. Crossings are `p < level ≤ s` (up) and `p ≥ level > s` (down);
  with zero hysteresis `≥ level` is high. The edge trigger keeps its own
  (v1) semantics.
- **Runt** uses the Schmitt detector on its first threshold (`low` for
  positive, `high` for negative) and checks whether any sample of the
  excursion reached the other threshold.
- **Timeout** fires at the first sample at or after `crossing + time` while
  the state is still high (low), once per stretch; the reported position is
  exactly `crossing + time`.
- **Slope** needs no extra hysteresis: the two thresholds are the band. It
  re-arms when the signal goes back past the first threshold; the time runs
  from the *last* crossing of the first threshold to the crossing of the
  second.
- **Property tests** use an independent oracle: random two-level pulse
  trains built from flat (noisy, outside the band) and linear (noiseless)
  segments, so every ramp has exactly one crossing whose interpolated time
  the test computes from the samples themselves. Reported positions must
  equal exactly the qualifying events', for random block splits. Only the
  timeout test leaves stretches within 5 samples of `time` unchecked
  (confirmation makes that boundary fuzzy by a sample or two).
- **Trigger filter:** a one-pole low-pass at 50 kHz
  (`a = 1 − exp(−2π·50 kHz / fs)`), primed with the first sample so there
  is no start-up step; LF reject is `x − lowpass + 128`. Output stays `u8`
  (rounded) so every trigger runs on it unchanged; the half-code rounding
  does not matter for triggering. Below 100 kS/s the corner is above
  Nyquist and HF reject does little, which is physically right.

## v2: protocol decoders (`decode`)

- **Logic levels:** a Schmitt detector per channel, ±2 codes around the
  threshold (a "little" hysteresis that still works on 20-code signals),
  reporting toggles with the interpolated crossing time.
- **UART:** the start edge's crossing time anchors the frame; every bit is
  read at the sample nearest its centre (no majority vote: at ≥ 10
  samples per bit with the Schmitt detector the centre sample is reliable).
  The decoder looks for the next start edge right after the centre of the
  first stop bit, which tolerates clock mismatch and makes 1.5/2 stop bits
  only lengthen the annotation. Framing error wins over parity error; a
  frame that is all space including parity and stop is a break (code 3,
  value 0); the decoder then waits for the line to return to mark.
- **I²C:** an SDA edge is a start/stop only if SCL was high before *and*
  after that sample; bits are clocked on SCL rising. Byte annotations run
  from the first bit's SCL rise to the sample before the ACK clock; the
  ACK/NACK from its rise to its fall.
- **SPI** (clock + one data line, no CS): a word starts on a *leading* clock
  edge (away from CPOL) after an idle gap of at least `gap_samples`, or
  after the previous word completed; the start of the stream counts as
  idle. A gap in the middle of a word emits code 21 as soon as the gap has
  elapsed, not at the next edge.
- **`auto_threshold`:** midway between the most common code below and above
  the middle of the code range (robust to overshoot and noise); `None` if
  the span is under 8 codes.

## v2: analysis

- **Harmonics:** one flat-top windowed FFT (the existing `Spectrum`) over
  the whole record (capped at 2^20 samples, mean removed). The flat-top
  window's side lobes (≈ −90 dB) keep leakage out of the noise sum, and its
  flat main lobe makes non-coherent tones read correctly. Each line's power
  is the sum over ±6 bins (main lobe ±5 + 1), which is exact for the power
  of a windowed tone regardless of where it falls between bins; ratios
  cancel the window's ENBW. The fundamental is the strongest bin outside
  the DC region, its frequency the power-weighted centroid of the lobe;
  harmonic h is the strongest bin within ±2 bins of h·f0, for h = 2..=10
  below Nyquist (aliased harmonics are ignored). The noise is the mean
  power of the remaining bins extrapolated to the whole band (DC region
  excluded). Allocates (plan and buffers): it runs at the measurement rate.
  Tested: THD within 0.1 pp, SNR/SINAD within 0.5 dB on tones with known
  harmonics and Gaussian noise.
- **Spectral measurements** (`thd`, `snr`, `sinad`, `enob`) are not computed
  by `Analysis::new` (it would add an FFT to every measurement cycle);
  `Analysis::with_harmonics` adds them and `MeasureKind::is_spectral` tells
  the engine when to use it.
- **Overshoot / preshoot** use the record's extremes against the histogram
  top/base: `(max − top)/(top − base)` and `(base − min)/(top − base)`, the
  usual "positive/negative overshoot" scope definition. It needs no edge
  bookkeeping and matches the probe-compensation use (a square wave).
- **Power** is a pair measurement, `mean(a·b)` over the common length.
- **Histogram** counts only samples inside `[v0, v0 + n·dv)` (the IPC bin
  definition); samples off screen are not "shown", so counts still sum to
  the samples shown.
- **Bit-rate recovery:** transitions through the threshold (Schmitt band
  ±5 % of the span); the shortest interval seeds the UI, the mean of the
  intervals under 1.5× that refines it (jitter averages out), and the final
  UI is the total span over the total number of whole UIs. Three passes, no
  allocation. Within 0.1 % on random NRZ at 10–25 samples per bit.
- **Eye diagram:** 2 UI wide, centred on a bit (crossings at ±0.5 UI, so
  the eye opening is in the middle). Each record is aligned on its own
  transitions (circular mean of their phase in the UI), and the trace
  between consecutive samples is drawn with linear interpolation into every
  column it crosses, so a 10-samples-per-bit signal still fills all
  columns. Rows: row 0 is `v0`. `decay` multiplies the counts (persistence).
  Interpolated drawing costs `columns / (2 · samples per UI)` cells per
  sample (100 at 2000 columns and 10 samples/bit: 428 ms for a 1 M-sample
  record), so one `add` draws at most `EYE_MAX_CELLS` = 4 M cells (the
  first part of a long record, still thousands of overlaid bits) while the
  alignment uses the whole record: 13.6 ms for 1 M samples.
- **Mask:** envelope is the min/max of the reference over ±`tol_cols`
  columns, ∓/± `tol_v`; a column fails if the trace's min is below `lo` or
  its max above `hi`. NaN (no data) never fails. O(columns × tol_cols) with
  no allocation; at 2000 columns this is well under a millisecond.
- **ETS:** each record's phase is rounded to 1/factor of a sample; sample k
  lands on fine index `k·factor − round(phase·factor)`, and each fine point
  is the mean of all samples that landed on it. Passing `len + 1` samples
  fills the last sample period. The output is produced once half the phase
  bins have data, with gaps interpolated linearly. Tested: 1 MHz sine at
  10 MS/s × 10, 200 random-phase records, 0.26 % RMS error (limit 2 %).

## v2: simulator signals

- `Waveform::Pattern` (a 0/1 table at a slot rate) reuses the UART bit
  generator. `Signal::i2c` (4 slots per SCL period, SDA changing a quarter
  into the low phase) and `Signal::spi` (2 slots per clock, words separated
  by 4 idle clocks) return `[clock, data]` patterns of equal length and rate.
- `Signal::with_phase` sets the start phase. `Gen::set_signal` now applies
  it (and resets the pattern position), so two channels set in the same
  command batch are phase-locked; previously a new signal continued the old
  phase.
- dev-dependency `serde_json =1.0.154` (already in the workspace) for the
  measurement-name test.

## v2 benchmarks

Same machine and settings as above (`cargo bench -p ripple-dsp`), 1 M
samples unless noted; mean times. Inputs: a random pulse train (widths and
gaps 5–200 samples, ±4 codes noise) for the triggers; random traffic at
10–12 samples per bit for the decoders, fed in 64 k blocks.

| Benchmark | Time | Throughput |
| --- | --- | --- |
| `PulseTrigger` (within), re-scanning after each hit | 1.78 ms | 563 Msamples/s |
| `RuntTrigger` | 1.97 ms | 508 Msamples/s |
| `TimeoutTrigger` | 2.80 ms | 358 Msamples/s |
| `SlopeTrigger` | 1.37 ms | 729 Msamples/s |
| `TriggerFilter` HF / LF reject | 2.73 / 2.71 ms | 366 Msamples/s |
| `UartDecoder`, 8N1 at 10 samples/bit | 5.50 ms | 182 Msamples/s |
| `I2cDecoder`, 2 × 1 M samples, 12 samples/bit | 4.01 ms | 250 Msamples/s per channel |
| `SpiDecoder`, 2 × 1 M samples, 10 samples/clock | 4.01 ms | 250 Msamples/s per channel |
| `harmonics`, 64 k samples (FFT plan included) | 2.92 ms | |
| `recover_bit_rate` | 8.03 ms | 125 Msamples/s |
| `EyeDiagram::add`, 2000 columns, 10 samples/UI | 13.6 ms | (capped at 4 M cells) |

At the 6022BE's 30 MS/s single-channel maximum the slowest trigger
(timeout) and the trigger filter each take under 10 % of a core; all of
them are scalar state machines, so if the budget gets tight the same
range-skipping trick as `Band::run` (skip runs that cannot change state)
would apply. Decoders run on displayed records, not the full stream.
