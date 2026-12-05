//! Hot-path benchmarks. Results are recorded in `docs/decisions/dsp.md`.
//! Run with `cargo bench -p ripple-dsp`.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use ripple_core::trigger::{Edge, EdgeTrigger};
use ripple_core::{Gain, GainCalibration, VoltLut};
use ripple_dsp::decimate::{Interpolation, minmax_f32, minmax_u8, trace_u8};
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

criterion_group!(benches, decimation, trigger, fft, measurements);
criterion_main!(benches);
