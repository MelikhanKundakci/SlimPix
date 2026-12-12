//! Main application state and UI.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use egui::{Color32, TextureHandle, Vec2};
use image::{DynamicImage, GenericImageView};
use slimpix_core::{
    BatchItemResult, BatchOptions, EncodeMode, OutputFormat, ResizeFilter, format_bytes,
    format_delta, format_duration,
};

use crate::settings::UiSettings;
use crate::ui::compare::{ViewTransform, show_compare};
use crate::worker::{DEBOUNCE, PreviewJob, PreviewResult, PreviewWorker};

/// Which top-level mode the window is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Single,
    Batch,
}

/// Loaded single-image state.
struct LoadedImage {
    path: Option<PathBuf>,
    /// Orientation-applied pixels (what the user sees as "original").
    image: Arc<DynamicImage>,
    source_bytes: u64,
    texture: TextureHandle,
    source_width: u32,
    source_height: u32,
}

/// Latest finished preview encode.
struct PreviewState {
    encoded: slimpix_core::EncodedOutput,
    texture: Option<TextureHandle>,
}

/// Batch queue row state.
#[derive(Debug, Clone)]
struct BatchRow {
    path: PathBuf,
    result: Option<BatchItemResult>,
}

pub struct SlimPixApp {
    ctx: egui::Context,
    mode: Mode,

    loaded: Option<LoadedImage>,
    preview: Option<PreviewState>,
    settings: UiSettings,
    view: ViewTransform,
    show_original_only: bool,
    encoding: bool,

    worker: PreviewWorker,
    job_counter: u64,
    pending_since: Option<Instant>,
    last_job_id: u64,

    error_banner: Option<String>,
    notice: Option<String>,

    // Batch state.
    batch_files: Vec<BatchRow>,
    batch_output_dir: Option<PathBuf>,
    batch_suffix: String,
    batch_running: bool,
    batch_progress: f32,
    batch_results: Vec<BatchItemResult>,
    batch_done_count: Arc<AtomicUsize>,
    batch_rx: Option<crossbeam_channel::Receiver<Vec<BatchItemResult>>>,
    /// Scheduled auto-run time for demo/screenshot batch preloads.
    demo_batch_at: Option<Instant>,
}

impl SlimPixApp {
    pub fn new(ctx: egui::Context) -> Self {
        let worker = PreviewWorker::new(ctx.clone());
        Self {
            ctx,
            mode: Mode::Single,
            loaded: None,
            preview: None,
            settings: UiSettings::default(),
            view: ViewTransform::default(),
            show_original_only: false,
            encoding: false,
            worker,
            job_counter: 0,
            pending_since: None,
            last_job_id: 0,
            error_banner: None,
            notice: None,
            batch_files: Vec::new(),
            batch_output_dir: None,
            batch_suffix: "_compressed".to_string(),
            batch_running: false,
            batch_progress: 0.0,
            batch_results: Vec::new(),
            batch_done_count: Arc::new(AtomicUsize::new(0)),
            batch_rx: None,
            demo_batch_at: None,
        }
    }

    /// Demo/screenshot helpers driven by environment variables; no-ops in
    /// normal use.
    pub fn set_demo_mode(&mut self, mode: &str) {
        self.mode = if mode.eq_ignore_ascii_case("batch") {
            Mode::Batch
        } else {
            Mode::Single
        };
    }

    pub fn set_demo_format(&mut self, format: &str) {
        if let Some(f) = OutputFormat::from_extension(format) {
            self.settings.format = f;
        }
    }

    pub fn set_demo_quality(&mut self, quality: u8) {
        self.settings.quality = quality.clamp(1, 100);
    }

    /// Open an image passed on the command line (or via "Open With").
    pub fn open_initial_path(&mut self, path: PathBuf) {
        let ctx = self.ctx.clone();
        self.load_path(&ctx, path);
    }

    // ------------------------------------------------------------ loading

