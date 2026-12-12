//! Parallel batch processing.
//!
//! Every input is decoded, (optionally) resized, encoded with the shared
//! settings, and written next to the source with a suffix (or into an
//! output folder). Source files are never overwritten. Jobs run on the
//! rayon pool; per-file failures are collected instead of aborting the
//! batch.

use std::path::{Path, PathBuf};

use rayon::iter::ParallelIterator;
use rayon::prelude::*;

use crate::decode::decode_path;
use crate::encode::encode;
use crate::error::Result;
use crate::options::CompressionOptions;
use crate::target::encode_to_target;

/// Options controlling a batch run.
#[derive(Debug, Clone)]
pub struct BatchOptions {
    /// Shared compression settings.
    pub compression: CompressionOptions,
    /// Output folder. `None` writes next to each source file.
    pub output_dir: Option<PathBuf>,
    /// Suffix appended to the file stem, e.g. `_compressed`. Ignored when
    /// the output is a different folder than the source (still applied).
    pub suffix: String,
}

impl Default for BatchOptions {
    fn default() -> Self {
        Self {
            compression: CompressionOptions::default(),
            output_dir: None,
            suffix: "_compressed".to_string(),
        }
    }
}

/// Outcome for a single input file.
#[derive(Debug, Clone)]
pub struct BatchItemResult {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub error: Option<String>,
}

impl BatchItemResult {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }

    /// Bytes saved (negative when the output grew).
    pub fn saved(&self) -> i64 {
        self.input_bytes as i64 - self.output_bytes as i64
    }
}

/// Aggregate totals for a batch run.
#[derive(Debug, Clone, Default)]
pub struct BatchSummary {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub input_bytes: u64,
    pub output_bytes: u64,
}

impl BatchSummary {
    pub fn saved(&self) -> i64 {
        self.input_bytes as i64 - self.output_bytes as i64
    }

    pub fn savings_percent(&self) -> f64 {
        if self.input_bytes == 0 {
            0.0
        } else {
            self.saved() as f64 / self.input_bytes as f64 * 100.0
        }
    }
}

/// Compute the output path for `input` under the batch options. The format
/// extension comes from the compression settings.
pub fn output_path_for(input: &Path, opts: &BatchOptions) -> PathBuf {
    let ext = opts.compression.format.extension();
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".to_string());
    let file_name = format!("{stem}{}.{ext}", opts.suffix);
    match &opts.output_dir {
        Some(dir) => dir.join(file_name),
        None => match input.parent() {
            Some(parent) => parent.join(file_name),
            None => PathBuf::from(file_name),
        },
    }
}

fn process_one(input: &Path, opts: &BatchOptions) -> BatchItemResult {
    let input_bytes = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    let fail = |msg: String| BatchItemResult {
        input: input.to_path_buf(),
        output: None,
        input_bytes,
        output_bytes: 0,
        error: Some(msg),
    };

    let decoded = match decode_path(input) {
        Ok(d) => d,
        Err(e) => return fail(e.to_string()),
    };

    let encoded = match opts.compression.target_bytes() {
        Some(target) => encode_to_target(&decoded.image, &opts.compression, target),
        None => encode(&decoded.image, &opts.compression),
    };
    let encoded = match encoded {
        Ok(e) => e,
        Err(e) => return fail(e.to_string()),
    };

    let out_path = output_path_for(input, opts);
    if let Some(parent) = out_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return fail(format!("failed to create output folder: {e}"));
        }
    }
    match std::fs::write(&out_path, &encoded.bytes) {
        Ok(()) => BatchItemResult {
            input: input.to_path_buf(),
            output: Some(out_path),
            input_bytes,
            output_bytes: encoded.bytes.len() as u64,
            error: None,
        },
        Err(e) => fail(format!("failed to write output: {e}")),
    }
}

/// Process a batch in parallel. Results preserve input order. `on_progress`
/// is invoked after each file completes with (completed, total).
///
/// Note: progress callbacks fire from rayon worker threads; keep them cheap
/// (e.g. an atomic counter bump).
pub fn process_batch<F>(
    inputs: &[PathBuf],
    opts: &BatchOptions,
    on_progress: Option<F>,
) -> Vec<BatchItemResult>
where
    F: Fn(usize, usize) + Sync + Send,
{
    let total = inputs.len();
    let counter = std::sync::atomic::AtomicUsize::new(0);

    let results: Vec<BatchItemResult> = inputs
        .par_iter()
        .map(|input| {
            let result = process_one(input, opts);
            let done = counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            if let Some(cb) = &on_progress {
                cb(done, total);
            }
            result
        })
        .collect();
    results
}

