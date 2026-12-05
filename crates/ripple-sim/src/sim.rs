//! A simulated Hantek 6022BE.

use crate::pacer::{Grant, Pacer};
use crate::signal::{Gen, Signal};
use crossbeam_channel::{Receiver, Sender};
use ripple_core::hw::RAW_ZERO;
use ripple_core::{
    Calibration, Device, DeviceConfig, DeviceError, DeviceInfo, DeviceKind, GainCalibration,
};
use std::time::Duration;

/// A fake calibration error per hardware gain (indexed by `Gain::index()`),
/// so the calibration wizard has something to correct.
///
/// The simulated ADC produces `code = 128 + offset + volts * 25 * gain_factor * gain`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalError {
    /// Zero error in ADC codes.
    pub offset: [f32; 4],
    /// Gain error as a multiplier (1.0 = none).
    pub gain: [f32; 4],
}

impl Default for CalError {
    fn default() -> Self {
        CalError {
            offset: [0.0; 4],
            gain: [1.0; 4],
        }
    }
}

impl CalError {
    /// The same error at every gain.
    pub fn uniform(offset: f32, gain: f32) -> CalError {
        CalError {
            offset: [offset; 4],
            gain: [gain; 4],
        }
    }
}

/// Runtime control of a `Simulator`, sent through a `SimHandle`. Applied at
/// the start of the next `read` (or `configure` / `start`).
#[derive(Debug, Clone, PartialEq)]
pub enum SimCommand {
    SetSignal {
        channel: usize,
        signal: Signal,
    },
    /// Both channels at once, starting in step (phase-locked pairs such as
    /// [`crate::curve::curve_tracer`]).
    SetSignals(Box<[Signal; 2]>),
    /// Connect the channel's probe to the calibration output (a 0–2 V
    /// square at the configured `cal_output` frequency) instead of its signal.
    ProbeOnCalOutput {
        channel: usize,
        on: bool,
    },
    SetCalError {
        channel: usize,
        error: CalError,
    },
    /// Every call fails with `Disconnected` until `reconnect`.
    Disconnect,
    /// The next `read` reports `Overrun { bytes }` and that many bytes are
    /// skipped in the stream.
    Overrun {
        bytes: u64,
    },
    SetPaced(bool),
}

/// Cloneable, `Send` remote control for a `Simulator` owned by another
/// thread. Methods return `false` once the simulator has been dropped.
#[derive(Debug, Clone)]
pub struct SimHandle {
    tx: Sender<SimCommand>,
}

impl SimHandle {
    pub fn send(&self, cmd: SimCommand) -> bool {
        self.tx.send(cmd).is_ok()
    }

    pub fn set_signal(&self, channel: usize, signal: Signal) -> bool {
        self.send(SimCommand::SetSignal { channel, signal })
    }

    pub fn set_signals(&self, signals: [Signal; 2]) -> bool {
        self.send(SimCommand::SetSignals(Box::new(signals)))
    }

    pub fn probe_on_cal_output(&self, channel: usize, on: bool) -> bool {
        self.send(SimCommand::ProbeOnCalOutput { channel, on })
    }

    pub fn set_cal_error(&self, channel: usize, error: CalError) -> bool {
        self.send(SimCommand::SetCalError { channel, error })
    }

    pub fn disconnect(&self) -> bool {
        self.send(SimCommand::Disconnect)
    }

    pub fn overrun(&self, bytes: u64) -> bool {
        self.send(SimCommand::Overrun { bytes })
    }

    pub fn set_paced(&self, paced: bool) -> bool {
        self.send(SimCommand::SetPaced(paced))
    }
}

/// Simulator options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimOptions {
    /// Deliver samples at the real rate (default). Unpaced, `read` fills the
    /// whole buffer at once: for tests and benchmarks.
    pub paced: bool,
    /// If the reader falls this far behind real time, the backlog is dropped
    /// and reported as `Overrun`, as the real FIFO would overflow. `None`
    /// never drops.
    pub lag_limit: Option<Duration>,
    /// Noise generator seed (channel 2 uses `seed + 1`).
    pub seed: u64,
}

impl Default for SimOptions {
    fn default() -> Self {
        SimOptions {
            paced: true,
            lag_limit: Some(Duration::from_millis(250)),
            seed: 0x5EED,
        }
    }
}

struct SimChannel {
    generator: Gen,
    /// The user's signal, kept while the probe is on the calibration output.
    signal: Signal,
    on_cal: bool,
    error: CalError,
}