    fn load_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        match slimpix_core::decode_path(&path) {
            Ok(decoded) => {
                let image = Arc::new(decoded.image);
                let (w, h) = image.dimensions();
                let color = dynamic_to_color_image(&image);
                let texture = ctx.load_texture("original", color, egui::TextureOptions::LINEAR);
                self.loaded = Some(LoadedImage {
                    path: Some(path),
                    image,
                    source_bytes: decoded.source_bytes,
                    texture,
                    source_width: decoded.source_width,
                    source_height: decoded.source_height,
                });
                self.preview = None;
                self.error_banner = None;
                self.view = ViewTransform {
                    split: 0.5,
                    ..Default::default()
                };
                // First frame will fit; mark center at image center.
                let size = Vec2::new(w as f32, h as f32);
                self.view.center = Vec2::new(size.x / 2.0, size.y / 2.0);
                self.schedule_preview(true);
            }
            Err(e) => {
                self.error_banner = Some(format!("Could not open image: {e}"));
            }
        }
    }

    // ------------------------------------------------------------ preview pipeline

    /// Mark settings dirty; the actual job is dispatched after the debounce
    /// window (or immediately when `immediate` is true).
    fn schedule_preview(&mut self, immediate: bool) {
        if self.loaded.is_none() {
            return;
        }
        if immediate {
            self.dispatch_preview();
            self.pending_since = None;
        } else {
            self.pending_since = Some(Instant::now());
        }
    }

    fn dispatch_preview(&mut self) {
        let Some(loaded) = &self.loaded else {
            return;
        };
        self.job_counter += 1;
        let job_id = self.job_counter;
        self.last_job_id = job_id;
        self.encoding = true;
        let options = self.settings.to_options();
        self.worker.submit(PreviewJob {
            job_id,
            image: Arc::clone(&loaded.image),
            options,
        });
    }

    fn poll_preview(&mut self, ctx: &egui::Context) {
        // Debounce: only dispatch once the user stopped changing settings.
        if let Some(since) = self.pending_since {
            if since.elapsed() >= DEBOUNCE {
                self.pending_since = None;
                self.dispatch_preview();
            } else {
                ctx.request_repaint_after(DEBOUNCE - since.elapsed());
                return;
            }
        }

        let mut latest: Option<PreviewResult> = None;
        while let Ok(result) = self.worker.rx.try_recv() {
            if result.job_id >= self.last_job_id {
                latest = Some(result);
            }
        }
        if let Some(result) = latest {
            self.encoding = false;
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [
                    result.preview_width as usize,
                    result.preview_height as usize,
                ],
                &result.preview_rgba,
            );
            let texture = ctx.load_texture("preview", color, egui::TextureOptions::LINEAR);
            self.preview = Some(PreviewState {
                encoded: result.encoded,
                texture: Some(texture),
            });
            self.error_banner = None;
        }
    }

    // ------------------------------------------------------------ saving

    fn save_preview(&mut self) {
        let Some(preview) = &self.preview else {
            self.error_banner = Some("Nothing to save yet — encode still running.".into());
            return;
        };
        let ext = preview.encoded.format.extension();
        let stem = self
            .loaded
            .as_ref()
            .and_then(|l| l.path.as_ref())
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".to_string());
        let default_name = format!("{stem}_compressed.{ext}");

        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter(preview.encoded.format.label(), &[ext])
            .save_file()
        {
            if let Err(e) = std::fs::write(&path, &preview.encoded.bytes) {
                self.error_banner = Some(format!("Save failed: {e}"));
            } else {
                self.notice = Some(format!("Saved {}", path.display()));
            }
        }
    }

    // ------------------------------------------------------------ batch

    fn add_batch_paths(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if path.is_dir() {
                if let Ok(entries) = std::fs::read_dir(&path) {
                    let mut found: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| {
                            p.extension()
                                .and_then(|e| e.to_str())
                                .map(is_image_extension)
                                .unwrap_or(false)
                        })
                        .collect();
                    found.sort();
                    for p in found {
                        self.push_batch_file(p);
                    }
                }
            } else {
                self.push_batch_file(path);
            }
        }
    }

    fn push_batch_file(&mut self, path: PathBuf) {
        if !self.batch_files.iter().any(|r| r.path == path) {
            self.batch_files.push(BatchRow { path, result: None });
        }
    }

    /// Demo/screenshot helper: preload a folder's images and schedule an
    /// automatic batch run after `delay_ms` (via `SLIMPIX_DEMO_BATCH_DIR`).
    pub fn demo_load_batch_dir(&mut self, dir: PathBuf, delay_ms: u64) {
        self.add_batch_paths(vec![dir]);
        self.mode = Mode::Batch;
        self.demo_batch_at = Some(Instant::now() + Duration::from_millis(delay_ms));
    }

    fn run_batch(&mut self, ctx: egui::Context) {
        if self.batch_running || self.batch_files.is_empty() {
            return;
        }
        let inputs: Vec<PathBuf> = self.batch_files.iter().map(|r| r.path.clone()).collect();
        let mut options = BatchOptions {
            compression: self.settings.to_options(),
            output_dir: self.batch_output_dir.clone(),
            suffix: self.batch_suffix.clone(),
        };
        if options.suffix.is_empty() {
            options.suffix = "_compressed".to_string();
        }
        self.batch_running = true;
        self.batch_progress = 0.0;
        self.batch_done_count.store(0, Ordering::SeqCst);
        let counter = Arc::clone(&self.batch_done_count);

        let (res_tx, res_rx) = crossbeam_channel::unbounded::<Vec<BatchItemResult>>();
        self.batch_rx = Some(res_rx);
        self.batch_results.clear();

        let progress_ctx = ctx.clone();
        std::thread::spawn(move || {
            let results = slimpix_core::process_batch(
                &inputs,
                &options,
                Some(move |done, _total| {
                    counter.store(done, Ordering::SeqCst);
                    progress_ctx.request_repaint();
                }),
            );
            let _ = res_tx.send(results);
            ctx.request_repaint();
        });
    }

    fn poll_batch(&mut self) {
        if !self.batch_running {
            return;
        }
        let total = self.batch_files.len().max(1);
        let done = self.batch_done_count.load(Ordering::SeqCst);
        self.batch_progress = done as f32 / total as f32;

        let finished = self.batch_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(results) = finished {
            self.batch_running = false;
            self.batch_progress = 1.0;
            self.batch_rx = None;
            self.batch_results = results;
            for (row, result) in self.batch_files.iter_mut().zip(self.batch_results.iter()) {
                row.result = Some(result.clone());
            }
        } else if done >= total {
            // Counter reached the total but the payload is still in flight;
            // keep the progress bar at 100% and finish next frame.
            self.batch_progress = 1.0;
        }
    }

    // ------------------------------------------------------------ UI

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("SlimPix");
            ui.separator();
            if ui
                .selectable_label(self.mode == Mode::Single, "Single image")
                .clicked()
            {
                self.mode = Mode::Single;
            }
            if ui
                .selectable_label(self.mode == Mode::Batch, "Batch")
                .clicked()
            {
                self.mode = Mode::Batch;
            }
            ui.separator();
            if ui.button("Open...").clicked() {
                self.open_dialog(ui.ctx());
            }
            if self.mode == Mode::Single {
                let can_save = self.preview.is_some();
                if ui
                    .add_enabled(can_save, egui::Button::new("Save..."))
                    .clicked()
                {
                    self.save_preview();
                }
            }
        });
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let filter = rfd::FileDialog::new().add_filter(
            "Images",
            &[
                "png", "jpg", "jpeg", "webp", "avif", "heic", "heif", "gif", "bmp", "tiff", "tif",
            ],
        );
        if self.mode == Mode::Batch {
            if let Some(paths) = filter.pick_files() {
                self.add_batch_paths(paths);
            }
        } else if let Some(path) = filter.pick_file() {
            self.load_path(ctx, path);
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;

        ui.heading("Format");
        egui::ComboBox::from_id_salt("format")
            .selected_text(self.settings.format.label())
            .show_ui(ui, |ui| {
                for format in OutputFormat::all() {
                    ui.selectable_value(&mut self.settings.format, format, format.label());
                }
            });
        if self.settings.format == OutputFormat::WebP {
            changed |= ui
                .checkbox(&mut self.settings.webp_lossless, "WebP lossless")
                .changed();
        }

        ui.separator();
        ui.heading("Mode");
        let target_applies = self.settings.target_applies();
        let quality_resp = ui.add_enabled(
            target_applies,
            egui::RadioButton::new(!self.settings.target_mode, "Quality"),
        );
        if quality_resp.clicked() {
            self.settings.target_mode = false;
            changed = true;
        }
        let target_resp = ui.add_enabled(
            target_applies,
            egui::RadioButton::new(self.settings.target_mode, "Target size"),
        );
        if target_resp.clicked() {
            self.settings.target_mode = true;
            changed = true;
        }
        if self.settings.format == OutputFormat::Png || !target_applies {
            ui.label("Target size applies to lossy formats only.");
        }

        if self.settings.target_mode && target_applies {
            ui.label("Target (KB):");
            ui.add(
                egui::DragValue::new(&mut self.settings.target_kb)
                    .range(1..=100_000)
                    .speed(5.0),
            );
            changed = true;
        } else {
            ui.label("Quality:");
            changed |= ui
                .add(egui::Slider::new(&mut self.settings.quality, 1..=100).show_value(true))
                .changed();
        }

        ui.separator();
        match self.settings.format {
            OutputFormat::Png => {
                ui.label("PNG optimization level (1-6):");
                changed |= ui
                    .add(egui::Slider::new(&mut self.settings.png_level, 1..=6))
                    .changed();
            }
            OutputFormat::Jpeg => {
                changed |= ui
                    .checkbox(&mut self.settings.jpeg_progressive, "Progressive JPEG")
                    .changed();
            }
            OutputFormat::Avif => {
                ui.label("AVIF speed (1 slowest · 10 fastest):");
                changed |= ui
                    .add(egui::Slider::new(&mut self.settings.avif_speed, 1..=10))
                    .changed();
            }
            OutputFormat::WebP => {}
        }

        ui.separator();
        ui.heading("Resize");
        changed |= ui
            .checkbox(&mut self.settings.resize_enabled, "Resize output")
            .changed();
        if self.settings.resize_enabled {
            ui.label("Width (0 = keep):");
            changed |= ui
                .add(egui::DragValue::new(&mut self.settings.resize_width).range(0..=65535))
                .changed();
            ui.label("Height (0 = keep):");
            changed |= ui
                .add(egui::DragValue::new(&mut self.settings.resize_height).range(0..=65535))
                .changed();
            changed |= ui
                .checkbox(&mut self.settings.preserve_aspect, "Preserve aspect ratio")
                .changed();
            ui.label("Filter:");
            egui::ComboBox::from_id_salt("resize_filter")
                .selected_text(self.settings.filter.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.settings.filter,
                        ResizeFilter::Lanczos3,
                        "Lanczos3",
                    );
                    ui.selectable_value(
                        &mut self.settings.filter,
                        ResizeFilter::CatmullRom,
                        "CatmullRom",
                    );
                });
        }

        ui.separator();
        ui.label("Metadata (EXIF/GPS/XMP) is stripped on save. Orientation is applied first, so rotated photos stay upright.");
        ui.small("Processed locally. Nothing leaves this machine.");

        if changed {
            self.schedule_preview(false);
        }
    }

    fn stats_bar(&mut self, ui: &mut egui::Ui) {
        let Some(loaded) = &self.loaded else { return };

        ui.horizontal(|ui| {
            let name = loaded
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "dropped image".to_string());
            ui.label(format!(
                "{name}  ·  {}×{}",
                loaded.image.width(),
                loaded.image.height()
            ));
            if loaded.source_width != loaded.image.width()
                || loaded.source_height != loaded.image.height()
            {
                ui.label(format!(
                    "(stored {}×{}, EXIF-rotated)",
                    loaded.source_width, loaded.source_height
                ));
            }
        });

        if let Some(preview) = &self.preview {
            let original = loaded.source_bytes;
            let new_size = preview.encoded.bytes.len() as u64;
            let delta = format_delta(original, new_size);
            let saved = original as i64 - new_size as i64;
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{} -> {} ({})",
                    format_bytes(original),
                    format_bytes(new_size),
                    delta
                ));
                ui.label(format!(
                    "{} · encoded in {} · {}×{}",
                    if saved >= 0 {
                        format!("saved {}", format_bytes(saved as u64))
                    } else {
                        format!("grew {}", format_bytes((-saved) as u64))
                    },
                    format_duration(preview.encoded.elapsed),
                    preview.encoded.width,
                    preview.encoded.height
                ));
                if matches!(self.settings.to_options().mode, EncodeMode::TargetSize(_)) {
                    ui.label(format!("quality {}", preview.encoded.quality_used));
                }
            });
        } else if self.encoding {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Encoding preview...");
            });
        }

        if let Some(err) = &self.error_banner {
            ui.colored_label(Color32::from_rgb(255, 110, 110), err.clone());
        }
        if let Some(note) = &self.notice {
            ui.colored_label(Color32::from_rgb(140, 220, 160), note.clone());
        }
    }

    fn single_view(&mut self, ui: &mut egui::Ui) {
        let Some(loaded) = &self.loaded else {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("Drop an image to compress");
                    ui.label("PNG · JPEG · WebP · AVIF — or press Open");
                    ui.label("Everything runs locally; metadata is stripped on save.");
                });
            });
            return;
        };

        // Toolbar row above the viewport.
        ui.horizontal(|ui| {
            if ui.button("Fit to View").clicked() {
                let size = Vec2::new(loaded.image.width() as f32, loaded.image.height() as f32);
                self.view.fit_to_view(size, ui.available_rect_before_wrap());
            }
            if ui.button("100%").clicked() {
                self.view.zoom_100();
            }
            ui.label(format!("zoom {:.0}%", self.view.zoom * 100.0));
            ui.separator();
            ui.label("Hold Space to peek original");
        });

        let size = Vec2::new(loaded.image.width() as f32, loaded.image.height() as f32);
        // Fit on first display if never fitted (center at 0,0 with zoom 1).
        if self.view.center == Vec2::ZERO {
            self.view.fit_to_view(size, ui.available_rect_before_wrap());
        }

        let preview_id = self
            .preview
            .as_ref()
            .and_then(|p| p.texture.as_ref())
            .map(|t| t.id());

        let show_original = self.show_original_only || preview_id.is_none();
        let changed = show_compare(
            ui,
            &mut self.view,
            loaded.texture.id(),
            preview_id,
            size,
            show_original,
        );
        if changed {
            ui.ctx().request_repaint();
        }
    }

    fn batch_view(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Add files...").clicked() {
                self.open_dialog(ui.ctx());
            }
            if ui.button("Add folder...").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.add_batch_paths(vec![dir]);
                }
            }
            if ui
                .add_enabled(
                    !self.batch_files.is_empty() && !self.batch_running,
                    egui::Button::new("Clear"),
                )
                .clicked()
            {
                self.batch_files.clear();
                self.batch_results.clear();
                self.batch_progress = 0.0;
            }
        });

        ui.horizontal(|ui| {
            ui.label("Suffix:");
            ui.add(egui::TextEdit::singleline(&mut self.batch_suffix).desired_width(140.0));
            ui.label("Output folder:");
            match &self.batch_output_dir {
                Some(dir) => {
                    ui.label(dir.display().to_string());
                }
                None => {
                    ui.label("(next to source)".to_string());
                }
            }
            if ui.button("Choose...").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.batch_output_dir = Some(dir);
                }
            }
            if self.batch_output_dir.is_some() && ui.button("Reset").clicked() {
                self.batch_output_dir = None;
            }
        });

        ui.separator();
        ui.label(
            "Settings in the sidebar apply to every file. Outputs are never written over sources.",
        );

        if self.batch_files.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("Drop files or a folder to batch");
                    ui.label("Progress and per-file savings appear here.");
                });
            });
            return;
        }

        ui.add(egui::ProgressBar::new(self.batch_progress).show_percentage());
        if self.batch_running {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "{} / {} done",
                    self.batch_done_count.load(Ordering::SeqCst),
                    self.batch_files.len()
                ));
            });
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for row in &self.batch_files {
                ui.horizontal(|ui| {
                    ui.label(
                        row.path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| row.path.display().to_string()),
                    );
                    match &row.result {
                        Some(result) if result.ok() => {
                            let delta = format_delta(result.input_bytes, result.output_bytes);
                            ui.label(format!(
                                "{} -> {} ({})",
                                format_bytes(result.input_bytes),
                                format_bytes(result.output_bytes),
                                delta
                            ));
                            if let Some(out) = &result.output {
                                ui.label(out.display().to_string());
                            }
                        }
                        Some(result) => {
                            ui.colored_label(
                                Color32::from_rgb(255, 110, 110),
                                format!("failed: {}", result.error.clone().unwrap_or_default()),
                            );
                        }
                        None => {
                            ui.label("queued");
                        }
                    }
                });
            }
        });

        ui.separator();
        let summary = slimpix_core::batch::summarize(&self.batch_results);
        if summary.total > 0 {
            let percent = format!("{:.1}%", summary.savings_percent());
            ui.label(format!(
                "{} files · {} succeeded · {} failed · {} -> {} ({} · saved {})",
                summary.total,
                summary.succeeded,
                summary.failed,
                format_bytes(summary.input_bytes),
                format_bytes(summary.output_bytes),
                percent,
                format_bytes(summary.saved().max(0) as u64),
            ));
        }

        if ui
            .add_enabled(!self.batch_running, egui::Button::new("Compress all"))
            .clicked()
        {
            self.run_batch(ui.ctx().clone());
        }
    }

    fn handle_shortcuts(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        let modifiers = egui::Modifiers::COMMAND;
        if ctx.input_mut(|i| i.consume_key(modifiers, egui::Key::O)) {
            self.open_dialog(ctx);
        }
        if ctx.input_mut(|i| i.consume_key(modifiers, egui::Key::S)) && self.mode == Mode::Single {
            self.save_preview();
        }
        // Space toggles original peek (only when not typing in a text field).
        let space_down = ctx.input(|i| i.key_down(egui::Key::Space));
        let text_focused = ctx.egui_wants_keyboard_input();
        self.show_original_only = space_down && !text_focused;
        if self.show_original_only {
            ctx.request_repaint();
        }
    }
}

