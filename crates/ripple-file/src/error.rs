use thiserror::Error;

/// Everything that can go wrong reading, writing or exporting a capture.
#[derive(Debug, Error)]
pub enum FileError {
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    /// The file does not start with the `.ripple` magic bytes.
    #[error("not a .ripple capture file")]
    NotRipple,
    /// Written by a newer Ripple that declared older readers unable to read it.
    #[error(
        "capture format version {found} needs a newer Ripple (this build reads up to {supported})"
    )]
    UnsupportedVersion { found: u16, supported: u16 },
    #[error("metadata: {0}")]
    Meta(#[from] serde_json::Error),
    /// A complete record failed validation (bad length, checksum, layout).
    #[error("corrupt capture at byte {offset}: {reason}")]
    Corrupt { offset: u64, reason: String },
    /// The file ended before its metadata block was complete.
    #[error("capture has no complete metadata block")]
    NoMeta,
    /// The caller passed data that does not fit the metadata.
    #[error("invalid capture: {0}")]
    Invalid(String),
    #[error("CSV export: {0}")]
    Csv(#[from] csv::Error),
    #[error("WAV export: {0}")]
    Wav(#[from] hound::Error),
}

pub type Result<T, E = FileError> = std::result::Result<T, E>;
