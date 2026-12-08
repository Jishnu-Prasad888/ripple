//! The seam between hardware and everything else.

use crate::calibration::Calibration;
use crate::hw::DeviceConfig;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceKind {
    /// A real Hantek 6022BE.
    Hantek,
    /// The signal simulator (tests and development only).
    Simulator,
    /// Replay of a saved `.ripple` capture.
    File,
    /// No scope connected: [`NoDevice`] stands in until one is found.
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub kind: DeviceKind,
    /// Human-readable name, e.g. "Hantek 6022BE" or the capture file name.
    pub name: String,
    pub serial: Option<String>,
    /// Firmware version as "major.minor", e.g. "2.10".
    pub firmware: Option<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DeviceError {
    #[error("no Hantek 6022BE found")]
    NotFound,
    #[error("device disconnected")]
    Disconnected,
    /// Samples were lost but the stream continues; the next read starts a new
    /// contiguous run. `bytes` is the best estimate of how much was lost.
    #[error("samples lost ({bytes} bytes)")]
    Overrun { bytes: u64 },
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("firmware: {0}")]
    Firmware(String),
    #[error("permission denied: {0} (is the udev rule installed?)")]
    Permission(String),
    #[error("USB: {0}")]
    Usb(String),
    #[error("I/O: {0}")]
    Io(String),
    /// A replayed file has no more samples.
    #[error("end of stream")]
    EndOfStream,
    #[error("not streaming")]
    NotStreaming,
}

/// A source of 6022BE-format samples: unsigned bytes, 0x80 ≈ 0 V, interleaved
/// CH1, CH2 when two channels are on.
///
/// Implementations: `hantek_usb::Hantek6022` (real scope),
/// `ripple_sim::Simulator`, `ripple_sim::FileReplay` and [`NoDevice`].
pub trait Device: Send {
    fn info(&self) -> &DeviceInfo;

    /// Apply a complete configuration. On real hardware this stops sampling;
    /// call `start` again afterwards.
    fn configure(&mut self, config: &DeviceConfig) -> Result<(), DeviceError>;

    /// The configuration last applied (or the device's own, for files).
    fn config(&self) -> DeviceConfig;

    /// Begin streaming. Junk samples the hardware emits right after a start
    /// are discarded by the implementation, never returned from `read`.
    fn start(&mut self) -> Result<(), DeviceError>;

    fn stop(&mut self) -> Result<(), DeviceError>;

    /// Wait up to `timeout` for samples and copy them into `buf`. Returns the
    /// number of bytes written, always a whole number of samples for the
    /// current channel count; `Ok(0)` means the timeout passed with no data.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, DeviceError>;

    /// Calibration stored on the device, if any.
    fn read_calibration(&mut self) -> Result<Option<Calibration>, DeviceError>;

    fn write_calibration(&mut self, calibration: &Calibration) -> Result<(), DeviceError>;

    /// After `Disconnected`, wait up to `timeout` for the device to return and
    /// reopen it (reloading firmware if needed). The previous configuration
    /// is re-applied; streaming is left stopped.
    fn reconnect(&mut self, timeout: Duration) -> Result<(), DeviceError> {
        let _ = timeout;
        Err(DeviceError::Unsupported("reconnect".into()))
    }

    /// Recommended `read` buffer size in bytes for the current configuration.
    fn preferred_read_size(&self) -> usize {
        64 * 1024
    }
}

/// Stands in while no scope is connected: accepts any configuration and
/// never delivers samples, so the engine idles with an empty screen.
#[derive(Debug, Clone)]
pub struct NoDevice {
    info: DeviceInfo,
    config: DeviceConfig,
}

impl NoDevice {
    pub fn new() -> NoDevice {
        NoDevice {
            info: DeviceInfo {
                kind: DeviceKind::None,
                name: "No scope".into(),
                serial: None,
                firmware: None,
            },
            config: DeviceConfig::default(),
        }
    }
}

impl Default for NoDevice {
    fn default() -> Self {
        NoDevice::new()
    }
}

impl Device for NoDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn configure(&mut self, config: &DeviceConfig) -> Result<(), DeviceError> {
        self.config = *config;
        Ok(())
    }
    fn config(&self) -> DeviceConfig {
        self.config
    }
    fn start(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn read(&mut self, _buf: &mut [u8], timeout: Duration) -> Result<usize, DeviceError> {
        std::thread::sleep(timeout);
        Ok(0)
    }
    fn read_calibration(&mut self) -> Result<Option<Calibration>, DeviceError> {
        Ok(None)
    }
    fn write_calibration(&mut self, _calibration: &Calibration) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported("no scope connected".into()))
    }
}
