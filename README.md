# SlimPix

<p align="center">
  <img src="docs/screenshots/single.png" alt="SlimPix single-image comparison view" width="900">
</p>

**A fast, native, offline desktop image compressor.** A local alternative to
browser-based compressors: drop an image in, tune quality or a target file
size, compare before/after at any zoom, and save. Batch mode applies the
same settings to a whole folder in parallel. Everything runs on your
machine — no uploads, no accounts, no tracking.

<p align="center">
  <img src="docs/demo.gif" alt="SlimPix demo: single-image compression and batch mode" width="720">
</p>

## Features

- **Encode to** PNG (lossless optimization), JPEG, WebP and AVIF.
  **Decode from** PNG, JPEG, WebP, AVIF, HEIC/HEIF, GIF, BMP and TIFF.
- **Before/after view:** split-screen comparison with synchronized zoom
  and pan, fit-to-view and 100% buttons, hold `Space` to peek at the
  original. The divider pill stays grabbable even at the screen edges.
- **Two ways to control size:** manual quality (1–100) or a target file
  size in KB — a binary search over quality finds the highest setting
  that fits your budget (max. 7 probes).
- **Resize:** optional downscale with Lanczos3 or CatmullRom, aspect
  ratio preserved or exact dimensions.
- **Batch:** drop files or a whole folder, compress everything in
  parallel with a live progress bar and per-file savings. Outputs never
  overwrite sources — pick an output folder or a suffix such as
  `_compressed`.
- **HEIC/HEIF input everywhere:** native ImageIO decoding on macOS
  (Apple Silicon and Intel); statically linked libheif on Windows/Linux
  release builds — nothing to install.
- **Privacy:** EXIF orientation is applied on decode (rotated photos
  stay upright), then all metadata (EXIF/GPS/XMP) is stripped on
  re-encode. Processed locally, on your machine only.
- **Self-contained binaries:** pure-Rust codecs (oxipng, jpeg-encoder,
  image-webp, ravif) — no C or assembly build dependencies, so binaries
  cross-compile cleanly.

## Installation

### macOS (Homebrew)

```sh
brew tap melikhankundakci/tap
brew install --cask slimpix
```

The app is ad-hoc signed without Apple notarization. On first launch,
macOS may block it: right-click → **Open**, or run
`xattr -cr /Applications/SlimPix.app` once.

### Direct downloads

Prebuilt, self-contained binaries for all platforms are on the
[Releases page](https://github.com/MelikhanKundakci/SlimPix/releases):

| Platform | Archive |
| --- | --- |
| macOS (Apple Silicon) | `slimpix-vX.Y.Z-aarch64-apple-darwin.tar.gz` |
| macOS (Intel) | `slimpix-vX.Y.Z-x86_64-apple-darwin.tar.gz` |
| Windows (x64) | `slimpix-vX.Y.Z-x86_64-pc-windows-msvc.zip` |
| Linux (x64) | `slimpix-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz` |

On macOS, extract the tarball and move `SlimPix.app` to `/Applications`.
On Linux, extract and run `./slimpix`. On Windows, extract the zip and
run `slimpix.exe`. SHA256 checksums are in `SHA256SUMS.txt` next to each
release.

## Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl/Cmd+O` | Open image |
| `Ctrl/Cmd+S` | Save compressed image |
| `Space` (hold) | Peek at original |
| Mouse wheel | Zoom toward cursor |
| Drag | Pan (drag the divider to move the split) |
| `slimpix <image>` | Open an image from the command line |

## Building from source

Requires a stable Rust toolchain (1.85+) and, on Linux, the usual egui
system libraries (`libxcb-render0-dev`, `libxcb-shape0-dev`,
`libxcb-xfixes0-dev`, `libxkbcommon-dev`, `libgtk-3-dev`).

```sh
cargo build --release
./target/release/slimpix
```

HEIC/HEIF input works out of the box on macOS (native ImageIO). On
Windows/Linux it is behind the `heic` feature and needs a system libheif
for local builds:

```sh
# Windows: install libheif via vcpkg first
# Linux: sudo apt install libheif-dev
cargo build --release --features heic
```

Official release builds link libheif statically, so end users never need
to install anything.

## Workspace layout

- `crates/core` — headless compression engine: decoding with EXIF
  orientation, resizing, encoders, target-size search, parallel batch
  runner. No GUI dependencies.
- `crates/app` — the eframe/egui desktop shell: sidebar controls,
  non-blocking preview worker with debouncing, split-screen comparison,
  batch tab.

## Benchmarks

Indicative numbers from a local run (Apple Silicon, debug fixtures):

| Source | Settings | Original | Compressed | Savings |
| --- | --- | --- | --- | --- |
| `photo.jpg` 1600×1067 | WebP q80 | 134.5 KB | 56.7 KB | −57.8% |
| `texture.png` 800×533 | WebP q80 | 1.45 MB | 81.1 KB | −94.5% |
| 6-file batch (mixed) | WebP q80 | 4.74 MB | 413.6 KB | −91.5% |

Single-image encodes complete in tens of milliseconds; batch mode
processes files in parallel across all cores.

## License

MIT — see [LICENSE](LICENSE). Copyright (c) 2026 Melikhan Kundakci.
