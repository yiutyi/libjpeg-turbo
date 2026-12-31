# Changelog

## 0.3.0

- Natural sort: files, archive entries and sidebar folders now order numeric runs by value (`img2.jpg` before `img10.jpg`, `page2` before `page10`), case-insensitively with a deterministic tie-breaker. Sorting, binary-search lookup, prefetch retention and directory-tree subtree lookup all share the same component-wise comparator (`natural::natural_path_cmp`), so directory subtrees stay contiguous.
- Image info panel: press `I` or click the new status-bar info button to open a floating panel with file name, pixel dimensions, format, file size and EXIF fields (camera, lens, focal length, aperture, shutter, ISO, capture time, software, artist, description). EXIF is read lazily on a background thread when the panel is opened or the image changes, with generation/path guards against stale results; it works for files inside ZIP/7z/RAR archives too. No metadata parsing runs on the startup path.
- Release profile: added `strip = "symbols"` and `panic = "abort"` to reduce the portable executable size.
- CI: added `scripts/check-unsafe-boundaries.sh`, which fails the Windows workflow if `unsafe` appears outside the approved platform/FFI files (`win32.rs`, `wic.rs`, `turbo.rs`, `webp_native.rs`, `scanner.rs`, `archive.rs`, `task.rs`).
- Tests: added natural-order, component-wise path ordering, EXIF metadata parsing/formatting, and byte-formatting unit tests (54 library tests on the host).

- Diagnostics: added the self-driving `--bench --bench-fixtures <dir> [--bench-out <file>]` mode. It measures startup stages, first-frame-to-first-image latency, next/previous navigation p50/p95, large-image decode wall time (JPEG/PNG/WebP/TIFF/BMP), single-directory scanning, and archive listing, writing a JSON report. Added `scripts/bench_fixtures.py` (Pillow) to generate deterministic fixtures and a `benchmark` GitHub Actions job that runs after the Windows build and publishes `TurboView-benchmark` plus a job summary.

## 0.2.10

- WebP fast path: static WebP files (local and archive entries) now decode through the statically linked native libwebp decoder (`webp-native` feature, enabled by default) instead of WIC's full-frame pipeline. The decoder scales to the viewport-sized output during decoding (`WebPDecoderOptions::use_scaling`), enables multi-threaded lossy decoding (`use_threads`), and writes BGRA directly into the external output buffer, avoiding the extra scaler, format conversion and RGBA-to-BGRA copy. Animated WebP, unsupported bitstreams and decode errors fall back to WIC / the `image` crate; WIC remains the scaled path for BMP and TIFF.

## 0.2.9

- Status bar: added a trash button immediately right of the fullscreen button. Clicking it moves the current image to the Recycle Bin and advances to the next image at the same position, matching the existing Delete-key behavior. The button is dimmed and inert when there is no current image or the current item is inside an archive (archive entries have no standalone file to delete).
- Input: middle mouse button pressed over the image area now toggles fullscreen, sharing state with F and the status-bar fullscreen button. The Delete key remains bound to the same delete action as the new button.
- Window title: the top-left window title now updates whenever the current image changes (wheel/keyboard navigation, slideshow, deletion, directory switch), showing the current file name or `archive › entry` for archive items.

## 0.2.8

- Fast startup (progressive first frame): the first frame now paints only the window background, sidebar/status-bar placeholders and any already-decoded image, with no text shaping or glyph rasterization. Once that frame is on screen, a text-free image frame is presented if needed, then the full sidebar/status-bar UI is laid out on the next frame (150 ms fallback timer for empty folders/unfinished decodes). On the Windows CI benchmark this cut `window_created` from ~467 ms to ~71 ms and first-image-visible from ~522 ms to ~211 ms (cold DirectWrite font fallback + glyph analysis had been 400-840 ms of the first frame).
- WIC scaled decoding (default feature `wic-decode`): BMP, TIFF and WebP now decode through Windows Imaging Component's native scaled output (with automatic fallback to the `image` crate); PNG tries the existing fast path first and falls back to WIC. WebP/BMP/TIFF no longer go through full-size `image` crate decode + CPU resize. The bench decode loop runs on a worker thread to match the real decode path and avoid UI-thread OLE STA issues. Decode timings on the same CI bench improved from BMP ~194 ms to ~22-41 ms, TIFF ~87 ms to ~29-72 ms, PNG ~104 ms to ~47-85 ms (runner variance; relative gains stable); JPEG remains libjpeg-turbo at ~9-16 ms.
- GPUI patch: `select_and_cache_font`'s missing-font fallback no longer forces `GetSystemFontCollection(..., true)` (same fix as the constructor path), avoiding a synchronous font-cache refresh on the UI thread when a requested family is absent.
- Benchmark: `first_image_visible` is recorded as soon as the image frame is on screen; the navigation test starts only after the full UI frame has been presented, so one-time first-frame UI layout no longer pollutes navigation latency. First-image callback and navigation remain driven by the existing `bench.json` schema.

## 0.2.7

