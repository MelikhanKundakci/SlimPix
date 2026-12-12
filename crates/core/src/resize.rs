//! Resizing via fast_image_resize (Lanczos3 / CatmullRom).

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, GenericImageView};

use crate::error::{Error, Result};
use crate::options::{ResizeFilter, ResizeOptions as SlResizeOptions};

/// Compute the output dimensions for a resize request.
///
/// - Both dimensions set + preserve aspect: fit inside, keeping aspect.
/// - One dimension set: derive the other from the source aspect.
/// - Neither set, or zero dimension without preservation: exact copy
///   (zero falls back to the source dimension).
pub fn target_dimensions(
    src_w: u32,
    src_h: u32,
    width: u32,
    height: u32,
    preserve_aspect: bool,
) -> (u32, u32) {
    let src_w = src_w.max(1);
    let src_h = src_h.max(1);

    if preserve_aspect {
        if width == 0 && height == 0 {
            return (src_w, src_h);
        }
        if width == 0 || height == 0 {
            let (w, h) = if width == 0 {
                (src_w, height)
            } else {
                (width, src_h)
            };
            let scale = if width == 0 {
                h as f64 / src_h as f64
            } else {
                w as f64 / src_w as f64
            };
            let nw = ((src_w as f64 * scale).round() as u32).max(1);
            let nh = ((src_h as f64 * scale).round() as u32).max(1);
            return (nw, nh);
        }
        // Both set: fit inside the box, preserve aspect.
        let scale = (width as f64 / src_w as f64).min(height as f64 / src_h as f64);
        let nw = ((src_w as f64 * scale).round() as u32).clamp(1, width);
        let nh = ((src_h as f64 * scale).round() as u32).clamp(1, height);
        (nw, nh)
    } else {
        let w = if width == 0 { src_w } else { width };
        let h = if height == 0 { src_h } else { height };
        (w.max(1), h.max(1))
    }
}

/// Map our filter enum onto fast_image_resize's convolution types.
/// Lanczos3 uses the Lanczos algorithm with a 3-lobe kernel; CatmullRom is
/// the classic bicubic Catmull-Rom spline.
fn filter_for(filter: ResizeFilter) -> FilterType {
    match filter {
        ResizeFilter::Lanczos3 => FilterType::Lanczos3,
        ResizeFilter::CatmullRom => FilterType::CatmullRom,
    }
}

/// Resize `image` according to `opts`. Returns the input clone when resize
/// is disabled or the target size equals the source size.
///
/// Builder for a resized 8-bit image of a given color type.
type BuildFn = fn(Vec<u8>, u32, u32) -> DynamicImage;

/// The resize runs on a normalized 8-bit RGBA copy (or RGB when there is no
/// alpha), which keeps `fast_image_resize` usage simple and predictable for
/// every decoded format, including 16-bit sources.
pub fn resize_image(image: &DynamicImage, opts: &SlResizeOptions) -> Result<DynamicImage> {
    if !opts.enabled {
        return Ok(image.clone());
    }
    let (sw, sh) = image.dimensions();
    let (tw, th) = target_dimensions(sw, sh, opts.width, opts.height, opts.preserve_aspect);
    if tw == sw && th == sh {
        return Ok(image.clone());
    }

    let has_alpha = image.color().has_alpha();
    let (src_buf, pixel_type, build): (Vec<u8>, PixelType, BuildFn) = if has_alpha {
        let rgba = image.to_rgba8();
        (rgba.as_raw().clone(), PixelType::U8x4, |buf, w, h| {
            DynamicImage::ImageRgba8(
                image::RgbaImage::from_raw(w, h, buf).expect("resized buffer size"),
            )
        })
    } else {
        let rgb = image.to_rgb8();
        (rgb.as_raw().clone(), PixelType::U8x3, |buf, w, h| {
            DynamicImage::ImageRgb8(
                image::RgbImage::from_raw(w, h, buf).expect("resized buffer size"),
            )
        })
    };

    let mut dst = Image::new(tw, th, pixel_type);
    let src = Image::from_vec_u8(sw, sh, src_buf, pixel_type).map_err(|e| Error::Encode {
        format: "resize".to_string(),
        message: e.to_string(),
    })?;

    let mut resizer = Resizer::new();
    let resize_opts =
        ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter_for(opts.filter)));
    resizer
        .resize(&src, &mut dst, Some(&resize_opts))
        .map_err(|e| Error::Encode {
            format: "resize".to_string(),
            message: e.to_string(),
        })?;

    Ok(build(dst.into_vec(), tw, th))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;

    fn gradient(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x * 255 / w.max(1)) as u8, (y * 255 / h.max(1)) as u8, 128])
        }))
    }

    #[test]
    fn dimensions_preserve_aspect_fit_inside() {
        assert_eq!(target_dimensions(400, 200, 100, 100, true), (100, 50));
        assert_eq!(target_dimensions(200, 400, 100, 100, true), (50, 100));
    }

    #[test]
    fn dimensions_single_side_derives_other() {
        assert_eq!(target_dimensions(400, 200, 100, 0, true), (100, 50));
        assert_eq!(target_dimensions(400, 200, 0, 50, true), (100, 50));
    }

    #[test]
    fn dimensions_exact_when_not_preserving() {
        assert_eq!(target_dimensions(400, 200, 100, 100, false), (100, 100));
        assert_eq!(target_dimensions(400, 200, 0, 100, false), (400, 100));
    }

    #[test]
    fn dimensions_noop_when_unset() {
        assert_eq!(target_dimensions(400, 200, 0, 0, true), (400, 200));
        assert_eq!(target_dimensions(400, 200, 0, 0, false), (400, 200));
    }

    #[test]
    fn resize_downscales() {
        let img = gradient(64, 48);
        let opts = SlResizeOptions {
            enabled: true,
            width: 32,
            height: 0,
            preserve_aspect: true,
            filter: ResizeFilter::Lanczos3,
        };
        let out = resize_image(&img, &opts).unwrap();
        assert_eq!(out.dimensions(), (32, 24));
    }

    #[test]
    fn resize_disabled_returns_clone() {
        let img = gradient(16, 16);
        let out = resize_image(&img, &SlResizeOptions::default()).unwrap();
        assert_eq!(out.dimensions(), (16, 16));
    }

    #[test]
    fn resize_catmull_rom() {
        let img = gradient(32, 32);
        let opts = SlResizeOptions {
            enabled: true,
            width: 16,
            height: 16,
            preserve_aspect: false,
            filter: ResizeFilter::CatmullRom,
        };
        let out = resize_image(&img, &opts).unwrap();
        assert_eq!(out.dimensions(), (16, 16));
    }
}
