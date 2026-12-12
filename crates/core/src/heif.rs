//! HEIC/HEIF decoding.
//!
//! Detection is format-level (ISO-BMFF `ftyp` brand sniffing) so the picker,
//! drag-and-drop, and batch scanner can recognize these files even on
//! builds without a decoder linked.
//!
//! Decoding backends:
//! - macOS: Apple's built-in ImageIO/CoreGraphics frameworks — no external
//!   libraries, ships in every release binary.
//! - Windows/Linux (behind the `heic` Cargo feature): `libheif-rs`, which
//!   CI/release builds link statically. libheif applies the HEIF
//!   orientation transforms (`irot`/`imir`) during decode, so pixels are
//!   returned already upright and must NOT be EXIF-rotated again.
//!
//! Decoded pixels never carry source metadata into re-encodes: everything
//! downstream re-encodes from raw pixels, so EXIF/GPS/XMP is stripped just
//! like every other input format.

use image::DynamicImage;

use crate::error::{Error, Result};

/// HEIF brands that indicate a HEIC/HEIF still image (ISO-BMFF `ftyp`).
const HEIF_BRANDS: [&[u8; 4]; 14] = [
    b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"hevm", b"hevs", b"mif1", b"mif2",
    b"msf1", b"avif", b"avis", b"mp41",
];

/// Sniff an ISO-BMFF `ftyp` box for a HEIF brand. Returns false for short
/// or non-HEIF inputs.
pub fn is_heif(bytes: &[u8]) -> bool {
    // ftyp layout: [size: u32be][brand: 4][minor: u32be][compatible brands..]
    if bytes.len() < 12 {
        return false;
    }
    if &bytes[4..8] != b"ftyp" {
        return false;
    }
    let major = &bytes[8..12];
    if HEIF_BRANDS.iter().any(|b| *b == major) {
        return true;
    }
    // Major brand unknown: check the compatible-brand list.
    bytes[16..]
        .chunks_exact(4)
        .any(|chunk| HEIF_BRANDS.iter().any(|b| b.as_slice() == chunk))
}

/// Decode HEIC/HEIF bytes into an upright image.
///
/// `source_width`/`source_height` are the stored (pre-orientation)
/// dimensions when the backend can report them; backends that already
/// apply orientation return the decoded dimensions for both.
pub fn decode_heif(bytes: &[u8]) -> Result<(DynamicImage, u32, u32)> {
    if !is_heif(bytes) {
        return Err(Error::InvalidOption(
            "not a HEIF file (missing ftyp brand)".into(),
        ));
    }
    platform::decode(bytes)
}

#[cfg(target_os = "macos")]
mod platform {
    //! ImageIO/CoreGraphics backend (available on both Apple-silicon and
    //! Intel Macs; frameworks ship with the OS).
    //!
    //! `CGImageSourceCreateThumbnailAtIndex` with
    //! `kCGImageThumbnailTransform` applies the file's orientation, so the
    //! returned pixels are already upright — matching libheif behavior on
    //! other platforms. The full-resolution image is requested (no max
    //! pixel size), which decodes the primary image at native resolution.

    use super::*;
    use std::os::raw::{c_char, c_void};
    use std::ptr::NonNull;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDataRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CGImageSourceRef = *const c_void;
    type CGImageRef = *const c_void;
    type CGContextRef = *const c_void;
    type CGColorSpaceRef = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreate(kAllocator: CFTypeRef, bytes: *const u8, length: isize) -> CFDataRef;
        fn CFRelease(cf: CFTypeRef);
        fn CFStringCreateWithCString(
            alloc: CFTypeRef,
            cStr: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFDictionaryCreateMutable(
            allocator: CFTypeRef,
            capacity: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *mut c_void;
        // Standard CF dictionary callbacks: retain/release keys and values.
        // Passing NULL callbacks instead would leave the dictionary holding
        // dangling pointers once our guards drop — ImageIO deep-copies the
        // options and crashes on the freed objects.
        #[link_name = "kCFTypeDictionaryKeyCallBacks"]
        static kCFTypeDictionaryKeyCallBacks: c_void;
        #[link_name = "kCFTypeDictionaryValueCallBacks"]
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionarySetValue(dict: *mut c_void, key: CFTypeRef, value: CFTypeRef);
        fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
        fn CFNumberGetValue(number: CFTypeRef, theType: isize, valuePtr: *mut c_void) -> u8;
        fn CFNumberCreate(
            allocator: CFTypeRef,
            theType: isize,
            valuePtr: *const c_void,
        ) -> CFTypeRef;
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithData(
            data: CFDataRef,
            options: CFDictionaryRef,
        ) -> CGImageSourceRef;
        fn CGImageSourceCreateImageAtIndex(
            source: CGImageSourceRef,
            index: usize,
            options: CFDictionaryRef,
        ) -> CGImageRef;
        fn CGImageSourceGetCount(source: CGImageSourceRef) -> usize;
        fn CGImageSourceCopyPropertiesAtIndex(
            source: CGImageSourceRef,
            index: usize,
            options: CFDictionaryRef,
        ) -> CFTypeRef;
        fn CGImageGetWidth(image: CGImageRef) -> usize;
        fn CGImageGetHeight(image: CGImageRef) -> usize;
        fn CGImageGetAlphaInfo(image: CGImageRef) -> u32;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: CGColorSpaceRef,
            bitmap_info: u32,
        ) -> CGContextRef;
        fn CGContextDrawImage(ctx: CGContextRef, rect: CGRect, image: CGImageRef);
    }

