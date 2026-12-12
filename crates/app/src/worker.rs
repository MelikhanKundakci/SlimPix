//! Background preview worker.
//!
//! The UI posts compression jobs with a monotonic `job_id`; the worker
//! processes them one at a time and only reports results for the newest
//! job (latest-wins). Stale encodes are dropped, so dragging the quality
//! slider never piles up work. Results come back over a crossbeam channel
//! together with the repaint context so the caller can wake the UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, unbounded};
use image::DynamicImage;
use slimpix_core::CompressionOptions;

/// A preview encode request.
pub struct PreviewJob {
    pub job_id: u64,
    pub image: Arc<DynamicImage>,
    pub options: CompressionOptions,
}

/// Result of a finished preview encode.
pub struct PreviewResult {
    pub job_id: u64,
    pub encoded: slimpix_core::EncodedOutput,
    /// RGBA pixels of the (possibly resized) output, decoded back for the
    /// comparison view.
    pub preview_rgba: Vec<u8>,
    pub preview_width: u32,
    pub preview_height: u32,
}

pub struct PreviewWorker {
    tx: Sender<PreviewJob>,
    pub rx: Receiver<PreviewResult>,
    latest_sent: Arc<AtomicU64>,
}

impl PreviewWorker {
    pub fn new(ctx: egui::Context) -> Self {
        let (job_tx, job_rx) = unbounded::<PreviewJob>();
        let (res_tx, res_rx) = unbounded::<PreviewResult>();
        let latest_sent = Arc::new(AtomicU64::new(0));
        let latest_worker = Arc::clone(&latest_sent);

        std::thread::spawn(move || {
            while let Ok(job) = job_rx.recv() {
                let job_id = job.job_id;
                // Skip jobs that are already stale on pickup.
                if job_id != latest_worker.load(Ordering::SeqCst) {
                    continue;
                }
                let result = run_job(job);
                if let Ok(result) = result {
                    // Only deliver if still the newest request.
                    if result.job_id == latest_worker.load(Ordering::SeqCst) {
                        let _ = res_tx.send(result);
                        ctx.request_repaint();
                    }
                }
            }
        });

        Self {
            tx: job_tx,
            rx: res_rx,
            latest_sent,
        }
    }

    pub fn submit(&self, job: PreviewJob) {
        let id = job.job_id;
        self.latest_sent.store(id, Ordering::SeqCst);
        let _ = self.tx.send(job);
    }
}

fn run_job(job: PreviewJob) -> Result<PreviewResult, String> {
    let image: &DynamicImage = &job.image;
    let encoded = match job.options.target_bytes() {
        Some(target) => slimpix_core::encode_to_target(image, &job.options, target)
            .map_err(|e| e.to_string())?,
        None => slimpix_core::encode(image, &job.options).map_err(|e| e.to_string())?,
    };
    // Decode the compressed bytes back to pixels for display. This mirrors
    // what a downstream viewer would show, including quantisation artifacts.
    let decoded = slimpix_core::decode_bytes(&encoded.bytes).map_err(|e| e.to_string())?;
    let rgba = decoded.image.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Ok(PreviewResult {
        job_id: job.job_id,
        encoded,
        preview_rgba: rgba.into_raw(),
        preview_width: w,
        preview_height: h,
    })
}

/// Debounce window for slider-driven preview requests.
pub const DEBOUNCE: Duration = Duration::from_millis(120);