/// A simulated 6022BE implementing `Device`.
///
/// Codes follow the nominal transfer `128 + volts × 25 × gain` (plus the
/// configured `CalError`), rounded and clipped to 0..=255 like the real ADC.
/// `read` is paced to real time and never allocates.
pub struct Simulator {
    info: DeviceInfo,
    config: DeviceConfig,
    options: SimOptions,
    channels: [SimChannel; 2],
    streaming: bool,
    disconnected: bool,
    pending_overrun: u64,
    pacer: Pacer,
    stored_cal: Option<Calibration>,
    tx: Sender<SimCommand>,
    rx: Receiver<SimCommand>,
}

impl Default for Simulator {
    fn default() -> Self {
        Simulator::new()
    }
}

impl Simulator {
    /// Demo signals: CH1 a 1 kHz, 1 V sine; CH2 a 5 kHz, ±0.5 V square;
    /// both with 5 mV RMS of noise.
    pub fn new() -> Simulator {
        Simulator::with_options(SimOptions::default())
    }

    pub fn with_options(options: SimOptions) -> Simulator {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mk = |signal: Signal, seed: u64| SimChannel {
            generator: Gen::new(signal.clone(), seed),
            signal,
            on_cal: false,
            error: CalError::default(),
        };
        let mut sim = Simulator {
            info: DeviceInfo {
                kind: DeviceKind::Simulator,
                name: "Simulated Hantek 6022BE".into(),
                serial: Some("SIM-6022BE".into()),
                firmware: Some("sim".into()),
            },
            config: DeviceConfig::default(),
            options,
            channels: [
                mk(Signal::sine(1000.0, 1.0).with_noise(0.005), options.seed),
                mk(
                    Signal::square(5000.0, 0.5, 0.5).with_noise(0.005),
                    options.seed.wrapping_add(1),
                ),
            ],
            streaming: false,
            disconnected: false,
            pending_overrun: 0,
            pacer: Pacer::new(options.paced),
            stored_cal: None,
            tx,
            rx,
        };
        sim.retune();
        sim
    }

    /// A remote control usable from other threads.
    pub fn handle(&self) -> SimHandle {
        SimHandle {
            tx: self.tx.clone(),
        }
    }

    pub fn set_signals(&mut self, signals: [Signal; 2]) {
        self.apply(SimCommand::SetSignals(Box::new(signals)));
    }

    pub fn set_signal(&mut self, channel: usize, signal: Signal) {
        self.apply(SimCommand::SetSignal { channel, signal });
    }

    pub fn signal(&self, channel: usize) -> &Signal {
        &self.channels[channel.min(1)].signal
    }

    pub fn set_probe_on_cal_output(&mut self, channel: usize, on: bool) {
        self.apply(SimCommand::ProbeOnCalOutput { channel, on });
    }

    pub fn set_cal_error(&mut self, channel: usize, error: CalError) {
        self.apply(SimCommand::SetCalError { channel, error });
    }

    pub fn set_paced(&mut self, paced: bool) {
        self.apply(SimCommand::SetPaced(paced));
    }

    /// The calibration that exactly cancels the configured `CalError`s:
    /// what a perfect calibration wizard would find.
    pub fn ideal_calibration(&self) -> Calibration {
        let mut cal = Calibration::default();
        for (ch, c) in self.channels.iter().enumerate() {
            for gain in ripple_core::Gain::ALL {
                let i = gain.index();
                let offset = f32::from(RAW_ZERO) + c.error.offset[i];
                *cal.get_mut(ch, gain) = GainCalibration {
                    offset,
                    offset_fast: offset,
                    gain: 1.0 / c.error.gain[i],
                };
            }
        }
        cal
    }

    fn apply(&mut self, cmd: SimCommand) {
        match cmd {
            SimCommand::SetSignal { channel, signal } => {
                let c = &mut self.channels[channel.min(1)];
                c.signal = signal;
                if !c.on_cal {
                    c.generator.set_signal(c.signal.clone());
                }
                self.retune();
            }
            SimCommand::SetSignals(signals) => {
                let [a, b] = *signals;
                for (c, s) in self.channels.iter_mut().zip([a, b]) {
                    c.signal = s;
                    if !c.on_cal {
                        c.generator.set_signal(c.signal.clone());
                    }
                }
                self.retune();
            }
            SimCommand::ProbeOnCalOutput { channel, on } => {
                let c = &mut self.channels[channel.min(1)];
                c.on_cal = on;
                let sig = if on {
                    Signal::calibration_output(self.config.cal_output.hz())
                } else {
                    c.signal.clone()
                };
                c.generator.set_signal(sig);
                self.retune();
            }
            SimCommand::SetCalError { channel, error } => {
                self.channels[channel.min(1)].error = error;
                self.retune();
            }
            SimCommand::Disconnect => {
                self.disconnected = true;
                self.streaming = false;
            }
            SimCommand::Overrun { bytes } => self.pending_overrun += bytes,
            SimCommand::SetPaced(p) => {
                self.pacer.paced = p;
                self.pacer.restart(self.bytes_per_sec());
            }
        }
    }