- Sidebar feedback pass: removed the stacked card look and the per-item Quick Access background bars. The sidebar is now one continuous flat surface (no section borders, Quick Access heading, or count pill backgrounds): compact toolbar, borderless clickable breadcrumb, quick-access rows flowing directly into the directory tree with hover-only feedback, and tree rows spanning the full width with a subtle selected tint and left accent.
- Quick Access now detects OneDrive from `OneDrive` / `OneDriveConsumer` / `OneDriveCommercial`, falling back to `%USERPROFILE%\OneDrive` when the folder exists. Drives already shown as the tree root are no longer duplicated in Quick Access, and the sidebar was tightened to 288 px with 28 px rows.
- Tests: 46 library tests unchanged (all passing).

## 0.2.6

- Sidebar redesign: explorer-style header with an image-count pill and consistent toolbar buttons, a clickable breadcrumb path bar with a parent-folder button, and a two-column Quick Access tile grid (Home/Desktop/Documents/Downloads/Pictures plus drives). The directory tree now has subtle indentation guides, selected-row accent bar, modern theme-aware selected/hover colors, count pills, loading ellipsis and improved empty/scanning states.
- Sidebar navigation: breadcrumb segments and the parent button open ancestor directories directly; clicking a breadcrumb in archive mode leaves the archive scope cleanly. Added a `DirTree::ancestors` / `parent_of` / `name_of` query API with unit coverage.
- Tests: added 1 directory-tree breadcrumb chain test (46 library tests total on host).

## 0.2.5

- Animated GIF: decode all composited frames with per-frame delays, autoplay by default, and pause/resume with `A` or the clickable status-bar badge (`⏸`/`▶`). Frames are resized to the current viewport-based decode limit; guard rails cap animations at 300 frames, a 64 MP source canvas and 64 MB of frame pixels. Oversized or invalid animations fall back to the static first frame. Only the current image's animation is decoded; prefetch/cache still keep single frames.
- Archive browsing: opening a ZIP/7z/RAR directly now confines the image list to that archive, so next/previous, random mode and slideshow stay inside the package instead of merging the containing directory's images or expanding the archive twice. Sidebar directory clicks leave archive scope and open the chosen directory; archive entries highlight their containing folder in the sidebar. In normal directory browsing, archive entries still expand inline and can be traversed image by image.
- Tests: added 9 cross-platform animation decoder/limit tests (45 library tests total on host).

## 0.2.4

- Logging: disabled by default. Normal launches no longer create `logs/` or write any log/diagnostic files; enable explicitly with `TURBOVIEW_LOG=1` (or by setting `TURBOVIEW_LOG_DIR` / `TV_TRACE`). `TURBOVIEW_LOG=0` forces logging off; `--smoke-test` and `--version` enable logging for that diagnostic run. Startup failure dialogs now show how to enable logs when logging is off.
- libjpeg-turbo: synced the root library sources to upstream release 3.2.2 (2026-12-17) from the fork's 3.2.2 development baseline, bringing in the 25 upstream commits (merged-upsampler/two-pass-quantizer uninitialized-read fixes, `tj3DecompressToYUV*()` buffer-overrun fix, `tj3TransformBufSize()` ICC APP2 accounting, lossless JPEG Huffman fixes, rejection of unsupported interlaced PNGs, plus MIPS64/RISC-V64 SIMD and test updates). TurboView changes remain isolated under `turboview/`.

## 0.2.3

- Fix Windows startup crash (`0xC000001D`, `STATUS_ILLEGAL_INSTRUCTION`) that occurred before `main()` and logging initialization on CPUs without AVX2: native static libraries are now built for the x86-64 SSE2 baseline. Unrar's static CRC table constructor (`CallInitCRC -> InitCRC32`) no longer contains AVX2/YMM instructions; AES/SSSE3/AVX2 paths remain enabled only behind runtime CPU detection.
- Build/CI: `scripts/build-turbojpeg.bat` falls back to the vendored NASM under `third-party/nasm/nasm-2.16.03`; `turboview-windows.yml` exports the vendored NASM path, triggers on libjpeg-turbo build inputs (`CMakeLists.txt`, `cmakescripts/**`, `src/**`, `simd/**`), and gates on the Windows smoke test (startup + first rendered frame).
- Cross-compiling: added `scripts/xwin/clang-cl`, `scripts/build-windows-cross.sh`, and `scripts/verify-windows-binary.sh` to make Linux→Windows builds reproducible and reject AVX2 instructions in unrar or non-SIMD libjpeg-turbo objects.

