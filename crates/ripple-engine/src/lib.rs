//! Acquisition and processing pipeline: everything between a `Device` and a
//! UI. Used by the Tauri app and by `ripple-cli`, so it is testable headless.

pub mod acquisition;
pub mod capture;
pub mod render;
pub mod settings;
pub mod status;

pub use settings::Settings;
pub use status::Status;