    fn drain(&mut self) {
        while let Ok(cmd) = self.rx.try_recv() {
            self.apply(cmd);
        }
    }

    fn bytes_per_sec(&self) -> u64 {
        self.config.rate.bytes_per_sec(self.config.channels)
    }

    fn retune(&mut self) {
        let rate = self.config.rate.hz();
        let cal_hz = self.config.cal_output.hz();
        for (ch, c) in self.channels.iter_mut().enumerate() {
            if c.on_cal && c.generator.signal() != &Signal::calibration_output(cal_hz) {
                c.generator.set_signal(Signal::calibration_output(cal_hz));
            }
            let gain = self.config.gain[ch];
            let i = gain.index();
            let zero = f32::from(RAW_ZERO) + c.error.offset[i];
            c.generator
                .tune(rate, zero, gain.counts_per_volt() * c.error.gain[i]);
        }
    }

    fn skip(&mut self, bytes: u64) {
        let n = self.config.channels.count() as u64;
        let samples = bytes / n;
        for c in self.channels.iter_mut().take(n as usize) {
            c.generator.skip(samples);
        }
        self.pacer.consume(samples * n);
    }

    fn check_connected(&mut self) -> Result<(), DeviceError> {
        self.drain();
        if self.disconnected {
            Err(DeviceError::Disconnected)
        } else {
            Ok(())
        }
    }
}

impl Device for Simulator {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Applies `config.sanitized()` (rates too fast for two channels are
    /// lowered, as `config()` then shows). Stops streaming.
    fn configure(&mut self, config: &DeviceConfig) -> Result<(), DeviceError> {
        self.check_connected()?;
        self.config = config.sanitized();
        self.streaming = false;
        self.retune();
        Ok(())
    }

    fn config(&self) -> DeviceConfig {
        self.config
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        self.check_connected()?;
        self.streaming = true;
        self.pending_overrun = 0;
        self.pacer.restart(self.bytes_per_sec());
        Ok(())
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.check_connected()?;
        self.streaming = false;
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, DeviceError> {
        self.check_connected()?;
        if !self.streaming {
            return Err(DeviceError::NotStreaming);
        }
        let c = self.config.channels.count();
        if self.pending_overrun > 0 {
            let bytes = self.pending_overrun / c as u64 * c as u64;
            self.pending_overrun = 0;
            self.skip(bytes);
            return Err(DeviceError::Overrun { bytes });
        }
        let lag = self
            .options
            .lag_limit
            .map(|d| (self.bytes_per_sec() as f64 * d.as_secs_f64()) as u64);
        match self.pacer.grant(buf.len(), c, timeout, lag) {
            Grant::Lost(bytes) => {
                self.skip(bytes);
                Err(DeviceError::Overrun { bytes })
            }
            Grant::Bytes(n) => {
                let out = &mut buf[..n];
                if c == 1 {
                    self.channels[0].generator.fill(out, 0, 1);
                } else {
                    let [a, b] = &mut self.channels;
                    a.generator.fill(out, 0, 2);
                    b.generator.fill(out, 1, 2);
                }
                self.pacer.consume(n as u64);
                Ok(n)
            }
        }
    }

    /// What was last written with `write_calibration` (initially none, like
    /// a scope with a blank EEPROM).
    fn read_calibration(&mut self) -> Result<Option<Calibration>, DeviceError> {
        self.check_connected()?;
        Ok(self.stored_cal)
    }

    fn write_calibration(&mut self, calibration: &Calibration) -> Result<(), DeviceError> {
        self.check_connected()?;
        self.stored_cal = Some(*calibration);
        Ok(())
    }

    /// Succeeds at once after an injected disconnect; the configuration is
    /// kept and streaming is left stopped.
    fn reconnect(&mut self, _timeout: Duration) -> Result<(), DeviceError> {
        self.drain();
        self.disconnected = false;
        self.streaming = false;
        self.retune();
        Ok(())
    }

    /// About 10 ms of data, like one USB transfer.
    fn preferred_read_size(&self) -> usize {
        let bytes = (self.bytes_per_sec() / 100).clamp(4096, 1 << 20) as usize;
        bytes / 512 * 512
    }
}