/// Convenience: summarize a finished batch.
pub fn summarize(results: &[BatchItemResult]) -> BatchSummary {
    let mut summary = BatchSummary {
        total: results.len(),
        ..Default::default()
    };
    for r in results {
        summary.input_bytes += r.input_bytes;
        if r.ok() {
            summary.succeeded += 1;
            summary.output_bytes += r.output_bytes;
        } else {
            summary.failed += 1;
        }
    }
    summary
}

/// Compress a single file end-to-end (used by tests and simple callers).
pub fn process_file(input: &Path, opts: &BatchOptions) -> Result<BatchItemResult> {
    Ok(process_one(input, opts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{EncodeMode, OutputFormat};
    use std::io::Cursor;
    use std::time::Instant;

    fn write_test_png(path: &Path, w: u32, h: u32) {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([((x * 3 + y) % 256) as u8, ((y * 7) % 256) as u8, 99])
        }));
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        std::fs::write(path, buf).unwrap();
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "slimpix-test-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn output_path_uses_suffix_and_format() {
        let opts = BatchOptions {
            compression: CompressionOptions {
                format: OutputFormat::WebP,
                ..Default::default()
            },
            output_dir: None,
            suffix: "_compressed".into(),
        };
        assert_eq!(
            output_path_for(Path::new("/tmp/photo.jpg"), &opts),
            PathBuf::from("/tmp/photo_compressed.webp")
        );
        let opts2 = BatchOptions {
            output_dir: Some(PathBuf::from("/tmp/out")),
            ..opts
        };
        assert_eq!(
            output_path_for(Path::new("/tmp/photo.jpg"), &opts2),
            PathBuf::from("/tmp/out/photo_compressed.webp")
        );
    }

    #[test]
    fn batch_processes_files_and_never_overwrites_sources() {
        let dir = temp_dir("batch");
        let a = dir.join("a.png");
        let b = dir.join("b.png");
        write_test_png(&a, 40, 30);
        write_test_png(&b, 32, 32);
        let original_a = std::fs::read(&a).unwrap();

        let opts = BatchOptions {
            compression: CompressionOptions {
                format: OutputFormat::Jpeg,
                mode: EncodeMode::Quality(50),
                ..Default::default()
            },
            ..Default::default()
        };
        let inputs = vec![a.clone(), b.clone()];
        let results: Vec<BatchItemResult> = inputs
            .par_iter()
            .map(|p| process_one(p, &opts))
            .collect::<Vec<_>>();

        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r.ok()), "{results:?}");

        // Outputs exist with the suffix and JPEG extension.
        let out_a = dir.join("a_compressed.jpg");
        assert!(out_a.exists());
        assert!(std::fs::read(&out_a).unwrap().starts_with(&[0xFF, 0xD8]));

        // Source untouched.
        assert_eq!(std::fs::read(&a).unwrap(), original_a);

        let summary = summarize(&results);
        assert_eq!(summary.succeeded, 2);
        assert_eq!(summary.failed, 0);
        assert!(summary.input_bytes > 0);
        assert!(summary.output_bytes > 0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn batch_reports_per_file_errors_without_panicking() {
        let dir = temp_dir("batch-err");
        let bad = dir.join("broken.png");
        std::fs::write(&bad, b"not an image").unwrap();
        let opts = BatchOptions::default();
        let result = process_one(&bad, &opts);
        assert!(!result.ok());
        assert!(result.error.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn parallel_batch_preserves_order() {
        let dir = temp_dir("batch-order");
        let mut inputs = Vec::new();
        for i in 0..5 {
            let p = dir.join(format!("img{i}.png"));
            write_test_png(&p, 20 + i, 20);
            inputs.push(p);
        }
        let opts = BatchOptions {
            compression: CompressionOptions {
                format: OutputFormat::Jpeg,
                mode: EncodeMode::Quality(60),
                ..Default::default()
            },
            ..Default::default()
        };
        let start = Instant::now();
        let results = process_batch(&inputs, &opts, None::<fn(usize, usize)>);
        assert!(start.elapsed().as_millis() < 10_000);
        assert_eq!(results.len(), inputs.len());
        for (result, input) in results.iter().zip(inputs.iter()) {
            assert_eq!(&result.input, input);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
