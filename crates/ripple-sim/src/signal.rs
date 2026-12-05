//! Signal models and the per-channel sample generator.
//!
//! The generator runs a 64-bit phase accumulator (2^64 = one period) per
//! channel and works in ADC counts, so the hot loop is a table lookup or a
//! compare, a multiply-add, an xorshift for noise and a clamp. No
//! transcendental functions and no allocation per sample.

use std::sync::OnceLock;

/// Waveform shape. Levels are set by `Signal::amplitude` and `Signal::offset`.
#[derive(Debug, Clone, PartialEq)]
pub enum Waveform {
    /// `offset + amplitude * sin`.
    Sine,
    /// `offset ± amplitude`, high for the first `duty` (0..1) of each period.
    Square { duty: f32 },
    /// `offset ± amplitude`, linear ramps.
    Triangle,
    /// Rising ramp from `offset - amplitude` to `offset + amplitude`.
    Sawtooth,
    /// Constant `offset`; amplitude and frequency are ignored.
    Dc,
    /// Gaussian noise of RMS `amplitude` around `offset`.
    Noise,
    /// Unipolar pulses from `offset` up to `offset + amplitude`, high for
    /// `duty` of each period. Every `glitch_every`-th period also has a
    /// narrow full-height glitch in its low part; every `runt_every`-th pulse
    /// only reaches half height. 0 disables either.
    PulseTrain {
        duty: f32,
        glitch_every: u32,
        runt_every: u32,
    },
    /// 8N1 UART frames at `baud`, LSB first, idle high: mark is
    /// `offset + amplitude`, space is `offset`. `text` repeats with a short
    /// idle gap; `frequency` is ignored.
    Uart { baud: u32, text: String },
    /// Amplitude-modulated sine: `offset + amplitude * (1 + depth * sin(2π
    /// mod_hz t)) * sin(2π frequency t)`; the peak is `amplitude * (1 + depth)`.
    AmSine { mod_hz: f64, depth: f32 },
}

/// One channel's input signal, in volts at the BNC input.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    pub waveform: Waveform,
    /// Peak amplitude in volts (RMS for `Noise`).
    pub amplitude: f32,
    /// Hz.
    pub frequency: f64,
    /// DC offset in volts.
    pub offset: f32,
    /// Additive Gaussian noise, volts RMS.
    pub noise: f32,
}

impl Signal {
    fn new(waveform: Waveform, frequency: f64, amplitude: f32) -> Signal {
        Signal {
            waveform,
            amplitude,
            frequency,
            offset: 0.0,
            noise: 0.0,
        }
    }

    pub fn sine(frequency: f64, amplitude: f32) -> Signal {
        Signal::new(Waveform::Sine, frequency, amplitude)
    }

    pub fn square(frequency: f64, amplitude: f32, duty: f32) -> Signal {
        Signal::new(Waveform::Square { duty }, frequency, amplitude)
    }

    pub fn triangle(frequency: f64, amplitude: f32) -> Signal {
        Signal::new(Waveform::Triangle, frequency, amplitude)
    }

    pub fn sawtooth(frequency: f64, amplitude: f32) -> Signal {
        Signal::new(Waveform::Sawtooth, frequency, amplitude)
    }

    pub fn dc(volts: f32) -> Signal {
        Signal::new(Waveform::Dc, 0.0, 0.0).with_offset(volts)
    }

    pub fn noise(rms: f32) -> Signal {
        Signal::new(Waveform::Noise, 0.0, rms)
    }

    pub fn pulse_train(
        frequency: f64,
        amplitude: f32,
        duty: f32,
        glitch_every: u32,
        runt_every: u32,
    ) -> Signal {
        Signal::new(
            Waveform::PulseTrain {
                duty,
                glitch_every,
                runt_every,
            },
            frequency,
            amplitude,
        )
    }

    pub fn uart(baud: u32, amplitude: f32, text: impl Into<String>) -> Signal {
        Signal::new(
            Waveform::Uart {
                baud,
                text: text.into(),
            },
            0.0,
            amplitude,
        )
    }

    pub fn am_sine(frequency: f64, amplitude: f32, mod_hz: f64, depth: f32) -> Signal {
        Signal::new(Waveform::AmSine { mod_hz, depth }, frequency, amplitude)
    }

