//! A recording fake of the bus and the scope, for tests.
//!
//! It models just enough of the device to exercise the driver: which ID is on
//! the bus, re-enumeration after the CPUCS run write, a 256-byte EEPROM, and a
//! script of bulk completions. Every operation is logged with its full
//! bmRequestType so tests can compare against PROTOCOL.md byte for byte.

#![allow(clippy::unwrap_used)]

use crate::protocol::*;
use crate::transport::{BulkEvent, Connector, DescriptorInfo, Transport, UsbError};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Open {
        id: UsbId,
        claim: bool,
    },
    Out {
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: Vec<u8>,
    },
    In {
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        length: usize,
    },
    BulkStart {
        transfer_len: usize,
        transfers: usize,
    },
    BulkStop,
}

/// Shorthand for an expected vendor OUT request.
pub fn out(request: u8, value: u16, data: &[u8]) -> Op {
    Op::Out {
        request_type: 0x40,
        request,
        value,
        index: 0,
        data: data.to_vec(),
    }
}

#[derive(Debug, Clone)]
pub enum Bulk {
    Data(Vec<u8>),
    Fail,
    Timeout,
    Disconnect,
}

#[derive(Debug)]
pub struct Scope {
    /// What is on the bus right now.
    pub present: Option<UsbId>,
    /// bcdDevice reported once the firmware runs.
    pub bcd: u16,
    pub serial: Option<String>,
    pub eeprom: [u8; 256],
    pub log: Vec<Op>,
    pub bulk: VecDeque<Bulk>,
    /// Errors returned by the next `open` calls for the given ID, in order.
    pub open_errors: VecDeque<(UsbId, UsbError)>,
    /// Fail control OUT requests with this bRequest.
    pub fail_out: Option<(u8, UsbError)>,
    /// Re-enumerate as 04b5:6022 when the CPU is released.
    pub reenumerate: bool,
    /// Error returned by the CPU run write (after re-enumerating).
    pub run_write_error: Option<UsbError>,
    pub transfer_len: usize,
}

impl Default for Scope {
    fn default() -> Self {
        let mut eeprom = [0xFF; 256];
        eeprom[..8].copy_from_slice(&[0xC0, 0xB4, 0x04, 0x22, 0x60, 0, 0, 0]);
        Scope {
            present: Some(ID_FIRMWARE),
            bcd: FIRMWARE_BCD,
            serial: Some("0123456789AB".into()),
            eeprom,
            log: Vec::new(),
            bulk: VecDeque::new(),
            open_errors: VecDeque::new(),
            fail_out: None,
            reenumerate: true,
            run_write_error: None,
            transfer_len: 0,
        }
    }
}

#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<Scope>>);

impl Shared {
    pub fn lock(&self) -> MutexGuard<'_, Scope> {
        self.0.lock().unwrap()
    }

    /// Take the log so far.
    pub fn take_log(&self) -> Vec<Op> {
        std::mem::take(&mut self.lock().log)
    }

    pub fn push_bulk(&self, b: Bulk) {
        self.lock().bulk.push_back(b);
    }
}

pub struct FakeConnector(pub Shared);

impl Connector for FakeConnector {
    type Transport = FakeTransport;

    fn scan(&mut self) -> Result<Vec<UsbId>, UsbError> {
        Ok(self.0.lock().present.into_iter().collect())
    }

    fn open(&mut self, id: UsbId, claim: bool) -> Result<FakeTransport, UsbError> {
        let mut s = self.0.lock();
        s.log.push(Op::Open { id, claim });
        if s.open_errors.front().is_some_and(|(i, _)| *i == id) {
            if let Some((_, e)) = s.open_errors.pop_front() {
                return Err(e);
            }
        }
        if s.present != Some(id) {
            return Err(UsbError::NotFound);
        }
        let descriptor = DescriptorInfo {
            id,
            bcd_device: if id == ID_FIRMWARE { s.bcd } else { 0x0000 },
            serial: if id == ID_FIRMWARE {
                s.serial.clone()
            } else {
                None
            },
        };
        Ok(FakeTransport {
            shared: self.0.clone(),
            descriptor,
            streaming: false,
        })
    }
}

