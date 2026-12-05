//! Signal processing for Ripple: min/max decimation and interpolation to
//! screen width, measurements, FFT, math channels, filters, acquisition-mode
//! helpers (averaging, high resolution, peak detect), auto-set and XY.
//!
//! Pure math: depends only on `ripple-core` and numeric crates, never on
//! USB, UI or GPU crates. Hot-path functions take caller-owned output
//! buffers or reusable state structs and do not allocate per call.

pub mod decimate;
