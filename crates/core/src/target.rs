//! Target-size encoding via binary search over quality 1..=100.
//!
//! The search assumes output size grows monotonically with quality (true
//! enough for JPEG, WebP and AVIF encoders) and stops after at most 7
//! probes, returning the highest quality whose output fits the budget.
//! When even quality 1 exceeds the budget, quality 1 is returned.

use std::time::Instant;

use image::{DynamicImage, GenericImageView};

use crate::encode::{EncodedOutput, encode_at_quality};
use crate::error::{Error, Result};
use crate::options::CompressionOptions;
use crate::resize::resize_image;

/// Encode to fit `target_bytes`, searching quality 1..=100 (max 7 probes
/// plus the returned encode). Respects `opts.resize` and format-specific
/// toggles; `opts.mode` is ignored except that PNG (lossless) and lossless
/// WebP simply encode once at quality 80.
pub fn encode_to_target(
    image: &DynamicImage,
    opts: &CompressionOptions,
    target_bytes: u64,
) -> Result<EncodedOutput> {
    let start = Instant::now();
    let prepared = resize_image(image, &opts.resize)?;
    let (w, h) = prepared.dimensions();

    if !opts.is_lossy() {
        let bytes = encode_at_quality(&prepared, opts, 80)?;
        return Ok(EncodedOutput {
            bytes,
            format: opts.format,
            width: w,
            height: h,
            quality_used: 100,
            elapsed: start.elapsed(),
        });
    }

    let mut lo: u8 = 1;
    let mut hi: u8 = 100;
    let mut best: Option<(u8, Vec<u8>)> = None;
    let mut iterations = 0;

    while lo <= hi && iterations < 7 {
        iterations += 1;
        let mid = lo + (hi - lo) / 2;
        let bytes = encode_at_quality(&prepared, opts, mid)?;
        if (bytes.len() as u64) <= target_bytes {
            best = Some((mid, bytes));
            lo = mid.saturating_add(1);
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }

    let (quality, bytes) = match best {
        Some(pair) => pair,
        None => {
            // Nothing fit the budget: fall back to minimum quality.
            let bytes = encode_at_quality(&prepared, opts, 1)?;
            (1, bytes)
        }
    };

    Ok(EncodedOutput {
        bytes,
        format: opts.format,
        width: w,
        height: h,
        quality_used: quality,
        elapsed: start.elapsed(),
    })
}

/// Generic binary search usable with any size-measuring encode closure.
/// Returns the highest quality in `1..=100` whose measured size is
/// `<= target_bytes`, probing at most `max_iters` times. `measure` is also
/// called to produce the final bytes for the chosen quality via `encode`.
pub fn encode_to_target_with<F, E>(
    mut measure: F,
    target_bytes: u64,
) -> std::result::Result<(u8, Vec<u8>), Error>
where
    F: FnMut(u8) -> std::result::Result<Vec<u8>, E>,
    E: std::fmt::Display,
{
    let mut lo: u8 = 1;
    let mut hi: u8 = 100;
    let mut best: Option<(u8, Vec<u8>)> = None;
    let mut iterations = 0;
    while lo <= hi && iterations < 7 {
        iterations += 1;
        let mid = lo + (hi - lo) / 2;
        let bytes = measure(mid).map_err(|e| Error::Encode {
            format: "target-size".to_string(),
            message: e.to_string(),
        })?;
        if (bytes.len() as u64) <= target_bytes {
            best = Some((mid, bytes));
            lo = mid.saturating_add(1);
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    match best {
        Some(pair) => Ok(pair),
        None => {
            let bytes = measure(1).map_err(|e| Error::Encode {
                format: "target-size".to_string(),
                message: e.to_string(),
            })?;
            Ok((1, bytes))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{EncodeMode, OutputFormat};

    fn noisy_image(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
            // Pseudo-random-but-deterministic noise: hard to compress.
            let n = ((x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503)) >> 8) % 256;
            image::Rgb([
                n as u8,
                ((n * 3 + x) % 256) as u8,
                ((n * 7 + y) % 256) as u8,
            ])
        }))
    }

    #[test]
    fn hits_budget_for_jpeg() {
        let img = noisy_image(120, 90);
        let opts = CompressionOptions {
            format: OutputFormat::Jpeg,
            ..Default::default()
        };
        let target: u64 = 6000;
        let out = encode_to_target(&img, &opts, target).unwrap();
        assert!(
            (out.bytes.len() as u64) <= target || out.quality_used == 1,
            "size {} quality {} target {}",
            out.bytes.len(),
            out.quality_used,
            target
        );
        assert!((1..=100).contains(&out.quality_used));
    }

    #[test]
    fn tiny_budget_falls_back_to_quality_1() {
        let img = noisy_image(80, 60);
        let opts = CompressionOptions {
            format: OutputFormat::Jpeg,
            ..Default::default()
        };
        let out = encode_to_target(&img, &opts, 10).unwrap();
        assert_eq!(out.quality_used, 1);
    }

    #[test]
    fn huge_budget_uses_high_quality() {
        let img = noisy_image(40, 40);
        let opts = CompressionOptions {
            format: OutputFormat::Jpeg,
            ..Default::default()
        };
        let out = encode_to_target(&img, &opts, u64::MAX).unwrap();
        assert!(out.quality_used >= 90, "quality {}", out.quality_used);
    }

    #[test]
    fn binary_search_finds_max_fitting_quality() {
        let opts = CompressionOptions {
            format: OutputFormat::Jpeg,
            ..Default::default()
        };
        let img = noisy_image(64, 64);
        // Pick the size at quality 50 as the budget; search must land >= 50
        // but its own output must fit.
        let at50 = crate::encode::encode_at_quality(&img, &opts, 50).unwrap();
        let out = encode_to_target(&img, &opts, at50.len() as u64).unwrap();
        assert!((out.bytes.len() as u64) <= at50.len() as u64);
        assert!(out.quality_used >= 50);
    }

    #[test]
    fn generic_search_with_closure() {
        // Size grows linearly: size(q) = 100 * q.
        let target = 5000;
        let (q, bytes) = encode_to_target_with(
            |quality| Ok::<_, String>(vec![0u8; quality as usize * 100]),
            target,
        )
        .unwrap();
        assert_eq!(q, 50);
        assert_eq!(bytes.len(), 5000);
    }

    #[test]
    fn respects_mode_target_size() {
        let opts = CompressionOptions {
            format: OutputFormat::Jpeg,
            mode: EncodeMode::TargetSize(1234),
            ..Default::default()
        };
        assert_eq!(opts.target_bytes(), Some(1234));
    }
}
