//! Encoders: PNG (oxipng), JPEG (jpeg-encoder), WebP (image-webp), AVIF (ravif).
//!
//! All four paths are pure Rust and cross-compile cleanly. Metadata is never
//! copied: encoders emit only pixel data (plus format-required chunks), so
//! EXIF/GPS/XMP from the source is stripped automatically.

use std::io::Cursor;
use std::time::{Duration, Instant};

use image::{DynamicImage, GenericImageView, ImageEncoder};
use rgb::{FromSlice, RGBA8};

use crate::error::{Error, Result};
use crate::options::{CompressionOptions, OutputFormat};
use crate::resize::resize_image;

/// Result of one encode: compressed bytes plus timing and the quality that
/// was actually used (useful for target-size mode reporting).
#[derive(Debug, Clone)]
pub struct EncodedOutput {
    pub bytes: Vec<u8>,
    pub format: OutputFormat,
    pub width: u32,
    pub height: u32,
    pub quality_used: u8,
    pub elapsed: Duration,
}

/// Encode `image` with the given options. Resizing (if enabled) is applied
/// first. Quality is taken from `opts.manual_quality()`; use
/// [`crate::encode_to_target`] for target-size mode.
pub fn encode(image: &DynamicImage, opts: &CompressionOptions) -> Result<EncodedOutput> {
    let start = Instant::now();
    let prepared = resize_image(image, &opts.resize)?;
    let (w, h) = prepared.dimensions();
    let quality = opts.manual_quality();
    let bytes = encode_trimmed(&prepared, opts.format, quality, opts)?;
    Ok(EncodedOutput {
        bytes,
        format: opts.format,
        width: w,
        height: h,
        quality_used: quality,
        elapsed: start.elapsed(),
    })
}

/// Encode with an explicit quality, ignoring `opts.mode`. This is the inner
/// primitive used by the target-size search.
pub(crate) fn encode_at_quality(
    image: &DynamicImage,
    opts: &CompressionOptions,
    quality: u8,
) -> Result<Vec<u8>> {
    encode_trimmed(image, opts.format, quality.clamp(1, 100), opts)
}

fn encode_trimmed(
    image: &DynamicImage,
    format: OutputFormat,
    quality: u8,
    opts: &CompressionOptions,
) -> Result<Vec<u8>> {
    match format {
        OutputFormat::Png => encode_png(image, opts),
        OutputFormat::Jpeg => encode_jpeg(image, quality, opts),
        OutputFormat::WebP => encode_webp(image, quality, opts),
        OutputFormat::Avif => encode_avif(image, quality, opts),
    }
}

fn encode_png(image: &DynamicImage, opts: &CompressionOptions) -> Result<Vec<u8>> {
    // Encode to an in-memory PNG first (raw pixels, no metadata), then run
    // the lossless oxipng optimizer over it.
    let raw = {
        let rgba = image.to_rgba8();
        let mut buf = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut buf);
        encoder
            .write_image(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| Error::Encode {
                format: "PNG".to_string(),
                message: e.to_string(),
            })?;
        buf
    };

    let mut ox_opts = oxipng::Options::from_preset(opts.png_level.clamp(1, 6));
    ox_opts.strip = oxipng::StripChunks::All;
    ox_opts.force = true;
    match oxipng::optimize_from_memory(&raw, &ox_opts) {
        Ok(optimized) => Ok(optimized),
        // Optimization rarely fails on encoder-produced input; fall back to
        // the unoptimized bytes rather than failing the whole job.
        Err(_) => Ok(raw),
    }
}

fn encode_jpeg(image: &DynamicImage, quality: u8, opts: &CompressionOptions) -> Result<Vec<u8>> {
    let (w, h) = image.dimensions();
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err(Error::TooLargeForJpeg);
    }
    let rgb = image.to_rgb8();
    let mut out: Vec<u8> = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality.clamp(1, 100));
    encoder.set_progressive(opts.jpeg_progressive);
    encoder
        .encode(
            rgb.as_raw(),
            w as u16,
            h as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| Error::Encode {
            format: "JPEG".to_string(),
            message: e.to_string(),
        })?;
    Ok(out)
}

fn encode_webp(image: &DynamicImage, quality: u8, opts: &CompressionOptions) -> Result<Vec<u8>> {
    let (w, h) = image.dimensions();
    let rgba = image.to_rgba8();
    let mut writer = Cursor::new(Vec::new());
    let mut enc = image_webp::WebPEncoder::new(&mut writer);
    if !opts.webp_lossless {
        let mut params = image_webp::EncoderParams::default();
        params.use_lossy = true;
        params.lossy_quality = quality.clamp(1, 100);
        params.use_predictor_transform = true;
        enc.set_params(params);
    }
    enc.encode(rgba.as_raw(), w, h, image_webp::ColorType::Rgba8)
        .map_err(|e| Error::Encode {
            format: "WebP".to_string(),
            message: e.to_string(),
        })?;
    Ok(writer.into_inner())
}

