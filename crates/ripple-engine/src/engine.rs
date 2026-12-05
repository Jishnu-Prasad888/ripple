//! The public face of the engine: spawns the acquisition and processing
//! threads and offers a small blocking API to the app and the CLI.

use crate::acquisition::{self, AcqCommand};
use crate::bode::{BodeParams, ToneOutput};
use crate::capture::Record;
use crate::logger::LoggerSummary;
use crate::processor::{
    CalStep, CalibrationResult, ProcCommand, Processor, RunAction, Sink, Snapshot,
};
use crate::settings::Settings;
use crossbeam_channel::{Sender, bounded, unbounded};
use ripple_core::calibration::Calibration;
use ripple_core::device::{Device, DeviceError, DeviceKind};
use ripple_core::stream;
use ripple_file::{Capture, CaptureMeta, ChannelMeta};
use std::path::PathBuf;
use std::thread::JoinHandle;
use std::time::Duration;

/// Sample ring between the threads: about 0.25 s at the fastest rate.
const STREAM_BYTES: usize = 8 << 20;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("engine stopped")]
    Stopped,
    #[error("timed out")]
    Timeout,
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Device(#[from] DeviceError),
    #[error(transparent)]
    File(#[from] ripple_file::FileError),
    #[error("could not start thread: {0}")]
    Spawn(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, EngineError>;

pub struct Engine {
    proc_tx: Sender<ProcCommand>,
    acq_tx: Sender<AcqCommand>,
    threads: Vec<JoinHandle<()>>,
}

impl Engine {
    /// Start streaming from `device`. `calibration` overrides what the device
    /// holds (e.g. from the config file); otherwise the device's EEPROM
    /// calibration is used.
    pub fn start(
        mut device: Box<dyn Device>,
        settings: Settings,
        calibration: Option<Calibration>,
        sink: Box<dyn Sink>,
    ) -> Result<Engine> {
        let (cal, calibrated) = match calibration {
            Some(c) => (c, true),
            None => match device.read_calibration() {
                Ok(Some(c)) => (c, c != Calibration::default()),
                _ => (Calibration::default(), false),
            },
        };
        let forced = (device.info().kind == DeviceKind::File).then(|| device.config());
        let (producer, consumer) = stream::stream(STREAM_BYTES);
        let (ev_tx, ev_rx) = unbounded();
        let (acq_tx, acq_handle) = acquisition::spawn(device, producer, ev_tx)?;
        let (proc_tx, proc_rx) = bounded(256);
        let p = Processor::new(
            consumer,
            acq_tx.clone(),
            ev_rx,
            proc_rx,
            sink,
            settings,
            cal,
            calibrated,
        );
        let proc_handle = std::thread::Builder::new()
            .name("ripple-proc".into())
            .spawn(move || p.run())?;
        let engine = Engine {
            proc_tx,
            acq_tx,
            threads: vec![acq_handle, proc_handle],
        };
        if forced.is_some() {
            engine.send(ProcCommand::DeviceReplaced { forced, file: None })?;
        }
        Ok(engine)
    }

    fn send(&self, cmd: ProcCommand) -> Result<()> {
        self.proc_tx.send(cmd).map_err(|_| EngineError::Stopped)
    }

    fn ask<T>(&self, make: impl FnOnce(Sender<T>) -> ProcCommand, timeout: Duration) -> Result<T> {
        let (tx, rx) = bounded(1);
        self.send(make(tx))?;
        rx.recv_timeout(timeout).map_err(|_| EngineError::Timeout)
    }

    /// Apply settings; returns the normalised copy (synchronously, so the UI
    /// can reconcile at once).
    pub fn apply_settings(&self, settings: Settings) -> Result<Settings> {
        let s = settings.normalized();
        self.send(ProcCommand::Settings(Box::new(s.clone())))?;
        Ok(s)
    }

    pub fn run_control(&self, action: RunAction) -> Result<()> {
        self.send(ProcCommand::Run(action))
    }

    pub fn history_step(&self, delta: i32) -> Result<()> {
        self.send(ProcCommand::HistoryStep(delta))
    }

    pub fn set_reference(&self, slot: usize, channel: Option<u8>) -> Result<()> {
        self.send(ProcCommand::SetReference { slot, channel })
    }

    pub fn autoset(&self) -> Result<Settings> {
        self.ask(ProcCommand::Autoset, Duration::from_secs(15))?
            .map_err(EngineError::Failed)
    }

    pub fn calibration_measure(&self, step: CalStep, channel: usize) -> Result<CalibrationResult> {
        self.ask(
            |reply| ProcCommand::CalMeasure {
                step,
                channel,
                reply,
            },
            Duration::from_secs(30),
        )?
        .map_err(EngineError::Failed)
    }

    pub fn calibration(&self) -> Result<Calibration> {
        self.ask(ProcCommand::GetCalibration, Duration::from_secs(2))
    }

    pub fn set_calibration(&self, calibration: Calibration, calibrated: bool) -> Result<()> {
        self.send(ProcCommand::SetCalibration {
            calibration,
            calibrated,
        })
    }

    /// Calibration stored on the device itself.
    pub fn read_device_calibration(&self) -> Result<Option<Calibration>> {
        let (tx, rx) = bounded(1);
        self.acq_tx
            .send(AcqCommand::ReadCalibration(tx))
            .map_err(|_| EngineError::Stopped)?;
        Ok(rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| EngineError::Timeout)??)
    }

    pub fn write_device_calibration(&self, calibration: Calibration) -> Result<()> {
        let (tx, rx) = bounded(1);
        self.acq_tx
            .send(AcqCommand::WriteCalibration(calibration, tx))
            .map_err(|_| EngineError::Stopped)?;
        Ok(rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| EngineError::Timeout)??)
    }

    /// Switch to another device. For a file replay, pass its path; the
    /// hardware configuration is then pinned to the file's.
    pub fn replace_device(&self, device: Box<dyn Device>, file: Option<String>) -> Result<()> {
        let forced = (device.info().kind == DeviceKind::File).then(|| device.config());
        self.acq_tx
            .send(AcqCommand::Replace(device))
            .map_err(|_| EngineError::Stopped)?;
        self.send(ProcCommand::DeviceReplaced { forced, file })
    }

    /// Display a saved capture, paused, exactly as it was recorded.
    pub fn show_capture(&self, capture: &Capture) -> Result<()> {
        self.send(ProcCommand::ShowRecord(Box::new(record_from_capture(
            capture,
        ))))
    }

    /// The record on screen, with everything needed to save it.
    pub fn snapshot(&self) -> Result<Option<Snapshot>> {
        self.ask(ProcCommand::Snapshot, Duration::from_secs(2))
    }

    /// The record on screen as a `.ripple` capture.
    pub fn capture(&self, note: &str, tags: &[String]) -> Result<Option<Capture>> {
        match self.snapshot()? {
            Some(s) => Ok(Some(capture_from_snapshot(&s, note, tags)?)),
            None => Ok(None),
        }
    }

    /// Start recording the full-rate raw stream to a chunked `.ripple` file
    /// at `path`, stopping by itself once the file reaches `max_bytes`.
    /// The device keeps streaming while recording, whatever the display is
    /// doing, and its configuration is pinned until the recording stops.
    pub fn logger_start(&self, path: impl Into<PathBuf>, max_bytes: Option<u64>) -> Result<()> {
        let path = path.into();
        self.ask(
            |reply| ProcCommand::LoggerStart {
                path,
                max_bytes,
                reply,
            },
            Duration::from_secs(5),
        )?
        .map_err(EngineError::Failed)
    }

    /// Stop recording; returns once the file is complete.
    pub fn logger_stop(&self) -> Result<LoggerSummary> {
        self.ask(ProcCommand::LoggerStop, Duration::from_secs(30))?
            .map_err(EngineError::Failed)
    }

    /// Start a Bode sweep: `output` plays each tone into the device under
    /// test and CH1, whose output goes to CH2. Progress and points arrive in
    /// `Status.bode`; the previous configuration is restored afterwards.
    pub fn bode_start(&self, params: BodeParams, output: Box<dyn ToneOutput>) -> Result<()> {
        self.ask(
            |reply| ProcCommand::BodeStart {
                params,
                output,
                reply,
            },
            Duration::from_secs(5),
        )?
        .map_err(EngineError::Failed)
    }

    /// Abort a running Bode sweep (the points so far are kept).
    pub fn bode_stop(&self) -> Result<()> {
        self.send(ProcCommand::BodeStop)
    }

    pub fn shutdown(mut self) {
        let _ = self.proc_tx.send(ProcCommand::Shutdown);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.proc_tx.send(ProcCommand::Shutdown);
        let _ = self.acq_tx.send(AcqCommand::Shutdown);
    }
}

/// Convert the on-screen record into a capture file's contents.
pub fn capture_from_snapshot(s: &Snapshot, note: &str, tags: &[String]) -> Result<Capture> {
    let rec = &s.record;
    let cfg = rec
        .config
        .ok_or_else(|| EngineError::Failed("record has no configuration".into()))?;
    let device = s.device.clone().unwrap_or(ripple_core::DeviceInfo {
        kind: DeviceKind::Simulator,
        name: "unknown".into(),
        serial: None,
        firmware: None,
    });
    let mut meta = CaptureMeta::new(device, cfg, s.calibration);
    for ch in 0..2 {
        meta.channels[ch] = ChannelMeta {
            enabled: s.settings.channels[ch].enabled && ch < rec.channels,
            probe: f32::from(s.settings.channels[ch].probe.max(1)),
        };
    }
    let vf = rec.valid_from.min(rec.len());
    meta.trigger_position = Some(rec.trigger_index - vf as f64);
    meta.display = serde_json::to_value(&s.settings).unwrap_or(serde_json::Value::Null);
    meta.note = note.to_string();
    meta.tags = tags.to_vec();
    let chans: Vec<Vec<u8>> = (0..rec.channels)
        .map(|ch| rec.data[ch][vf..].to_vec())
        .collect();
    Ok(Capture::new(meta, chans)?)
}

/// Rebuild a displayable record from a capture file.
pub fn record_from_capture(c: &Capture) -> Record {
    let n = c.channels.len().min(2);
    let mut data: [Vec<u8>; 2] = Default::default();
    for (ch, d) in c.channels.iter().take(2).enumerate() {
        data[ch] = d.clone();
    }
    let len = data[0].len();
    Record {
        data,
        channels: n.max(1),
        config: Some(c.meta.config),
        trigger_index: c.meta.trigger_position.unwrap_or(len as f64 / 2.0),
        triggered: c.meta.trigger_position.is_some(),
        roll: false,
        valid_from: 0,
        seq: 0,
        unix_ms: c.meta.created_unix_ms.max(0) as u64,
    }
}

/// Settings stored in a capture (to restore the view), if readable.
pub fn settings_from_capture(c: &Capture) -> Option<Settings> {
    serde_json::from_value::<Settings>(c.meta.display.clone())
        .ok()
        .map(Settings::normalized)
}
