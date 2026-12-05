//! Hot-path benchmarks. Results are recorded in `docs/decisions/dsp.md`.
//! Run with `cargo bench -p ripple-dsp`.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use ripple_core::trigger::{
    Edge, EdgeTrigger, Polarity, PulseTrigger, Reject, RuntTrigger, SlopeCondition, SlopeTrigger,
    TimeoutTrigger, Trigger, TriggerFilter, WidthCondition,
};
use ripple_core::{Gain, GainCalibration, VoltLut};
use ripple_dsp::analysis::{EyeDiagram, harmonics, recover_bit_rate};
use ripple_dsp::decimate::{Interpolation, minmax_f32, minmax_u8, trace_u8};
use ripple_dsp::decode::{
    Annotation, Decoder, I2cConfig, I2cDecoder, Parity, SpiConfig, SpiDecoder, UartConfig,
    UartDecoder,
};
use ripple_dsp::fft::{Spectrum, Window};
use ripple_dsp::measure::{Analysis, levels, timing};
use std::hint::black_box;

const COLUMNS: usize = 2000;

/// A noisy 8-bit sine, `periods` cycles over `n` samples.
fn raw_sine(n: usize, periods: f64) -> Vec<u8> {
    let mut seed = 0x1234_5678u32;
    (0..n)
        .map(|k| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = f64::from(seed >> 29) - 3.5;
            let s = 128.0
                + 100.0 * (std::f64::consts::TAU * periods * k as f64 / n as f64).sin()
                + noise;
            s.round().clamp(0.0, 255.0) as u8
        })
        .collect()
}

fn lut() -> VoltLut {
    VoltLut::new(&GainCalibration::default(), Gain::X1, 1_000_000, 1.0)
}

fn decimation(c: &mut Criterion) {
    let l = lut();
    let mut mn = vec![0.0f32; COLUMNS];
    let mut mx = vec![0.0f32; COLUMNS];
    let mut g = c.benchmark_group("decimate");
    for n in [1_000_000usize, 10_000_000] {
        let raw = raw_sine(n, 100.0);
        g.throughput(Throughput::Elements(n as u64));
        g.bench_function(format!("minmax_u8 {}M -> {COLUMNS}", n / 1_000_000), |b| {
            b.iter(|| minmax_u8(black_box(&raw), &l, 0.0, n as f64, &mut mn, &mut mx))
        });
    }
    let n = 1_000_000;
    let volts: Vec<f32> = raw_sine(n, 100.0).iter().map(|&r| l.volts(r)).collect();
    g.throughput(Throughput::Elements(n as u64));
    g.bench_function(format!("minmax_f32 1M -> {COLUMNS}"), |b| {
        b.iter(|| minmax_f32(black_box(&volts), 0.0, n as f64, &mut mn, &mut mx))
    });
    let raw = raw_sine(n, 100.0);
    g.throughput(Throughput::Elements(COLUMNS as u64));
    g.bench_function(format!("sinc 500 samples -> {COLUMNS}"), |b| {
        b.iter(|| {
            trace_u8(
                black_box(&raw),
                &l,
                1000.0,
                500.0,
                Interpolation::Sinc,
                &mut mn,
                &mut mx,
            )
        })
    });
    g.finish();
}

fn trigger(c: &mut Criterion) {
    let n = 1_000_000;
    let mut g = c.benchmark_group("trigger");
    g.throughput(Throughput::Elements(n as u64));
    // Worst case: the level is never crossed, so the whole block is scanned.
    let raw = raw_sine(n, 100.0);
    g.bench_function("EdgeTrigger::scan 1M no hit", |b| {
        b.iter(|| {
            let mut t = EdgeTrigger::new(Edge::Rising, 250.0, 4.0);
            black_box(t.scan(black_box(&raw)))
        })
    });
    g.bench_function("EdgeTrigger::scan 1M all 100 hits", |b| {
        b.iter(|| {
            let mut t = EdgeTrigger::new(Edge::Rising, 128.0, 4.0);
            let mut base = 0;
            let mut hits = 0;
            while let Some((i, _)) = t.scan(&raw[base..]) {
                base += i + 1;
                hits += 1;
            }
            black_box(hits)
        })
    });
    g.finish();
}

fn fft(c: &mut Criterion) {
    let n = 65_536;
    let l = lut();
    let x: Vec<f32> = raw_sine(n, 1000.0).iter().map(|&r| l.volts(r)).collect();
    let mut s = Spectrum::new(n, Window::Hann);
    let mut g = c.benchmark_group("fft");
    g.throughput(Throughput::Elements(n as u64));
    g.bench_function("Spectrum::process 64k hann dBV", |b| {
        b.iter(|| black_box(s.process(black_box(&x), 1e6)[1]))
    });
    g.finish();
}

