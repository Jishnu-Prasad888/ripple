//! A simulated Hantek 6022BE and `.ripple` file replay, both behind the
//! `ripple_core::Device` trait, so the whole pipeline runs without a scope.
//!
//! ```no_run
//! use ripple_core::Device;
//! use ripple_sim::{Signal, Simulator};
//! # fn main() -> Result<(), ripple_core::DeviceError> {
//! let mut sim = Simulator::new();
//! let remote = sim.handle(); // usable from any thread
//! sim.configure(&ripple_core::DeviceConfig::default())?;
//! sim.start()?;
//! remote.set_signal(0, Signal::square(1000.0, 1.0, 0.5));
//! let mut buf = vec![0; sim.preferred_read_size()];
//! let n = sim.read(&mut buf, std::time::Duration::from_millis(100))?;
//! # let _ = n; Ok(()) }
//! ```

pub mod curve;
mod pacer;
mod replay;
mod signal;
mod sim;

pub use replay::{FileReplay, ReplayOptions};
pub use signal::{Signal, TABLE_LEN, Waveform};
pub use sim::{CalError, SimCommand, SimHandle, SimOptions, Simulator};
