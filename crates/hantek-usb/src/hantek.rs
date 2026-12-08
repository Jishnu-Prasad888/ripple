//! `Hantek6022`: the `ripple_core::Device` implementation for the real scope.

use crate::carry::Carry;
use crate::firmware;
use crate::nusb_transport::NusbConnector;
use crate::protocol::*;
use crate::transport::{BulkEvent, Connector, DescriptorInfo, Transport, UsbError};
use ripple_core::calibration::{EEPROM_CAL_ADDR, EEPROM_CAL_LEN};
use ripple_core::{Calibration, Device, DeviceConfig, DeviceError, DeviceInfo, DeviceKind};
use std::time::{Duration, Instant};

/// Consecutive failed bulk transfers after which streaming gives up.
const MAX_CONSECUTIVE_FAILURES: usize = 3 * TRANSFERS_IN_FLIGHT;

/// Timing for discovery and re-enumeration.
#[derive(Debug, Clone, Copy)]
pub struct OpenOptions {
    /// How long to wait for the scope to re-appear after a firmware upload.
    pub reenumerate_timeout: Duration,
    /// Bus polling interval while waiting.
    pub poll_interval: Duration,
}

impl Default for OpenOptions {
    fn default() -> Self {
        OpenOptions {
            reenumerate_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(100),
        }
    }
}

/// Streaming state, present between `start` and `stop`.
struct Stream {
    /// Bytes per sample frame (1 or 2 channels).
    frame: usize,
    junk_left: usize,
    carry: Carry,
    /// Lost bytes not yet reported to the caller.
    lost: u64,
    failures: usize,
}

impl Stream {
    fn accept(&mut self, mut data: &[u8]) {
        if self.junk_left > 0 {
            let skip = self.junk_left.min(data.len());
            self.junk_left -= skip;
            data = &data[skip..];
        }
        let dropped = self.carry.push(data);
        self.lost += dropped as u64;
    }

    fn failed(&mut self, lost: usize) {
        self.failures += 1;
        if self.junk_left > 0 {
            // Lost during the junk period: nothing usable was lost.
            self.junk_left = self.junk_left.saturating_sub(lost);
        } else {
            self.lost += lost as u64;
        }
    }

    /// Hand out carried whole samples, else a pending loss report.
    fn deliver(&mut self, buf: &mut [u8]) -> Option<Result<usize, DeviceError>> {
        let n = self.carry.take_frames(buf, self.frame);
        if n > 0 {
            return Some(Ok(n));
        }
        if self.lost > 0 {
            let bytes = std::mem::take(&mut self.lost);
            return Some(Err(DeviceError::Overrun { bytes }));
        }
        None
    }
}

/// A Hantek 6022BE running the open-source firmware 2.10.
///
/// Generic over the [`Connector`] so the protocol logic can be tested with a
/// fake bus; normal code uses [`Hantek6022::open`] with the nusb backend.
pub struct Hantek6022<C: Connector = NusbConnector> {
    connector: C,
    /// `None` once the device has disconnected.
    transport: Option<C::Transport>,
    opts: OpenOptions,
    info: DeviceInfo,
    descriptor: DescriptorInfo,
    firmware_uploaded: bool,
    config: DeviceConfig,
    stream: Option<Stream>,
}

impl Hantek6022<NusbConnector> {
    /// Find the scope, upload firmware if needed, open it and apply the
    /// default configuration.
    pub fn open() -> Result<Self, DeviceError> {
        Self::open_with(NusbConnector, OpenOptions::default())
    }

    /// Open the device at `bus`/`address`, picked by hand when discovery
    /// does not recognise it. With firmware 2.10 running it is used as is;
    /// anything else is taken for a 6022BE (or a clone) without firmware:
    /// Ripple's firmware is loaded into it, and it must then re-appear as
    /// 04b5:6022.
    pub fn open_at(bus: &str, address: u8) -> Result<Self, DeviceError> {
        let opts = OpenOptions::default();
        let mut connector = NusbConnector;
        let boot = connector.open_at(bus, address, false)?;
        let id = boot.descriptor().id;
        if id == ID_FIRMWARE {
            drop(boot);
            let t = connector.open_at(bus, address, true)?;
            check_version(t.descriptor())?;
            return Self::from_transport(connector, t, false, opts);
        }
        let chunks =
            firmware::parse(FIRMWARE_HEX, FIRMWARE_CHUNK).map_err(DeviceError::Firmware)?;
        {
            let mut boot = boot;
            tracing::info!(
                "uploading firmware {} to {id}",
                version_string(FIRMWARE_BCD)
            );
            firmware::upload(&mut boot, &chunks).map_err(|e| {
                DeviceError::Firmware(format!(
                    "{id} did not accept the 6022BE firmware ({e}): it is probably not the scope"
                ))
            })?;
        }
        let t = wait_for_firmware(&mut connector, &opts)?;
        Self::from_transport(connector, t, true, opts)
    }
}

