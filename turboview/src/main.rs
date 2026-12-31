//! TurboView — Rust + GPUI + libjpeg-turbo SIMD 的极速图片浏览器
//!
//! 功能：
//! - JPEG 经 libjpeg-turbo SIMD 直接解码为 BGRA（零转换、零拷贝上传 GPU）
//! - WebP 经 libwebp 原生缩放解码；其他格式（PNG/BMP/GIF/TIFF/TGA/PNM/QOI/ICO）经 WIC/image crate 解码
//! - 压缩包（zip/7z/rar）内图片直接浏览：只读目录 + 按需解压单条目到内存
//! - 滚轮以光标为锚点缩放、左键拖拽平移、0=适应窗口、1=原始大小
//! - 左右方向键/空格切换同目录图片，后台预取相邻图片（LRU 缓存）
//! - F / 鼠标中键切换全屏，Shift+F 切换快速解码（FASTDCT + FASTUPSAMPLE）
//! - 支持把图片文件/压缩包直接拖入窗口
//! - 侧边栏目录树（资源管理器风格）：图片计数与工具栏（刷新 / 折叠全部 / 定位 /
//!   在资源管理器中打开 / 隐藏）、可点击面包屑路径条与上级按钮、双列"快速访问"
//!   磁贴、缩进参考线、选中强调条与计数徽标；
//!   切换图片时自动展开祖先链并把当前目录滚进视野（B 键 / 工具栏按钮显隐）
//! - 以默认看图器方式打开单张图片时，目录树自动收起，状态栏最左侧保留恢复按钮

// GUI 子系统：不弹控制台窗口（同时消灭"运行时多出一个命令行窗口"问题）
#![windows_subsystem = "windows"]

mod actions;
mod app;
mod bench;
mod decode;
mod icons;
mod info;
mod input;
mod roi;
mod sidebar;
mod view;
mod vpath;

use decode::*;
use icons::*;
use turboview::logging::{self, trace, trace_enabled};
use vpath::*;

#[cfg(all(target_os = "windows", feature = "wic-decode"))]
mod wic;

use turboview::{archive, turbo, viewport, win32};

use anyhow::Result;
use archive::{ARCHIVE_EXTENSIONS, IMAGE_EXTENSIONS as SUPPORTED_EXTENSIONS};
use gpui::{
    AnyElement, App, AsyncApp, Bounds, ClickEvent, DevicePixels, ExternalPaths, FocusHandle,
    ImageSource, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    Pixels, Point, RenderImage, ScrollDelta, ScrollStrategy, ScrollWheelEvent, SvgRenderer,
    SvgSize, UniformListScrollHandle, WeakEntity, Window, WindowAppearance, WindowBounds,
    WindowOptions, actions, div, img, point, prelude::*, px, size, uniform_list,
};
use image::{Frame, GenericImageView, RgbaImage};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turbo::{DecodedImage, RoiRect};
use turboview::dirtree::{DirTree, fmt_count};
use turboview::natural::natural_path_cmp;
use turboview::scanner::scan_one_level;
use turboview::scheduler::{TaskPriority, TaskScheduler};
use turboview::task::TaskRegistry;

actions!(
    turboview,
    [
        NextImage,
        PrevImage,
        ZoomIn,
        ZoomOut,
        ZoomActual,
        ZoomFit,
        ToggleFastMode,
        ToggleSidebar,
        ToggleAnimation,
        ToggleInfo,
        RandomImage,
        ToggleSlideshow,
        ToggleFullscreen,
        ExitFullscreen,
        DeleteImage,
        CopyImage,
        CopyPath,
        RevealInExplorer,
        ToggleTheme,
        RefreshTree,
        Quit,
    ]
);

/// 侧边栏宽度（像素）
const SIDEBAR_WIDTH: f32 = 288.0;
/// 侧边栏行高
const ROW_HEIGHT: f32 = 28.0;
/// 目录树每级缩进宽度
const TREE_INDENT: f32 = 14.0;

// 解码输出的最长边上限/下限/余量由跨平台库 `viewport` 模块统一维护，
// 便于脱离 Windows/GPUI 做单元测试。