    pub fn with_offset(mut self, volts: f32) -> Signal {
        self.offset = volts;
        self
    }

    pub fn with_noise(mut self, volts_rms: f32) -> Signal {
        self.noise = volts_rms;
        self
    }

    /// The scope's calibration output: a 0–2 V square at `hz`, 50 % duty.
    pub fn calibration_output(hz: u32) -> Signal {
        Signal::square(f64::from(hz), 1.0, 0.5).with_offset(1.0)
    }
}

const SINE_BITS: u32 = 12;
const SINE_LEN: usize = 1 << SINE_BITS;

fn sine_table() -> &'static [f32; SINE_LEN] {
    static TABLE: OnceLock<Box<[f32; SINE_LEN]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = Box::new([0.0f32; SINE_LEN]);
        for (i, v) in t.iter_mut().enumerate() {
            *v = (i as f64 * std::f64::consts::TAU / SINE_LEN as f64).sin() as f32;
        }
        t
    })
}

/// Phase increment per sample for `hz` at `rate` (2^64 = one period).
fn phase_inc(hz: f64, rate: f64) -> u64 {
    let frac = (hz / rate).abs().fract();
    (frac * 18_446_744_073_709_551_616.0) as u64
}

/// Phase as a fraction of a period, 0..1.
#[inline]
fn frac(phase: u64) -> f32 {
    (phase >> 40) as f32 * (1.0 / 16_777_216.0)
}

/// Waveform shapes as constants, so the generator loop is monomorphised
/// per shape (`Gen::fill`) and has no per-sample dispatch.
mod shape {
    pub const SINE: u8 = 0;
    pub const SQUARE: u8 = 1;
    pub const TRIANGLE: u8 = 2;
    pub const SAWTOOTH: u8 = 3;
    pub const DC: u8 = 4;
    pub const NOISE: u8 = 5;
    pub const PULSE: u8 = 6;
    pub const UART: u8 = 7;
    pub const AM: u8 = 8;
}

/// Generates one channel's raw codes.
pub(crate) struct Gen {
    signal: Signal,
    shape: u8,
    sine: &'static [f32; SINE_LEN],
    phase: u64,
    inc: u64,
    mod_phase: u64,
    mod_inc: u64,
    /// Counts for `offset` (including the fake calibration error).
    base: f32,
    /// Counts per `amplitude`.
    amp: f32,
    depth: f32,
    /// Counts RMS of additive noise.
    noise: f32,
    duty_thr: u64,
    glitch: (u64, u64),
    glitch_every: u64,
    runt_every: u64,
    period: u64,
    bits: Vec<u8>,
    bit_pos: u64,
    bit_inc: u64,
    bit_wrap: u64,
    rng: u64,
}

impl Gen {
    pub(crate) fn new(signal: Signal, seed: u64) -> Gen {
        let mut g = Gen {
            signal: Signal::dc(0.0),
            shape: shape::DC,
            sine: sine_table(),
            phase: 0,
            inc: 0,
            mod_phase: 0,
            mod_inc: 0,
            base: 128.0,
            amp: 0.0,
            depth: 0.0,
            noise: 0.0,
            duty_thr: 0,
            glitch: (0, 0),
            glitch_every: 0,
            runt_every: 0,
            period: 0,
            bits: Vec::new(),
            bit_pos: 0,
            bit_inc: 0,
            bit_wrap: 0,
            // xorshift must not start at 0.
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
        };
        g.set_signal(signal);
        g
    }

    pub(crate) fn signal(&self) -> &Signal {
        &self.signal
    }

    /// Change the signal; call `tune` afterwards.
    pub(crate) fn set_signal(&mut self, signal: Signal) {
        self.shape = match &signal.waveform {
            Waveform::Sine => shape::SINE,
            Waveform::Square { .. } => shape::SQUARE,
            Waveform::Triangle => shape::TRIANGLE,
            Waveform::Sawtooth => shape::SAWTOOTH,
            Waveform::Dc => shape::DC,
            Waveform::Noise => shape::NOISE,
            Waveform::PulseTrain { .. } => shape::PULSE,
            Waveform::Uart { .. } => shape::UART,
            Waveform::AmSine { .. } => shape::AM,
        };
        self.bits.clear();
        if let Waveform::Uart { text, .. } = &signal.waveform {
            self.bits = uart_bits(text.as_bytes());
        }
        self.bit_pos = 0;
        self.signal = signal;
    }

