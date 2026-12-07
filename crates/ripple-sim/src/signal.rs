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
    /// A repeating digital pattern: `levels[k]` (0 or 1) for slot `k`, at
    /// `rate` slots per second; 0 is `offset`, 1 is `offset + amplitude`.
    /// `frequency` is ignored. Used for I²C and SPI bus traffic
    /// ([`Signal::i2c`], [`Signal::spi`]): two patterns of the same length
    /// and rate set on both channels together stay phase-locked.
    Pattern { rate: f64, levels: Vec<u8> },
    /// One period of an arbitrary waveform in volts, [`TABLE_LEN`] points,
    /// interpolated; `offset` is added, `amplitude` ignored. Used for the
    /// component tester ([`crate::curve`]): tables of the same frequency set
    /// on both channels together stay phase-locked.
    Table { volts: std::sync::Arc<[f32]> },
}

/// Points per period of a [`Waveform::Table`].
pub const TABLE_LEN: usize = 1 << TABLE_BITS;
const TABLE_BITS: u32 = 13;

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
    /// Start phase of the periodic waveforms, degrees (applied when the
    /// signal is set, so two channels set together keep this offset).
    pub phase: f32,
}

impl Signal {
    fn new(waveform: Waveform, frequency: f64, amplitude: f32) -> Signal {
        Signal {
            waveform,
            amplitude,
            frequency,
            offset: 0.0,
            noise: 0.0,
            phase: 0.0,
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

    /// One period of `volts` (resampled to [`TABLE_LEN`] points), repeated
    /// at `frequency`.
    pub fn table(frequency: f64, volts: &[f32]) -> Signal {
        let n = volts.len().max(1);
        let t: Vec<f32> = (0..TABLE_LEN)
            .map(|k| volts.get(k * n / TABLE_LEN).copied().unwrap_or(0.0))
            .collect();
        Signal::new(Waveform::Table { volts: t.into() }, frequency, 1.0)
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

    /// Start phase in degrees (e.g. `Signal::sine(f, a).with_phase(90.0)`
    /// starts at the positive peak).
    pub fn with_phase(mut self, degrees: f32) -> Signal {
        self.phase = degrees;
        self
    }

    /// A repeating 0/1 pattern at `rate` slots per second.
    pub fn pattern(rate: f64, amplitude: f32, levels: Vec<u8>) -> Signal {
        Signal::new(Waveform::Pattern { rate, levels }, 0.0, amplitude)
    }

    /// I²C traffic, `[SCL, SDA]`, 0 V to `amplitude`: a write of `data` to
    /// the 7-bit `address`, then a one-byte read from it (the byte read is
    /// `!data[0]`, answered with NACK), then 8 idle clocks; repeated. Every
    /// other byte is ACKed. SDA changes a quarter clock into the SCL low
    /// phase, so set the two signals on both channels in the same batch of
    /// commands to keep them phase-locked.
    pub fn i2c(clock_hz: f64, amplitude: f32, address: u8, data: &[u8]) -> [Signal; 2] {
        let mut b = I2cPattern::default();
        b.idle(4);
        b.start();
        b.byte((address & 0x7F) << 1, false);
        for &d in data {
            b.byte(d, false);
        }
        b.stop();
        b.idle(2);
        b.start();
        b.byte(((address & 0x7F) << 1) | 1, false);
        b.byte(!data.first().copied().unwrap_or(0), true);
        b.stop();
        b.idle(8);
        let rate = 4.0 * clock_hz;
        [
            Signal::pattern(rate, amplitude, b.scl),
            Signal::pattern(rate, amplitude, b.sda),
        ]
    }

    /// SPI traffic, `[CLK, DATA]`, 0 V to `amplitude`: each of `words`
    /// (`bits` wide, MSB or LSB first) in the given mode, separated by 4
    /// idle clock periods, then 16 idle clocks; repeated. Without chip
    /// select the decoder frames words by idle gaps, so its gap setting must
    /// be below 4 clock periods (and above one).
    pub fn spi(
        clock_hz: f64,
        amplitude: f32,
        cpol: bool,
        cpha: bool,
        bits: u32,
        msb_first: bool,
        words: &[u32],
    ) -> [Signal; 2] {
        let bits = bits.clamp(1, 32);
        let (mut clk, mut dat) = (Vec::new(), Vec::new());
        let mut push = |c: bool, d: bool, n: usize| {
            for _ in 0..n {
                clk.push(u8::from(c));
                dat.push(u8::from(d));
            }
        };
        // Two slots per clock period.
        push(cpol, false, 8);
        let mut last = false;
        for &w in words {
            for k in 0..bits {
                let pos = if msb_first { bits - 1 - k } else { k };
                let b = (w >> pos) & 1 == 1;
                if cpha {
                    push(!cpol, b, 1);
                    push(cpol, b, 1);
                } else {
                    push(cpol, b, 1);
                    push(!cpol, b, 1);
                }
                last = b;
            }
            push(cpol, last, 8);
        }
        push(cpol, last, 24);
        let rate = 2.0 * clock_hz;
        [
            Signal::pattern(rate, amplitude, clk),
            Signal::pattern(rate, amplitude, dat),
        ]
    }

    /// The scope's calibration output: a 0–2 V square at `hz`, 50 % duty.
    pub fn calibration_output(hz: u32) -> Signal {
        Signal::square(f64::from(hz), 1.0, 0.5).with_offset(1.0)
    }
}

/// Builds I²C line patterns at four slots per SCL period.
#[derive(Default)]
struct I2cPattern {
    scl: Vec<u8>,
    sda: Vec<u8>,
}

impl I2cPattern {
    fn put(&mut self, scl: bool, sda: bool, slots: usize) {
        for _ in 0..slots {
            self.scl.push(u8::from(scl));
            self.sda.push(u8::from(sda));
        }
    }

    fn sda(&self) -> bool {
        self.sda.last().is_none_or(|&v| v == 1)
    }

    fn idle(&mut self, clocks: usize) {
        self.put(true, true, 4 * clocks);
    }

    /// SDA falls while SCL is high, then SCL falls.
    fn start(&mut self) {
        if !self.sda() {
            self.put(false, true, 1);
        }
        self.put(true, true, 1);
        self.put(true, false, 1);
        self.put(false, false, 1);
    }

    /// SDA changes a quarter into the low phase; SCL high for half a clock.
    fn bit(&mut self, b: bool) {
        let prev = self.sda();
        self.put(false, prev, 1);
        self.put(false, b, 1);
        self.put(true, b, 2);
    }

    fn byte(&mut self, v: u8, nack: bool) {
        for k in (0..8).rev() {
            self.bit((v >> k) & 1 == 1);
        }
        self.bit(nack);
    }

    /// SDA rises while SCL is high.
    fn stop(&mut self) {
        let prev = self.sda();
        self.put(false, prev, 1);
        self.put(false, false, 1);
        self.put(true, false, 1);
        self.put(true, true, 1);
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
    /// Bit table at a fixed slot rate (UART and `Pattern`).
    pub const UART: u8 = 7;
    pub const AM: u8 = 8;
    pub const TABLE: u8 = 9;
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
    /// `Table`: counts per point, plus the first point again at the end.
    tab: Vec<f32>,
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
            tab: Vec::new(),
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
            Waveform::Pattern { .. } => shape::UART,
            Waveform::Table { .. } => shape::TABLE,
        };
        self.bits.clear();
        match &signal.waveform {
            Waveform::Uart { text, .. } => self.bits = uart_bits(text.as_bytes()),
            Waveform::Pattern { levels, .. } => {
                self.bits.extend(levels.iter().map(|&v| u8::from(v != 0)));
            }
            _ => {}
        }
        self.bit_pos = 0;
        // Start every waveform at its configured phase, so channels set
        // together have a defined phase relation.
        self.phase = (f64::from(signal.phase).rem_euclid(360.0) / 360.0
            * 18_446_744_073_709_551_616.0) as u64;
        self.mod_phase = 0;
        self.period = 0;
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
            Waveform::Uart { .. } | Waveform::Pattern { .. } => {
                let slots_per_sec = match &s.waveform {
                    Waveform::Uart { baud, .. } => f64::from(*baud),
                    Waveform::Pattern { rate, .. } => rate.max(0.0),
                    _ => 0.0,
                };
                let per_sample = slots_per_sec / rate;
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
            Waveform::Table { volts } => {
                self.tab.clear();
                let base = self.base;
                let cpv = counts_per_volt;
                self.tab.extend(volts.iter().map(|v| base + v * cpv));
                self.tab.resize(TABLE_LEN, base);
                let first = self.tab[0];
                self.tab.push(first);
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
            shape::TABLE => {
                let i = (p >> (64 - TABLE_BITS)) as usize;
                let f = ((p << TABLE_BITS) >> 40) as f32 * (1.0 / 16_777_216.0);
                match (self.tab.get(i), self.tab.get(i + 1)) {
                    (Some(&a), Some(&b)) => a + (b - a) * f,
                    _ => self.base,
                }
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
            shape::TABLE => self.run_shape::<{ shape::TABLE }>(buf, offset, stride),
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
            Signal::i2c(100_000.0, 1.0, 0x50, &[1, 2])[1].clone(),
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

    /// Both channels' logic levels for a signal pair, generated in
    /// lock-step, interleaved in uneven blocks like the simulator.
    fn pair(sigs: [Signal; 2], rate: u32, n: usize) -> [Vec<bool>; 2] {
        let [a, b] = sigs;
        let mut ga = Gen::new(a, 1);
        let mut gb = Gen::new(b, 2);
        ga.tune(rate, 128.0, 25.0);
        gb.tune(rate, 128.0, 25.0);
        let mut buf = vec![0u8; 2 * n];
        for chunk in buf.chunks_mut(2 * 777) {
            ga.fill(chunk, 0, 2);
            gb.fill(chunk, 1, 2);
        }
        let level = |k: usize| -> Vec<bool> { buf.chunks(2).map(|f| f[k] > 140).collect() };
        [level(0), level(1)]
    }

    #[test]
    fn i2c_traffic_is_phase_locked() {
        // 100 kHz SCL at 1 MS/s: 10 samples per bit.
        let sigs = Signal::i2c(100_000.0, 1.0, 0x50, &[0xA5, 0x3C]);
        let [scl, sda] = pair(sigs, 1_000_000, 2000);
        let (mut bytes, mut acks, mut events) = (Vec::new(), Vec::new(), Vec::new());
        let (mut byte, mut bits) = (0u32, 0);
        for k in 1..scl.len() {
            if scl[k] && scl[k - 1] && sda[k] != sda[k - 1] {
                events.push(if sda[k] { 'P' } else { 'S' });
                bits = 0;
                byte = 0;
            } else if scl[k] && !scl[k - 1] {
                if bits < 8 {
                    byte = (byte << 1) | u32::from(sda[k]);
                    bits += 1;
                } else {
                    bytes.push(byte);
                    acks.push(!sda[k]);
                    bits = 0;
                    byte = 0;
                }
            }
        }
        assert_eq!(&bytes[..5], &[0xA0, 0xA5, 0x3C, 0xA1, u32::from(!0xA5u8)]);
        assert_eq!(&acks[..5], &[true, true, true, true, false]);
        assert_eq!(&events[..4], &['S', 'P', 'S', 'P']);
    }

    #[test]
    fn spi_traffic_all_modes() {
        for mode in 0..4u8 {
            let (cpol, cpha) = (mode & 2 != 0, mode & 1 != 0);
            for msb in [true, false] {
                let words = [0x5A3u32, 0x0F1, 0xFFF];
                let sigs = Signal::spi(100_000.0, 1.0, cpol, cpha, 12, msb, &words);
                let [clk, dat] = pair(sigs, 1_000_000, 1200);
                // Sample on the mode's sampling edge; words of 12 bits.
                let sample_rising = cpol == cpha;
                let mut got = Vec::new();
                let (mut w, mut n) = (0u32, 0);
                for k in 1..clk.len() {
                    if clk[k] != clk[k - 1] && clk[k] == sample_rising {
                        let b = u32::from(dat[k]);
                        w = if msb { (w << 1) | b } else { w | (b << n) };
                        n += 1;
                        if n == 12 {
                            got.push(w);
                            w = 0;
                            n = 0;
                        }
                    }
                }
                assert_eq!(&got[..3], &words, "mode {mode} msb {msb}");
                assert_eq!(clk[0], cpol, "clock idles at CPOL");
            }
        }
    }

    #[test]
    fn phase_offset() {
        let c = codes(Signal::sine(1000.0, 2.0).with_phase(90.0), 1_000_000, 10);
        assert_eq!(c[0], 178);
        let mut ga = Gen::new(Signal::sine(1000.0, 2.0), 1);
        let mut gb = Gen::new(Signal::sine(1000.0, 2.0).with_phase(-90.0), 1);
        ga.tune(1_000_000, 128.0, 25.0);
        gb.tune(1_000_000, 128.0, 25.0);
        let (mut x, mut y) = (vec![0u8; 2000], vec![0u8; 2000]);
        ga.fill(&mut x, 0, 1);
        gb.fill(&mut y, 0, 1);
        // b lags a by a quarter period (250 samples).
        assert_eq!(&y[250..1250], &x[..1000]);
    }
}