/// 首帧预览的最长边目标（DCT 降采样一档：6000px 的图落在 1/8 → 750px）。
/// 用 EXIF 内嵌缩略图（常见 160×120）直接拉伸到满屏会糊成一片，
/// 改成一档 DCT 快解码（~20ms），清晰度提升 4~5 倍，代价仍可忽略。
const PREVIEW_DIM: u32 = 1024;
/// EXIF 缩略图够大才值得直接用（够大 = 不糊且比快解码更省时）
const PREVIEW_MIN_THUMB: u32 = 512;
/// 文件小于这个体积就不做"1/8 快解码"预览：全质量解码本来就快，
/// 预览抢不到时间还白占一个核
const PREVIEW_MIN_BYTES: u64 = 1024 * 1024;

/// 预取缓存的字节预算上限；实际预算按可用内存自适应（见 `ImageViewer::new`）
const CACHE_BUDGET_CAP: usize = 96 * 1024 * 1024;
/// 保留基本的前后翻页缓存，但避免图库元数据之外再常驻数百 MB 像素缓存
const CACHE_BUDGET_FLOOR: usize = 32 * 1024 * 1024;

/// ROI 重解码触发阈值：每个原始像素占 0.5 个屏幕像素时就值得补细节。
/// 解码尺寸按窗口自适应后（可能只有原图 1/4），这个阈值必须跟着降低，
/// 否则"原始大小"时看到的仍是降采样纹理。
const ROI_SCALE_THRESHOLD: f32 = 0.5;
/// ROI 期望区域面积上限（像素）：视口 + 余量通常 < 10MP，超出说明视野太大
const ROI_MAX_PIXELS: u64 = 16_000_000;
/// ROI 请求防抖时间
const ROI_DEBOUNCE: Duration = Duration::from_millis(150);

/// 幻灯片播放间隔（秒）
const SLIDESHOW_INTERVAL: u64 = 3;

const ZOOM_MIN: f32 = 0.02;
const ZOOM_MAX: f32 = 64.0;

/// 当前显示的图片
/// 预热通道的三种状态
enum PreloadState {
    /// 已解好并塞进缓存
    Hit,
    /// 还在读/解，别重复发起
    Pending,
    /// 没有可用的预热结果
    None,
}

struct LoadedImage {
    render: Arc<RenderImage>,
    width: u32,
    height: u32,
    /// 原始 JPEG 尺寸（缩放前，存储方向，未应用 EXIF 旋转）
    src_width: u32,
    src_height: u32,
    /// EXIF orientation（1-8）
    orientation: u32,
    /// 冷启动预热解码的结果：解码与 UI 初始化并行，没有占用户的等待时间
    preloaded: bool,
}

/// LRU 缓存条目（只保留 GPU 侧 RenderImage）
#[derive(Clone)]
struct CacheEntry {
    render: Arc<RenderImage>,
    width: u32,
    height: u32,
    src_width: u32,
    src_height: u32,
    orientation: u32,
}