    /// Recompute the per-sample constants for a sample rate and the ADC
    /// transfer `code = zero + volts * counts_per_volt`. Phases are kept.
    pub(crate) fn tune(&mut self, rate_hz: u32, zero: f32, counts_per_volt: f32) {
        let rate = f64::from(rate_hz.max(1));
        let s = &self.signal;
        self.inc = phase_inc(s.frequency, rate);
        self.base = zero + s.offset * counts_per_volt;
        self.amp = s.amplitude * counts_per_volt;
        self.noise = s.noise * counts_per_volt;
        self.depth = 0.0;
        self.mod_inc = 0;
        self.glitch_every = 0;
        self.runt_every = 0;
        self.duty_thr = 0;
        let thr =
            |duty: f32| (f64::from(duty.clamp(0.0, 1.0)) * 18_446_744_073_709_551_615.0) as u64;
        match &s.waveform {
            Waveform::Square { duty } => self.duty_thr = thr(*duty),
            Waveform::PulseTrain {
                duty,
                glitch_every,
                runt_every,
            } => {
                let duty = duty.clamp(0.0, 0.9);
                self.duty_thr = thr(duty);
                self.glitch_every = u64::from(*glitch_every);
                self.runt_every = u64::from(*runt_every);
                // A glitch 1/50 period wide (at least 1.5 samples) centred in
                // the low part.
                let width = (u64::MAX / 50).max(self.inc.saturating_mul(3) / 2);
                let mid = thr(duty + (1.0 - duty) / 2.0);
                let start = mid.saturating_sub(width / 2).max(self.duty_thr);
                self.glitch = (start, start.saturating_add(width));
            }
            Waveform::Uart { baud, .. } => {
                let per_sample = f64::from(*baud) / rate;
                self.bit_inc = (per_sample * 4_294_967_296.0) as u64;
                self.bit_wrap = (self.bits.len() as u64) << 32;
                if self.bit_wrap > 0 {
                    self.bit_pos %= self.bit_wrap;
                }
            }
            Waveform::AmSine { mod_hz, depth } => {
                self.mod_inc = phase_inc(*mod_hz, rate);
                self.depth = *depth;
            }
            _ => {}
        }
    }

    #[inline]
    fn gauss(&mut self) -> f32 {
        // xorshift64, then the sum of four 16-bit uniforms (Irwin–Hall),
        // scaled to unit variance: close enough to Gaussian for a scope.
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        let s = (x & 0xFFFF) + ((x >> 16) & 0xFFFF) + ((x >> 32) & 0xFFFF) + (x >> 48);
        (s as f32 - 131_070.0) * (1.732_050_8 / 65_535.0)
    }

    /// Next sample in counts (before noise and clamping).
    #[inline]
    fn level<const S: u8>(&mut self) -> f32 {
        let p = self.phase;
        match S {
            shape::SINE => self.base + self.amp * self.sine[(p >> (64 - SINE_BITS)) as usize],
            shape::SQUARE => {
                if p < self.duty_thr {
                    self.base + self.amp
                } else {
                    self.base - self.amp
                }
            }
            shape::TRIANGLE => self.base + self.amp * (1.0 - 4.0 * (frac(p) - 0.5).abs()),
            shape::SAWTOOTH => self.base + self.amp * (2.0 * frac(p) - 1.0),
            shape::DC => self.base,
            shape::NOISE => self.base + self.amp * self.gauss(),
            shape::PULSE => {
                if p < self.duty_thr {
                    let runt = self.runt_every > 0 && self.period % self.runt_every == 0;
                    self.base + if runt { 0.5 * self.amp } else { self.amp }
                } else if self.glitch_every > 0
                    && self.period % self.glitch_every == self.glitch_every / 2
                    && p >= self.glitch.0
                    && p < self.glitch.1
                {
                    self.base + self.amp
                } else {
                    self.base
                }
            }
            shape::UART => {
                let bit = self
                    .bits
                    .get((self.bit_pos >> 32) as usize)
                    .copied()
                    .unwrap_or(1);
                self.bit_pos += self.bit_inc;
                if self.bit_pos >= self.bit_wrap {
                    self.bit_pos = self.bit_pos.checked_rem(self.bit_wrap).unwrap_or(0);
                }
                self.base + self.amp * f32::from(bit)
            }
            shape::AM => {
                let m = self.sine[(self.mod_phase >> (64 - SINE_BITS)) as usize];
                self.mod_phase = self.mod_phase.wrapping_add(self.mod_inc);
                let c = self.sine[(p >> (64 - SINE_BITS)) as usize];
                self.base + self.amp * (1.0 + self.depth * m) * c
            }
            _ => self.base,
        }
    }

