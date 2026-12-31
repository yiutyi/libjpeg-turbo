# TurboView 0.3.0

TurboView is a Windows x64 image viewer built with Rust, GPUI and libjpeg-turbo.

## Portable use

1. Extract the ZIP to a writable folder.
2. Run `turboview.exe`.
3. You do not need Rust or Cargo installed.

The package includes the TurboView application documentation and the applicable libjpeg-turbo license notices. This software is based in part on the work of the Independent JPEG Group.

## Runtime requirements

The Windows x64 portable build statically links the MSVC C/C++ runtime and does not require a separately installed Visual C++ Redistributable or ICU runtime. Windows system components such as DirectX and the Windows shell remain operating-system dependencies.

## Included capabilities

- Natural ordering for images, archive entries and sidebar folders (`img2.jpg` before `img10.jpg`, `page2` before `page10`).
- Image info panel (`I` or the status-bar info button): file name, pixel dimensions, format, size and lazily loaded EXIF fields (camera, lens, focal length, aperture, shutter, ISO, capture time, software, artist, description); works for images inside ZIP/7z/RAR archives without slowing startup.
- Fast JPEG decoding through the libjpeg-turbo SIMD path.
- Native libwebp decoding for static WebP with in-decoder scaling, threaded lossy decode and direct BGRA output (automatic fallback to WIC / `image` crate for animated WebP or errors), plus WIC scaled decoding for BMP, TIFF and PNG (WIC fallback when the libpng-style fast path bails); GIF/TGA/PNM/ICO remain on the `image` crate.
- Fast startup: the first frame paints only the window shell and any ready image (no text shaping), so the window and first image appear immediately; the full sidebar/status-bar UI is laid out on the following frame.
- ZIP, 7z and RAR archive browsing. Opening an archive directly confines next/previous, random and slideshow navigation to its image entries; in directory browsing, archive entries expand inline.
- Animated GIF playback with automatic playback, pause/resume (`A` key or the clickable status-bar badge), frame-count/canvas/memory limits, and graceful fallback to the static first frame when an animation is too large.
- Flat, Explorer-style directory sidebar: one continuous surface with a compact toolbar, clickable breadcrumb path bar with parent navigation, a borderless Quick Access list (Home, OneDrive auto-detected from Windows settings, common folders and non-current drives), indentation guides, selected-row accent and plain-text image/archive counts, scanning feedback and virtualized lazy directory tree scanning for large libraries.
- Adjacent-image prefetch, bounded pending work, decode-result generation checks and cooperative task cancellation.
- Preview, viewport-sized decode and ROI detail loading.
- Window title follows the current image filename (or `archive › entry`) as you navigate with the wheel, keyboard, slideshow, delete or directory changes.
- Fullscreen toggled by F, the status-bar button, or a middle-mouse-button press in the image area.
- Status-bar delete button immediately right of the fullscreen button; it and the Delete key move the current image to the Recycle Bin (archive entries are read-only and disable the button).
- System-theme initialization, image dimensions and Windows application icon.

## Important implementation boundaries

- JPEG keeps the libjpeg-turbo SIMD path. Static WebP uses the statically linked libwebp decoder (`webp-native` feature) on the worker decode thread with in-decoder scaling and `use_threads`; animated WebP and failures fall back to WIC / `image` crate. BMP/TIFF/PNG WIC decoding remains enabled by default (`wic-decode` feature) and runs on the worker decode thread.
- Cancellation is cooperative at task boundaries. Third-party decoder calls already in progress cannot currently be interrupted.
- Animated GIF frames are decoded only for the current image and are not kept in the LRU cache; navigating back re-decodes the animation.
- Image information is read only when the panel is open; EXIF parsing is skipped for formats without EXIF (BMP/GIF and similar still show dimensions, format and size).
- Performance and memory use vary with image formats, storage devices, network shares and available GPU memory.

## Keyboard shortcuts

- Left / Right: previous / next image
- Space: next image
- I: show / hide the image information (EXIF) panel
- B: show / hide the directory sidebar
- T: toggle light / dark theme
- F: toggle fullscreen
- Shift+F: toggle fast JPEG mode
- 0: fit image to viewport
- 1: original-size view
- R: random image
- S: toggle slideshow
- A: pause / resume the current animated GIF
- Delete: move current image to the Recycle Bin (same action as the status-bar trash button)
- Middle mouse button (in the image area): toggle fullscreen
- Ctrl+C / Ctrl+Shift+C: copy image / copy path
- Ctrl+E: reveal in Explorer

## Built-in benchmark

TurboView includes a self-driving benchmark harness for startup and navigation diagnostics:

```powershell
python scripts/bench_fixtures.py bench-fixtures
.\turboview.exe --bench --bench-fixtures bench-fixtures --bench-out bench.json
```

The fixture script requires Pillow and writes `nav/` (8 small JPEGs), `decode/` (large JPEG/PNG/WebP/TIFF/BMP samples), `scan/` (400 files) and `archive/bench.zip` (300 entries). `--bench` opens `nav/` first, measures startup until the first image is displayed, then switches through the remaining images and reports p50/p95 latency; it also measures decode time for each large sample, single-directory scanning and archive listing. Results are written as JSON to `--bench-out` (default: `logs/bench.json` next to the executable).

GitHub Actions runs this benchmark in a separate Windows job after every build and uploads `TurboView-benchmark` (JSON report plus job summary). Hosted runners use virtualized CPUs and a virtual display adapter, so absolute numbers are not comparable to a desktop GPU; use them for relative regressions on the same runner.