    /// Owned CGContext: released exactly once on drop.
    struct CgContext(CGContextRef);
    impl Drop for CgContext {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }

    /// Owned CGColorSpace: released exactly once on drop.
    struct CgColorSpace(CGColorSpaceRef);
    impl Drop for CgColorSpace {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }

    #[repr(C)]
    struct CGRect {
        origin_x: f64,
        origin_y: f64,
        width: f64,
        height: f64,
    }

    const KCF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    // kCFNumberSInt32Type
    const KCF_NUMBER_SINT32: isize = 3;
    // CGImageAlphaInfo.premultipliedLast
    const CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
    // CGBitmapInfo: byte order 32-bit big-endian host order for RGBA output
    const CGBITMAP_BYTE_ORDER_32_BIG: u32 = 0x4000;
    const CG_IMAGE_ALPHA_NONE_SKIP_LAST: u32 = 6;

    struct CfGuard(NonNull<c_void>);
    impl Drop for CfGuard {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0.as_ptr()) };
        }
    }

    fn guard(ptr: CFTypeRef) -> Option<CfGuard> {
        NonNull::new(ptr as *mut c_void).map(CfGuard)
    }

    fn cf_string(s: &[u8]) -> Option<CfGuard> {
        let mut terminated = s.to_vec();
        terminated.push(0);
        let ptr = unsafe {
            CFStringCreateWithCString(
                std::ptr::null(),
                terminated.as_ptr() as *const c_char,
                KCF_STRING_ENCODING_UTF8,
            )
        };
        guard(ptr)
    }

    fn cf_bool(v: bool) -> Option<CfGuard> {
        // Encode as CFNumber 1/0; ImageIO accepts numeric values for its
        // boolean options.
        let n: i32 = if v { 1 } else { 0 };
        let ptr = unsafe {
            CFNumberCreate(
                std::ptr::null(),
                KCF_NUMBER_SINT32,
                &n as *const i32 as *const c_void,
            )
        };
        guard(ptr)
    }

    fn options_dict(pairs: &[(&[u8], CfGuard)]) -> Option<CfGuard> {
        let dict = unsafe {
            CFDictionaryCreateMutable(
                std::ptr::null(),
                0,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        };
        let dict = guard(dict)?;
        // Keep key strings alive for the whole dictionary lifetime; the
        // dictionary retains them on insertion, our guards release at the
        // end of this function.
        let mut key_guards: Vec<CfGuard> = Vec::with_capacity(pairs.len());
        for (key, value) in pairs {
            // Move the guard itself into the vec (NonNull is Copy; copying
            // the pointer out would double-release the CFString).
            let key_cf = cf_string(key)?;
            key_guards.push(key_cf);
            unsafe {
                CFDictionarySetValue(
                    dict.0.as_ptr(),
                    key_guards.last().unwrap().0.as_ptr(),
                    value.0.as_ptr(),
                );
            }
        }
        Some(dict)
    }

    pub fn decode(bytes: &[u8]) -> Result<(DynamicImage, u32, u32)> {
        unsafe {
            let data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
            let data = guard(data).ok_or_else(|| heif_err("CFDataCreate failed"))?;

            let should_cache_val =
                cf_bool(true).ok_or_else(|| heif_err("CFNumberCreate failed"))?;
            let source_opts =
                options_dict(&[(b"kCGImageSourceShouldCacheImmediately", should_cache_val)])
                    .ok_or_else(|| heif_err("CFDictionaryCreateMutable failed"))?;

            let source = CGImageSourceCreateWithData(data.0.as_ptr(), source_opts.0.as_ptr());
            let source = guard(source)
                .ok_or_else(|| heif_err("CGImageSourceCreateWithData failed (corrupt HEIF?)"))?;

            if CGImageSourceGetCount(source.0.as_ptr()) == 0 {
                return Err(heif_err("HEIF contains no images"));
            }

            // Orientation from the image properties (EXIF-style 1..=8).
            // Applied manually below, mirroring the `image` crate path, so
            // nothing is double-rotated.
            let orientation = read_orientation(source.0.as_ptr());

            let image = CGImageSourceCreateImageAtIndex(source.0.as_ptr(), 0, std::ptr::null());
            let image =
                guard(image).ok_or_else(|| heif_err("CGImageSourceCreateImageAtIndex failed"))?;

            let width = CGImageGetWidth(image.0.as_ptr());
            let height = CGImageGetHeight(image.0.as_ptr());
            if width == 0 || height == 0 {
                return Err(heif_err("HEIF decoded to zero size"));
            }

            let has_alpha = CGImageGetAlphaInfo(image.0.as_ptr()) != CG_IMAGE_ALPHA_NONE_SKIP_LAST
                && CGImageGetAlphaInfo(image.0.as_ptr()) != 0;
            let bpc = 8usize;
            let bytes_per_row = width * 4;
            let mut buffer = vec![0u8; bytes_per_row * height];

            let space = CGColorSpaceCreateDeviceRGB();
            if space.is_null() {
                return Err(heif_err("CGColorSpaceCreateDeviceRGB failed"));
            }
            let space = CgColorSpace(space);
            let bitmap_info = if has_alpha {
                CG_IMAGE_ALPHA_PREMULTIPLIED_LAST | CGBITMAP_BYTE_ORDER_32_BIG
            } else {
                CG_IMAGE_ALPHA_NONE_SKIP_LAST | CGBITMAP_BYTE_ORDER_32_BIG
            };
            let ctx = CGBitmapContextCreate(
                buffer.as_mut_ptr() as *mut c_void,
                width,
                height,
                bpc,
                bytes_per_row,
                space.0,
                bitmap_info,
            );
            if ctx.is_null() {
                return Err(heif_err("CGBitmapContextCreate failed"));
            }
            let ctx = CgContext(ctx);
            CGContextDrawImage(
                ctx.0,
                CGRect {
                    origin_x: 0.0,
                    origin_y: 0.0,
                    width: width as f64,
                    height: height as f64,
                },
                image.0.as_ptr(),
            );
            // Context and color space release exactly once when the typed
            // guards drop at the end of this scope.

            // Bitmap contexts store the first row in memory as the top of
            // the image, matching DynamicImage's top-left origin — no
            // vertical flip needed (verified against the C probe).
            let flipped = buffer;

            let dynamic = if has_alpha {
                DynamicImage::ImageRgba8(
                    image::RgbaImage::from_raw(width as u32, height as u32, flipped)
                        .ok_or_else(|| heif_err("RGBA buffer size mismatch"))?,
                )
            } else {
                // Buffer is RGBA with opaque alpha; keep RGB for smaller
                // downstream buffers by dropping alpha.
                let mut rgb = Vec::with_capacity(width * height * 3);
                for px in flipped.chunks_exact(4) {
                    rgb.extend_from_slice(&px[..3]);
                }
                DynamicImage::ImageRgb8(
                    image::RgbImage::from_raw(width as u32, height as u32, rgb)
                        .ok_or_else(|| heif_err("RGB buffer size mismatch"))?,
                )
            };

            // Apply the stored orientation exactly once (the raw CGImage
            // is unrotated), matching the `image` crate's decode path.
            let stored_w = dynamic.width();
            let stored_h = dynamic.height();
            let mut dynamic = dynamic;
            dynamic.apply_orientation(orientation);
            Ok((dynamic, stored_w, stored_h))
        }
    }

    /// Read `kCGImagePropertyOrientation` (1..=8) from the image at index
    /// 0. Returns `NoTransforms` when unavailable or unreadable.
    unsafe fn read_orientation(source: CGImageSourceRef) -> image::metadata::Orientation {
        use image::metadata::Orientation;
        let props = unsafe { CGImageSourceCopyPropertiesAtIndex(source, 0, std::ptr::null()) };
        let Some(props) = guard(props) else {
            return Orientation::NoTransforms;
        };
        let Some(key) = cf_string(b"Orientation") else {
            return Orientation::NoTransforms;
        };
        let value = unsafe { CFDictionaryGetValue(props.0.as_ptr(), key.0.as_ptr()) };
        if value.is_null() {
            return Orientation::NoTransforms;
        }
        let mut n: i32 = 1;
        let ok = unsafe {
            CFNumberGetValue(value, KCF_NUMBER_SINT32, &mut n as *mut i32 as *mut c_void)
        };
        if ok == 0 {
            return Orientation::NoTransforms;
        }
        Orientation::from_exif(n as u8).unwrap_or(Orientation::NoTransforms)
    }

    fn heif_err(msg: &str) -> Error {
        Error::Encode {
            format: "HEIF".to_string(),
            message: msg.to_string(),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    #[cfg(feature = "heic")]
    pub fn decode(bytes: &[u8]) -> Result<(DynamicImage, u32, u32)> {
        use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};

        let ctx = HeifContext::read_from_bytes(bytes).map_err(|e| Error::Encode {
            format: "HEIF".to_string(),
            message: format!("failed to parse HEIF: {e}"),
        })?;
        let handle = ctx.primary_image_handle().map_err(|e| Error::Encode {
            format: "HEIF".to_string(),
            message: format!("HEIF has no primary image: {e}"),
        })?;
        // libheif's decode applies irot/imir orientation transforms itself.
        // Do NOT apply EXIF orientation again afterwards.
        let lib = LibHeif::new();
        let image = lib
            .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgb), None)
            .map_err(|e| Error::Encode {
                format: "HEIF".to_string(),
                message: format!("HEIF decode failed: {e}"),
            })?;

        let width = image.width() as usize;
        let height = image.height() as usize;
        if width == 0 || height == 0 {
            return Err(Error::Encode {
                format: "HEIF".to_string(),
                message: "HEIF decoded to zero size".into(),
            });
        }

        let planes = image.planes();
        let plane = planes.interleaved.ok_or_else(|| Error::Encode {
            format: "HEIF".to_string(),
            message: "HEIF decode produced no interleaved plane".into(),
        })?;
        let stride = plane.stride;
        let row_bytes = width * 3;
        let mut rgb = Vec::with_capacity(row_bytes * height);
        for y in 0..height {
            let start = y * stride;
            let end = (start + row_bytes).min(plane.data.len());
            rgb.extend_from_slice(&plane.data[start..end]);
        }

        let dynamic = DynamicImage::ImageRgb8(
            image::RgbImage::from_raw(width as u32, height as u32, rgb).ok_or_else(|| {
                Error::Encode {
                    format: "HEIF".to_string(),
                    message: "RGB buffer size mismatch".into(),
                }
            })?,
        );
        Ok((dynamic, width as u32, height as u32))
    }

    #[cfg(not(feature = "heic"))]
    pub fn decode(bytes: &[u8]) -> Result<(DynamicImage, u32, u32)> {
        let _ = bytes;
        Err(Error::InvalidOption(
            "HEIC/HEIF decoding requires the `heic` feature on this platform".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&24u32.to_be_bytes());
        v.extend_from_slice(b"ftyp");
        v.extend_from_slice(brand);
        v.extend_from_slice(&0u32.to_be_bytes());
        v.extend_from_slice(b"heic");
        v.extend_from_slice(b"mif1");
        v
    }

    #[test]
    fn detects_heic_brands() {
        assert!(is_heif(&ftyp(b"heic")));
        assert!(is_heif(&ftyp(b"heix")));
        assert!(is_heif(&ftyp(b"mif1")));
        assert!(is_heif(&ftyp(b"avif")));
    }

    #[test]
    fn detects_via_compatible_brands() {
        // Unknown major brand, but compatible list contains heic.
        assert!(is_heif(&ftyp(b"xxxx")));
    }

    #[test]
    fn rejects_short_and_non_heif_inputs() {
        assert!(!is_heif(&[]));
        assert!(!is_heif(b"short"));
        assert!(!is_heif(b"\x89PNG\r\n\x1a\n........"));
        let mut mp4 = ftyp(b"isom");
        mp4[16..20].copy_from_slice(b"isom");
        mp4[20..24].copy_from_slice(b"iso2");
        assert!(!is_heif(&mp4));
    }

    #[test]
    fn malformed_heif_errors_gracefully() {
        // Valid brand header, garbage payload: must error, never panic.
        let mut garbage = ftyp(b"heic");
        garbage.extend_from_slice(&[0xAB; 64]);
        assert!(decode_heif(&garbage).is_err());
        assert!(decode_heif(b"not a heif file at all").is_err());
        assert!(decode_heif(&[]).is_err());
    }
}