    #[inline(always)]
    fn next_code<const S: u8, const NOISE: bool>(&mut self) -> u8 {
        let mut v = self.level::<S>();
        let (p, wrapped) = self.phase.overflowing_add(self.inc);
        self.phase = p;
        self.period += u64::from(wrapped);
        if NOISE {
            v += self.noise * self.gauss();
        }
        // Round, and clip like the ADC does. `as` saturates (NaN → 0).
        (v + 0.5).clamp(0.0, 255.0) as u8
    }

    fn run<const S: u8, const NOISE: bool>(
        &mut self,
        buf: &mut [u8],
        offset: usize,
        stride: usize,
    ) {
        if stride <= 1 {
            for b in buf.iter_mut() {
                *b = self.next_code::<S, NOISE>();
            }
        } else {
            for frame in buf.chunks_exact_mut(stride) {
                frame[offset] = self.next_code::<S, NOISE>();
            }
        }
    }

    fn run_shape<const S: u8>(&mut self, buf: &mut [u8], offset: usize, stride: usize) {
        if self.noise != 0.0 {
            self.run::<S, true>(buf, offset, stride);
        } else {
            self.run::<S, false>(buf, offset, stride);
        }
    }

    /// Write samples to `buf[offset]`, `buf[offset + stride]`, ...
    pub(crate) fn fill(&mut self, buf: &mut [u8], offset: usize, stride: usize) {
        match self.shape {
            shape::SINE => self.run_shape::<{ shape::SINE }>(buf, offset, stride),
            shape::SQUARE => self.run_shape::<{ shape::SQUARE }>(buf, offset, stride),
            shape::TRIANGLE => self.run_shape::<{ shape::TRIANGLE }>(buf, offset, stride),
            shape::SAWTOOTH => self.run_shape::<{ shape::SAWTOOTH }>(buf, offset, stride),
            shape::NOISE => self.run_shape::<{ shape::NOISE }>(buf, offset, stride),
            shape::PULSE => self.run_shape::<{ shape::PULSE }>(buf, offset, stride),
            shape::UART => self.run_shape::<{ shape::UART }>(buf, offset, stride),
            shape::AM => self.run_shape::<{ shape::AM }>(buf, offset, stride),
            _ => self.run_shape::<{ shape::DC }>(buf, offset, stride),
        }
    }

    /// Advance as if `n` samples had been generated (lost samples).
    pub(crate) fn skip(&mut self, n: u64) {
        let total = u128::from(self.phase) + u128::from(self.inc) * u128::from(n);
        self.phase = total as u64;
        self.period = self.period.wrapping_add((total >> 64) as u64);
        self.mod_phase = self.mod_phase.wrapping_add(self.mod_inc.wrapping_mul(n));
        if self.bit_wrap > 0 {
            let pos = u128::from(self.bit_pos) + u128::from(self.bit_inc) * u128::from(n);
            self.bit_pos = (pos % u128::from(self.bit_wrap)) as u64;
        }
    }
}

