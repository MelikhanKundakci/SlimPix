//! Editable UI state for the compression settings sidebar.

use slimpix_core::{CompressionOptions, EncodeMode, OutputFormat, ResizeFilter, ResizeOptions};

/// Sidebar-editable settings. Converted into `CompressionOptions` for each
/// encode job.
#[derive(Debug, Clone)]
pub struct UiSettings {
    pub format: OutputFormat,
    pub target_mode: bool,
    pub quality: u8,
    /// Target size in KB (the UI works in KB; core works in bytes).
    pub target_kb: u32,
    pub png_level: u8,
    pub webp_lossless: bool,
    pub jpeg_progressive: bool,
    pub avif_speed: u8,
    pub resize_enabled: bool,
    pub resize_width: u32,
    pub resize_height: u32,
    pub preserve_aspect: bool,
    pub filter: ResizeFilter,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            format: OutputFormat::WebP,
            target_mode: false,
            quality: 80,
            target_kb: 200,
            png_level: 2,
            webp_lossless: false,
            jpeg_progressive: false,
            avif_speed: 6,
            resize_enabled: false,
            resize_width: 0,
            resize_height: 0,
            preserve_aspect: true,
            filter: ResizeFilter::Lanczos3,
        }
    }
}

impl UiSettings {
    pub fn to_options(&self) -> CompressionOptions {
        let mode = if self.target_mode && self.format.is_lossy() && !self.webp_lossless {
            EncodeMode::TargetSize((self.target_kb.max(1) as u64) * 1024)
        } else {
            EncodeMode::Quality(self.quality.clamp(1, 100))
        };
        CompressionOptions {
            format: self.format,
            mode,
            png_level: self.png_level.clamp(1, 6),
            webp_lossless: self.webp_lossless,
            jpeg_progressive: self.jpeg_progressive,
            avif_speed: self.avif_speed.clamp(1, 10),
            resize: ResizeOptions {
                enabled: self.resize_enabled,
                width: self.resize_width,
                height: self.resize_height,
                preserve_aspect: self.preserve_aspect,
                filter: self.filter,
            },
        }
    }

    /// Whether the target-size mode applies to the current format choice.
    pub fn target_applies(&self) -> bool {
        self.format.is_lossy() && !(self.format == OutputFormat::WebP && self.webp_lossless)
    }
}
