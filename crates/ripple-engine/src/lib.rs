//! Acquisition and processing pipeline: everything between a `Device` and a
//! UI. Used by the Tauri app and by `ripple-cli`, so it is testable headless.

pub mod acquisition;
pub mod bode;
pub mod capture;
pub mod decoding;
pub mod engine;
pub mod logger;
pub mod processor;
pub mod remote;
pub mod render;
pub mod settings;
pub mod sigrok;
pub mod status;
pub mod triggering;

pub use bode::{BodeParams, ToneOutput};
pub use engine::{Engine, EngineError};
pub use logger::{LoggerSummary, StopReason};
pub use processor::{CalStep, CalibrationResult, RunAction, Sink, Snapshot};
pub use settings::Settings;
pub use status::Status;
