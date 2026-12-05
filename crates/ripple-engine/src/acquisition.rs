//! The acquisition thread: owns the `Device`, keeps it streaming, and pushes
//! raw blocks into the sample stream. It does no processing, so nothing the
//! UI or the processing thread does can make it miss USB data.

use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded};
use ripple_core::calibration::Calibration;
use ripple_core::device::{Device, DeviceError, DeviceInfo};
use ripple_core::hw::DeviceConfig;
use ripple_core::stream::{StreamEvent, StreamProducer};
use std::time::{Duration, Instant};

/// Reply channel for synchronous requests.
pub type Reply<T> = Sender<Result<T, DeviceError>>;

pub enum AcqCommand {
    /// Apply a configuration; streaming resumes if it was running.
    Configure(DeviceConfig),
    Start,
    Stop,
    /// Swap in a different device (live, simulator, file). Streaming stops.
    Replace(Box<dyn Device>),
    ReadCalibration(Reply<Option<Calibration>>),
    WriteCalibration(Calibration, Reply<()>),
    Shutdown,
}

/// Events from the acquisition thread that are not part of the sample stream.
#[derive(Debug, Clone)]
pub enum AcqEvent {
    DeviceChanged(DeviceInfo),
    Error(String),
}

const READ_TIMEOUT: Duration = Duration::from_millis(20);
const RECONNECT_INTERVAL: Duration = Duration::from_millis(500);

struct Acquisition {
    device: Box<dyn Device>,
    producer: StreamProducer,
    commands: Receiver<AcqCommand>,
    events: Sender<AcqEvent>,
    config: Option<DeviceConfig>,
    streaming: bool,
    disconnected: bool,
    last_reconnect: Instant,
    buf: Vec<u8>,
}

/// Spawn the acquisition thread. Returns the command sender and the thread handle.
pub fn spawn(
    device: Box<dyn Device>,
    producer: StreamProducer,
    events: Sender<AcqEvent>,
) -> std::io::Result<(Sender<AcqCommand>, std::thread::JoinHandle<()>)> {
    let (tx, rx) = bounded(64);
    let handle = std::thread::Builder::new()
        .name("ripple-acq".into())
        .spawn(move || {
            let size = device.preferred_read_size().max(512);
            let mut acq = Acquisition {
                device,
                producer,
                commands: rx,
                events,
                config: None,
                streaming: false,
                disconnected: false,
                last_reconnect: Instant::now(),
                buf: vec![0; size],
            };
            acq.run();
        })?;
    Ok((tx, handle))
}

impl Acquisition {
    fn run(&mut self) {
        let _ = self
            .events
            .send(AcqEvent::DeviceChanged(self.device.info().clone()));
        loop {
            // Commands first, without blocking while streaming.
            let cmd = if self.streaming && !self.disconnected {
                match self.commands.try_recv() {
                    Ok(c) => Some(c),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => return,
                }
            } else {
                match self.commands.recv_timeout(RECONNECT_INTERVAL / 5) {
                    Ok(c) => Some(c),
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                }
            };
            if let Some(cmd) = cmd {
                if !self.handle(cmd) {
                    return;
                }
                continue;
            }
            if self.producer.is_abandoned() {
                return;
            }
            if self.disconnected {
                self.try_reconnect();
            } else if self.streaming {
                self.read_once();
            }
        }
    }

    /// Returns false on shutdown.
    fn handle(&mut self, cmd: AcqCommand) -> bool {
        match cmd {
            AcqCommand::Configure(cfg) => {
                let resume = self.streaming;
                self.config = Some(cfg);
                if self.disconnected {
                    return true;
                }
                match self.device.configure(&cfg) {
                    Ok(()) => {
                        self.resize_buffer();
                        if resume {
                            self.start();
                        }
                    }
                    Err(e) => self.fail(e),
                }
            }
            AcqCommand::Start => {
                if !self.disconnected {
                    self.start();
                } else {
                    self.streaming = true;
                }
            }
            AcqCommand::Stop => {
                self.streaming = false;
                if !self.disconnected {
                    if let Err(e) = self.device.stop() {
                        self.fail(e);
                    }
                }
            }
            AcqCommand::Replace(device) => {
                let _ = self.device.stop();
                self.device = device;
                self.streaming = false;
                self.disconnected = false;
                self.resize_buffer();
                let _ = self
                    .events
                    .send(AcqEvent::DeviceChanged(self.device.info().clone()));
            }
            AcqCommand::ReadCalibration(reply) => {
                let _ = reply.send(self.device.read_calibration());
            }
            AcqCommand::WriteCalibration(cal, reply) => {
                let was = self.streaming;
                let r = self.device.write_calibration(&cal);
                if was {
                    self.start();
                }
                let _ = reply.send(r);
            }
            AcqCommand::Shutdown => {
                let _ = self.device.stop();
                return false;
            }
        }
        true
    }

    fn resize_buffer(&mut self) {
        let size = self.device.preferred_read_size().max(512);
        if self.buf.len() != size {
            self.buf.resize(size, 0);
        }
    }

    fn start(&mut self) {
        if let Some(cfg) = self.config {
            if self.device.config() != cfg {
                if let Err(e) = self.device.configure(&cfg) {
                    self.fail(e);
                    return;
                }
                self.resize_buffer();
            }
        }
        match self.device.start() {
            Ok(()) => {
                self.streaming = true;
                self.producer.event(StreamEvent::Segment {
                    config: self.device.config(),
                });
            }
            Err(e) => self.fail(e),
        }
    }

    fn read_once(&mut self) {
        match self.device.read(&mut self.buf, READ_TIMEOUT) {
            Ok(0) => {}
            Ok(n) => {
                self.producer.push(&self.buf[..n]);
            }
            Err(DeviceError::Overrun { bytes }) => self.producer.lost(bytes),
            Err(e) => self.fail(e),
        }
    }

    fn fail(&mut self, e: DeviceError) {
        match e {
            DeviceError::Disconnected => {
                if !self.disconnected {
                    self.disconnected = true;
                    self.last_reconnect = Instant::now();
                    self.producer.event(StreamEvent::Disconnected);
                    tracing::warn!("device disconnected");
                }
            }
            DeviceError::EndOfStream => {
                self.streaming = false;
                self.producer.event(StreamEvent::EndOfStream);
            }
            other => {
                tracing::error!("device error: {other}");
                let _ = self.events.send(AcqEvent::Error(other.to_string()));
                self.streaming = false;
            }
        }
    }

    fn try_reconnect(&mut self) {
        if self.last_reconnect.elapsed() < RECONNECT_INTERVAL {
            return;
        }
        self.last_reconnect = Instant::now();
        match self.device.reconnect(Duration::from_millis(200)) {
            Ok(()) => {
                self.disconnected = false;
                self.producer.event(StreamEvent::Reconnected);
                let _ = self
                    .events
                    .send(AcqEvent::DeviceChanged(self.device.info().clone()));
                tracing::info!("device reconnected");
                if let Some(cfg) = self.config {
                    if let Err(e) = self.device.configure(&cfg) {
                        self.fail(e);
                        return;
                    }
                }
                if self.streaming {
                    self.start();
                }
            }
            Err(DeviceError::Unsupported(_)) => {
                // This device cannot come back; stay stopped.
                self.disconnected = false;
                self.streaming = false;
            }
            Err(_) => {}
        }
    }
}
