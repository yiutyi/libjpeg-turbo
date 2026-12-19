//! 运行日志：把启动/运行事件和 panic 写进 `logs/` 目录。
//!
//! 默认关闭：普通启动不会创建 `logs/`，也不会写任何日志文件。
//! 开启方式：
//! - 环境变量 `TURBOVIEW_LOG=1`（显式设为 `0`/`false` 可强制关闭）
//! - 设置 `TURBOVIEW_LOG_DIR`（同时覆盖日志目录）
//! - 设置 `TV_TRACE`（写入启动耗时探针 `tvtrace.log`）
//! - `--smoke-test` / `--version` 等显式诊断模式会自动开启
//!
//! 开启后日志目录选择顺序：
//! 1. 环境变量 `TURBOVIEW_LOG_DIR`（测试或便携部署可覆盖）
//! 2. 可执行文件同级的 `logs/`（便携包目录结构，发布后 logs 目录见内容）
//! 3. 系统临时目录下的 `turboview-logs/`

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();
static TRACE_ON: OnceLock<bool> = OnceLock::new();
static FIRST_FRAME_MS: OnceLock<f64> = OnceLock::new();
static FIRST_DECODE_MS: OnceLock<f64> = OnceLock::new();
static WRITE_LOCK: Mutex<()> = Mutex::new(());
static ENABLED: AtomicBool = AtomicBool::new(false);

/// 判断环境变量是否开启日志；`TURBOVIEW_LOG=0/false/no/off` 显式关闭。
fn env_enables_logs() -> bool {
    if let Some(value) = std::env::var_os("TURBOVIEW_LOG") {
        let lower = value.to_string_lossy().trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "0" | "false" | "no" | "off") {
            return false;
        }
        if !lower.is_empty() {
            return true;
        }
    }
    std::env::var_os("TURBOVIEW_LOG_DIR").is_some() || std::env::var_os("TV_TRACE").is_some()
}

fn resolve_log_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TURBOVIEW_LOG_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.join("logs");
        }
    }
    std::env::temp_dir().join("turboview-logs")
}

/// 决定日志目录（并尽力创建）。不保证可写；写入失败时由调用方降级。
/// 仅在日志已启用时才会调用。
pub fn default_log_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TURBOVIEW_LOG_DIR") {
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let dir = parent.join("logs");
            if std::fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
    }
    let dir = std::env::temp_dir().join("turboview-logs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 初始化计时起点；日志默认关闭，只有环境变量或显式诊断模式才会创建目录。
/// `force` 用于 `--smoke-test` / `--version` 这类明确需要落盘诊断的入口。
pub fn init_with_diagnostics(force: bool) {
    let _ = START.set(Instant::now());
    let enabled = force || env_enables_logs();
    ENABLED.store(enabled, Ordering::Relaxed);
    if !enabled {
        return;
    }
    let dir = LOG_DIR.get_or_init(default_log_dir);
    // 每次启动重置性能计时文件，只保留本次运行的阶段耗时。
    let _ = std::fs::write(dir.join("perf.log"), "");
}

/// 兼容旧调用：按环境变量决定是否开启日志（默认关闭）。
pub fn init() {
    init_with_diagnostics(false);
}

/// 当前是否开启日志输出。
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// 当前日志目录；未初始化且日志关闭时只返回路径，不创建目录。
pub fn log_dir() -> PathBuf {
    if let Some(dir) = LOG_DIR.get() {
        return dir.clone();
    }
    if enabled() {
        return LOG_DIR.get_or_init(default_log_dir).clone();
    }
    resolve_log_dir()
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

/// 追加一行运行日志到 `logs/app.log`。日志关闭或写入失败时静默忽略。
pub fn info(msg: &str) {
    if !enabled() {
        return;
    }
    let file = log_dir().join("app.log");
    let line = format!("[{:>8.2} ms] {}\n", elapsed_ms(), msg.replace('\n', " "));
    let _ = append(&file, &line);
}

/// 写入错误日志到 `logs/error.log`。日志关闭时静默忽略。
pub fn error(msg: &str) {
    if !enabled() {
        return;
    }
    let file = log_dir().join("error.log");
    let line = format!("[{:>8.2} ms] {}\n", elapsed_ms(), msg.replace('\n', " "));
    let _ = append(&file, &line);
}

/// 安装 panic hook：把 panic 信息与 backtrace 追加到 `logs/panic.log`。
/// 仅在日志开启时安装；日志默认关闭时不做任何文件写入。
pub fn install_panic_hook() {
    if !enabled() {
        return;
    }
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

/// `TV_TRACE` 是否开启（需日志已启用；只查一次环境变量）。
pub fn trace_enabled() -> bool {
    enabled() && *TRACE_ON.get_or_init(|| std::env::var_os("TV_TRACE").is_some())
}

fn elapsed_ms() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// 从 `logging::init_with_diagnostics()` 起算的毫秒数（供 smoke 测试/性能输出使用）。
pub fn now_ms() -> f64 {
    elapsed_ms()
}

/// 写入一条性能计时到 `logs/perf.log`（日志开启时写入，每次启动重置）。
/// 仍然计算耗时返回给调用方，便于 smoke 测试在无日志时使用。
pub fn mark(label: &str) -> f64 {
    let ms = elapsed_ms();
    if !enabled() {
        return ms;
    }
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

/// 启动耗时探针：仅在日志启用且 `TV_TRACE` 环境变量存在时写入 `logs/tvtrace.log`。
pub fn trace(msg: &str) {
    if !trace_enabled() {
        return;
    }
    let file = log_dir().join("tvtrace.log");
    let line = format!("{:>8.2} ms  {}\n", elapsed_ms(), msg);
    let _ = append(&file, &line);
}

#[cfg(test)]
mod tests {
    #[test]
    fn default_logging_is_off_and_writes_nothing() {
        if std::env::var_os("TURBOVIEW_LOG").is_some()
            || std::env::var_os("TURBOVIEW_LOG_DIR").is_some()
            || std::env::var_os("TV_TRACE").is_some()
        {
            return;
        }
        let dir = super::resolve_log_dir();
        let existed = dir.exists();
        super::init_with_diagnostics(false);
        assert!(!super::enabled());
        let marker = "__turboview_default_off_test__";
        super::info(marker);
        super::error(marker);
        super::mark(marker);
        super::trace(marker);
        if !existed {
            assert!(
                !dir.exists(),
                "logging must be off by default: {}",
                dir.display()
            );
        }
        for name in ["app.log", "error.log", "perf.log", "tvtrace.log"] {
            let content = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
            assert!(
                !content.contains(marker),
                "{name} was written with logging off"
            );
        }
    }
}
