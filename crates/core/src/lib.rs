//! Headless image compression engine.
//!
//! Decoding (with EXIF orientation applied), resizing, encoding to
//! PNG / JPEG / WebP / AVIF, a binary-search target-size encoder, and a
//! parallel batch runner. This crate has no GUI dependencies.

pub mod batch;
pub mod decode;
pub mod encode;
pub mod error;
pub mod heif;
pub mod options;
pub mod resize;
pub mod target;

pub use batch::{BatchItemResult, BatchOptions, BatchSummary, process_batch};
pub use decode::{DecodedImage, decode_bytes, decode_path};
pub use encode::{EncodedOutput, encode};
pub use error::{Error, Result};
pub use heif::is_heif;
pub use options::{CompressionOptions, EncodeMode, OutputFormat, ResizeFilter, ResizeOptions};
pub use resize::{resize_image, target_dimensions};
pub use target::{encode_to_target, encode_to_target_with};

use std::time::Duration;

/// Human-readable byte size, e.g. `4.21 MB`, `382 KB`, `512 B`.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.2} {}", UNITS[unit])
}

/// Size delta string, e.g. `-90.9%` or `+12.3%`. Percentages over 1000 are
/// clamped to avoid absurd values from tiny inputs.
pub fn format_delta(original: u64, new: u64) -> String {
    if original == 0 {
        return "0.0%".to_string();
    }
    let pct = (new as f64 - original as f64) / original as f64 * 100.0;
    let sign = if pct >= 0.0 { "+" } else { "-" };
    format!("{sign}{:.1}%", pct.abs().min(1000.0))
}

/// Format an encoding duration the way a live readout wants it: whole
/// milliseconds, at least one decimal.
pub fn format_duration(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.00 KB");
        assert_eq!(format_bytes(382_000), "373.05 KB");
    }

    #[test]
    fn formats_delta() {
        assert_eq!(format_delta(1000, 900), "-10.0%");
        assert_eq!(format_delta(1000, 1100), "+10.0%");
        assert_eq!(format_delta(0, 100), "0.0%");
    }

    #[test]
    fn formats_duration() {
        assert_eq!(format_duration(Duration::from_millis(0)), "0.0 ms");
    }
}
