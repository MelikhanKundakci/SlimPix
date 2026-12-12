//! Error type for the compression engine.

use std::path::PathBuf;

/// Result alias used across the crate.
pub type Result<T> = std::result::Result<T, Error>;

/// All failures the engine can surface. Variants carry enough context for a
/// clean UI banner; nothing here panics.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("failed to decode image: {0}")]
    Decode(#[from] image::ImageError),

    #[error("unsupported image format")]
    UnsupportedFormat,

    #[error("failed to encode {format}: {message}")]
    Encode { format: String, message: String },

    #[error("invalid option: {0}")]
    InvalidOption(String),

    #[error("image dimensions too large for JPEG (max 65535x65535)")]
    TooLargeForJpeg,
}