impl CacheEntry {
    fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// 动图的一帧（已上传为 GPU 纹理）
struct AnimFrame {
    render: Arc<RenderImage>,
    width: u32,
    height: u32,
}

/// 已读取的 EXIF 结果
struct InfoState {
    metadata: turboview::metadata::ImageMetadata,
}

/// 当前图是动态 GIF 时的帧序列与播放游标（仅当前图持有，不进 LRU 缓存）
struct LoadedAnimation {
    frames: Vec<AnimFrame>,
    delays_ms: Vec<u32>,
    frame_index: usize,
}

/// ROI 渐进重解码覆盖层：当前图的一个 1/1 原始分辨率区域
/// （坐标为显示方向源坐标系，绘制时按缩放映射到屏幕）
struct RoiOverlay {
    render: Arc<RenderImage>,
    rect: RoiRect,
}

struct ImageViewer {
    /// 同目录下的图片列表（排序后）
    images: Vec<Arc<Path>>,
    index: usize,
    current: Option<LoadedImage>,
    /// 显示缩放（1.0 = 一图素一屏幕像素）
    zoom: f32,
    /// 是否处于“适应窗口”模式
    fit: bool,
    /// 状态栏「原图」开关：开 = 屏幕像素对齐原图像素（1:1），关 = 适应窗口。
    /// 默认关闭；跨翻页保持（切图后仍按 1:1 显示新图）。
    original_view: bool,
    /// 新图落地后需要按当前模式重新居中（居中要用视口尺寸，只能在 render 里算）
    recenter: bool,
    /// 图片左上角在窗口中的位置（拖拽平移用）
    offset: Point<Pixels>,
    /// 上一帧实际生效的缩放（fit 模式下作为滚轮缩放的起点）
    effective_zoom: f32,
    fast_mode: bool,
    error: Option<String>,
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    focus_handle: FocusHandle,
    focus_requested: bool,
    initial_load_started: bool,
    /// 启动渐进渲染：false = 首帧只画窗口底与已就绪图片（不排任何文字），
    /// true = 完整界面（侧边栏/状态栏/提示文案）。
    /// DirectWrite 冷启动加载中文回退字体与首帧字形栅格化动辄数百 ms，
    /// 先让窗口和首图尽快上屏，再在下一帧补齐界面。
    chrome_ready: bool,
    /// 上一帧（快速首帧阶段）是否已经把图片画进场景；用来判断还需要不需要
    /// 先补一帧"只有图片、无文字"的帧让首图立刻上屏。
    boot_last_frame_had_image: bool,
    /// chrome_ready 的兜底定时器是否已启动（空目录/慢解码也在 150ms 后出完整界面）。
    chrome_timer_started: bool,
    /// 完整界面第一帧是否已呈现（bench 导航计时从这之后开始）。
    ui_full_presented: bool,
    /// `--bench` 脚本状态；普通启动为 None
    bench: Option<bench::UiBench>,
    cache: Vec<(PathBuf, CacheEntry)>,
    /// 缓存字节预算（按可用内存自适应，低配机不再硬吃 256MB）
    cache_budget: usize,
    /// 缓存条目上限（按预算推导）
    cache_max_entries: usize,
    /// 预取并发上限；当前图独立解码，不计入此上限。
    max_prefetch_tasks: usize,
    /// 有界优先级预取队列；执行中的任务仍由 in_flight 跟踪
    prefetch_queue: TaskScheduler<PathBuf>,
    /// 最近一次渲染的视口物理尺寸 (w, h)：解码尺寸按它自适应
    viewport_px: (f32, f32),
    /// 缩略图代际：全图落地后递增，迟到的缩略图结果据此丢弃
    thumb_gen: u64,
    /// 解码代际：切换 fast 模式等操作作废旧结果，避免旧模式结果落地污染新模式缓存
    decode_gen: u64,
    /// 是否机械盘（决定预取跨度：机械盘随机读代价高，只取 +1）
    rotational: bool,
    /// 磁盘类型是否已探测（懒探测，避免启动即做 IOCTL）
    rotational_known: bool,
    /// 图片是否在网络上（SMB/UNC）：带宽是瓶颈，预取要收紧、预览帧要跳过
    remote: Option<bool>,
    /// 冷启动预热通道：main() 在平台初始化之前就开线程解码首图，
    /// 结果在这里被认领（与 DirectWrite 字体库初始化并行，白赚 ~250ms）
    preload: Option<std::sync::mpsc::Receiver<(PathBuf, Result<DecodedImage>)>>,
    /// 认领预热结果时带出来的 (路径, decode_ms, read_ms, fast)，状态栏显示真实耗时。
    /// 必须带路径：否则预热标签会飘到后面翻到的图上。
    preload_stats: Option<(PathBuf, f64, f64, bool)>,
    /// 预热的是哪张图（用于判断"要不要等它"）。
    /// 用共享 Arc 是因为目录模式下"第一张是谁"要等后台线程扫完才知道。
    preload_path: std::sync::Arc<std::sync::Mutex<Option<PathBuf>>>,
    /// 已经在等预热结果（防止重复挂等待任务）
    preload_waiting: bool,
    in_flight: Vec<PathBuf>,
    /// 运行任务身份与协作取消；旧回调不能清除同路径的新一代任务
    active_tasks: TaskRegistry<PathBuf>,
    /// 扫描代际：切换根目录后，旧根的迟到扫描结果会被丢弃
    scan_generation: u64,
    /// 进行中的惰性层级扫描数（状态栏提示用）
    pending_levels: usize,
    /// 惰性扫描完成后要跳转到的目录节点（点击未扫描目录时设置）
    nav_target: Option<usize>,
    /// 增量目录树（侧边栏）
    tree: DirTree,
    /// 侧边栏是否可见
    sidebar_visible: bool,
    /// 目录树滚动句柄：切换图片时把当前目录行滚进视野（资源管理器行为）
    tree_scroll: UniformListScrollHandle,
    /// 待滚动定位到的节点（当前目录变化时置位，渲染时消费一次）
    tree_reveal: Option<usize>,
    /// 幻灯片播放开关与代际（防旧循环干扰）
    slideshow: bool,
    slideshow_gen: u64,
    /// 随机模式（R 切换）："下一张"变为随机跳转，右键/上滚退回历史
    random_mode: bool,
    /// 随机跳转历史（右键退回用）
    history: Vec<usize>,
    /// 真全屏状态及进入前的侧边栏可见性（退出恢复）
    fullscreen: bool,
    sidebar_before_fullscreen: bool,
    /// ROI 渐进重解码覆盖层（当前图 1/1 原始分辨率区域）
    roi_overlay: Option<RoiOverlay>,
    /// ROI 最新期望区域（渲染时更新；加载完成后按需重新调度）
    roi_wanted: Option<RoiRect>,
    /// ROI 请求代际（防抖 + 过期结果丢弃）
    roi_gen: u64,
    /// 是否有 ROI 解码在途（仅用于避免无谓重发；不阻塞新请求）
    roi_inflight: bool,
    /// 当前图的动态 GIF 帧序列（无动画/静态图为 None）
    animation: Option<LoadedAnimation>,
    /// 动图是否自动播放（A 键或状态栏徽标切换；跨图保持此偏好）
    animate_playing: bool,
    /// 动图解码请求代际：切图/重置后旧结果丢弃
    animation_load_gen: u64,
    /// 动图播放循环代际：暂停/切图后旧定时循环退出
    animation_play_gen: u64,
    /// 正在解码动图的路径（避免同一路径重复派发）
    animation_target: Option<PathBuf>,
    /// 图片信息面板（I 键 / 状态栏图标）：按需后台读取 EXIF
    info_visible: bool,
    info_loading: bool,
    info_state: Option<InfoState>,
    /// 信息读取代际：切图/关闭面板后丢弃迟到的 EXIF 结果
    info_gen: u64,
    /// 状态栏操作反馈（复制/删除等），切图时清除
    note: Option<String>,
    /// 直接打开的压缩包（浏览范围限定在包内）；目录内联展开浏览时为 None
    archive_scope: Option<PathBuf>,
    /// 压缩包浏览信息（"📦 包名 › N 张"），跟随当前图：在包内才显示
    archive_info: Option<String>,
    /// 已内联展开的压缩包：其条目已插入到 `images` 里紧跟其后
    archive_expanded: HashSet<PathBuf>,
    /// 打开失败的压缩包（列表里再次经过时直接跳过，不反复重试）
    archive_failed: HashSet<PathBuf>,
    /// 各压缩包的图片条目数（状态栏显示用）
    archive_counts: HashMap<PathBuf, usize>,
    /// 目录变化监控器（跟随当前浏览目录），元素被替换即停止上一个
    watch: Option<(PathBuf, win32::DirWatch)>,
    /// 监控事件通道
    watch_tx: flume::Sender<PathBuf>,
    watch_rx: flume::Receiver<PathBuf>,
    /// 正在重扫（刷新）的目录，防重入
    refreshing: HashSet<PathBuf>,
    /// 暗色模式开关（T 键切换；Windows 上 gpui 内置外观切换为 no-op，
    /// 故自建调色板由本字段驱动）
    dark_mode: bool,
    /// 状态栏左侧的 P 字 logo（启动时栅格化一次，RGBA 位图保颜色）
    logo: Arc<RenderImage>,
    /// 目录树文件夹图标：[明暗][是否展开]，启动时按两套主题色各栅格化一次
    folder_icons: [[Arc<RenderImage>; 2]; 2],
    /// 状态栏主题图标：[明暗]，显示当前所处主题
    theme_icons: [Arc<RenderImage>; 2],
    /// 状态栏图标：[明暗][压缩包、随机、幻灯片、原图、全屏、删除、信息]，启动时栅格化
    status_icons: [[Arc<RenderImage>; 7]; 2],
    /// About 浮层是否显示（点击状态栏 P logo 切换）
    about_visible: bool,
    /// 全屏时右上角关闭按钮的 X 图标：[明暗]
    close_icons: [Arc<RenderImage>; 2],
    /// 最近一次写入平台窗口标题的文本（仅变化时调用 SetWindowTextW）
    last_window_title: String,
}

/// 启动失败：写错误日志、弹可见提示框，然后非零退出。
/// GUI 子系统没有控制台，否则用户只会看到"什么都没发生"。
fn fatal_exit(context: &str, detail: &str) -> ! {
    let msg = format!("{context}: {detail}");
    logging::error(&msg);
    logging::info("fatal exit");
    let body = if logging::enabled() {
        format!("{msg}\n\n日志目录：{}", logging::log_dir().display())
    } else {
        format!("{msg}\n\n日志输出默认关闭；设置环境变量 TURBOVIEW_LOG=1 后重试可生成诊断日志。")
    };
    win32::show_error_box("TurboView 启动失败", &body);
    std::process::exit(1);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut smoke_test = false;
    let mut bench_mode = false;
    let mut bench_fixtures: Option<PathBuf> = None;
    let mut bench_out: Option<PathBuf> = None;
    let mut version_only = false;
    let mut initial_path: Option<PathBuf> = None;
    let mut arg_ix = 1;
    while arg_ix < args.len() {
        match args[arg_ix].as_str() {
            "--smoke-test" => smoke_test = true,
            "--bench" => bench_mode = true,
            "--bench-fixtures" => {
                if arg_ix + 1 < args.len() {
                    bench_fixtures = Some(PathBuf::from(&args[arg_ix + 1]));
                    arg_ix += 1;
                }
            }
            "--bench-out" => {
                if arg_ix + 1 < args.len() {
                    bench_out = Some(PathBuf::from(&args[arg_ix + 1]));
                    arg_ix += 1;
                }
            }
            "--version" => {
                version_only = true;
                break;
            }
            arg if !arg.starts_with("--") && initial_path.is_none() => {
                initial_path = Some(PathBuf::from(arg));
            }
            _ => {}
        }
        arg_ix += 1;
    }
    // 日志默认关闭：普通启动不创建 logs/、不写文件。
    // 只有显式诊断模式（--smoke-test / --bench / --version）或设置
    // TURBOVIEW_LOG / TURBOVIEW_LOG_DIR / TV_TRACE 才开启。
    logging::init_with_diagnostics(smoke_test || bench_mode || version_only);
    logging::install_panic_hook();
    logging::info("startup");
    logging::trace("entry");
    logging::mark("startup");
    if version_only {
        // GUI 子系统无 stdout；--version 写一份版本文件便于自动化读取
        let _ = std::fs::write(
            logging::log_dir().join("version.txt"),
            env!("CARGO_PKG_VERSION"),
        );
        return;
    }
    // 必须第一个调用：PerMonitorV2 DPI 感知。否则 125%+ 缩放的屏幕上
    // 窗口按 1:1 物理像素渲染，“最大化”只占屏幕左上角一小块。
    // 内置性能基准：`--bench --bench-fixtures <dir>`；无夹具时只测启动与窗口。
    // 必须在 dpi_aware 打点之前激活，否则第一个阶段会被漏记。
    let bench_state = if bench_mode {
        let out_path = bench_out.unwrap_or_else(|| logging::log_dir().join("bench.json"));
        Some(bench::UiBench::new(bench_fixtures, out_path))
    } else {
        None
    };
    if initial_path.is_none() {
        initial_path = bench_state.as_ref().and_then(bench::UiBench::nav_dir);
    }
    win32::set_per_monitor_dpi_aware();
    logging::trace("dpi aware");
    logging::mark("dpi_aware");
    bench::stage("dpi_aware");
    if smoke_test {
        let _ = std::fs::remove_file(logging::log_dir().join("smoke-ready.txt"));
    }
    // 目录参数 → 打开该根（惰性扫第一层）；压缩包参数 → 包内图片列表；
    // 文件参数 → 立即显示 + 扫其所在目录

    // 机械盘：JPEG 读取改走 FILE_FLAG_SEQUENTIAL_SCAN。
    // mmap 的缺页是同步的、无法预读，冷缓存下等于一串 4KB 随机读。
    //
    // 注意：网络盘**不用**顺序读。实测（E: → SMB → 百兆网卡）顺序读只快 4%
    // （1.87 s vs 1.95 s），但一个 18 MB 的 ReadFile 长期占着 SMB 会话，
    // UI 线程同时要做的目录枚举/变更通知会被压在后面，首帧反而晚 1.3 s。
    // mmap 的按需缺页是"细水长流"，和元数据请求能交错。
    if let Some(p) = initial_path.as_deref() {
        if win32::is_rotational(p).unwrap_or(false) {
            turbo::set_sequential_io(true);
        }
    }
    logging::trace("rotational probe done");

    // 是否"打开单张图片"：双击图片 / 文件关联（本程序已注册为默认看图器）
    // 传进来的都是一个图片文件路径 —— 这种场景用户只想看图，
    // 目录树自动收起，状态栏最左侧保留恢复按钮（点一下或按 B 随时叫回来）。
    // 传目录或压缩包时是"浏览"意图，目录树保持展开。
    let open_single_image = initial_path
        .as_ref()
        .is_some_and(|p| !p.is_dir() && !archive::is_archive(p));

    // 首次启动询问是否注册为 jpg/png 默认图片查看器；已注册或用户拒绝后不再打扰。
    // smoke 测试跳过任何交互弹窗，避免 CI 无人值守时卡住。
    if smoke_test || bench_mode {
        logging::trace("default viewer prompt skipped (smoke/bench test)");
    } else if let Ok(exe) = std::env::current_exe() {
        win32::maybe_prompt_default_viewer(&exe);
        logging::trace("default viewer prompt handled");
    }

    // ---- 冷启动重叠：首图解码提前到平台初始化之前 ----
    // WindowsPlatform::new 里建 DirectWrite 字体库要 ~250ms，open_window 再 ~100ms，
    // 这段时间 CPU 和磁盘完全闲着。先把首图丢给后台线程解码，等窗口建好时
    // 像素已经在手里 —— 用户等的时间从"初始化 + 解码"变成 max(初始化, 解码)。
    let (preload_tx, preload_rx) = std::sync::mpsc::channel();
    let mut preload: Option<std::sync::mpsc::Receiver<(PathBuf, Result<DecodedImage>)>> = None;
    // 预热线程正在处理哪张（供 viewer 判断"要不要等它"，避免重复读一遍）
    let preload_shared: std::sync::Arc<std::sync::Mutex<Option<PathBuf>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    if open_single_image {
        if let Some(p) = initial_path.clone() {
            let dim = decode_dim_for(estimate_viewport_px());
            if let Ok(mut g) = preload_shared.lock() {
                *g = Some(p.clone());
            }
            let shared = preload_shared.clone();
            std::thread::Builder::new()
                .name("tv-predecode".into())
                .stack_size(1024 * 1024)
                .spawn(move || {
                    let decoded = decode_any(&p, false, dim);
                    let _ = shared;
                    let _ = preload_tx.send((p, decoded));
                })
                .ok();
            preload = Some(preload_rx);
        }
    } else if let Some(dir) = initial_path.clone().filter(|p| p.is_dir()) {
        // 目录模式：第一张图要等目录扫描完才知道是谁。扫描本身是
        // FindFirstFileEx 一趟的事（几百项也就几毫秒），先在后台扫一层
        // 挑出排序最靠前的图片预热解码，缩略图窗口建好时像素已经在手里。
        let dim = decode_dim_for(estimate_viewport_px());
        let shared = preload_shared.clone();
        std::thread::Builder::new()
            .name("tv-predecode-dir".into())
            .stack_size(1024 * 1024)
            .spawn(move || {
                let level = scan_one_level(&dir, SUPPORTED_EXTENSIONS, ARCHIVE_EXTENSIONS);
                let mut first = level.images;
                // 列表里图片和压缩包统一按 PathBuf 排序，压缩包要展开才知道
                // 包内首图，这里只预热"排序最靠前的图片"——不是它也无妨，
                // 认领失败就走常规异步路径，只是白解一张。
                first.append(&mut level.archives.clone());
                first.sort_unstable_by(|a, b| natural_path_cmp(a, b));
                let mut picked = None;
                for p in first {
                    if archive::is_archive(&p) {
                        continue;
                    }
                    picked = Some(p);
                    break;
                }
                if let Some(p) = picked {
                    if let Ok(mut g) = shared.lock() {
                        *g = Some(p.clone());
                    }
                    let decoded = decode_any(&p, false, dim);
                    let _ = preload_tx.send((p, decoded));
                }
            })
            .ok();
        preload = Some(preload_rx);
    }
    logging::trace("predecode thread spawned");
    logging::mark("predecode_started");
    bench::stage("predecode_started");

    // 标题带 " - TurboView" 后缀：伪全屏 FindWindowW 靠标题找窗口，
    // 后缀降低与资源管理器等同名窗口撞车的概率
    let window_title = match &initial_path {
        Some(p) => format!(
            "{} - TurboView",
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string())
        ),
        None => "TurboView".to_string(),
    };

