//! The `.ripple` capture format (see `docs/FILE_FORMAT.md`) and exports to
//! CSV, NumPy `.npy` and WAV.
//!
//! A `.ripple` file holds raw 6022BE codes plus everything needed to turn
//! them into volts later: device, configuration, calibration and probe
//! factors. Samples are stored per channel in zstd-compressed,
//! self-delimiting chunks, so a long recording can be appended to as it
//! runs and a file whose writer crashed still opens up to its last
//! complete chunk.
//!
//! ```no_run
//! # fn main() -> ripple_file::Result<()> {
//! let capture = ripple_file::load("scope.ripple")?;
//! ripple_file::export_csv("scope.csv", &capture)?;
//! # Ok(()) }
//! ```

mod error;
mod export;
pub mod format;
mod interchange;
mod meta;
mod read;
mod thumbnail;
mod write;

pub use error::{FileError, Result};
pub use export::{export_csv, export_csv_to, export_npy, export_npy_to, export_wav, sample_time};
pub use format::FORMAT_VERSION;
pub use interchange::{
    export_sr, export_sr_to, export_vcd, export_vcd_to, logic_levels, logic_threshold,
};
pub use meta::{Capture, CaptureMeta, ChannelMeta, now_unix_ms};
pub use read::{Chunk, ChunkReader, load, read_meta};
pub use thumbnail::{THUMBNAIL_COLUMNS, Thumbnail, ThumbnailBuilder};
pub use write::{ChunkWriter, DEFAULT_CHUNK_SAMPLES, DEFAULT_LEVEL, WriteOptions, save, save_with};