impl<C: Connector> Hantek6022<C> {
    pub fn open_with(mut connector: C, opts: OpenOptions) -> Result<Self, DeviceError> {
        let (transport, uploaded) = connect(&mut connector, &opts)?;
        Self::from_transport(connector, transport, uploaded, opts)
    }

    fn from_transport(
        connector: C,
        transport: C::Transport,
        uploaded: bool,
        opts: OpenOptions,
    ) -> Result<Self, DeviceError> {
        let descriptor = transport.descriptor().clone();
        let mut dev = Hantek6022 {
            connector,
            transport: Some(transport),
            opts,
            info: info_for(&descriptor),
            descriptor,
            firmware_uploaded: uploaded,
            config: DeviceConfig::default(),
            stream: None,
        };
        dev.apply(&DeviceConfig::default())?;
        tracing::info!(
            serial = dev.info.serial.as_deref().unwrap_or("?"),
            firmware = dev.info.firmware.as_deref().unwrap_or("?"),
            "Hantek 6022BE opened"
        );
        Ok(dev)
    }

    /// Descriptor of the opened device (USB IDs, bcdDevice, serial).
    pub fn descriptor(&self) -> &DescriptorInfo {
        &self.descriptor
    }

    /// True if this process uploaded the firmware when opening (or
    /// reconnecting), false if it was already running.
    pub fn firmware_uploaded(&self) -> bool {
        self.firmware_uploaded
    }

    pub fn is_streaming(&self) -> bool {
        self.stream.is_some()
    }

    /// Read raw EEPROM bytes starting at `addr`. Stops streaming.
    pub fn read_eeprom(&mut self, addr: u16, buf: &mut [u8]) -> Result<(), DeviceError> {
        if usize::from(addr) + buf.len() > 256 {
            return Err(DeviceError::Unsupported(
                "EEPROM read past 256 bytes".into(),
            ));
        }
        self.halt_stream();
        let n = self.call(|t| t.control_in(REQ_EEPROM, addr, 0, buf, CONTROL_TIMEOUT))?;
        if n != buf.len() {
            return Err(DeviceError::Usb(format!(
                "short EEPROM read: {n} of {} bytes",
                buf.len()
            )));
        }
        Ok(())
    }

    /// Write raw EEPROM bytes at `addr` and verify them by reading back.
    /// Refuses to touch bytes 0–7 (the FX2 boot record). Stops streaming.
    fn write_eeprom(&mut self, addr: u16, data: &[u8]) -> Result<(), DeviceError> {
        if addr < EEPROM_CAL_ADDR || usize::from(addr) + data.len() > 256 {
            return Err(DeviceError::Unsupported(format!(
                "EEPROM write to 0x{addr:02X}+{} refused",
                data.len()
            )));
        }
        self.halt_stream();
        self.call(|t| t.control_out(REQ_EEPROM, addr, 0, data, EEPROM_WRITE_TIMEOUT))?;
        let mut back = [0u8; 256];
        let back = &mut back[..data.len()];
        self.read_eeprom(addr, back)?;
        if back != data {
            return Err(DeviceError::Io("EEPROM verify failed after write".into()));
        }
        Ok(())
    }