/// Line levels (1 = mark) for 8N1 frames of `text`: two idle bits between
/// bytes and twenty after the message.
fn uart_bits(text: &[u8]) -> Vec<u8> {
    let mut bits = Vec::with_capacity(text.len() * 12 + 20);
    for &byte in text {
        bits.push(0); // start
        for k in 0..8 {
            bits.push((byte >> k) & 1);
        }
        bits.extend_from_slice(&[1, 1, 1]); // stop + idle
    }
    bits.extend(std::iter::repeat_n(1, 20));
    bits
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn codes(signal: Signal, rate: u32, n: usize) -> Vec<u8> {
        let mut g = Gen::new(signal, 1);
        g.tune(rate, 128.0, 25.0);
        let mut buf = vec![0; n];
        g.fill(&mut buf, 0, 1);
        buf
    }

    #[test]
    fn sine_levels() {
        let c = codes(Signal::sine(1000.0, 2.0), 1_000_000, 1000);
        assert_eq!(*c.iter().max().unwrap(), 178);
        assert_eq!(*c.iter().min().unwrap(), 78);
        assert_eq!(c[0], 128);
        assert_eq!(c[250], 178);
    }

    #[test]
    fn square_duty_and_clipping() {
        let c = codes(Signal::square(1000.0, 1.0, 0.25), 100_000, 100);
        assert_eq!(c.iter().filter(|&&v| v == 153).count(), 25);
        assert_eq!(c.iter().filter(|&&v| v == 103).count(), 75);
        let clip = codes(Signal::square(1000.0, 8.0, 0.5), 100_000, 100);
        assert!(clip.iter().all(|&v| v == 0 || v == 255));
    }

    #[test]
    fn triangle_and_saw() {
        let t = codes(Signal::triangle(1000.0, 1.0), 1_000_000, 1000);
        assert_eq!(t[0], 103);
        assert_eq!(t[500], 153);
        let s = codes(Signal::sawtooth(1000.0, 1.0), 1_000_000, 1000);
        assert_eq!(s[0], 103);
        assert!(s[999] >= 152);
    }

    #[test]
    fn noise_rms() {
        let c = codes(Signal::noise(1.0), 1_000_000, 100_000);
        let mean = c.iter().map(|&v| f64::from(v)).sum::<f64>() / c.len() as f64;
        let var = c
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / c.len() as f64;
        assert!((mean - 128.0).abs() < 0.3, "mean {mean}");
        assert!((var.sqrt() - 25.0).abs() < 0.5, "rms {}", var.sqrt());
    }

    #[test]
    fn uart_frames() {
        // 1 sample per bit: the stream is exactly the bit pattern.
        let c = codes(Signal::uart(100_000, 2.0, "A"), 100_000, 32);
        let bits: Vec<u8> = c.iter().map(|&v| u8::from(v > 150)).collect();
        // start, 0x41 LSB first, stop, idle
        assert_eq!(&bits[..12], &[0, 1, 0, 0, 0, 0, 0, 1, 0, 1, 1, 1]);
        assert!(bits[12..].iter().all(|&b| b == 1));
    }

    #[test]
    fn pulse_train_glitches_and_runts() {
        let c = codes(
            Signal::pulse_train(1000.0, 2.0, 0.3, 4, 5),
            1_000_000,
            20_000,
        );
        let high = c.iter().filter(|&&v| v == 178).count();
        let runt = c.iter().filter(|&&v| v == 153).count();
        // ±1 sample per pulse from phase rounding.
        assert!((4 * 300 - 4..=4 * 300 + 4).contains(&runt), "runt {runt}");
        // 16 normal pulses of 300 + 5 glitches of 20 samples.
        assert!(
            (high as i64 - (16 * 300 + 5 * 20)).abs() <= 21,
            "high {high}"
        );
    }

    #[test]
    fn am_envelope() {
        let c = codes(
            Signal::am_sine(10_000.0, 1.0, 100.0, 0.5),
            1_000_000,
            10_000,
        );
        let max = *c.iter().max().unwrap();
        assert!((165..=166).contains(&max), "max {max}"); // 128 + 37.5
    }

    #[test]
    fn skip_matches_generation() {
        for sig in [
            Signal::sine(1234.5, 1.0),
            Signal::uart(9600, 1.0, "hi"),
            Signal::am_sine(5000.0, 1.0, 50.0, 0.3),
        ] {
            let mut a = Gen::new(sig.clone(), 1);
            let mut b = Gen::new(sig, 1);
            a.tune(1_000_000, 128.0, 25.0);
            b.tune(1_000_000, 128.0, 25.0);
            let mut buf = vec![0; 777];
            a.fill(&mut buf, 0, 1);
            b.skip(777);
            let (mut x, mut y) = (vec![0; 100], vec![0; 100]);
            a.fill(&mut x, 0, 1);
            b.fill(&mut y, 0, 1);
            assert_eq!(x, y);
        }
    }
}
