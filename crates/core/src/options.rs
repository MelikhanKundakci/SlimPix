//! Compression settings shared by the single-image and batch pipelines.

/// Output image format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputFormat {
    Png,
    Jpeg,
    WebP,
    Avif,
}

impl OutputFormat {
    /// File extension without a leading dot, e.g. `jpg`.
    pub fn extension(&self) -> &'static str {
        match self {
            OutputFormat::Png => "png",
            OutputFormat::Jpeg => "jpg",
            OutputFormat::WebP => "webp",
            OutputFormat::Avif => "avif",
        }
    }

    /// Short display name, e.g. `JPEG`.
    pub fn label(&self) -> &'static str {
        match self {
            OutputFormat::Png => "PNG",
            OutputFormat::Jpeg => "JPEG",
            OutputFormat::WebP => "WebP",
            OutputFormat::Avif => "AVIF",
        }
    }

    /// Whether this format supports a manual quality setting or a target
    /// file size (i.e. it is lossy).
    pub fn is_lossy(&self) -> bool {
        !matches!(self, OutputFormat::Png)
    }

    /// Derive the output format from a file name or extension. Returns
    /// `None` for unknown extensions.
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(OutputFormat::Png),
            "jpg" | "jpeg" => Some(OutputFormat::Jpeg),
            "webp" => Some(OutputFormat::WebP),
            "avif" => Some(OutputFormat::Avif),
            _ => None,
        }
    }

    /// All formats, in display order.
    pub fn all() -> [Self; 4] {
        [
            OutputFormat::Png,
            OutputFormat::Jpeg,
            OutputFormat::WebP,
            OutputFormat::Avif,
        ]
    }
}

/// Resize filter kernels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeFilter {
    Lanczos3,
    CatmullRom,
}

impl ResizeFilter {
    pub fn label(&self) -> &'static str {
        match self {
            ResizeFilter::Lanczos3 => "Lanczos3",
            ResizeFilter::CatmullRom => "CatmullRom",
        }
    }
}

/// Optional resize step applied before encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeOptions {
    pub enabled: bool,
    /// Target width in pixels. `0` means "keep original width" when the
    /// other dimension is set, and vice versa.
    pub width: u32,
    pub height: u32,
    /// Preserve aspect ratio (derive the missing dimension from the source
    /// aspect). When false, both dimensions apply exactly (may distort).
    pub preserve_aspect: bool,
    pub filter: ResizeFilter,
}

impl Default for ResizeOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 0,
            height: 0,
            preserve_aspect: true,
            filter: ResizeFilter::Lanczos3,
        }
    }
}

/// How the encoder picks quality.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EncodeMode {
    /// Fixed quality 1..=100 (ignored for PNG).
    Quality(u8),
    /// Binary-search the highest quality whose output is `<= target_bytes`.
    TargetSize(u64),
}

/// Full set of compression settings for one encode job.
#[derive(Debug, Clone)]
pub struct CompressionOptions {
    pub format: OutputFormat,
    pub mode: EncodeMode,
    /// PNG optimization preset 1..=6 (oxipng levels). Ignored for other
    /// formats.
    pub png_level: u8,
    /// WebP lossless toggle. When true, quality is ignored.
    pub webp_lossless: bool,
    /// JPEG progressive encoding.
    pub jpeg_progressive: bool,
    /// AVIF encoder speed 1 (slowest, best compression) ..= 10 (fastest).
    pub avif_speed: u8,
    pub resize: ResizeOptions,
}

impl Default for CompressionOptions {
    fn default() -> Self {
        Self {
            format: OutputFormat::WebP,
            mode: EncodeMode::Quality(80),
            png_level: 2,
            webp_lossless: false,
            jpeg_progressive: false,
            avif_speed: 6,
            resize: ResizeOptions::default(),
        }
    }
}

impl CompressionOptions {
    /// Effective quality: `TargetSize` falls back to the supplied default
    /// while searching.
    pub fn manual_quality(&self) -> u8 {
        match self.mode {
            EncodeMode::Quality(q) => q.clamp(1, 100),
            EncodeMode::TargetSize(_) => 80,
        }
    }

    /// Target byte budget, if in target-size mode.
    pub fn target_bytes(&self) -> Option<u64> {
        match self.mode {
            EncodeMode::TargetSize(n) if n > 0 => Some(n),
            _ => None,
        }
    }

    pub fn is_lossy(&self) -> bool {
        match self.format {
            OutputFormat::WebP => !self.webp_lossless,
            other => other.is_lossy(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_extensions_round_trip() {
        for format in OutputFormat::all() {
            assert_eq!(
                OutputFormat::from_extension(format.extension()),
                Some(format)
            );
        }
        assert_eq!(
            OutputFormat::from_extension("JPG"),
            Some(OutputFormat::Jpeg)
        );
        assert_eq!(
            OutputFormat::from_extension("jpeg"),
            Some(OutputFormat::Jpeg)
        );
        assert_eq!(OutputFormat::from_extension("gif"), None);
    }

    #[test]
    fn defaults_are_sane() {
        let opts = CompressionOptions::default();
        assert_eq!(opts.manual_quality(), 80);
        assert_eq!(opts.target_bytes(), None);
        assert!(opts.is_lossy());
        assert_eq!(opts.avif_speed, 6);
        assert!((1..=6).contains(&opts.png_level));
    }

    #[test]
    fn quality_is_clamped() {
        let opts = CompressionOptions {
            mode: EncodeMode::Quality(0),
            ..Default::default()
        };
        assert_eq!(opts.manual_quality(), 1);
        let opts = CompressionOptions {
            mode: EncodeMode::Quality(250),
            ..Default::default()
        };
        assert_eq!(opts.manual_quality(), 100);
    }

    #[test]
    fn lossless_webp_is_not_lossy() {
        let opts = CompressionOptions {
            format: OutputFormat::WebP,
            webp_lossless: true,
            ..Default::default()
        };
        assert!(!opts.is_lossy());
    }
}