pub struct FakeTransport {
    shared: Shared,
    descriptor: DescriptorInfo,
    streaming: bool,
}

impl FakeTransport {
    fn gone(&self, s: &Scope) -> bool {
        s.present != Some(self.descriptor.id)
    }
}

impl Transport for FakeTransport {
    fn descriptor(&self) -> &DescriptorInfo {
        &self.descriptor
    }

    fn control_out(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
        _timeout: Duration,
    ) -> Result<(), UsbError> {
        let shared = self.shared.clone();
        let mut s = shared.lock();
        s.log.push(Op::Out {
            request_type: REQUEST_TYPE_OUT,
            request,
            value,
            index,
            data: data.to_vec(),
        });
        if self.gone(&s) {
            return Err(UsbError::Disconnected);
        }
        if let Some((r, e)) = s.fail_out.clone() {
            if r == request {
                return Err(e);
            }
        }
        match request {
            REQ_RAM if value == CPUCS && data == [0] => {
                if s.reenumerate {
                    s.present = Some(ID_FIRMWARE);
                } else {
                    s.present = None;
                }
                if let Some(e) = s.run_write_error.clone() {
                    return Err(e);
                }
            }
            REQ_EEPROM => {
                let a = usize::from(value);
                s.eeprom[a..a + data.len()].copy_from_slice(data);
            }
            _ => {}
        }
        Ok(())
    }

    fn control_in(
        &mut self,
        request: u8,
        value: u16,
        index: u16,
        buf: &mut [u8],
        _timeout: Duration,
    ) -> Result<usize, UsbError> {
        let shared = self.shared.clone();
        let mut s = shared.lock();
        s.log.push(Op::In {
            request_type: REQUEST_TYPE_IN,
            request,
            value,
            index,
            length: buf.len(),
        });
        if self.gone(&s) {
            return Err(UsbError::Disconnected);
        }
        match request {
            REQ_EEPROM => {
                let a = usize::from(value);
                buf.copy_from_slice(&s.eeprom[a..a + buf.len()]);
                Ok(buf.len())
            }
            _ => Err(UsbError::Stall),
        }
    }

    fn bulk_start(&mut self, transfer_len: usize, transfers: usize) -> Result<(), UsbError> {
        let shared = self.shared.clone();
        let mut s = shared.lock();
        s.log.push(Op::BulkStart {
            transfer_len,
            transfers,
        });
        if self.gone(&s) {
            return Err(UsbError::Disconnected);
        }
        assert_eq!(transfer_len % PACKET, 0);
        s.transfer_len = transfer_len;
        self.streaming = true;
        Ok(())
    }

    fn bulk_wait(
        &mut self,
        _timeout: Duration,
        sink: &mut dyn FnMut(&[u8]),
    ) -> Result<BulkEvent, UsbError> {
        assert!(self.streaming, "bulk_wait without bulk_start");
        let shared = self.shared.clone();
        let mut s = shared.lock();
        match s.bulk.pop_front() {
            Some(Bulk::Data(d)) => {
                assert!(d.len() <= s.transfer_len, "fake transfer too long");
                drop(s);
                sink(&d);
                Ok(BulkEvent::Data)
            }
            Some(Bulk::Fail) => Ok(BulkEvent::Failed {
                lost: s.transfer_len,
            }),
            Some(Bulk::Disconnect) => {
                s.present = None;
                Err(UsbError::Disconnected)
            }
            Some(Bulk::Timeout) | None => Ok(BulkEvent::Timeout),
        }
    }

    fn bulk_stop(&mut self) {
        if self.streaming {
            self.streaming = false;
            self.shared.lock().log.push(Op::BulkStop);
        }
    }
}