- Release: `build.rs` embeds a Windows `VERSIONINFO` resource (ProductName/FileVersion/ProductVersion); CI now verifies the resource and rejects dynamic VC++/ICU imports, publishes a SHA256SUMS file, and creates a GitHub Release for `v*` tags.
- Vendoring: `third-party/zed` is pruned from 84MB (4300+ files) to the 13 crates reachable from `gpui`/`gpui_windows` (6.4MB, 348 files); all local patches are recorded in `third-party/patches/` and described in `PATCHES.md`, with `scripts/verify-patches.sh` run by CI. `unrar_sys` is vendored under `third-party/unrar_sys` so the Linux→Windows cross-compile fix no longer lives in `~/.cargo/registry`.
- Structure: `app.rs` (2095 lines) split into `app.rs` (state/loading/cache/prefetch), `actions.rs` (nav/zoom/fullscreen/theme/slideshow), `roi.rs` (ROI scheduling) and `input.rs` (file ops/mouse/drag/tree); pure geometry/policy logic moved to cross-platform `src/viewport.rs` and `src/limits.rs` with unit tests (35 total on host). Fixed ROI coverage tolerance on left/top edges.
- Robustness: startup failures now write `logs/error.log` and show a native error dialog with the log path; default-viewer registration is asked once on first run (HKCU marker, skipped in `--smoke-test`); source images above 200 MP are rejected before allocation (JPEG and image-crate paths), and archive-entry decode/extraction is serialized.
- Diagnostics: `logs/perf.log` records startup milestones (startup → dpi_aware → predecode_started → platform_ready → app_run_enter → window_created → first_frame → first_decode → smoke_ready → event_loop_exit); `--smoke-test` waits for the first rendered frame, writes `logs/smoke-ready.txt` and exits non-zero if no frame arrives in 20 s; `--version` writes `logs/version.txt`; `scripts/collect-logs.ps1` zips logs plus environment summary.
- Build reproducibility: `scripts/build-turbojpeg.bat` now locates Visual Studio via `vswhere`/`vcvars64` instead of hardcoded paths; `build.rs` warns instead of panicking when the icon or `rc.exe` is missing, and supports `TURBOJPEG_LIB_DIR`.
- Add GitHub Actions workflow (`turboview-windows.yml`) running fmt, clippy, unit tests, release build and portable packaging (excluding `.workbuddy`).
- Security/robustness: cap archive entry extraction at 256 MB and listed image entries at 100k; skip archive entry names that are absolute, drive-prefixed or contain `..`.
- Logging: panic hook and `TV_TRACE` startup probe now write to the `logs/` directory (`TURBOVIEW_LOG_DIR` overrides), plus `logs/app.log` / `logs/error.log` helpers.
- Add archive unit tests (zip listing/extraction round-trip, unsafe names, size cap); total library tests 25.
- Code structure: split `main.rs` (4090 lines) into `main.rs` (entry + state), `app.rs`, `decode.rs`, `icons.rs`, `sidebar.rs`, `view.rs`, `vpath.rs`; library modules are cfg-gated by platform so cross-platform tests can run on any host.
- Docs: document build steps and correct keyboard shortcuts; fix compiler/clippy warnings.
## 0.2.2

- True fullscreen via GPUI (title bar hidden, fills the physical display); ESC / F / top-right X all exit and restore the sidebar.
- Center the image on viewport resize.
- Status-bar toggles (shuffle, slideshow, original, fullscreen) show an active background state.
- Click the status-bar logo to open an About overlay; dismiss with the backdrop or ESC.

## 0.2.1

- Restore immediate decoding for the current image instead of queuing it behind a global decode cap; page turns respond without waiting for a prefetch worker.
- Count only prefetch work against the prefetch concurrency limit, decoupled from the current image.
- Keep nearby prefetch entries on navigation rather than clearing the whole pending queue.
- Clear in-flight and active task state on root change and fast-mode toggle; cancellation alone left decode slots occupied.
- Replace serialized ROI decoding with latest-wins requests and a debounced generation check.
- Fix stale completions after a full state reset by adding a real registry clear.

## 0.2.0

- Remove the Windows GPUI jump-list parser's ICU DLL dependency by using the equivalent bounded UTF-16 terminator scan.
- Statically link the MSVC C/C++ runtime across Rust, UnRAR and libjpeg-turbo so the portable package does not require the Visual C++ Redistributable.
- Add a CI import-table audit that rejects ICU and VC++ runtime DLL dependencies in the packaged executable.
- Consolidate the previously merged viewer UX, large-directory-tree memory, remote-navigation, WebP fallback, PNG decode-cap and centered-fit improvements from the stable main line.
- Add a bounded priority-aware pending decode queue and deduplication/promotion semantics.
- Add task identity tracking and cooperative cancellation tokens to prevent stale task completions from publishing results or clearing newer task state.
- Keep JPEG SIMD decoding, preview loading, viewport-sized decoding and ROI detail loading on the stable production path.
- Keep WIC native-scale decoding opt-in and experimental pending format, EXIF, alpha, color-management and representative performance validation.
- Produce a Windows x64 portable ZIP from the exact workflow commit.

### Known limitations

- Third-party decoder calls already executing cannot be interrupted; cancellation is checked before and after decode and before retry/publication.
- WIC is compiled in CI but is not enabled as the production decoder.
- GPU resource accounting and representative low-end Windows / SMB-NAS profiling remain acceptance work; no unsupported memory or speed claim is made.
- PathStore / PrefixPathStore experiments are excluded from this release.
