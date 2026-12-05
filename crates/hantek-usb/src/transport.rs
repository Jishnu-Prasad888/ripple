//! The few USB operations the driver needs, behind traits so the protocol
//! logic can be tested without hardware.
//!
//! All control requests are vendor requests to the device: bmRequestType is
//! 0x40 (OUT) or 0xC0 (IN), which is why only request, value, index and data
//! appear in the signatures.

use crate::protocol::UsbId;
use ripple_core::DeviceError;
use std::time::Duration;

/// Transport-level failure, mapped to `DeviceError` by the driver.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UsbError {
    #[error("device disconnected")]
    Disconnected,
    #[error("permission denied: {0}")]
    Permission(String),
    #[error("device busy: {0}")]
    Busy(String),
    #[error("not found")]
    NotFound,
    #[error("request stalled")]
    Stall,
    #[error("timed out")]
    Timeout,
    #[error("{0}")]
    Other(String),
}

impl From<UsbError> for DeviceError {
    fn from(e: UsbError) -> DeviceError {
        match e {
            UsbError::Disconnected => DeviceError::Disconnected,
            UsbError::Permission(m) => DeviceError::Permission(m),
            UsbError::NotFound => DeviceError::NotFound,
            UsbError::Busy(m) => {
                DeviceError::Usb(format!("{m} (is another program using the scope?)"))
            }
            UsbError::Stall => DeviceError::Usb("request rejected by the device (stall)".into()),
            UsbError::Timeout => DeviceError::Usb("request timed out".into()),
            UsbError::Other(m) => DeviceError::Usb(m),
        }
    }
}

/// What the device descriptor says about an opened device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescriptorInfo {
    pub id: UsbId,
    /// bcdDevice: the firmware version once the custom firmware runs.
    pub bcd_device: u16,
    /// iSerialNumber string, if the device has one.
    pub serial: Option<String>,
}

/// Outcome of waiting for one bulk transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkEvent {
    /// A transfer completed; its data was passed to the sink and the buffer
    /// was resubmitted.
    Data,
    /// A transfer failed (not a disconnect). Its data, if any, was dropped,
    /// and the buffer was resubmitted. `lost` is the transfer length.
    Failed { lost: usize },
    /// Nothing completed within the timeout.
    Timeout,
}

/// An opened device.
pub trait Transport: Send {
    fn descriptor(&self) -> &DescriptorInfo;

    /// Vendor OUT request (bmRequestType 0x40).
    fn control_out(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<(), UsbError>;

    /// Vendor IN request (bmRequestType 0xC0) for `buf.len()` bytes. Returns
    /// the number of bytes received.
    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<usize, UsbError>;

    /// Allocate `transfers` buffers of `transfer_len` bytes (a multiple of the
    /// packet size) and submit them all on the sample endpoint.
    fn bulk_start(&mut self, transfer_len: usize, transfers: usize) -> Result<(), UsbError>;

    /// Wait up to `timeout` for the oldest transfer. On success its received
    /// bytes are passed to `sink`, then the buffer is resubmitted before
    /// returning. A disconnect is returned as `Err(UsbError::Disconnected)`.
    fn bulk_wait(
        &mut self,
        timeout: Duration,
        sink: &mut dyn FnMut(&[u8]),
    ) -> Result<BulkEvent, UsbError>;

    /// Cancel and reap every pending transfer. Never fails; errors (such as a
    /// vanished device) are ignored.
    fn bulk_stop(&mut self);
}

/// Finds and opens devices.
pub trait Connector: Send {
    type Transport: Transport;

    /// IDs of every 6022BE (either state) currently on the bus.
    fn scan(&mut self) -> Result<Vec<UsbId>, UsbError>;

    /// Open the first device with `id`. With `claim`, also claim the
    /// streaming interface (only possible once the firmware runs).
    fn open(&mut self, id: UsbId, claim: bool) -> Result<Self::Transport, UsbError>;
}
