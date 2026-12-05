//! Hantek 6022BE driver: discovery, firmware upload, control requests and
//! bulk streaming.
//!
//! The protocol is documented in `docs/PROTOCOL.md`; design choices in
//! `docs/decisions/usb.md`.

pub mod firmware;
pub mod protocol;
pub mod transport;

pub use protocol::UsbId;
pub use transport::{BulkEvent, Connector, DescriptorInfo, Transport, UsbError};
