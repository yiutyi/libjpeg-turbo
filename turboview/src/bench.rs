//! 内置性能基准：`--bench --bench-fixtures <dir> [--bench-out <file>]`。
//!
//! 设计参考 Winc 的 `WINC_BENCH`：基准动作由程序内部脚本驱动，不依赖
//! 脆弱的 GUI 自动化。`--bench-fixtures` 目录约定（`scripts/bench_fixtures.py`
//! 会生成同样的结构）：
//!
//! - `nav/`：若干小图，按文件名排序；启动打开第一张，然后自动顺序切换 7 次，
//!   记录“发起切换 → 新图所在帧绘制完成”的耗时。
//! - `decode/`：大图（JPEG / PNG / WebP / TIFF / BMP），各解码 3 次，记录耗时。
//! - `scan/`：大量文件与小目录，测 `scan_one_level` 单层扫描耗时。
//! - `archive/bench.zip`：大量图片条目，测 `archive::list_images` 列目录耗时。
//!
//! 输出 `bench.json`：版本、阶段时间、启动、导航、解码、扫描、压缩包。

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);
static STAGES: Mutex<Vec<(&'static str, f64)>> = Mutex::new(Vec::new());
static OUT_PATH: OnceLock<PathBuf> = OnceLock::new();

/// 连续切换次数：8 张导航图从第 0 张出发，切 7 次正好覆盖其余 7 张。
const NAV_STEPS: usize = 7;
/// 每张大图解码重复次数。
const DECODE_RUNS: usize = 3;

pub(crate) fn activate(out_path: PathBuf) {
    ACTIVE.store(true, Ordering::Relaxed);
    let _ = OUT_PATH.set(out_path);
}

pub(crate) fn is_done() -> bool {
    DONE.load(Ordering::Relaxed)
}

/// 记录启动阶段耗时；非基准模式直接忽略。
pub(crate) fn stage(name: &'static str) {
    if ACTIVE.load(Ordering::Relaxed) {
        if let Ok(mut stages) = STAGES.lock() {
            stages.push((name, logging::now_ms()));
        }
    }
}

/// 看门狗触发：写入带 `error` 的报告，避免 CI 只拿到一个超时退出码。
pub(crate) fn write_timeout(message: &str) {
    DONE.store(true, Ordering::Relaxed);
    let json = format!(
        "{{\n  \"version\": \"{}\",\n  \"error\": \"{}\"\n}}\n",
        env!("CARGO_PKG_VERSION"),
        json_escape(message)
    );
    write_report(&json);
}

fn write_report(json: &str) {
    if let Some(path) = OUT_PATH.get() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, json);
    }
    let log_path = logging::log_dir().join("bench.json");
    if OUT_PATH.get().map(PathBuf::as_path) != Some(log_path.as_path()) {
        let _ = std::fs::write(log_path, json);
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn json_f64(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.2}")
    } else {
        "null".to_string()
    }
}

fn json_opt(v: Option<f64>) -> String {
    v.map_or_else(|| "null".to_string(), json_f64)
}

fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((p / 100.0) * (sorted.len() as f64 - 1.0)).ceil() as usize;
    Some(sorted[rank.min(sorted.len() - 1)])
}

