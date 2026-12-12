//! Real-file HEIC decode test (macOS ImageIO backend).
//!
//! Generates a small PNG with the `image` crate, converts it to HEIC with
//! the system `sips` tool, then decodes it through the core ImageIO path
//! and verifies dimensions. Runs only on macOS.

#![cfg(target_os = "macos")]

use std::io::Cursor;
use std::process::Command;

#[test]
fn decodes_real_heic_file() {
    let dir = std::env::temp_dir().join(format!("heif-decode-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let png_path = dir.join("test.png");
    let heic_path = dir.join("test.heic");

    // 64x48 gradient PNG.
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(64, 48, |x, y| {
        image::Rgb([
            ((x * 4) % 256) as u8,
            ((y * 5) % 256) as u8,
            ((x + y) % 256) as u8,
        ])
    }));
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("write png");
    std::fs::write(&png_path, png).expect("write png file");

    let status = Command::new("sips")
        .args(["-s", "format", "heic"])
        .arg(&png_path)
        .arg("--out")
        .arg(&heic_path)
        .status()
        .expect("run sips");
    assert!(status.success(), "sips HEIC conversion failed");

    let bytes = std::fs::read(&heic_path).expect("read generated HEIC");
    assert!(slimpix_core::is_heif(&bytes));
    let decoded = slimpix_core::decode_bytes(&bytes).expect("HEIC decode must succeed");
    assert_eq!(decoded.image.width(), 64);
    assert_eq!(decoded.image.height(), 48);

    // Pixel-level orientation check: the gradient's green channel grows
    // with y, so the top row must be dark and the bottom row bright.
    // (Regression: the bitmap-context buffer is already top-down; an
    // extra manual flip used to mirror every HEIC vertically.)
    let rgb = decoded.image.to_rgb8();
    let top_g = rgb.get_pixel(0, 0).0[1];
    let bottom_g = rgb.get_pixel(0, 47).0[1];
    assert!(top_g < 50, "top row green {top_g}, expected near 0");
    assert!(
        bottom_g > 180,
        "bottom row green {bottom_g}, expected near 235"
    );

    std::fs::remove_dir_all(&dir).ok();
}