## Building from source

Prerequisites (Windows x64):

- Rust stable (edition 2024 requires Rust 1.85 or newer) with the `x86_64-pc-windows-msvc` target
- Visual Studio Build Tools with the "Desktop development with C++" workload (MSVC + Windows SDK, provides `rc.exe`)
- CMake and Ninja on `PATH` (a global NASM works too; otherwise the vendored copy under `turboview\third-party\nasm\nasm-2.16.03` is used automatically)

Steps (run from the libjpeg-turbo checkout root, the parent of `turboview/`):

```bat
turboview\scripts\build-turbojpeg.bat
cd turboview
cargo build --release
```

`build-turbojpeg.bat` locates Visual Studio through `vswhere` and builds `build-turbo\turbojpeg-static.lib`.
The app is produced at `turboview\target\release\turboview.exe`.
`build.rs` also accepts `TURBOJPEG_LIB_DIR` to point at a prebuilt `turbojpeg-static.lib` directory.
It embeds the application icon and a `VERSIONINFO` resource (ProductName, FileVersion, ProductVersion) from `Cargo.toml`.
Missing `assets\turboview.ico` or `rc.exe` only produce build warnings; the exe is built without the icon/version resource.

### Cross-compiling from Linux

Prerequisites: `clang-14`, `lld-14`, `llvm-14` (`llvm-lib`, `llvm-rc`, `llvm-mt`), `nasm`, `cmake`, `ninja`, the Rust `x86_64-pc-windows-msvc` target, and `cargo-xwin`.

```bash
bash turboview/scripts/build-windows-cross.sh
bash turboview/scripts/verify-windows-binary.sh
```

`build-windows-cross.sh` uses `turboview/scripts/xwin/clang-cl`, which keeps generic C/C++ at the x86-64 SSE2 baseline and only enables `+aes`/`+ssse3` for unrar's runtime-dispatched translation units. Never pass a global `/arch:AVX2` to the wrapper: unrar's static CRC table constructor runs before `main()` and would crash with `STATUS_ILLEGAL_INSTRUCTION` on CPUs without AVX2. `verify-windows-binary.sh` scans `libunrar.a` and non-SIMD libjpeg-turbo objects to catch regressions.

Diagnostics and automation:

- Logging is off by default: a normal launch creates no `logs/` directory and writes no log files. Set `TURBOVIEW_LOG=1` to enable logs next to the exe (`app.log`, `error.log`, `panic.log`, `perf.log`; `tvtrace.log` when `TV_TRACE` is set). `TURBOVIEW_LOG_DIR` overrides the directory and also enables logging; `TURBOVIEW_LOG=0` forces logging off.
- `turboview.exe --smoke-test` (explicit diagnostic mode, enables logs for that run) opens the window, waits for the first rendered frame (up to 20 s), writes `logs/smoke-ready.txt` with timing and exits; exit code is non-zero if startup/first frame fails.
- `turboview.exe --version` (explicit diagnostic mode, enables logs for that run) writes the version to `logs/version.txt` (the GUI subsystem has no console).
- `powershell -ExecutionPolicy Bypass -File scripts\collect-logs.ps1` packs the logs plus an environment summary into `TurboView-logs-<time>.zip` for bug reports.
- Pushing a `v*` tag runs `.github/workflows/turboview-windows.yml`, which runs fmt/clippy/unit tests, audits the exe's version resource and DLL import table, runs the smoke test as a required startup/first-frame gate, uploads the portable ZIP plus `.sha256`, and publishes a GitHub Release.

Vendored dependencies: `third-party/zed` contains only the 13 crates needed by `gpui`/`gpui_windows` (trimmed from the full editor checkout), and `third-party/unrar_sys` is a vendored patched copy. See `PATCHES.md` and `third-party/patches/`; `bash scripts/verify-patches.sh` (or `git apply -R --check third-party/patches/*.patch`) verifies the source still matches the recorded patches.

## Project layout

- `src/main.rs`: entry point, CLI flags (`--smoke-test`, `--version`), shared state types, constants
- `src/app.rs`: viewer state machine (loading, cache, prefetch, directory-tree subscriptions)
- `src/actions.rs`, `roi.rs`, `input.rs`, `info.rs`: navigation/zoom/fullscreen/theme/slideshow actions, ROI scheduling, file/mouse/drag/tree input, image info panel
- `src/metadata.rs`, `src/natural.rs` (library): lazy EXIF reading and the shared natural-order comparator
- `src/decode.rs`: unified decode entry, image-crate fallback, archive decode gate
- `src/view.rs` / `sidebar.rs`: GPUI render implementation and sidebar rendering
- `src/icons.rs` / `vpath.rs`: embedded SVG/logo rasterizers and archive virtual-path helpers
- `src/viewport.rs`, `limits.rs`, `archive.rs`, `dirtree.rs`, `scheduler.rs`, `task.rs`, `logging.rs`: cross-platform library modules with unit tests (pure geometry/policy, decode pixel limit, archives, directory tree, scheduling, logging)
- `src/turbo.rs`, `win32.rs`, `scanner.rs`: Windows-only SIMD decode, Win32 helpers, directory scanner
- `third-party/zed`, `third-party/unrar_sys`, `third-party/patches`: trimmed vendored GPUI and UnRAR bindings plus recorded patches (`PATCHES.md`)

## Third-party notices

This software is based in part on the work of the Independent JPEG Group. See the libjpeg-turbo `LICENSE.md` and `README.ijg` shipped in the repository root for the applicable notices and license terms.