    /// Run a transport call; a disconnect drops the transport.
    fn call<R>(
        &mut self,
        f: impl FnOnce(&mut C::Transport) -> Result<R, UsbError>,
    ) -> Result<R, DeviceError> {
        let Some(t) = self.transport.as_mut() else {
            return Err(DeviceError::Disconnected);
        };
        match f(t) {
            Ok(r) => Ok(r),
            Err(UsbError::Disconnected) => {
                self.drop_device();
                Err(DeviceError::Disconnected)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn drop_device(&mut self) {
        self.stream = None;
        if let Some(mut t) = self.transport.take() {
            t.bulk_stop();
        }
        tracing::warn!("Hantek 6022BE disconnected");
    }

    /// Stop our bulk transfers without telling the device (the next vendor
    /// request stops sampling anyway).
    fn halt_stream(&mut self) {
        if self.stream.take().is_some() {
            if let Some(t) = self.transport.as_mut() {
                t.bulk_stop();
            }
        }
    }

    /// Send a complete configuration (PROTOCOL.md §10 order).
    fn apply(&mut self, config: &DeviceConfig) -> Result<(), DeviceError> {
        let requests = [
            (REQ_GAIN_CH1, config.gain[0].factor()),
            (REQ_GAIN_CH2, config.gain[1].factor()),
            (REQ_SAMPLE_RATE, config.rate.firmware_id()),
            (REQ_CHANNELS, config.channels.count() as u8),
            (REQ_COUPLING, config.coupling_mask()),
            (REQ_CAL_OUTPUT, config.cal_output.firmware_code()),
        ];
        for (request, value) in requests {
            self.call(|t| t.control_out(request, 0, 0, &[value], CONTROL_TIMEOUT))?;
        }
        self.config = *config;
        tracing::debug!(?config, "configuration applied");
        Ok(())
    }
}

impl<C: Connector> Drop for Hantek6022<C> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn info_for(d: &DescriptorInfo) -> DeviceInfo {
    DeviceInfo {
        kind: DeviceKind::Hantek,
        name: "Hantek 6022BE".into(),
        serial: d.serial.clone(),
        firmware: Some(version_string(d.bcd_device)),
    }
}

fn check_version(d: &DescriptorInfo) -> Result<(), DeviceError> {
    if d.bcd_device == FIRMWARE_BCD {
        return Ok(());
    }
    Err(DeviceError::Firmware(format!(
        "the scope runs firmware {} but Ripple supports only {}; unplug and replug \
         the scope so Ripple can load its own firmware",
        version_string(d.bcd_device),
        version_string(FIRMWARE_BCD)
    )))
}

/// Find the scope and return an opened, claimed transport running firmware
/// 2.10, plus whether the firmware was uploaded now.
fn connect<C: Connector>(
    connector: &mut C,
    opts: &OpenOptions,
) -> Result<(C::Transport, bool), DeviceError> {
    let ids = connector.scan()?;
    if ids.contains(&ID_FIRMWARE) {
        let t = connector.open(ID_FIRMWARE, true)?;
        check_version(t.descriptor())?;
        return Ok((t, false));
    }
    if !ids.contains(&ID_NO_FIRMWARE) {
        return Err(DeviceError::NotFound);
    }
    let chunks = firmware::parse(FIRMWARE_HEX, FIRMWARE_CHUNK).map_err(DeviceError::Firmware)?;
    {
        let mut boot = connector.open(ID_NO_FIRMWARE, false)?;
        tracing::info!("uploading firmware {}", version_string(FIRMWARE_BCD));
        firmware::upload(&mut boot, &chunks)?;
    }
    let t = wait_for_firmware(connector, opts)?;
    Ok((t, true))
}

/// Poll until the re-enumerated scope can be opened. Permission and busy
/// errors are retried: udev applies the access rule a moment after the
/// device node appears.
fn wait_for_firmware<C: Connector>(
    connector: &mut C,
    opts: &OpenOptions,
) -> Result<C::Transport, DeviceError> {
    let deadline = Instant::now() + opts.reenumerate_timeout;
    let mut last: Option<UsbError> = None;
    loop {
        std::thread::sleep(opts.poll_interval);
        if connector.scan()?.contains(&ID_FIRMWARE) {
            match connector.open(ID_FIRMWARE, true) {
                Ok(t) => {
                    check_version(t.descriptor())?;
                    return Ok(t);
                }
                Err(
                    e @ (UsbError::Permission(_)
                    | UsbError::Busy(_)
                    | UsbError::NotFound
                    | UsbError::Disconnected),
                ) => last = Some(e),
                Err(e) => return Err(e.into()),
            }
        }
        if Instant::now() >= deadline {
            return Err(match last {
                Some(UsbError::Permission(m)) => DeviceError::Permission(m),
                _ => DeviceError::Firmware(format!(
                    "firmware uploaded but the scope did not re-appear as {ID_FIRMWARE} \
                     within {:.1} s",
                    opts.reenumerate_timeout.as_secs_f32()
                )),
            });
        }
    }
}

impl<C: Connector> Device for Hantek6022<C> {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn configure(&mut self, config: &DeviceConfig) -> Result<(), DeviceError> {
        if !config.rate.allows(config.channels) {
            return Err(DeviceError::Unsupported(format!(
                "{} with two channels (the limit is {} S/s per channel)",
                config.rate,
                ripple_core::hw::MAX_TWO_CHANNEL_HZ
            )));
        }
        self.halt_stream();
        self.apply(config)
    }

    fn config(&self) -> DeviceConfig {
        self.config
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        self.halt_stream();
        let len = transfer_len(self.config.rate, self.config.channels);
        self.call(|t| t.bulk_start(len, TRANSFERS_IN_FLIGHT))?;
        if let Err(e) = self.call(|t| t.control_out(REQ_START, 0, 0, &[1], CONTROL_TIMEOUT)) {
            if let Some(t) = self.transport.as_mut() {
                t.bulk_stop();
            }
            return Err(e);
        }
        let frame = self.config.channels.count();
        self.stream = Some(Stream {
            frame,
            junk_left: JUNK_BYTES,
            carry: Carry::new(len + frame),
            lost: 0,
            failures: 0,
        });
        Ok(())
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.stream = None;
        let Some(t) = self.transport.as_mut() else {
            return Ok(());
        };
        let sent = t.control_out(REQ_START, 0, 0, &[0], CONTROL_TIMEOUT);
        t.bulk_stop();
        match sent {
            Ok(()) => Ok(()),
            Err(UsbError::Disconnected) => {
                self.drop_device();
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, DeviceError> {
        let (Some(stream), Some(transport)) = (self.stream.as_mut(), self.transport.as_mut())
        else {
            return Err(if self.transport.is_none() {
                DeviceError::Disconnected
            } else {
                DeviceError::NotStreaming
            });
        };
        if buf.len() < stream.frame {
            return Err(DeviceError::Unsupported(
                "read buffer smaller than one sample".into(),
            ));
        }
        if let Some(r) = stream.deliver(buf) {
            return r;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match transport.bulk_wait(remaining, &mut |data| stream.accept(data)) {
                Ok(BulkEvent::Data) => stream.failures = 0,
                Ok(BulkEvent::Failed { lost }) => {
                    stream.failed(lost);
                    if stream.failures >= MAX_CONSECUTIVE_FAILURES {
                        self.halt_stream();
                        return Err(DeviceError::Usb(format!(
                            "{MAX_CONSECUTIVE_FAILURES} bulk transfers failed in a row"
                        )));
                    }
                }
                Ok(BulkEvent::Timeout) => return Ok(0),
                Err(UsbError::Disconnected) => {
                    self.drop_device();
                    return Err(DeviceError::Disconnected);
                }
                Err(e) => return Err(e.into()),
            }
            if let Some(r) = stream.deliver(buf) {
                return r;
            }
            if Instant::now() >= deadline {
                return Ok(0);
            }
        }
    }

    fn read_calibration(&mut self) -> Result<Option<Calibration>, DeviceError> {
        let mut bytes = [0u8; EEPROM_CAL_LEN];
        self.read_eeprom(EEPROM_CAL_ADDR, &mut bytes)?;
        if bytes.iter().all(|&b| b == 0x00 || b == 0xFF) {
            return Ok(None);
        }
        Ok(Some(Calibration::from_eeprom(&bytes)))
    }

    fn write_calibration(&mut self, calibration: &Calibration) -> Result<(), DeviceError> {
        self.write_eeprom(EEPROM_CAL_ADDR, &calibration.to_eeprom())
    }

    fn reconnect(&mut self, timeout: Duration) -> Result<(), DeviceError> {
        self.halt_stream();
        self.transport = None;
        let deadline = Instant::now() + timeout;
        let config = self.config;
        loop {
            match connect(&mut self.connector, &self.opts) {
                Ok((t, uploaded)) => {
                    self.descriptor = t.descriptor().clone();
                    self.info = info_for(&self.descriptor);
                    self.firmware_uploaded = uploaded;
                    self.transport = Some(t);
                    match self.apply(&config) {
                        Ok(()) => {
                            tracing::info!("Hantek 6022BE reconnected");
                            return Ok(());
                        }
                        Err(DeviceError::Disconnected) => {}
                        Err(e) => return Err(e),
                    }
                }
                Err(DeviceError::NotFound | DeviceError::Disconnected | DeviceError::Usb(_)) => {}
                Err(e @ DeviceError::Permission(_)) if Instant::now() >= deadline => {
                    return Err(e);
                }
                Err(DeviceError::Permission(_)) => {}
                Err(e) => return Err(e),
            }
            if Instant::now() >= deadline {
                return Err(DeviceError::NotFound);
            }
            std::thread::sleep(self.opts.poll_interval);
        }
    }

    fn preferred_read_size(&self) -> usize {
        transfer_len(self.config.rate, self.config.channels)
    }
}
