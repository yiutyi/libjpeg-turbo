//! 运行日志：把启动/运行事件和 panic 写进 `logs/` 目录。
//!
//! 日志目录选择顺序：
//! 1. 环境变量 `TURBOVIEW_LOG_DIR`（测试或便携部署可覆盖）
//! 2. 可执行文件同级的 `logs/`（便携包目录结构，发布后 logs 目录见内容）
//! 3. 系统临时目录下的 `turboview-logs/`
//!
//! `TV_TRACE` 环境变量开启启动耗时探针（写入 `logs/tvtrace.log`）；
//! 未开启时 `trace` 只做一次环境变量查询，零文件 IO。

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();
static TRACE_ON: OnceLock<bool> = OnceLock::new();
static FIRST_FRAME_MS: OnceLock<f64> = OnceLock::new();
static FIRST_DECODE_MS: OnceLock<f64> = OnceLock::new();
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 决定日志目录（并尽力创建）。不保证可写；写入失败时由调用方降级。
pub fn default_log_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TURBOVIEW_LOG_DIR") {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let dir = dir.join("logs");
            if std::fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
    }
    let dir = std::env::temp_dir().join("turboview-logs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 初始化日志目录与计时起点。幂等，可在 `main` 最开头调用。
pub fn init() -> &'static PathBuf {
    let dir = LOG_DIR.get_or_init(default_log_dir);
    if START.set(Instant::now()).is_ok() {
        // 每次启动重置性能计时文件，只保留本次运行的阶段耗时。
        let _ = std::fs::write(dir.join("perf.log"), "");
    }
    dir
}

/// 当前日志目录；未初始化时使用 `default_log_dir()` 的结果。
pub fn log_dir() -> PathBuf {
    LOG_DIR.get_or_init(default_log_dir).clone()
}

fn append(file: &Path, content: &str) -> bool {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut f| f.write_all(content.as_bytes()))
        .is_ok()
}

/// 追加一行运行日志到 `logs/app.log`。写入失败时静默忽略。
pub fn info(msg: &str) {
    let file = log_dir().join("app.log");
    let line = format!("[{:>8.2} ms] {}\n", elapsed_ms(), msg.replace('\n', " "));
    let _ = append(&file, &line);
}

/// 写入错误日志到 `logs/error.log`。
pub fn error(msg: &str) {
    let file = log_dir().join("error.log");
    let line = format!("[{:>8.2} ms] {}\n", elapsed_ms(), msg.replace('\n', " "));
    let _ = append(&file, &line);
}

/// 安装 panic hook：把 panic 信息与 backtrace 追加到 `logs/panic.log`。
/// GUI 子系统没有控制台，这是崩溃后唯一可查的现场。
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let text = format!(
            "[PANIC] {info}\n[BACKTRACE] {}\n",
            std::backtrace::Backtrace::force_capture()
        );
        let file = log_dir().join("panic.log");
        if !append(&file, &text) {
            // 日志目录不可写时退回系统临时目录，保证至少留一份现场。
            let _ = append(&std::env::temp_dir().join("turboview-panic.log"), &text);
        }
    }));
}

/// `TV_TRACE` 是否开启（只查一次环境变量）。
pub fn trace_enabled() -> bool {
    *TRACE_ON.get_or_init(|| std::env::var_os("TV_TRACE").is_some())
}

fn elapsed_ms() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// 从 `logging::init()` 起算的毫秒数（供 smoke 测试/性能输出使用）。
pub fn now_ms() -> f64 {
    elapsed_ms()
}

/// 写入一条性能计时到 `logs/perf.log`（始终开启，文件很小，每次启动重置）。
/// 用于在真实 Windows 上测量平台初始化、建窗、首帧、首图解码等阶段耗时。
pub fn mark(label: &str) -> f64 {
    let ms = elapsed_ms();
    let line = format!("[{:>9.2} ms] {}\n", ms, label.replace('\n', " "));
    let _ = append(&log_dir().join("perf.log"), &line);
    ms
}

/// 首帧渲染打点：记录第一次首帧时间（多次调用只记第一次），返回毫秒数。
pub fn mark_first_frame() -> f64 {
    let ms = elapsed_ms();
    let _ = FIRST_FRAME_MS.set(ms);
    mark("first_frame");
    ms
}

/// 本次启动的首帧耗时（尚未渲染首帧时为 None）。
pub fn first_frame_ms() -> Option<f64> {
    FIRST_FRAME_MS.get().copied()
}

/// 首图解码落地打点（只记录第一次），用来量化"打开到看到第一张图"的耗时。
pub fn mark_first_decode(detail: &str) -> f64 {
    let ms = elapsed_ms();
    if FIRST_DECODE_MS.set(ms).is_ok() {
        mark(&format!("first_decode {} ({:.2} ms)", detail, ms));
    }
    ms
}

/// 首图解码落地时的启动耗时（没有加载图片时为 None）。
pub fn first_decode_ms() -> Option<f64> {
    FIRST_DECODE_MS.get().copied()
}

/// 启动耗时探针：仅在 `TV_TRACE` 环境变量存在时写入 `logs/tvtrace.log`。
pub fn trace(msg: &str) {
    if !trace_enabled() {
        return;
    }
    let file = log_dir().join("tvtrace.log");
    let line = format!("{:>8.2} ms  {}\n", elapsed_ms(), msg);
    let _ = append(&file, &line);
}