    logging::trace("platform init begin");
    let platform = match gpui_windows::WindowsPlatform::new(false) {
        Ok(platform) => Rc::new(platform),
        Err(e) => fatal_exit("初始化 Windows 平台失败", &format!("{e:#}")),
    };
    logging::trace("platform ready");
    logging::mark("platform_ready");
    bench::stage("platform_ready");
    let app = gpui::Application::with_platform(platform);
    app.run(move |cx: &mut App| {
        logging::trace("app.run enter");
        logging::mark("app_run_enter");
        bench::stage("app_run_enter");
        cx.init_colors();

        cx.bind_keys([
            KeyBinding::new("right", NextImage, None),
            KeyBinding::new("left", PrevImage, None),
            KeyBinding::new("down", NextImage, None),
            KeyBinding::new("up", PrevImage, None),
            KeyBinding::new("n", NextImage, None),
            KeyBinding::new("p", PrevImage, None),
            KeyBinding::new("space", NextImage, None),
            KeyBinding::new("pageup", PrevImage, None),
            KeyBinding::new("pagedown", NextImage, None),
            KeyBinding::new("+", ZoomIn, None),
            KeyBinding::new("=", ZoomIn, None),
            KeyBinding::new("-", ZoomOut, None),
            KeyBinding::new("_", ZoomOut, None),
            KeyBinding::new("0", ZoomFit, None),
            KeyBinding::new("1", ZoomActual, None),
            KeyBinding::new("f", ToggleFullscreen, None),
            KeyBinding::new("shift-f", ToggleFastMode, None),
            KeyBinding::new("b", ToggleSidebar, None),
            KeyBinding::new("a", ToggleAnimation, None),
            KeyBinding::new("i", ToggleInfo, None),
            KeyBinding::new("t", ToggleTheme, None),
            KeyBinding::new("f5", RefreshTree, None),
            KeyBinding::new("r", RandomImage, None),
            KeyBinding::new("s", ToggleSlideshow, None),
            KeyBinding::new("q", Quit, None),
            KeyBinding::new("ctrl-q", Quit, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("escape", ExitFullscreen, None),
            KeyBinding::new("delete", DeleteImage, None),
            KeyBinding::new("ctrl-c", CopyImage, None),
            KeyBinding::new("ctrl-shift-c", CopyPath, None),
            KeyBinding::new("ctrl-e", RevealInExplorer, None),
        ]);

        // 还原尺寸按主显示器可视区域（逻辑像素）的 85% 取，
        // 高 DPI 缩放下也不会超过屏幕；启动时永远以最大化呈现。
        let restore = cx
            .primary_display()
            .map(|d| {
                let vb = d.visible_bounds();
                size(vb.size.width * 0.85, vb.size.height * 0.85)
            })
            .unwrap_or_else(|| size(px(900.), px(600.)));
        let bounds = Bounds::centered(None, restore, cx);

        logging::trace("open_window begin");
        if let Err(e) = cx.open_window(
            WindowOptions {
                // 启动即最大化（bounds 作为还原尺寸记忆）
                window_bounds: Some(WindowBounds::Maximized(bounds)),
                window_min_size: Some(size(px(480.), px(360.))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(window_title.clone().into()),
                    appears_transparent: false,
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| {
                logging::trace("window entity init begin");
                cx.new(|cx| {
                    // 打开单张图片（默认看图器场景）时目录树默认收起，只留展开按钮
                    let mut viewer = ImageViewer::new(Vec::new(), 0, true, !open_single_image, cx);
                    // 认领通道必须在第一次 goto 之前挂上，否则预热结果赶不上首帧
                    viewer.preload = preload;
                    viewer.preload_path = preload_shared.clone();
                    viewer.bench = bench_state;
                    match &initial_path {
                        Some(p) if p.is_dir() => viewer.open_root(p.clone(), cx),
                        Some(p) if archive::is_archive(p) => viewer.open_archive(p.clone(), cx),
                        Some(p) => {
                            let root = p
                                .parent()
                                .map(Path::to_path_buf)
                                .unwrap_or_else(|| p.clone());
                            viewer.images = vec![Arc::<Path>::from(p.clone())];
                            viewer.goto(0, cx);
                            viewer.seed_root(root, cx);
                        }
                        None => {}
                    }
                    logging::trace("window entity init complete");
                    viewer
                })
            },
        ) {
            fatal_exit("创建主窗口失败", &format!("{e:#}"));
        }
        logging::trace("window created");
        logging::mark("window_created");
        bench::stage("window_created");

        cx.activate(true);
        logging::trace("window activated");

        // 基准看门狗：解码/导航卡住时也要留下 JSON 报告并以失败收尾。
        if bench_mode {
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if !bench::is_done() {
                    bench::write_timeout("benchmark did not finish within 60 seconds");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        }

        // 自动化冒烟：等首帧渲染并上屏后写 smoke-ready.txt，然后自动退出。
        // 用于 GitHub Actions / 本地验证"能真正打开窗口并渲染首帧"。
        if smoke_test {
            cx.spawn(async move |cx: &mut AsyncApp| {
                let started = Instant::now();
                while logging::first_frame_ms().is_none()
                    && started.elapsed() < Duration::from_secs(20)
                {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                }
                if logging::first_frame_ms().is_none() {
                    logging::error("smoke test failed: first frame not rendered within 20s");
                    cx.update(|cx| cx.quit());
                    return;
                }
                // 给首帧一次实际提交/上屏的时间
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let first_frame = logging::first_frame_ms().unwrap_or_default();
                let first_decode = logging::first_decode_ms()
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "none".to_string());
                let perf = std::fs::read_to_string(logging::log_dir().join("perf.log"))
                    .unwrap_or_default();
                let content = format!(
                    "version={}\nfirst_frame_ms={first_frame:.2}\nfirst_decode_ms={first_decode}\nelapsed_ms={:.2}\n--- perf.log ---\n{}",
                    env!("CARGO_PKG_VERSION"),
                    logging::now_ms(),
                    perf
                );
                let _ = std::fs::write(logging::log_dir().join("smoke-ready.txt"), content);
                logging::mark("smoke_ready");
                logging::info("smoke test ready");
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
    logging::trace("event loop exit");
    logging::mark("event_loop_exit");
    logging::info("exit");
    if smoke_test && !logging::log_dir().join("smoke-ready.txt").exists() {
        logging::error("smoke test failed: smoke-ready.txt not produced");
        std::process::exit(1);
    }
    if bench_mode && !bench::is_done() {
        bench::write_timeout("event loop exited before benchmark completed");
        std::process::exit(1);
    }
}