impl eframe::App for SlimPixApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        self.poll_preview(&ctx);
        self.poll_batch();
        self.handle_shortcuts(ui);

        // Demo/screenshot auto-run once the scheduled time arrives.
        if let Some(at) = self.demo_batch_at {
            if Instant::now() >= at {
                self.demo_batch_at = None;
                self.run_batch(ctx.clone());
            } else {
                ctx.request_repaint();
            }
        }

        // Drag-and-drop.
        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            if self.mode == Mode::Batch {
                self.add_batch_paths(dropped);
            } else {
                // Single mode: load the first dropped file; extras are
                // offered to the batch queue.
                let mut iter = dropped.into_iter();
                if let Some(first) = iter.next() {
                    self.load_path(&ctx, first);
                }
                let rest: Vec<PathBuf> = iter.collect();
                if !rest.is_empty() {
                    self.add_batch_paths(rest);
                }
            }
        }

        egui::Panel::top("top_bar").show(ui, |ui| {
            self.top_bar(ui);
        });

        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    self.sidebar(ui);
                });
            });

        egui::Panel::bottom("stats")
            .resizable(false)
            .show(ui, |ui| {
                if self.mode == Mode::Single {
                    self.stats_bar(ui);
                }
            });

        egui::CentralPanel::default().show(ui, |ui| match self.mode {
            Mode::Single => self.single_view(ui),
            Mode::Batch => self.batch_view(ui),
        });
    }
}

/// Convert a decoded image to an egui color image (RGBA8, unpremultiplied).
fn dynamic_to_color_image(image: &DynamicImage) -> egui::ColorImage {
    let rgba = image.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    egui::ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw())
}

fn is_image_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "avif" | "heic" | "heif" | "gif" | "bmp" | "tif" | "tiff"
    )
}
