<div align="center">

<img src="assets/icon.svg" width="88" height="88" alt="Lumina EXIF">

# Lumina EXIF

**Blazing-fast, local-first photo & video metadata workbench in pure Rust — no Electron, no database, zero telemetry.**

[![Release](https://img.shields.io/github/v/release/for404cat/lumina-exif?style=flat-square&color=6ca8ff&labelColor=141926)](https://github.com/for404cat/lumina-exif/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/for404cat/lumina-exif/ci.yml?style=flat-square&label=CI&labelColor=141926)](https://github.com/for404cat/lumina-exif/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-1.85%2B-f2b858?style=flat-square&logo=rust&logoColor=white&labelColor=141926)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20Linux%20%7C%20macOS-6ca8ff?style=flat-square&labelColor=141926)](#download)
[![License](https://img.shields.io/github/license/for404cat/lumina-exif?style=flat-square&color=5ec7bb&labelColor=141926)](LICENSE)

[简体中文](README.md) · English · [Project Page](https://for404cat.github.io/lumina-exif/index.en.html) · [Releases](https://github.com/for404cat/lumina-exif/releases) · [Changelog](CHANGELOG.md)

</div>

<br>

[![Lumina EXIF browse view (Dark)](site/assets/en/browse.webp)](https://for404cat.github.io/lumina-exif/index.en.html)

## Why Lumina EXIF?

Open any local folder or NAS/SMB share directly—no import catalog, no WebView, and no account required. Scanning, thumbnails, multi-threaded batch EXIF editing, EXIF frame watermarking, interactive GPS footprint maps, `v2` visual deduplication with basic auto-cull, 1600 px HD comparison, and crop/remix-resilient watermarking all run locally (only the optional GPS picker and footprint map fetch keyless open tiles and Nominatim geocoding on demand).

| Pain Point | Typical Tools | Lumina EXIF |
| --- | --- | --- |
| **Huge folders & NAS shares** | Slow catalog imports, heavy Electron RAM usage | Native Rust + `egui` single binary (~22 MB); **39,496 SMB files scanned in 37.1 s** with virtualized scrolling |
| **Batch EXIF & clock fixes** | Cryptic CLI flags or single-threaded UI freezes | Multi-select batch workbench with **multi-threaded Rust writes** (4–8× faster), `±d/h/m/s` time shift, one-click privacy scrub & templates |
| **Geotagging & photo footprints** | Typing raw coordinates or configuring paid API keys | Embedded & full-screen **5-style keyless open map picker**; **interactive GPS footprint map** in Statistics with auto-fit bounds and click-to-locate |
| **Burst culling & dedupe** | Naive dHash false positives & blurry thumbnails | **`v2` vision engine + zero-dependency auto-cull** (SHA-256 + DCT pHash + H+V dHash + YCbCr color grid + 5-ROI sharpness) + **1600 px side-by-side compare** |
| **EXIF frames & anti-theft** | Slow manual framing; fragile watermarks that break on crop or grade | Dedicated **Frames & Marks Studio** + **4-style EXIF frames** + **15 original SDF emblems** (incl. DJI, Apple, HUAWEI, Insta360) / custom & private logos + `Original / 4K / 2560px` + **dual watermarks** |
| **Extensible plugins & safety** | Closed-source, cloud uploads, or bloated bundled AI runtimes | Live bilingual UI & 4-pane Settings Center; optional **`lumina-plugin/1` bidirectional plugin API** for external Ollama/ONNX/cloud culling (**never touches originals**); zero telemetry |

### What's New in v0.4.1

- **Atomic EXIF Writes & True Privacy Scrubbing**: Writes now go through in-memory byte buffers, sibling temp files with `sync_all()`, and atomic `rename`; baseline-diff saves preserve shutter/aperture precision, clear the last tag with `clear_metadata`, promote MakerNote lenses, and strip unsafe `MakerNote` pointers; full privacy scrub strips JPEG `APP1`/`APP12`/`APP13`/`COM` and PNG text/EXIF chunks while keeping orientation, ICC profiles, and dimensions.
- **SMB Recycle Bin Safety & Async Background Tasks**: Windows Trash now uses COM `IFileOperation` + `SHQueryRecycleBinW` volume checks, disabling Trash on SMB/no-Recycle-Bin drives with a one-click **Move to Quarantine (Safe)** fallback; batch EXIF (with confirmation & `.bak` status), delete, quarantine, and CSV/JSON manifest exports run inside a cancellable progress `BackgroundTask`.
- **Read-Only GPS Map in Metadata & Unified 1.5 s Scroll Guards**: Expanding **GPS & Location** under **Metadata** now shows a read-only map preview (5 styles, recenter `◎`, Copy Coords, plus video GPS fallback); all embedded maps share the click or 1.5 s dwell wheel-zoom guard.
- **Studio Unification & Core Hardening**: Removed legacy duplicate watermark/frame modals in favor of the top-level **Frames & Marks** tab; fixed 5-ROI sharpness clamping, `UnionFind` drift chains, 3×3 tiled LSB sampling, QuickTime non-FullBox `meta` / `tkhd` rotation, ±180° antimeridian wrapping, API concurrency limits, and clean shutdown via `unblock()`.
- **UI/UX & Bilingual Polish**: Renamed `2-Col` to `Waterfall`, added subfolder labels on cross-folder/colliding groups, protected manually starred photos during cleanup, added HD Compare Retry + two-row footers for 1080 px safety, `−`/`+` zoom cues, video-skipping Lightbox navigation, single-line `bar_row` ellipsis, `Esc` modal dismissal, non-persistent CLI theme/lang flags, and missing English i18n keys.

> **Note**: Formerly *Exif Studio*, now renamed to **Lumina EXIF** (`for404cat/lumina-exif`). The Cargo package, executable name, and config/cache directory remain `exif-studio` for backward compatibility.

## Screenshots

| Morning Dew Light Theme | Frames & Marks Studio |
| :---: | :---: |
| ![Morning Dew light theme browse view](site/assets/en/browse-light.webp) | ![Frames and Marks studio view](site/assets/en/studio.webp) |

| Statistics Dashboard | Duplicate Detection & Quality Picks (v2 Vision Engine) |
| :---: | :---: |
| ![Statistics dashboard view](site/assets/en/stats.webp) | ![Duplicate detection and quality pick view](site/assets/en/duplicates.webp) |

## Download

Prebuilt binaries are published on the [Releases](https://github.com/for404cat/lumina-exif/releases) page:

| Platform | File | Requirements |
| --- | --- | --- |
| Windows 10/11 x64 | `exif-studio-v*-x86_64-windows.zip` | Unzip and run; no installer or runtime needed |
| Linux x64 | `exif-studio-v*-x86_64-linux.tar.gz` | glibc 2.35+ (Ubuntu 22.04 / Debian 12 or newer), X11 or Wayland desktop, CJK fonts |
| macOS Apple Silicon (arm64) | `exif-studio-v*-arm64-macos.tar.gz` | macOS 13+, unzip and run (unsigned binary: allow in Privacy & Security if prompted) |

Every archive ships with a matching `.sha256` file; the combined list is in `SHA256SUMS.txt` on the release page.

## Features

### UI and browsing

- Light ("Morning Dew") and Dark ("Night Dew") dual themes with restrained frosted-acrylic surfaces, dual-tone ambient canvas and 180 ms view transitions.
- Built-in **English / Simplified Chinese** bilingual UI with live switching inside the categorized Settings Center (no restart required, plus `--en` / `--zh` / `--lang` CLI flags).
- Categorized Settings Center (**General / Performance / Workflow / Local API**): configure scan worker threads, batch EXIF write concurrency, HD compare decode ceiling (1200 / 1600 / 2400 px), external video confirmation, hiding quarantine/watermark output subfolders in Browse, and one-click `curl` copy for the local API.
- Multiple folder tabs, each keeping its own filters, multi-selection set, statistics and unsaved edits.
- Recursive scanning and a virtualized thumbnail grid with continuous zoom and `Ctrl` / `Shift` / `Ctrl+A` multi-selection.
- Full-screen Lightbox (`Space` or clicking the preview): wheel zoom, double-click 2×, drag pan, arrow navigation, `S` to star, and closing via clicking blank margin, `Esc`, `Alt+←` or mouse Back side button.
- Search by filename, camera or lens; filter by images/videos, subfolder or favorites; time sorting adds a clickable/draggable timeline.
- Subfolder groups are shown as chips (two rows by default; expanded list is height-limited and virtualized).
- Opening a video in an external player asks for confirmation by default (toggleable in Settings for instant playback).

### Metadata, batch workbench and online map GPS picker

- **EXIF reading with MakerNote lens fallback**: reads camera, lens, resolution, capture time, exposure, aperture, shutter speed, focal length, ISO and GPS; falls back to Panasonic (`0x0051`) and Canon (`0x0095`) MakerNote lens tags when standard `LensModel` is absent; full EXIF groups, collapsible summaries, raw-tag toggle and one-click "Extract as batch template".
- Single-photo and multi-select batch editing for artist, copyright, description, software, user comment, camera make/model, lens make/model, focal length, 35 mm equivalent, capture time and GPS; creates `.bak` backups by default.
- **Multi-threaded Rust batch EXIF writer**: parallelized across CPU cores via `std::thread::scope` (4–8× faster on large batches); includes **batch timestamp shift (`±days/hours/minutes/seconds`)** to fix timezone mistakes or multi-camera clock drift while keeping burst intervals.
- **Privacy scrubbing & manifest export**: one-click GPS strip, one-click full privacy scrub (clears GPS, camera, lens and author tags while preserving orientation), and CSV / JSON manifest export with optional SHA-256 checksums.
- **Double-confirmed batch deletion**: moves files to the OS Recycle Bin / Trash by default (`IFileOperation` with volume capability probing on Windows, `gio trash` on Linux, `~/.Trash` on macOS), disables Trash on SMB/no-Recycle-Bin drives with a safe Quarantine option, and gates permanent deletion behind an explicit checkbox.
- **Interactive keyless online map picker & read-only preview**: **Metadata → GPS & Location** renders a read-only map preview, while single and batch GPS editors embed interactive maps (all inline maps use a 1.5 s dwell / click-to-arm scroll guard) plus a full-screen modal with Nominatim search and direct `lat, lon` jump. Ships with 5 keyless public tile styles (**Golden Dark**, **ArcGIS Dark Gray**, **ArcGIS Light Gray**, **OSM Standard**, **ArcGIS Satellite**) and local disk caching via native WinHTTP on Windows (auto system proxy) or system `curl` on Unix.
- Damaged, truncated or unsupported images show a short message; the raw error stays in a hover tooltip.

### Duplicate detection, basic auto-cull and HD compare workspace

- Rewritten `v2` vision engine: exact SHA-256 deduplication + 32×32 separable 2D DCT `pHash` + 128-bit H+V `dHash` + exposure-tolerant 4×4 spatial YCbCr color grid + full-resolution 5-ROI Tenengrad/Laplacian optical sharpness scoring.
- **Zero-dependency basic auto-cull**: combines highlight/shadow clipping ratios, optical sharpness, and burst winners to assign non-destructive Pick / Maybe / Reject badges locally; heavier semantic/blink/aesthetic models plug in externally via `lumina-plugin/1`.
- 4 live sensitivity presets (**Exact Only / Strict / Balanced / Loose**) that re-cluster instantly without re-decoding photos.
- Single-click focuses an item in the list without popping up an intrusive modal; double-click or "HD Compare" opens a full-pane **1600 px side-by-side compare workspace**:
  - Dedicated 1600 px HD decode channel with synchronized 1×–6× zoom/pan and winner highlights across resolution, size, sharpness and overall score.
  - Group switching (`Prev / Next group`) sits cleanly beneath the left base photo, candidate switching (`Prev / Next photo`) sits beneath the right candidate photo, plus a bottom filmstrip to jump to any frame or swap the base photo.
  - Supports returning via clicking blank margin, `Esc`, `Alt+←` or mouse Back side button, plus safe quarantine folder or Recycle Bin cleanup.
- Paged (20 groups/page with First/Last/Jump-to-page) and waterfall views (Load All Remaining, infinite scroll, viewport virtualization, and smooth `0.28 s` back-to-top `↑`); exact groups label same-folder vs. cross-folder copies with right-click **Locate in Browse** and **Reveal in Folder**; sort by count, reclaimable bytes, similarity, time or resolution.

### Statistics footprint map, EXIF frames and watermarking

- **Interactive GPS footprint map & masonry analytics**: aggregates counts, sizes, formats, gear, adaptive year/month distributions (double-click to open filtered sessions, click/hover for representative previews), and exposure triangles; sparse folders auto-pack into the shortest column; GPS locations render on the keyless open map engine (5 styles, auto-fit bounds, count bubbles, click/1.5 s-dwell wheel guards and bidirectional cluster focus).
- **Top-level Frames & Marks Studio (custom brand logos + private-logo override)**: dedicated tab (`--studio`, `Ctrl+A` multi-select, skippable onboarding) with 4 presets (Classic White, Darkroom Gold, Blur Card, Polaroid Film), live preview and multi-threaded batch export; auto-strips camera model suffixes to match **15 original SDF parody emblems** (Red-Dot Optik, Amber `α`, Crimson `C`, Obsidian `L`, Nikon `N`, Fuji `F`, Hasselblad `H`, Rangefinder, DJI, Insta360, GoPro, Apple, HUAWEI, vivo/OPPO/OnePlus, and Lumina Dual-Iris), with one-click brand logo binding and global **Private Logo Only** override; includes `Original / 4K / Social 2560px` tiers and dual-watermark output choices.
- **v2 Crop- & Remix-Resilient Invisible Watermark**: writes an optimized 8-bit PNG copy (auto-strips redundant alpha on opaque photos with Adaptive filtering) without modifying the original, with optional passphrase scrambling. Uses **64×64 self-synchronizing tiled LSB with majority voting** so off-center crops (≥64 px) and local sticker/doodle occlusion still recover exact text directly.
- **Multi-Scale Color-Invariant Visual Matching**: stores 20-anchor dual-axis gradient + 32×32 DCT structural hashes with horizontal mirror matching—surviving **heavy color grading/LUTs, B&W filters, flips, aspect crops, text overlays, and JPEG recompression**. LSB is not encryption.

### Local plugin API (`lumina-plugin/1`)

Disabled by default. When enabled, it listens only on `127.0.0.1` with Bearer token auth: plugins can query open folders, active selection and EXIF metadata, and optionally write back non-destructive scores, pick/reject statuses and tags from local (ONNX/Ollama) or cloud vision models—**never modifying original files**. See [docs/API.en.md](docs/API.en.md) and [docs/PLUGINS.en.md](docs/PLUGINS.en.md).

## Supported formats

| Capability | Formats |
| --- | --- |
| Scan and list | JPEG, PNG, TIFF, WebP, HEIC/HEIF/HIF, AVIF, JXL; MP4, M4V, MOV, 3GP, 3G2 |
| EXIF read | JPEG and TIFF; PNG/WebP/HEIC/AVIF/JXL depend on `little_exif` container support and are treated as unsupported when parsing fails |
| Thumbnails/preview | JPEG, PNG, TIFF, WebP, BMP, GIF |
| EXIF write | JPEG, PNG, TIFF, WebP, HEIC/HEIF/HIF, AVIF, JXL; actual writing depends on `little_exif` container support and failures are reported |
| Duplicate detection | JPEG, PNG, TIFF, WebP, BMP, GIF |
| EXIF frame watermark | Decodable JPEG, PNG, TIFF, WebP, BMP or GIF input; exports high-quality JPEG or dual-watermark PNG (`Original / 4K / 2560px`) with PNG custom logos |
| Invisible watermark | Always writes an optimized 8-bit 3-channel RGB PNG copy (with 64×64 tiled LSB and 20-anchor visual fingerprint); decodable JPEG, PNG, TIFF, WebP, BMP or GIF input |
| Video metadata | MP4, M4V, MOV, 3GP, 3G2; H.264/H.265 codec names, other FourCCs shown verbatim |
| RAW | Not supported |

Video metadata is always read-only. HEIC/AVIF/JXL have no built-in decode preview.

## Build and run

Rust stable is required (edition 2024, at least 1.85) plus a working graphical environment.

```bash
cargo run --release
cargo run --release -- "D:\\Photos"
cargo run --release -- "D:\\Photos" --stats
cargo run --release -- "D:\\Photos" --duplicates
cargo run --release -- "D:\\Photos" --light   # override startup theme (--light / --dark)
cargo run --release -- "D:\\Photos" --en      # override startup language (--en / --zh / --lang en)
```

Build output:

```bash
cargo build --release
# Windows: target/release/exif-studio.exe
# macOS / Linux: target/release/exif-studio
```

Linux needs the usual X11/Wayland desktop dependencies and a CJK font (Noto Sans CJK, WenQuanYi, etc.). On Debian/Ubuntu:

```bash
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev \
  libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev
```

The folder picker uses XDG Desktop Portal or the desktop environment's native picker.

Generate test media:

```bash
cargo run --example make_samples
# Writes to ./samples by default; the folder is ignored by git
```

Checks:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+1/2/3/4` | Browse / Frames & Marks / Statistics / Duplicates |
| `Ctrl+O` | Open folder |
| `Ctrl+W` | Close current tab |
| `Ctrl+Tab` | Next tab |
| `Ctrl+A` | Select all filtered files in Browse |
| `Space` | Toggle full-screen Lightbox |
| `S` | Toggle favorite star |
| `← / →` | Navigate photos / switch candidate in HD Compare |
| `[ / ]` | Previous / next group in HD Compare |
| `0` | Reset Lightbox or HD Compare zoom |
| `Esc` / `Alt+←` / Mouse Back button | Close Lightbox, HD Compare, map modal or dialogs |
| `F5` | Rescan |
| `Ctrl+S` | Save EXIF edits |
| `PageUp/PageDown` | Duplicate pages |

## Configuration and cache

| Content | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Settings, ratings, watermark index | `%APPDATA%\exif-studio` | `~/Library/Application Support/exif-studio` | `~/.config/exif-studio` |
| Default cache | `%LOCALAPPDATA%\exif-studio` | `~/Library/Caches/exif-studio` | `~/.cache/exif-studio` |

Cache layout:

```text
exif-studio/
├── metadata.json          # file metadata, invalidated by size/mtime
├── vision.json            # visual fingerprints (v2) and optical quality scores
├── thumbs/                # thumbnails/previews/1600px compare frames, sharded by hash
└── map_tiles/             # cached online map tiles
```

The cache location, limit and cleanup are available in Settings. Files on disk are the only source of truth; deleting the cache only causes a re-read.

## Code layout

```text
assets/
├── icon.svg           # dual-iris aperture vector icon source
├── icon_128.png       # runtime window / taskbar icon
├── icon.ico           # multi-size Windows .exe embedded icon
└── social-preview.png # 1280×640 GitHub Social Preview banner
build.rs               # Windows MSVC build script embedding icon.ico via rc.exe
src/
├── main.rs            # entry point, window icon, CLI flags and wgpu setup
├── app/               # modular UI and interaction coordinator
│   ├── mod.rs         # app state, polling, shortcuts and 1600px compare channel
│   ├── tab.rs         # per-tab state and batch edit draft (time shift / privacy scrub)
│   ├── shell.rs       # top bar, dual-theme toggle, tab strip, status bar and welcome
│   ├── browse.rs      # virtualized grid, multi-select, filters and left panel
│   ├── studio.rs      # top-level Frames & Marks studio workspace and live preview
│   ├── detail.rs      # single-photo inspector/editor and parallel batch workbench
│   ├── lightbox.rs    # full-screen Lightbox viewer
│   ├── stats.rs       # statistics dashboard (masonry/date sessions) and manifest export
│   ├── duplicates.rs  # duplicate list (waterfall/paged) and docked HD compare workspace
│   ├── settings.rs    # settings modal
│   ├── dialogs.rs     # delete/quarantine/watermark/external-open confirmations
│   └── helpers.rs     # pure helpers, timeline axis and safe quarantine moves
├── map_picker.rs      # keyless open map tiles, golden-dark LUT and Nominatim search
├── model.rs           # media entries, formats and formatting
├── scan.rs            # streaming discovery + parallel metadata reads
├── details.rs         # background full-EXIF details
├── exif_io.rs         # EXIF read/write (Panasonic/Canon MakerNote lens fallback), grouping & thumbs
├── i18n.rs            # bilingual English / Simplified Chinese localization
├── video.rs           # MP4/MOV container parser
├── video_poster.rs    # video posters (ffmpeg -ss 0 retry & no-window mode)
├── vision.rs          # SHA-256, pHash, H+V dHash, YCbCr grid, SMB prefetch & 192 MB budget
├── frame_watermark.rs # EXIF frame watermark, 15 original SDF badges, custom/private logos & sizing
├── watermark.rs       # v2 tiled LSB watermark, optimized PNG output & 20-anchor visual index
├── annotations.rs     # thread-safe non-destructive cull/plugin annotation store
├── stats.rs           # media analytics and GPS footprint cluster aggregation
├── cache.rs           # thumbnail disk cache
├── metacache.rs       # metadata cache
├── catalog.rs         # ratings
├── settings.rs
├── api.rs             # loopback bidirectional plugin HTTP API (lumina-plugin/1)
├── platform.rs        # paths, fonts, OS Recycle Bin/Trash and external launchers
└── widgets.rs         # dual-theme palette, cached ambient canvas, unified buttons and charts
```

`site/` contains the GitHub Pages landing page; `docs/` contains architecture, development, frame/plugin and API documentation.

See [docs/ARCHITECTURE.en.md](docs/ARCHITECTURE.en.md) for the scan pipeline, caches, threading model, state invariants and performance constraints.

## Documentation

- [EXIF frames & plugin guide](docs/PLUGINS.en.md): custom brand/private logos, dual-watermark modes and local/cloud AI culling plugin examples.
- [Local API](docs/API.en.md): `lumina-plugin/1` endpoints, parameters, response shapes and security boundaries.
- [Architecture and internals](docs/ARCHITECTURE.en.md): data flow, threads, caches, algorithms and change constraints.
- [Development and maintenance](docs/DEVELOPMENT.en.md): debugging, adding formats/fields/views/API, release checks.
- [Contributing](CONTRIBUTING.en.md)
- [Security](SECURITY.en.md)

## Known limitations

- Perceptual hashing (pHash + H+V dHash) and the YCbCr color grid detect near-duplicates such as bursts, copies, exposure shifts and small crops; it is not semantic search.
- Video is read-only; Linux/macOS posters rely on system tools or external programs (Quick Look, ffmpeg).
- Watermarking uses a two-layer design: the 64×64 tiled LSB layer survives off-center crops and local occlusions but not heavy lossy transcoding, while color grading, recompression, and reposts are matched via the local 20-anchor visual fingerprint index; passphrases scramble the bitstream and are not encryption.
- The UI currently ships in English and Simplified Chinese; additional languages are planned.
- File metadata served by the local plugin API (`lumina-plugin/1`) is a read-only snapshot refreshed at most once per second and does not expose thumbnails or full EXIF groups; annotation writes (`POST/DELETE /v1/annotations`) require explicit opt-in in Settings and never modify original files.
- Low GPU usage during duplicate detection is expected: SHA-256, pHash/dHash and ROI optical sharpness run on CPU threads.

## License

MIT. See [LICENSE](LICENSE).
