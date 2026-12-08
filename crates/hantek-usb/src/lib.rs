//! Hantek 6022BE driver: discovery, firmware upload, control requests and
//! bulk streaming, implementing [`ripple_core::Device`].
//!
//! The protocol is documented in `docs/PROTOCOL.md`; design choices in
//! `docs/decisions/usb.md`.
//!
//! ```no_run
//! use hantek_usb::Hantek6022;
//! use ripple_core::Device;
//! use std::time::Duration;
//!
//! # fn main() -> Result<(), ripple_core::DeviceError> {
//! let mut scope = Hantek6022::open()?;
//! scope.start()?;
//! let mut buf = vec![0u8; scope.preferred_read_size()];
//! let n = scope.read(&mut buf, Duration::from_millis(100))?;
//! println!("{n} bytes");
//! # Ok(()) }
//! ```

mod carry;
pub mod firmware;
mod hantek;
mod nusb_transport;
pub mod protocol;
pub mod transport;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;

pub use hantek::{Hantek6022, OpenOptions};
pub use nusb_transport::{NusbConnector, NusbTransport, UsbDevice, list_usb_devices};
pub use protocol::UsbId;
pub use transport::{BulkEvent, Connector, DescriptorInfo, Transport, UsbError};
