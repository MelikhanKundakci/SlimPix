//! SlimPix desktop app.
//!
//! Thin eframe/egui shell over `slimpix-core`: a Squoosh-style interactive
//! comparison view with a non-blocking background preview worker, plus a
//! parallel batch mode. The heavy lifting (decode, resize, encode) lives
//! in the core crate.

mod app;
mod settings;
mod ui;
mod worker;

use app::SlimPixApp;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 480.0])
            .with_title("SlimPix"),
        ..Default::default()
    };

    // Optional first CLI argument: open this image on launch
    // (also enables "Open With SlimPix" from Finder/service menus).
    let initial_path: Option<std::path::PathBuf> = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .filter(|p| p.exists());

    eframe::run_native(
        "SlimPix",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            let mut app = SlimPixApp::new(cc.egui_ctx.clone());
            // Screenshot/demo helpers (no effect in normal use):
            //   SLIMPIX_DEMO_MODE=batch|single   initial tab
            //   SLIMPIX_DEMO_FORMAT=webp|jpeg|png|avif
            //   SLIMPIX_DEMO_QUALITY=1..100
            //   SLIMPIX_DEMO_BATCH_DIR=<folder>  preload files, auto-run
            //   SLIMPIX_DEMO_BATCH_DELAY_MS=<n>  wait before auto-run
            if let Ok(mode) = std::env::var("SLIMPIX_DEMO_MODE") {
                app.set_demo_mode(&mode);
            }
            if let Ok(dir) = std::env::var("SLIMPIX_DEMO_BATCH_DIR") {
                let delay_ms: u64 = std::env::var("SLIMPIX_DEMO_BATCH_DELAY_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1500);
                app.demo_load_batch_dir(std::path::PathBuf::from(dir), delay_ms);
            }
            if let Ok(fmt) = std::env::var("SLIMPIX_DEMO_FORMAT") {
                app.set_demo_format(&fmt);
            }
            if let Ok(q) = std::env::var("SLIMPIX_DEMO_QUALITY") {
                if let Ok(q) = q.parse::<u8>() {
                    app.set_demo_quality(q);
                }
            }
            if let Some(path) = initial_path {
                app.open_initial_path(path);
            }
            Ok(Box::new(app))
        }),
    )
}
