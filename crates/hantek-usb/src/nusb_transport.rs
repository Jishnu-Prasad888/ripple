//! The real transport, on `nusb` 0.2 (pure Rust, usbfs on Linux).

use crate::protocol::{EP_SAMPLES, ID_FIRMWARE, ID_NO_FIRMWARE, INTERFACE, UsbId};
use crate::transport::{BulkEvent, Connector, DescriptorInfo, Transport, UsbError};
use nusb::transfer::{Bulk, ControlIn, ControlOut, ControlType, In, Recipient, TransferError};
use nusb::{Endpoint, ErrorKind, MaybeFuture};
use std::time::Duration;

fn map_err(e: nusb::Error) -> UsbError {
    match e.kind() {
        ErrorKind::Disconnected => UsbError::Disconnected,
        ErrorKind::PermissionDenied => UsbError::Permission(e.to_string()),
        ErrorKind::Busy => UsbError::Busy(e.to_string()),
        ErrorKind::NotFound => UsbError::NotFound,
        _ => UsbError::Other(e.to_string()),
    }
}

fn map_transfer_err(e: TransferError) -> UsbError {
    match e {
        TransferError::Disconnected => UsbError::Disconnected,
        TransferError::Stall => UsbError::Stall,
        TransferError::Cancelled => UsbError::Timeout,
        e => UsbError::Other(e.to_string()),
    }
}

fn is_6022(id: UsbId) -> bool {
    id == ID_FIRMWARE || id == ID_NO_FIRMWARE
}

/// Discovers the scope with `nusb::list_devices`.
#[derive(Debug, Default, Clone, Copy)]
pub struct NusbConnector;

impl Connector for NusbConnector {
    type Transport = NusbTransport;

    fn scan(&mut self) -> Result<Vec<UsbId>, UsbError> {
        let devices = nusb::list_devices().wait().map_err(map_err)?;
        Ok(devices
            .map(|d| UsbId {
                vendor: d.vendor_id(),
                product: d.product_id(),
            })
            .filter(|&id| is_6022(id))
            .collect())
    }

    fn open(&mut self, id: UsbId, claim: bool) -> Result<NusbTransport, UsbError> {
        let info = nusb::list_devices()
            .wait()
            .map_err(map_err)?
            .find(|d| d.vendor_id() == id.vendor && d.product_id() == id.product)
            .ok_or(UsbError::NotFound)?;
        let device = info.open().wait().map_err(map_err)?;
        let serial = match info.serial_number() {
            Some(s) => Some(s.to_owned()),
            None => info.get_serial_number_string().wait().ok().flatten(),
        };
        let interface = if claim {
            Some(
                device
                    .detach_and_claim_interface(INTERFACE)
                    .wait()
                    .map_err(map_err)?,
            )
        } else {
            None
        };
        let descriptor = DescriptorInfo {
            id,
            bcd_device: device.device_descriptor().device_version(),
            serial,
        };
        Ok(NusbTransport {
            device,
            interface,
            endpoint: None,
            descriptor,
        })
    }
}

/// An opened scope.
pub struct NusbTransport {
    device: nusb::Device,
    interface: Option<nusb::Interface>,
    endpoint: Option<Endpoint<Bulk, In>>,
    descriptor: DescriptorInfo,
}

impl Transport for NusbTransport {
    fn descriptor(&self) -> &DescriptorInfo {
        &self.descriptor
    }

    fn control_out(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
        timeout: Duration,
    ) -> Result<(), UsbError> {
        self.device
            .control_out(
                ControlOut {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request,
                    value,
                    index,
                    data,
                },
                timeout,
            )
            .wait()
            .map_err(map_transfer_err)
    }

    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<usize, UsbError> {
        let length = u16::try_from(buf.len())
            .map_err(|_| UsbError::Other("control read too long".into()))?;
        let data = self
            .device
            .control_in(
                ControlIn {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request,
                    value,
                    index,
                    length,
                },
                timeout,
            )
            .wait()
            .map_err(map_transfer_err)?;
        let n = data.len().min(buf.len());
        buf[..n].copy_from_slice(&data[..n]);
        Ok(n)
    }

    fn bulk_start(&mut self, transfer_len: usize, transfers: usize) -> Result<(), UsbError> {
        self.bulk_stop();
        let interface = self
            .interface
            .as_ref()
            .ok_or_else(|| UsbError::Other("streaming interface not claimed".into()))?;
        let mut ep = interface
            .endpoint::<Bulk, In>(EP_SAMPLES)
            .map_err(map_err)?;
        for _ in 0..transfers {
            let mut buf = ep.allocate(transfer_len);
            buf.set_requested_len(transfer_len);
            ep.submit(buf);
        }
        self.endpoint = Some(ep);
        Ok(())
    }

    fn bulk_wait(
        &mut self,
        timeout: Duration,
        sink: &mut dyn FnMut(&[u8]),
    ) -> Result<BulkEvent, UsbError> {
        let Some(ep) = self.endpoint.as_mut() else {
            return Err(UsbError::Other("not streaming".into()));
        };
        if ep.pending() == 0 {
            return Err(UsbError::Other("no bulk transfers pending".into()));
        }
        let Some(done) = ep.wait_next_complete(timeout) else {
            return Ok(BulkEvent::Timeout);
        };
        match done.status {
            Ok(()) => {
                let n = done.actual_len.min(done.buffer.len());
                sink(&done.buffer[..n]);
                ep.submit(done.buffer);
                Ok(BulkEvent::Data)
            }
            Err(TransferError::Disconnected) => Err(UsbError::Disconnected),
            Err(_) => {
                let lost = done.buffer.requested_len();
                ep.submit(done.buffer);
                Ok(BulkEvent::Failed { lost })
            }
        }
    }

    fn bulk_stop(&mut self) {
        if let Some(mut ep) = self.endpoint.take() {
            ep.cancel_all();
            while ep.pending() > 0 {
                if ep.wait_next_complete(Duration::from_millis(500)).is_none() {
                    break;
                }
            }
        }
    }
}