fn median(sorted: &[f64]) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some((sorted[mid - 1] + sorted[mid]) / 2.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BenchArm {
    FirstImage,
    Nav,
    FinishOnly,
}

/// 挂在 `ImageViewer.bench` 上的脚本状态；非基准模式为 `None`。
pub(crate) struct UiBench {
    nav_dir: Option<PathBuf>,
    decode_dir: Option<PathBuf>,
    scan_dir: Option<PathBuf>,
    archive_zip: Option<PathBuf>,
    first_image_landed_ms: Option<f64>,
    first_image_visible_ms: Option<f64>,
    arm: Option<BenchArm>,
    nav_start_ms: Option<f64>,
    /// 当前导航目标索引：迟到的高质量帧只有落在目标图上才结束本次样本
    nav_target: Option<usize>,
    nav_done: usize,
    nav_samples: Vec<f64>,
    errors: Vec<String>,
}

impl UiBench {
    pub(crate) fn new(fixtures: Option<PathBuf>, out_path: PathBuf) -> Self {
        activate(out_path);
        let fixtures = fixtures.filter(|p| p.is_dir());
        let nav_dir = fixtures
            .as_ref()
            .map(|f| f.join("nav"))
            .filter(|p| p.is_dir());
        let decode_dir = fixtures
            .as_ref()
            .map(|f| f.join("decode"))
            .filter(|p| p.is_dir());
        let scan_dir = fixtures
            .as_ref()
            .map(|f| f.join("scan"))
            .filter(|p| p.is_dir());
        let archive_zip = fixtures
            .as_ref()
            .map(|f| f.join("archive").join("bench.zip"))
            .filter(|p| p.is_file());
        // 没有导航样本时，首帧渲染后立即收尾（仍会跑 decode/scan/archive 静态项）。
        let arm = if nav_dir.is_some() {
            None
        } else {
            Some(BenchArm::FinishOnly)
        };
        Self {
            nav_dir,
            decode_dir,
            scan_dir,
            archive_zip,
            first_image_landed_ms: None,
            first_image_visible_ms: None,
            arm,
            nav_start_ms: None,
            nav_target: None,
            nav_done: 0,
            nav_samples: Vec::new(),
            errors: Vec::new(),
        }
    }

    pub(crate) fn nav_dir(&self) -> Option<PathBuf> {
        self.nav_dir.clone()
    }
}

impl ImageViewer {
    /// `set_image` 末尾调用：首图落地或导航目标图落地时挂上下一帧回调。
    pub(crate) fn bench_on_set_image(&mut self) {
        let Some(b) = self.bench.as_mut() else {
            return;
        };
        if b.first_image_landed_ms.is_none() {
            b.first_image_landed_ms = Some(logging::now_ms());
            b.arm = Some(BenchArm::FirstImage);
        } else if b.nav_start_ms.is_some() && b.arm.is_none() && b.nav_target == Some(self.index) {
            b.arm = Some(BenchArm::Nav);
        }
    }

    /// `render` 中调用：当前帧（含新图）绘制完成后，在下一帧开头回调。
    pub(crate) fn bench_on_render(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(arm) = self.bench.as_mut().and_then(|b| b.arm.take()) else {
            return;
        };
        cx.on_next_frame(window, move |this, _window, cx| {
            this.bench_after_frame(arm, cx);
        });
    }

    fn bench_after_frame(&mut self, arm: BenchArm, cx: &mut Context<Self>) {
        if self.bench.is_none() {
            return;
        }
        match arm {
            BenchArm::FirstImage => {
                if let Some(b) = self.bench.as_mut() {
                    b.first_image_visible_ms = Some(logging::now_ms());
                }
                self.bench_maybe_start_nav(cx);
            }
            BenchArm::Nav => {
                if let Some(b) = self.bench.as_mut() {
                    if let Some(start) = b.nav_start_ms.take() {
                        b.nav_done += 1;
                        b.nav_samples.push((logging::now_ms() - start).max(0.0));
                    }
                }
                self.bench_begin_nav(cx);
            }
            BenchArm::FinishOnly => self.bench_finish(cx),
        }
    }

    /// 完整界面首帧呈现后再启动导航基准，避免把一次性的 UI 首帧排版算进翻页延迟。
    pub(crate) fn bench_maybe_start_nav(&mut self, cx: &mut Context<Self>) {
        let Some(b) = self.bench.as_ref() else {
            return;
        };
        if !self.ui_full_presented
            || b.first_image_visible_ms.is_none()
            || b.nav_start_ms.is_some()
            || b.nav_done > 0
        {
            return;
        }
        self.bench_begin_nav(cx);
    }

    fn bench_begin_nav(&mut self, cx: &mut Context<Self>) {
        let Some(done) = self.bench.as_ref().map(|b| b.nav_done) else {
            return;
        };
        let len = self.images.len();
        if done >= NAV_STEPS || len < 2 {
            self.bench_finish(cx);
            return;
        }
        let next = (self.index + 1) % len;
        if let Some(b) = self.bench.as_mut() {
            b.nav_start_ms = Some(logging::now_ms());
            b.nav_target = Some(next);
        }
        // 缓存命中时 goto 会同步 set_image，arm 在 bench_on_set_image 里挂上；
        // 未命中则等异步解码落地后由 set_image 挂上。
        self.goto(next, cx);
    }

    fn bench_finish(&mut self, cx: &mut Context<Self>) {
        let Some(mut b) = self.bench.take() else {
            return;
        };
        let json = build_report(&mut b, self.viewport_px);
        write_report(&json);
        DONE.store(true, Ordering::Relaxed);
        cx.quit();
    }
}

fn build_report(b: &mut UiBench, viewport_px: (f32, f32)) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let cpu = std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "unknown".to_string());
    let logical = std::env::var("NUMBER_OF_PROCESSORS").unwrap_or_else(|_| "unknown".to_string());
    let computer = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "unknown".to_string());

    let stages = STAGES.lock().map(|g| g.clone()).unwrap_or_default();
    let window_created_ms = stages
        .iter()
        .find(|(name, _)| *name == "window_created")
        .map(|(_, v)| *v);
    let gpui_first_render_ms = logging::first_frame_ms();

    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!("  \"version\": \"{}\",\n", json_escape(version)));
    out.push_str("  \"platform\": {\n");
    out.push_str(&format!("    \"os\": \"{}\",\n", std::env::consts::OS));
    out.push_str(&format!("    \"arch\": \"{}\",\n", std::env::consts::ARCH));
    out.push_str(&format!(
        "    \"machine\": \"{}\",\n",
        json_escape(&computer)
    ));
    out.push_str(&format!("    \"processor\": \"{}\",\n", json_escape(&cpu)));
    out.push_str(&format!(
        "    \"logical_cpus\": {}\n",
        if logical.chars().all(|c| c.is_ascii_digit()) {
            logical.as_str()
        } else {
            "null"
        }
    ));
    out.push_str("  },\n");

    out.push_str("  \"stages_ms\": {\n");
    for (ix, (name, value)) in stages.iter().enumerate() {
        let comma = if ix + 1 == stages.len() { "" } else { "," };
        out.push_str(&format!(
            "    \"{}\": {}{}\n",
            json_escape(name),
            json_f64(*value),
            comma
        ));
    }
    out.push_str("  },\n");

    out.push_str("  \"startup\": {\n");
    out.push_str(&format!(
        "    \"gpui_first_render_ms\": {},\n",
        json_opt(gpui_first_render_ms)
    ));
    out.push_str(&format!(
        "    \"window_created_ms\": {},\n",
        json_opt(window_created_ms)
    ));
    out.push_str(&format!(
        "    \"first_image_landed_ms\": {},\n",
        json_opt(b.first_image_landed_ms)
    ));
    out.push_str(&format!(
        "    \"first_image_visible_ms\": {},\n",
        json_opt(b.first_image_visible_ms)
    ));
    let after_window = match (b.first_image_visible_ms, window_created_ms) {
        (Some(img), Some(win)) => Some((img - win).max(0.0)),
        _ => None,
    };
    out.push_str(&format!(
        "    \"first_image_after_window_ms\": {}\n",
        json_opt(after_window)
    ));
    out.push_str("  },\n");

    let mut nav_sorted = b.nav_samples.clone();
    nav_sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out.push_str("  \"nav\": {\n");
    out.push_str(&format!("    \"count\": {},\n", b.nav_samples.len()));
    out.push_str("    \"samples_ms\": [");
    for (ix, v) in b.nav_samples.iter().enumerate() {
        if ix > 0 {
            out.push_str(", ");
        }
        out.push_str(&json_f64(*v));
    }
    out.push_str("],\n");
    out.push_str(&format!(
        "    \"p50_ms\": {},\n",
        json_opt(percentile(&nav_sorted, 50.0))
    ));
    out.push_str(&format!(
        "    \"p95_ms\": {},\n",
        json_opt(percentile(&nav_sorted, 95.0))
    ));
    out.push_str(&format!(
        "    \"min_ms\": {},\n",
        json_opt(nav_sorted.first().copied())
    ));
    out.push_str(&format!(
        "    \"max_ms\": {}\n",
        json_opt(nav_sorted.last().copied())
    ));
    out.push_str("  },\n");

    // ---- 解码基准（放到独立工作线程：与真实预取/解码线程一致，
    // 也避免 UI 线程的 OLE STA 影响 WIC 等解码器的 COM 初始化）----
    let vp = if viewport_px.0 > 0.0 && viewport_px.1 > 0.0 {
        viewport_px
    } else {
        (1920.0, 1080.0)
    };
    let decode_max_dim = decode_dim_for(vp);
    out.push_str("  \"decode\": {\n");
    out.push_str(&format!("    \"max_dim\": {},\n", decode_max_dim));
    out.push_str("    \"items\": [\n");
    let decode_dir = b.decode_dir.clone();
    let (decode_items, decode_errors) = std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let mut items: Vec<String> = Vec::new();
                let mut errors: Vec<String> = Vec::new();
                if let Some(dir) = decode_dir {
                    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_file())
                        .collect();
                    files.sort();
                    for path in files {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                        let mut walls = Vec::new();
                        let mut reported_decode_ms = 0.0;
                        let mut dims = String::from("null");
                        for _ in 0..DECODE_RUNS {
                            let started = Instant::now();
                            match decode_any(&path, false, decode_max_dim) {
                                Ok(d) => {
                                    walls.push(started.elapsed().as_secs_f64() * 1000.0);
                                    reported_decode_ms = d.decode_ms;
                                    dims = format!("\"{}x{}\"", d.width, d.height);
                                }
                                Err(e) => {
                                    errors.push(format!("decode {name}: {e:#}"));
                                    break;
                                }
                            }
                        }
                        walls.sort_by(|a, b| {
                            a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
                        });
                        items.push(format!(
                            "      {{\"file\": \"{}\", \"bytes\": {}, \"runs\": {}, \"min_wall_ms\": {}, \"median_wall_ms\": {}, \"reported_decode_ms\": {}, \"out\": {}}}",
                            json_escape(&name),
                            bytes,
                            walls.len(),
                            json_opt(walls.first().copied()),
                            json_opt(median(&walls)),
                            json_f64(reported_decode_ms),
                            dims
                        ));
                    }
                }
                (items, errors)
            })
            .join()
            .unwrap_or_default()
    });
    b.errors.extend(decode_errors);
    out.push_str(&decode_items.join(",\n"));
    out.push('\n');
    out.push_str("    ]\n");
    out.push_str("  },\n");

    // ---- 单层目录扫描 ----
    out.push_str("  \"scan\": {\n");
    if let Some(dir) = &b.scan_dir {
        let started = Instant::now();
        let level = scan_one_level(dir, SUPPORTED_EXTENSIONS, ARCHIVE_EXTENSIONS);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        out.push_str(&format!(
            "    \"entries\": {},\n    \"subdirs\": {},\n    \"archives\": {},\n    \"ms\": {}\n",
            level.images.len(),
            level.subdirs.len(),
            level.archives.len(),
            json_f64(ms)
        ));
    } else {
        out.push_str("    \"skipped\": true\n");
    }
    out.push_str("  },\n");

    // ---- 压缩包列目录 ----
    out.push_str("  \"archive\": {\n");
    if let Some(zip_path) = &b.archive_zip {
        let started = Instant::now();
        match archive::list_images(zip_path) {
            Ok(names) => {
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                out.push_str(&format!(
                    "    \"images\": {},\n    \"ms\": {}\n",
                    names.len(),
                    json_f64(ms)
                ));
            }
            Err(e) => {
                let msg = format!("archive: {e:#}");
                b.errors.push(msg.clone());
                out.push_str(&format!("    \"error\": \"{}\"\n", json_escape(&msg)));
            }
        }
    } else {
        out.push_str("    \"skipped\": true\n");
    }
    out.push_str("  },\n");

    out.push_str("  \"errors\": [");
    for (ix, err) in b.errors.iter().enumerate() {
        if ix > 0 {
            out.push_str(", ");
        }
        out.push_str(&format!("\"{}\"", json_escape(err)));
    }
    out.push_str("]\n");
    out.push_str("}\n");
    out
}