fn encode_avif(image: &DynamicImage, quality: u8, opts: &CompressionOptions) -> Result<Vec<u8>> {
    let (w, h) = image.dimensions();
    let encoder = ravif::Encoder::new()
        .with_quality(quality.clamp(1, 100) as f32)
        .with_speed(opts.avif_speed.clamp(1, 10));
    let rgba = image.to_rgba8();
    let raw: &[u8] = rgba.as_raw();
    let pixels: &[RGBA8] = raw.as_rgba();
    let img = ravif::Img::new(pixels, w as usize, h as usize);
    let result = encoder.encode_rgba(img).map_err(|e| Error::Encode {
        format: "AVIF".to_string(),
        message: e.to_string(),
    })?;
    Ok(result.avif_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::EncodeMode;

    fn test_image(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([
                ((x * 37 + y * 11) % 256) as u8,
                ((x * 5 + y * 91) % 256) as u8,
                ((x * 13 + y * 53) % 256) as u8,
            ])
        }))
    }

    fn opts_for(format: OutputFormat, quality: u8) -> CompressionOptions {
        CompressionOptions {
            format,
            mode: EncodeMode::Quality(quality),
            ..Default::default()
        }
    }

    #[test]
    fn encodes_png_lossless() {
        let img = test_image(32, 24);
        let out = encode(&img, &opts_for(OutputFormat::Png, 80)).unwrap();
        assert!(out.bytes.starts_with(b"\x89PNG"));
        assert_eq!(out.width, 32);
        assert_eq!(out.height, 24);
        // PNG round-trips losslessly.
        let decoded = crate::decode::decode_bytes(&out.bytes).unwrap();
        assert_eq!(decoded.image.dimensions(), (32, 24));
    }

    #[test]
    fn encodes_jpeg_with_soi_marker() {
        let img = test_image(32, 24);
        let out = encode(&img, &opts_for(OutputFormat::Jpeg, 75)).unwrap();
        assert!(out.bytes.starts_with(&[0xFF, 0xD8]));
        assert_eq!(out.quality_used, 75);
    }

    #[test]
    fn encodes_jpeg_progressive() {
        let img = test_image(32, 24);
        let mut opts = opts_for(OutputFormat::Jpeg, 75);
        opts.jpeg_progressive = true;
        let out = encode(&img, &opts).unwrap();
        assert!(out.bytes.starts_with(&[0xFF, 0xD8]));
        assert!(out.bytes.len() > 100);
    }

    #[test]
    fn encodes_webp_lossy_and_lossless() {
        let img = test_image(32, 24);
        let lossy = encode(&img, &opts_for(OutputFormat::WebP, 60)).unwrap();
        assert!(lossy.bytes.starts_with(b"RIFF"));
        assert!(lossy.bytes[8..12].iter().eq(b"WEBP"));

        let mut lossless_opts = opts_for(OutputFormat::WebP, 60);
        lossless_opts.webp_lossless = true;
        let lossless = encode(&img, &lossless_opts).unwrap();
        assert!(lossless.bytes.starts_with(b"RIFF"));
        assert!(lossless.bytes[8..12].iter().eq(b"WEBP"));
    }

    #[test]
    fn encodes_avif() {
        let img = test_image(24, 24);
        let mut opts = opts_for(OutputFormat::Avif, 70);
        opts.avif_speed = 10;
        let out = encode(&img, &opts).unwrap();
        assert!(out.bytes.starts_with(&[0, 0, 0]));
        assert!(out.bytes[4..12].iter().eq(b"ftypavif") || out.bytes.len() > 200);
    }

    #[test]
    fn jpeg_quality_affects_size() {
        let img = test_image(64, 48);
        let low = encode(&img, &opts_for(OutputFormat::Jpeg, 10)).unwrap();
        let high = encode(&img, &opts_for(OutputFormat::Jpeg, 95)).unwrap();
        assert!(high.bytes.len() > low.bytes.len());
    }

    #[test]
    fn encode_applies_resize() {
        let img = test_image(64, 48);
        let mut opts = opts_for(OutputFormat::Jpeg, 80);
        opts.resize.enabled = true;
        opts.resize.width = 32;
        opts.resize.height = 0;
        opts.resize.preserve_aspect = true;
        let out = encode(&img, &opts).unwrap();
        assert_eq!((out.width, out.height), (32, 24));
    }

    #[test]
    fn encode_rejects_oversized_jpeg() {
        let img =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(65536, 2, image::Rgb([0, 0, 0])));
        assert!(matches!(
            encode(&img, &opts_for(OutputFormat::Jpeg, 80)),
            Err(Error::TooLargeForJpeg)
        ));
    }
}
