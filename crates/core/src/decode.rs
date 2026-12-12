//! Orientation-safe decoding.
//!
//! [`decode_bytes`] reads the EXIF orientation reported by the decoder and
//! applies it to the pixels before handing the image back, so rotated phone
//! photos stay upright after metadata is stripped on re-encode.

use std::io::Cursor;
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::error::{Error, Result};

/// A decoded image that has already been rotated upright.
pub struct DecodedImage {
    pub image: DynamicImage,
    /// Source dimensions encoded in the file (before orientation is applied).
    pub source_width: u32,
    pub source_height: u32,
    /// Raw size of the encoded source, in bytes.
    pub source_bytes: u64,
}

/// Decode an image from memory, applying EXIF orientation.
///
/// HEIC/HEIF inputs go through the dedicated backend in [`crate::heif`],
/// which applies orientation during decode; the `image` EXIF path is
/// skipped entirely for those files so nothing is ever double-rotated.
pub fn decode_bytes(bytes: &[u8]) -> Result<DecodedImage> {
    if crate::heif::is_heif(bytes) {
        let (image, source_width, source_height) = crate::heif::decode_heif(bytes)?;
        return Ok(DecodedImage {
            image,
            source_width,
            source_height,
            source_bytes: bytes.len() as u64,
        });
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| Error::Encode {
            format: "decode".to_string(),
            message: e.to_string(),
        })?;
    if reader.format().is_none() {
        return Err(Error::UnsupportedFormat);
    }
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let (source_width, source_height) = decoder.dimensions();
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(DecodedImage {
        image,
        source_width,
        source_height,
        source_bytes: bytes.len() as u64,
    })
}

/// Decode an image file, applying EXIF orientation.
pub fn decode_path(path: &Path) -> Result<DecodedImage> {
    let bytes = std::fs::read(path).map_err(|e| Error::Io {
        path: path.to_path_buf(),
        source: e,
    })?;
    decode_bytes(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, RgbImage};

    fn solid_png(w: u32, h: u32) -> Vec<u8> {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, image::Rgb([200, 40, 90])));
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        buf
    }

    #[test]
    fn decodes_png_and_reports_dimensions() {
        let decoded = decode_bytes(&solid_png(48, 32)).unwrap();
        assert_eq!(decoded.image.width(), 48);
        assert_eq!(decoded.image.height(), 32);
        assert_eq!(decoded.source_width, 48);
        assert_eq!(decoded.source_height, 32);
        assert!(decoded.source_bytes > 0);
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode_bytes(b"this is not an image file at all......").is_err());
        assert!(decode_bytes(&[]).is_err());
    }

    #[test]
    fn decodes_jpeg() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(24, 24, image::Rgb([10, 20, 30])));
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Jpeg)
            .unwrap();
        let decoded = decode_bytes(&buf).unwrap();
        assert_eq!(decoded.image.width(), 24);
        assert_eq!(decoded.image.height(), 24);
    }
}
