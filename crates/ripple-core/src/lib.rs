//! Shared types for Ripple: Hantek 6022BE hardware model, calibration, the
//! `Device` trait, the lock-free sample stream, the software triggers and
//! the binary frame format sent to the UI.
//!
//! This crate must not depend on USB, UI or GPU crates (see
//! `docs/ARCHITECTURE.md`).

pub mod calibration;
pub mod device;
pub mod frame;
pub mod hw;
pub mod stream;
pub mod trigger;
pub mod units;

pub use calibration::{Calibration, ChannelCalibration, GainCalibration, VoltLut};
pub use device::{Device, DeviceError, DeviceInfo, DeviceKind, NoDevice};
pub use hw::{CalOutput, ChannelCount, Coupling, DeviceConfig, Gain, SampleRate};