fn measurements(c: &mut Criterion) {
    let n = 1_000_000;
    let l = lut();
    let x: Vec<f32> = raw_sine(n, 1000.0).iter().map(|&r| l.volts(r)).collect();
    let mut g = c.benchmark_group("measure");
    g.throughput(Throughput::Elements(n as u64));
    g.bench_function("Analysis::new 1M (all single-channel kinds)", |b| {
        b.iter(|| black_box(Analysis::new(black_box(&x), 1e-6)))
    });
    g.bench_function("levels 1M (min/max/mean/rms/top/base)", |b| {
        b.iter(|| black_box(levels(black_box(&x))))
    });
    if let Some(lv) = levels(&x) {
        g.bench_function("timing 1M (period/widths/rise/fall)", |b| {
            b.iter(|| black_box(timing(black_box(&x), 1e-6, &lv)))
        });
    }
    g.finish();
}

/// Deterministic xorshift.
fn rng(seed: u64) -> impl FnMut() -> u64 {
    let mut x = seed | 1;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    }
}

/// Two-level line (codes 50/200, ±4 noise) from `(samples, high)` runs.
fn line(runs: impl Iterator<Item = (usize, bool)>, n: usize, seed: u64) -> Vec<u8> {
    let mut r = rng(seed);
    let mut out = Vec::with_capacity(n);
    for (len, high) in runs {
        for _ in 0..len {
            if out.len() == n {
                return out;
            }
            let noise = (r() % 9) as i16 - 4;
            out.push((if high { 200 } else { 50 } + noise) as u8);
        }
    }
    out.resize(n, 200);
    out
}

/// Random pulse train: widths and gaps of 5–200 samples.
fn pulse_train(n: usize) -> Vec<u8> {
    let mut r = rng(7);
    let mut high = false;
    let runs = std::iter::from_fn(move || {
        high = !high;
        Some((5 + (r() % 196) as usize, high))
    });
    line(runs, n, 8)
}

/// Run a trigger over `data` like the engine: re-scan after every hit.
fn scan_all(t: &mut dyn Trigger, data: &[u8]) -> usize {
    let (mut base, mut hits) = (0usize, 0usize);
    while let Some((i, _)) = t.scan(&data[base..]) {
        base += i + 1;
        hits += 1;
    }
    hits
}

fn advanced_triggers(c: &mut Criterion) {
    let n = 1_000_000;
    let data = pulse_train(n);
    let mut g = c.benchmark_group("trigger-advanced");
    g.throughput(Throughput::Elements(n as u64));
    g.bench_function("PulseTrigger within 1M", |b| {
        b.iter(|| {
            let mut t = PulseTrigger::new(
                Polarity::Positive,
                WidthCondition::Within,
                50.0,
                60.0,
                128.0,
                4.0,
            );
            black_box(scan_all(&mut t, black_box(&data)))
        })
    });
    g.bench_function("RuntTrigger 1M", |b| {
        b.iter(|| {
            let mut t = RuntTrigger::new(Polarity::Positive, 80.0, 190.0, 4.0);
            black_box(scan_all(&mut t, black_box(&data)))
        })
    });
    g.bench_function("TimeoutTrigger 1M", |b| {
        b.iter(|| {
            let mut t = TimeoutTrigger::new(Polarity::Positive, 128.0, 4.0, 150.0);
            black_box(scan_all(&mut t, black_box(&data)))
        })
    });
    g.bench_function("SlopeTrigger 1M", |b| {
        b.iter(|| {
            let mut t = SlopeTrigger::new(Edge::Rising, 80.0, 170.0, SlopeCondition::Lt, 2.0);
            black_box(scan_all(&mut t, black_box(&data)))
        })
    });
    let mut out = vec![0u8; n];
    for reject in [Reject::Hf, Reject::Lf] {
        g.bench_function(format!("TriggerFilter {reject:?} 1M"), |b| {
            b.iter(|| {
                let mut f = TriggerFilter::new(reject, 10e6);
                f.process(black_box(&data), &mut out);
                black_box(out[n - 1])
            })
        });
    }
    g.finish();
}

/// 8N1 UART at 10 samples per bit, random bytes back to back.
fn uart_line(n: usize) -> Vec<u8> {
    let mut r = rng(3);
    let mut runs = Vec::new();
    while runs.len() * 10 < n {
        let v = r() as u8;
        runs.push((10, false));
        for k in 0..8 {
            runs.push((10, (v >> k) & 1 == 1));
        }
        runs.push((10, true));
    }
    line(runs.into_iter(), n, 4)
}

/// I²C writes at 12 samples per bit (3 per quarter clock).
fn i2c_lines(n: usize) -> [Vec<u8>; 2] {
    let mut r = rng(5);
    let mut steps: Vec<(usize, bool, bool)> = vec![(12, true, true)];
    while steps.iter().map(|s| s.0).sum::<usize>() < n {
        steps.extend([(3, true, true), (3, true, false), (3, false, false)]);
        let mut sda = false;
        for _ in 0..8 {
            let byte = r() as u8;
            for k in (0..9).rev() {
                let b = k > 0 && (byte >> (k - 1)) & 1 == 1;
                steps.extend([(3, false, sda), (3, false, b), (6, true, b)]);
                sda = b;
            }
        }
        steps.extend([
            (3, false, sda),
            (3, false, false),
            (3, true, false),
            (6, true, true),
        ]);
    }
    [
        line(steps.iter().map(|s| (s.0, s.1)), n, 6),
        line(steps.iter().map(|s| (s.0, s.2)), n, 7),
    ]
}

/// SPI mode 0, 8-bit words, 10 samples per clock, bursts of 16 words.
fn spi_lines(n: usize) -> [Vec<u8>; 2] {
    let mut r = rng(9);
    let mut steps: Vec<(usize, bool, bool)> = Vec::new();
    while steps.iter().map(|s| s.0).sum::<usize>() < n {
        steps.push((100, false, false));
        for _ in 0..16 {
            let w = r() as u8;
            for k in (0..8).rev() {
                let b = (w >> k) & 1 == 1;
                steps.extend([(5, false, b), (5, true, b)]);
            }
        }
    }
    [
        line(steps.iter().map(|s| (s.0, s.1)), n, 10),
        line(steps.iter().map(|s| (s.0, s.2)), n, 11),
    ]
}

/// Feed in 64 k blocks like the engine.
fn decode_all(d: &mut dyn Decoder, ch: [&[u8]; 2], out: &mut Vec<Annotation>) -> usize {
    d.reset();
    out.clear();
    const BLOCK: usize = 65_536;
    let n = ch[0].len();
    let mut i = 0;
    while i < n {
        let e = (i + BLOCK).min(n);
        let b = if ch[1].is_empty() {
            ch[1]
        } else {
            &ch[1][i..e]
        };
        d.feed([&ch[0][i..e], b], i as u64, out);
        i = e;
    }
    out.len()
}

fn decoders(c: &mut Criterion) {
    let n = 1_000_000;
    let mut out = Vec::with_capacity(200_000);
    let mut g = c.benchmark_group("decode");
    g.throughput(Throughput::Elements(n as u64));
    let uart = uart_line(n);
    let mut d = UartDecoder::new(UartConfig {
        channel: 0,
        samples_per_bit: 10.0,
        data_bits: 8,
        parity: Parity::None,
        stop_bits: 1.0,
        idle_low: false,
        threshold: 125.0,
    });
    g.bench_function("UART 8N1 1M samples (10/bit)", |b| {
        b.iter(|| black_box(decode_all(&mut d, [black_box(&uart), &[]], &mut out)))
    });
    let [scl, sda] = i2c_lines(n);
    let mut d = I2cDecoder::new(I2cConfig {
        scl: 0,
        sda: 1,
        threshold: [125.0; 2],
    });
    g.bench_function("I2C 1M samples x2 (12/bit)", |b| {
        b.iter(|| black_box(decode_all(&mut d, [black_box(&scl), &sda], &mut out)))
    });
    let [clk, dat] = spi_lines(n);
    let mut d = SpiDecoder::new(SpiConfig {
        clk: 0,
        data: 1,
        cpol: false,
        cpha: false,
        bits: 8,
        msb_first: true,
        gap_samples: 50.0,
        threshold: [125.0; 2],
    });
    g.bench_function("SPI 1M samples x2 (10/clock)", |b| {
        b.iter(|| black_box(decode_all(&mut d, [black_box(&clk), &dat], &mut out)))
    });
    g.finish();
}

fn analysis(c: &mut Criterion) {
    let l = lut();
    let mut g = c.benchmark_group("analysis");
    let n = 65_536;
    let x: Vec<f32> = raw_sine(n, 1000.3).iter().map(|&r| l.volts(r)).collect();
    g.throughput(Throughput::Elements(n as u64));
    g.bench_function("harmonics 64k (THD/SNR/SINAD)", |b| {
        b.iter(|| black_box(harmonics(black_box(&x), 1e6)))
    });
    let n = 1_000_000;
    let nrz: Vec<f32> = uart_line(n).iter().map(|&r| l.volts(r)).collect();
    let mid = 0.5 * (l.volts(50) + l.volts(200));
    g.throughput(Throughput::Elements(n as u64));
    g.bench_function("recover_bit_rate 1M", |b| {
        b.iter(|| black_box(recover_bit_rate(black_box(&nrz), 1e-6, mid)))
    });
    let mut eye = EyeDiagram::new(COLUMNS, 256, l.volts(0), l.volts(255));
    g.bench_function(
        format!("EyeDiagram::add 1M ({COLUMNS} columns, 10 samples/UI)"),
        |b| b.iter(|| eye.add(black_box(&nrz), 1e-6, 100_000.0)),
    );
    g.finish();
}

criterion_group!(
    benches,
    decimation,
    trigger,
    advanced_triggers,
    fft,
    measurements,
    decoders,
    analysis
);
criterion_main!(benches);
