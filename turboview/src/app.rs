//! ImageViewer 的业务方法（加载/预取/导航/目录树订阅/输入事件/viewer 状态维护）。

use super::*;
use gpui::prelude::*;

impl ImageViewer {
    pub(crate) fn new(
        images: Vec<PathBuf>,
        index: usize,
        fast_mode: bool,
        // 启动时是否显示目录树（作为默认看图器打开单张图片时隐藏）
        sidebar_visible: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        // 目录变化事件通道：监控线程 → UI（unbounded，事件量极小）
        let (watch_tx, watch_rx) = flume::unbounded();

        // ---- 低配机自适应：缓存预算跟内存走，预取并发跟核数走 ----
        // 具体公式收敛到跨平台库 viewport 模块，便于单测。
        let (total_mem, avail_mem) = win32::memory_info().unwrap_or((8 << 30, 4 << 30));
        let cache_budget =
            viewport::cache_budget(total_mem, avail_mem, CACHE_BUDGET_FLOOR, CACHE_BUDGET_CAP);
        let cache_max_entries = (cache_budget / (8 << 20)).clamp(2, 12);
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let max_prefetch_tasks = viewport::max_prefetch_tasks(cores);

        // ---- 首图解码尺寸：用主显示器工作区先估一个视口 ----
        // 窗口启动即最大化，工作区减去标题栏/边框就是视口上界；
        // 拿不到就退回 1600×900（比原来的 1920×1080 保守，宁可先糊后清）。
        let viewport_px = estimate_viewport_px();

        let dark_mode = win32::system_prefers_dark_mode();

        let mut viewer = Self {
            images: images.into_iter().map(Arc::<Path>::from).collect(),
            index,
            current: None,
            zoom: 1.0,
            fit: true,
            original_view: false,
            recenter: false,
            offset: point(px(0.), px(0.)),
            effective_zoom: 1.0,
            fast_mode,
            error: None,
            drag: None,
            focus_handle: cx.focus_handle(),
            focus_requested: false,
            initial_load_started: false,
            chrome_ready: false,
            boot_last_frame_had_image: false,
            chrome_timer_started: false,
            ui_full_presented: false,
            bench: None,
            cache: Vec::new(),
            cache_budget,
            cache_max_entries,
            max_prefetch_tasks,
            prefetch_queue: TaskScheduler::new(16, 1),
            viewport_px,
            thumb_gen: 0,
            decode_gen: 0,
            rotational: false,
            rotational_known: false,
            remote: None,
            preload: None,
            preload_stats: None,
            preload_path: std::sync::Arc::new(std::sync::Mutex::new(None)),
            preload_waiting: false,
            in_flight: Vec::new(),
            active_tasks: TaskRegistry::default(),
            scan_generation: 0,
            pending_levels: 0,
            nav_target: None,
            tree: DirTree::new(),
            sidebar_visible,
            tree_scroll: UniformListScrollHandle::new(),
            tree_reveal: None,
            slideshow: false,
            slideshow_gen: 0,
            random_mode: false,
            history: Vec::new(),
            fullscreen: false,
            sidebar_before_fullscreen: true,
            roi_overlay: None,
            roi_wanted: None,
            roi_gen: 0,
            roi_inflight: false,
            note: None,
            archive_scope: None,
            archive_info: None,
            archive_expanded: HashSet::new(),
            archive_failed: HashSet::new(),
            archive_counts: HashMap::new(),
            animation: None,
            animate_playing: true,
            animation_load_gen: 0,
            animation_play_gen: 0,
            animation_target: None,
            info_visible: false,
            info_loading: false,
            info_state: None,
            info_gen: 0,
            watch: None,
            watch_tx: watch_tx.clone(),
            watch_rx,
            refreshing: HashSet::new(),
            dark_mode,
            logo: make_logo_image(),
            // [0]=亮色用深灰，[1]=暗色用浅灰；每帧只克隆 Arc
            folder_icons: [
                [
                    make_mono_icon(ICON_FOLDER, 20, 0x5A5A5A),
                    make_mono_icon(ICON_FOLDER_OPEN, 20, 0x5A5A5A),
                ],
                [
                    make_mono_icon(ICON_FOLDER, 20, 0xC8C8C8),
                    make_mono_icon(ICON_FOLDER_OPEN, 20, 0xC8C8C8),
                ],
            ],
            theme_icons: [
                make_mono_icon(ICON_THEME_SUN, 20, 0x5A5A5A),
                make_mono_icon(ICON_THEME_MOON, 20, 0xC8C8C8),
            ],
            status_icons: [
                [
                    make_mono_icon(ICON_ARCHIVE, 20, 0x64748B),
                    make_mono_icon(ICON_RANDOM, 20, 0x64748B),
                    make_mono_icon(ICON_SLIDESHOW, 20, 0x64748B),
                    make_mono_icon(ICON_ORIGINAL, 20, 0x64748B),
                    make_mono_icon(ICON_FULLSCREEN, 20, 0x64748B),
                    make_mono_icon(ICON_DELETE, 20, 0x64748B),
                    make_mono_icon(ICON_INFO, 20, 0x64748B),
                ],
                [
                    make_mono_icon(ICON_ARCHIVE, 20, 0xAAB4C3),
                    make_mono_icon(ICON_RANDOM, 20, 0xAAB4C3),
                    make_mono_icon(ICON_SLIDESHOW, 20, 0xAAB4C3),
                    make_mono_icon(ICON_ORIGINAL, 20, 0xAAB4C3),
                    make_mono_icon(ICON_FULLSCREEN, 20, 0xAAB4C3),
                    make_mono_icon(ICON_DELETE, 20, 0xAAB4C3),
                    make_mono_icon(ICON_INFO, 20, 0xAAB4C3),
                ],
            ],
            about_visible: false,
            close_icons: [
                make_mono_icon(ICON_CLOSE, 20, 0x5A5A5A),
                make_mono_icon(ICON_CLOSE, 20, 0xC8C8C8),
            ],
            last_window_title: String::new(),
        };
        viewer.spawn_watch_pump(cx);
        viewer
    }

    /// 常驻任务：接收目录变化事件 → 增量刷新列表。
    /// 走异步通道而非每帧轮询：空闲（无重绘）时的文件变化也能及时刷新。
    pub(crate) fn spawn_watch_pump(&mut self, cx: &mut Context<Self>) {
        let rx = self.watch_rx.clone();
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Ok(dir) = rx.recv_async().await {
                let alive = view
                    .update(cx, |v, cx| {
                        v.on_dir_changed(dir, cx);
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn current_path(&self) -> Option<&Path> {
        self.images.get(self.index).map(|p| p.as_ref())
    }

    /// 顶部窗口标题：当前图片文件名（压缩包条目显示 "包名 › 条目名"）。
    /// 文件名为空时保留应用名，避免标题只剩 " - TurboView"。
    pub(crate) fn current_window_title(&self) -> String {
        match self.current_path() {
            Some(path) => format!("{} - TurboView", display_name(path)),
            None => "TurboView".to_string(),
        }
    }

    /// 切换到指定索引并加载
    pub(crate) fn goto(&mut self, index: usize, cx: &mut Context<Self>) {
        self.goto_dir(index, false, cx);
    }

    /// 切换索引并加载。`back` = 后退方向（←/↑）：经过压缩包时向**前**跳过它，
    /// 而不是展开后掉进包内——否则按"上一张"会莫名跳到包里的第一张。
    pub(crate) fn goto_dir(&mut self, index: usize, back: bool, cx: &mut Context<Self>) {
        if self.images.is_empty() {
            return;
        }
        let mut idx = index % self.images.len();
        self.error = None; // 先清：展开失败留下的错误要能显示出来
        // 压缩包不是图片：路过时内联展开（前进则落进包内首图，后退则越过它）。
        // 上限为初始长度 + 8，展开会加长列表，绕行因此有界。
        let guard = self.images.len() + 8;
        for _ in 0..guard {
            let Some(p) = self.images.get(idx).cloned() else {
                return;
            };
            if !archive::is_archive(&p) || self.archive_failed.contains(p.as_ref()) {
                break;
            }
            if !self.archive_expanded.contains(p.as_ref()) && !self.expand_archive_at(idx, cx) {
                // 打不开/包里没图：记下来，之后直接跳过它
                self.archive_failed.insert(p.to_path_buf());
            }
            let n = self.images.len();
            idx = if back {
                // 后退：越过这个压缩包，落到它前面的条目
                if idx == 0 { n - 1 } else { idx - 1 }
            } else {
                // 前进：落到包内首图（紧跟其后）；未展开成功则继续往后
                (idx + 1) % n
            };
        }
        self.index = idx;
        self.drag = None;
        self.stop_animation();
        self.sync_archive_info();
        self.update_watch();
        self.reveal_current_dir();
        let path = self.images[self.index].to_path_buf();
        if self.info_visible {
            self.load_current_info(cx);
        }

        // Navigation is a priority boundary: keep work for the newly selected
        // image, cancel obsolete decodes, and discard stale queued prefetches.
        // The decoder itself may finish its current native call; its token
        // prevents retries/result publication and the slot stays occupied until return.
        self.active_tasks.cancel_where(|active| active != &path);
        // 保留当前图 ±3 的预取项，只丢弃更远/失效的。0.2 每次翻页 clear_pending
        // 让预取永远做无用功：刚排上队就被下一次翻页清掉。与 prefetch() 的
        // 保留策略一致（images 按路径有序，用二分定位）。
        {
            let idx_now = self.index;
            let imgs = &self.images;
            self.prefetch_queue.retain_pending(|p| {
                let i = imgs.partition_point(|x| natural_path_cmp(x.as_ref(), p.as_path()).is_lt());
                i < imgs.len() && imgs[i].as_ref() == p.as_path() && i.abs_diff(idx_now) <= 3
            });
        }

        // 冷启动：预热线程可能已经把这张图解好了（与 UI 初始化并行），
        // 认领后直接走下面的缓存命中分支，连一次异步往返都省掉
        if self.preload_waiting {
            if trace_enabled() {
                trace("preload: waiting (skip duplicate decode)");
            }
            return;
        }
        let st = self.take_preload(&path);
        if trace_enabled() {
            trace(match st {
                PreloadState::Hit => "preload: hit",
                PreloadState::Pending => "preload: pending",
                PreloadState::None => "preload: none",
            });
        }
        match st {
            PreloadState::Hit => {}
            PreloadState::Pending => {
                // 预热线程正在读这张图：网络盘上 18 MB 要 1.6 s，
                // 此刻再开一个解码会把同一份字节读第二遍，两路互相拖慢。
                self.wait_preload(cx);
                return;
            }
            PreloadState::None => {}
        }

        // 命中 LRU 缓存：直接显示
        if let Some(pos) = self.cache.iter().position(|(p, _)| *p == path) {
            let (p, entry) = self.cache.remove(pos);
            self.cache.insert(0, (p, entry.clone()));
            // 冷启动预热帧：像素是真的解出来的，状态栏照实报解码耗时（而不是"缓存命中"）
            let preloaded = matches!(
                self.preload_stats.take(),
                Some((sp, _, _, _)) if sp == path
            );
            self.set_image(
                entry.render,
                entry.width,
                entry.height,
                entry.src_width,
                entry.src_height,
                entry.orientation,
            );
            if preloaded {
                if let Some(img) = self.current.as_mut() {
                    img.preloaded = true;
                }
            }
            self.maybe_load_animation(path.clone(), cx);
            self.prefetch(cx);
            cx.notify();
            return;
        }

        if self.in_flight.contains(&path) {
            // 原生解码调用仍占用 worker。无论它是预取还是已取消任务，都不
            // 启动同路径的第二份解码；若已取消且用户又选回此图，完成回调会重启。
            cx.notify();
            return;
        }

        // 缓存未命中：不清掉 current —— 上一张保持显示直到新图解码完成，
        // 避免"解码中…"闪屏。过期解码结果由 spawn_load 里的守卫丢弃。
        cx.notify();
        self.spawn_load(path, true, cx);
    }

    /// 把 `idx` 处的压缩包内联展开：包内图片条目插到它后面，成为可导航项。
    /// 展开后翻页会顺序穿过包内所有图，再回到目录里的下一项。
    pub(crate) fn expand_archive_at(&mut self, idx: usize, cx: &mut Context<Self>) -> bool {
        let path = self.images[idx].to_path_buf();
        let _ = cx;
        match archive::list_images(&path) {
            Ok(names) if !names.is_empty() => {
                let entries: Vec<PathBuf> = names.iter().map(|n| virtual_path(&path, n)).collect();
                self.archive_expanded.insert(path.clone());
                self.archive_counts.insert(path.clone(), names.len());
                self.images
                    .splice(idx + 1..idx + 1, entries.into_iter().map(Arc::<Path>::from));
                true
            }
            Ok(_) => {
                self.error = Some(format!("{} 里没有图片", display_name(&path)));
                false
            }
            Err(e) => {
                self.error = Some(format!("打开 {} 失败: {e}", display_name(&path)));
                false
            }
        }
    }

    /// 状态栏压缩包信息跟随当前图：在包内显示"包名 › N 张"，否则清空
    pub(crate) fn sync_archive_info(&mut self) {
        self.archive_info = match self.current_path().and_then(|p| split_virtual(p)) {
            Some((a, _)) => {
                let pkg = a
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| a.display().to_string());
                self.archive_counts
                    .get(&a)
                    .map(|n| format!("📦 {pkg} › {n} 张"))
            }
            None => None,
        };
    }

    /// 让目录监控跟着当前浏览目录走（压缩包内 / 未扫描的目录不监控）。
    /// `DirWatch` 被替换时自动 Drop → 停止上一个监控线程。
    pub(crate) fn update_watch(&mut self) {
        let target = self
            .current_path()
            .filter(|p| split_virtual(p).is_none())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .filter(|d| {
                self.tree
                    .lookup(d)
                    .is_some_and(|id| self.tree.is_scanned(id))
            });
        if target == self.watch.as_ref().map(|(d, _)| d.clone()) {
            return;
        }
        if let Some((_, w)) = self.watch.take() {
            w.stop();
        } // 旧监控停掉
        if let Some(dir) = target {
            let watch = win32::watch_dir(dir.clone(), self.watch_tx.clone());
            self.watch = Some((dir, watch));
        }
    }

    /// 目录变化事件到达：重扫该层并增量更新列表
    pub(crate) fn on_dir_changed(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        // 压缩包独立浏览模式下目录列表不参与导航，忽略目录监控事件
        if self.archive_scope.is_some() {
            return;
        }
        // 初始扫描还在跑时不插一脚（那次扫描本身就会把新文件收进来）
        if self.pending_levels > 0 || self.refreshing.contains(&dir) {
            return;
        }
        self.refresh_dir(dir, cx);
    }

    /// 后台重扫目录 `dir`，完成后增量合并（只动增删项，不动其余）
    pub(crate) fn refresh_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.refreshing.insert(dir.clone());
        let generation = self.scan_generation;
        let done = dir.clone();
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let level = cx
                .background_executor()
                .spawn(
                    async move { scan_one_level(&dir, SUPPORTED_EXTENSIONS, ARCHIVE_EXTENSIONS) },
                )
                .await;
            view.update(cx, |v, cx| {
                v.refreshing.remove(&done);
                if v.scan_generation == generation {
                    v.on_dir_refreshed(&done, level, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 一层重扫结果落地：新增项并入列表，消失项（含其内联展开的压缩包内容）剔除
    pub(crate) fn on_dir_refreshed(
        &mut self,
        dir: &Path,
        level: turboview::scanner::DirLevel,
        cx: &mut Context<Self>,
    ) {
        if self.tree.lookup(dir).is_none() {
            return;
        }
        let turboview::scanner::DirLevel {
            subdirs,
            images,
            archives,
        } = level;
        // 新建的子目录先挂进树（收起状态，用户点开才扫）
        let removed_dirs = self.tree.reconcile_subdirs(dir, &subdirs);
        let Some(id) = self.tree.lookup(dir) else {
            return;
        };

        let new: HashSet<PathBuf> = images
            .iter()
            .cloned()
            .chain(archives.iter().cloned())
            .collect();
        let under_removed_dir = |p: &Path| match split_virtual(p) {
            Some((archive, _)) => removed_dirs.iter().any(|root| archive.starts_with(root)),
            None => removed_dirs.iter().any(|root| p.starts_with(root)),
        };
        let old: HashSet<PathBuf> = self
            .images
            .iter()
            .filter(|p| {
                (p.parent() == Some(dir) && split_virtual(p).is_none()) || under_removed_dir(p)
            })
            .map(|p| p.to_path_buf())
            .collect();
        let removed: Vec<PathBuf> = old.iter().filter(|p| !new.contains(*p)).cloned().collect();
        let added: Vec<PathBuf> = new.into_iter().filter(|p| !old.contains(p)).collect();
        if removed.is_empty() && added.is_empty() {
            return;
        }

        let gone: HashSet<PathBuf> = removed.iter().cloned().collect();
        // 被删项连带清理：缓存、在途、展开标记（虚拟条目 = 包内图，一并剔除）
        let belongs = |p: &Path| -> bool {
            gone.contains(p) || split_virtual(p).is_some_and(|(a, _)| gone.contains(&a))
        };
        // 文件被删除时同步移除尚未派发的预取，避免队列继续读失效路径。
        self.prefetch_queue.cancel_pending(|p| belongs(p));
        self.active_tasks.cancel_where(|p| belongs(p));
        let cur = self.current_path().map(Path::to_path_buf);
        let cur_gone = cur.as_ref().is_some_and(|p| belongs(p));
        self.images.retain(|p| !belongs(p));
        self.cache.retain(|(p, _)| !belongs(p));
        for a in &removed {
            if archive::is_archive(a) {
                self.archive_expanded.remove(a);
                self.archive_failed.remove(a);
                self.archive_counts.remove(a);
            }
        }
        // 删项会让索引错位：先把 index 重新对准当前图
        if let Some(c) = &cur {
            if let Some(i) = self.find_image_index(c) {
                self.index = i;
            }
        }

        // Virtual archive entries are navigation items, not directory-tree files.
        let removed_disk: Vec<&PathBuf> = removed
            .iter()
            .filter(|p| split_virtual(p).is_none())
            .collect();
        let rm_img = removed_disk
            .iter()
            .filter(|p| !archive::is_archive(p))
            .count();
        let rm_arc = removed_disk.len() - rm_img;
        let add_img = added.iter().filter(|p| !archive::is_archive(p)).count();
        let add_arc = added.len() - add_img;
        let add_total = added.len();

        self.insert_level_sorted(added);
        self.tree.adjust_counts(
            dir,
            add_img as isize - rm_img as isize,
            add_arc as isize - rm_arc as isize,
        );
        // first_image 可能已指向被删的文件：用全量有序列表重算这一支
        self.tree.recompute_first_from(id, &self.images);

        if cur_gone && !self.images.is_empty() {
            // 当前图被删：落到原位置的图（越界则取末位），保持浏览位置感
            let i = self.index.min(self.images.len() - 1);
            self.goto(i, cx);
        } else if self.images.is_empty() {
            self.current = None;
            self.index = 0;
        }
        self.note = Some(format!("列表已更新：+{} −{}", add_total, removed.len()));
    }

    /// 按当前视口物理尺寸算解码最长边上限。
    /// "适应窗口"只需要视口那么多像素；放大到 100% 由 ROI 补细节。
    pub(crate) fn decode_max_dim(&self) -> u32 {
        decode_dim_for(self.viewport_px)
    }

    /// 当前浏览位置是否在网络上（懒探测一次：GetDriveTypeW 是纯本地调用）。
    ///
    /// 网络盘上带宽就是硬上限，解码已经不重要了：
    /// 18 MB 的扫描图在百兆口上光传输就要 1.6 s，此时
    /// ① 多个预取并发只会互相抢带宽 → 限制成单通道 +1；
    /// ② 1/8 快解码预览毫无意义（它读的字节数和全图一样多）→ 直接跳过。
    pub(crate) fn on_remote(&mut self) -> bool {
        if let Some(v) = self.remote {
            return v;
        }
        let probe = self
            .current_path()
            .or_else(|| self.images.get(self.index).map(|p| p.as_ref()))
            .map(|p| win32::is_remote(p))
            .unwrap_or(false);
        self.remote = Some(probe);
        probe
    }

    /// 认领冷启动预热结果：命中就塞进缓存（goto 随后的缓存查询会直接上屏）。
    pub(crate) fn take_preload(&mut self, want: &Path) -> PreloadState {
        let Some(rx) = self.preload.as_ref() else {
            return PreloadState::None;
        };
        match rx.try_recv() {
            Ok((path, result)) => {
                self.preload = None;
                if let Ok(mut g) = self.preload_path.lock() {
                    *g = None;
                }
                if path != want {
                    return PreloadState::None;
                }
                let Ok(decoded) = result else {
                    return PreloadState::None;
                };
                let (w, h) = (decoded.width, decoded.height);
                let (sw, sh) = (decoded.src_width, decoded.src_height);
                let o = decoded.orientation;
                self.preload_stats = Some((
                    path.clone(),
                    decoded.decode_ms,
                    decoded.read_ms,
                    decoded.fast,
                ));
                let render = make_render_image(decoded);
                self.cache_insert(
                    path,
                    CacheEntry {
                        render,
                        width: w,
                        height: h,
                        src_width: sw,
                        src_height: sh,
                        orientation: o,
                    },
                );
                PreloadState::Hit
            }
            // 还在读/解（网络盘上一张大图要 1～2 s）：调用方应该等它，
            // 而不是另开一次解码把同一份字节再拉一遍
            Err(std::sync::mpsc::TryRecvError::Empty)
                if self
                    .preload_path
                    .lock()
                    .map(|g| g.as_deref() == Some(want))
                    .unwrap_or(false) =>
            {
                PreloadState::Pending
            }
            // 不是这张图，或通道已断：走常规异步路径
            Err(_) => PreloadState::None,
        }
    }

    /// 预热还在路上：等它落地后直接上屏，避免二次读盘/二次解码。
    pub(crate) fn wait_preload(&mut self, cx: &mut Context<Self>) {
        if self.preload_waiting {
            return;
        }
        let Some(rx) = self.preload.take() else {
            return;
        };
        self.preload_waiting = true;
        let dec_gen = self.decode_gen;
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let msg = cx
                .background_executor()
                .spawn(async move { rx.recv().ok() })
                .await;
            view.update(cx, |view, cx| {
                view.preload_waiting = false;
                if view.decode_gen != dec_gen {
                    cx.notify();
                    return;
                }
                match msg {
                    Some((p, Ok(decoded))) => {
                        let stats = (decoded.decode_ms, decoded.read_ms, decoded.fast);
                        let (w, h) = (decoded.width, decoded.height);
                        let (sw, sh) = (decoded.src_width, decoded.src_height);
                        let o = decoded.orientation;
                        let render = make_render_image(decoded);
                        view.cache_insert(
                            p.clone(),
                            CacheEntry {
                                render,
                                width: w,
                                height: h,
                                src_width: sw,
                                src_height: sh,
                                orientation: o,
                            },
                        );
                        view.preload_stats = Some((p.clone(), stats.0, stats.1, stats.2));
                        if let Ok(mut g) = view.preload_path.lock() {
                            *g = None;
                        }
                        // 预热期间用户可能翻到别的图：无条件按当前 index 重入 goto。
                        // 路径相同则命中刚插入的缓存，不同则走正常异步加载。
                        let idx = view.index;
                        view.goto(idx, cx);
                    }
                    // 预热失败（文件损坏/还没下载完）：回到常规异步路径重试
                    _ => {
                        if let Ok(mut g) = view.preload_path.lock() {
                            *g = None;
                        }
                        if let Some(p) = view.images.get(view.index) {
                            view.spawn_load(p.to_path_buf(), true, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 后台解码；`set_current` 为 false 时是纯预取（只进缓存）。
    /// 预取受并发上限约束：满了排队，解码完成回调里再补位。
    pub(crate) fn spawn_load(&mut self, path: PathBuf, set_current: bool, cx: &mut Context<Self>) {
        if set_current {
            // 当前图永远立即解码，不受预取并发上限约束。0.2 把它塞进队列等
            // worker 是"下一张变慢"的直接原因。goto / 取消回调都已保证走到
            // 这里时 in_flight 不含此路径，无需重复守卫（那会让已取消的在途
            // 任务无法重启，且同路径回调互相阻塞）。
            self.prefetch_queue.cancel_pending(|queued| queued == &path);
            self.spawn_load_now(path, true, cx);
            return;
        }
        if self.in_flight.contains(&path) {
            return;
        }
        if self.in_flight.len() >= self.max_prefetch_tasks {
            self.prefetch_queue.schedule(path, TaskPriority::Prefetch);
            return;
        }
        self.spawn_load_now(path, false, cx);
    }

    /// 并发有空位时补发排队中的预取任务。
    /// 只对"预取"计数，不含当前图：当前图总是立即解码，不该被预取占满的槽位挡住。
    pub(crate) fn pump_prefetch_queue(&mut self, cx: &mut Context<Self>) {
        // in_flight 同时含当前图，先减掉它再看预取是否有空位。
        let cur_path = self.current_path().map(Path::to_path_buf);
        let in_flight_prefetch = self
            .in_flight
            .iter()
            .filter(|p| cur_path.as_ref() != Some(*p))
            .count();
        let mut slots = self.max_prefetch_tasks.saturating_sub(in_flight_prefetch);
        while slots > 0 {
            let Some((next, _priority)) = self.prefetch_queue.pop_pending_with_priority() else {
                break;
            };
            if self.cache.iter().any(|(p, _)| *p == next) || self.in_flight.contains(&next) {
                continue;
            }
            self.spawn_load_now(next, false, cx);
            slots -= 1;
        }
    }

    /// 第一级渲染（首帧预览）：全质量解码还没回来时，先上屏一个"够清楚"的版本。
    ///
    /// 取图顺序：
    /// 1. EXIF 内嵌缩略图，且最长边 ≥ PREVIEW_MIN_THUMB（相机常见 160×120 会被跳过：
    ///    拉伸到满屏就是一团马赛克，正是之前"初始缩略图太糊"的原因）；
    /// 2. JPEG 走一档 DCT 降采样快解码（最长边 ~PREVIEW_DIM，6000px 图落在 1/8 = 750px，
    ///    约 20ms，比缩略图清晰 4 倍以上）；
    /// 3. 都不行就退回缩略图（哪怕小，聊胜于无）。
    /// 非 JPEG（PNG/BMP 等）不做第 2 步：那条路是全量解码，做预览等于白解一遍。
    pub(crate) fn spawn_preview(&mut self, path: PathBuf, preview_id: u64, cx: &mut Context<Self>) {
        let fast = self.fast_mode;
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let p = path.clone();
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    let thumb = turbo::jpeg_thumbnail_file(&p);
                    let big_enough = thumb
                        .as_ref()
                        .is_some_and(|t| t.width.max(t.height) >= PREVIEW_MIN_THUMB);
                    if big_enough {
                        return thumb;
                    }
                    // 小文件（<1MB）全质量解码本来就 20~30ms，快解码抢不到时间，
                    // 反而白占一个核；这种就直接等全质量帧，不闪一下糊图。
                    let worth_it = std::fs::metadata(&p)
                        .map(|m| m.len() >= PREVIEW_MIN_BYTES)
                        .unwrap_or(true);
                    if !worth_it {
                        return None;
                    }
                    if looks_like_jpeg(&p) {
                        if let Ok(d) = decode_any(&p, fast, PREVIEW_DIM) {
                            return Some(d);
                        }
                    }
                    thumb
                })
                .await;
            let Some(decoded) = decoded else {
                return;
            };
            view.update(cx, |view, cx| {
                // 全图已落地（代际前进）或已翻走 → 丢弃
                if view.thumb_gen != preview_id || view.current_path() != Some(&path) {
                    return;
                }
                let (w, h) = (decoded.width, decoded.height);
                let (sw, sh) = (decoded.src_width, decoded.src_height);
                let o = decoded.orientation;
                view.set_image(make_render_image(decoded), w, h, sw, sh, o);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn spawn_load_now(
        &mut self,
        path: PathBuf,
        set_current: bool,
        cx: &mut Context<Self>,
    ) {
        let task = self.active_tasks.start(path.clone());
        let task_id = task.id;
        let cancellation = task.cancellation;
        self.in_flight.push(path.clone());
        let fast = self.fast_mode;
        let dec_gen = self.decode_gen;
        let max_dim = self.decode_max_dim();

        if set_current {
            trace("decode spawn (current)");
            self.thumb_gen += 1;
            // 网络盘上不做"快解码预览"：JPEG 的熵编码数据必须从头走到尾，
            // 1/8 缩放解出来的字节数和全图一样多。同一份 18 MB 读两遍，
            // 只会让真正的全质量帧更晚到 —— 直接跳过。
            if !self.on_remote() {
                self.spawn_preview(path.clone(), self.thumb_gen, cx);
            }
        }

        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let decode_path = path.clone();
            let decode_cancellation = cancellation.clone();
            let mut result = cx
                .background_executor()
                .spawn(async move {
                    if !decode_cancellation.is_active() {
                        return Err(anyhow::anyhow!("decode cancelled"));
                    }
                    // 预取降优先级：低配机上 4 个同级线程会把当前图的解码挤慢
                    if !set_current {
                        win32::thread_priority_low();
                    }
                    let r = decode_any(&decode_path, fast, max_dim);
                    if !set_current {
                        win32::thread_priority_normal();
                    }
                    if !decode_cancellation.is_active() {
                        return Err(anyhow::anyhow!("decode cancelled"));
                    }
                    r
                })
                .await;

            // 第三方解码器本身不可中断；解码返回后立即检查取消信号，
            // 避免已失效任务继续重试或把结果送回 UI。

            // 文件可能还在下载/拷贝中（NAS 上的扫描本很常见）：读到半个 JPEG
            // 时等一下重试。用异步 timer 而不是 thread::sleep —— 后者会占死
            // 一个 executor worker 800ms，低配机核少时把预取/ROI 全堵在后面。
            if cancellation.is_active() {
                if let Err(e) = &result {
                    if is_truncated_jpeg_error(&format!("{e:#}")) {
                        if trace_enabled() {
                            trace("decode truncated → retry in 800ms");
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(800))
                            .await;
                        if cancellation.is_active() {
                            let retry_path = path.clone();
                            let retry_token = cancellation.clone();
                            result = cx
                                .background_executor()
                                .spawn(async move {
                                    if !retry_token.is_active() {
                                        return Err(anyhow::anyhow!("decode cancelled"));
                                    }
                                    if !set_current {
                                        win32::thread_priority_low();
                                    }
                                    let r = decode_any(&retry_path, fast, max_dim);
                                    if !set_current {
                                        win32::thread_priority_normal();
                                    }
                                    if !retry_token.is_active() {
                                        return Err(anyhow::anyhow!("decode cancelled"));
                                    }
                                    r
                                })
                                .await;
                        }
                    }
                }
            }

            view.update(cx, |view, cx| {
                // 先按任务身份完成登记。即使任务已取消，也必须在原生解码
                // 调用返回后释放 in_flight；旧一代不能清理同路径的新一代。
                if !view.active_tasks.finish(&path, task_id) {
                    return;
                }
                view.in_flight.retain(|p| p != &path);
                if !cancellation.is_active() {
                    // 用户可能在旧任务取消后又选回同一路径，或切换了解码模式。
                    // 等旧原生调用真正退出后再启动新一代，避免同路径解码重叠。
                    // 当前图先占位，再补发低优先级预取。
                    let cached = view
                        .cache
                        .iter()
                        .any(|(cached_path, _)| cached_path == &path);
                    if view.current_path() == Some(&path) && !cached {
                        view.spawn_load(path.clone(), true, cx);
                    } else {
                        view.pump_prefetch_queue(cx);
                    }
                    cx.notify();
                    return;
                }
                view.pump_prefetch_queue(cx);
                // decode_gen 变化：模式切换已作废旧解码，连缓存都不写入
                if view.decode_gen != dec_gen {
                    cx.notify();
                    return;
                }
                // 过期守卫：用户已翻走（当前索引不再是这张图）时丢弃结果，
                // 防止快速连翻时旧图覆盖新图
                let still_current = view.current_path() == Some(&path);
                match result {
                    Ok(decoded) => {
                        let width = decoded.width;
                        let height = decoded.height;
                        let src_width = decoded.src_width;
                        let src_height = decoded.src_height;
                        let orientation = decoded.orientation;
                        let decode_ms = decoded.decode_ms;
                        let render = make_render_image(decoded);
                        view.cache_insert(
                            path.clone(),
                            CacheEntry {
                                render: render.clone(),
                                width,
                                height,
                                src_width,
                                src_height,
                                orientation,
                            },
                        );
                        if still_current {
                            if trace_enabled() {
                                trace(&format!(
                                    "decode landed: {}x{} {}ms",
                                    width, height, decode_ms
                                ));
                            }
                            logging::mark_first_decode(&format!(
                                "{}x{} decode={:.1}ms",
                                width, height, decode_ms
                            ));
                            view.set_image(
                                render,
                                width,
                                height,
                                src_width,
                                src_height,
                                orientation,
                            );
                            // 全图已落地：作废还没回来的缩略图
                            view.thumb_gen += 1;
                            // GIF 当前图上屏后再异步解码完整动图帧序列
                            view.maybe_load_animation(path.clone(), cx);
                            // 首次从磁盘解出来的图也要预取下一张，
                            // 否则"打开目录→第 2 张"永远是冷解码
                            view.prefetch(cx);
                        }
                    }
                    Err(e) => {
                        if still_current {
                            let msg = format!("{e:#}");
                            view.error = Some(if is_truncated_jpeg_error(&msg) {
                                // 数据没走完：多半是文件还在下载/拷贝，或传输中断
                                format!("文件不完整（可能仍在下载/传输中断）：{msg}")
                            } else {
                                msg
                            });
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn cache_insert(&mut self, path: PathBuf, entry: CacheEntry) {
        if let Some(pos) = self.cache.iter().position(|(p, _)| *p == path) {
            self.cache.remove(pos);
        }
        self.cache.insert(0, (path, entry));
        // 字节预算淘汰：从最旧的尾部弹出，直到总占用回到预算内
        let mut total: usize = self.cache.iter().map(|(_, e)| e.bytes()).sum();
        while (total > self.cache_budget || self.cache.len() > self.cache_max_entries)
            && self.cache.len() > 1
        {
            if let Some((_, e)) = self.cache.pop() {
                total -= e.bytes();
            }
        }
    }

    /// 后台预取相邻图。
    ///
    /// 机械盘上只预取 +1：4 个随机读会让磁头来回跳，反而把当前图的
    /// 解码拖慢（低配机常配机械盘，这是最典型的一类）。SSD 才前后各取两张。
    pub(crate) fn prefetch(&mut self, cx: &mut Context<Self>) {
        if self.images.is_empty() {
            return;
        }
        // 懒探测一次磁盘类型（IOCTL 约 0.1ms，只做一次）
        if !self.rotational_known {
            self.rotational_known = true;
            self.rotational = self
                .images
                .first()
                .and_then(|p| win32::is_rotational(p))
                .unwrap_or(false);
        }
        // 网络盘：只有一条 11 MB/s 的通道，四个预取并发就是四个 2.7 MB/s
        // 的流，用户一按"下一张"就得排在它们后面等好几秒。
        // 收紧成"单线程 + 只取下一张"，把带宽留给用户真正要看的那张。
        let slow_source = self.on_remote() || self.rotational;
        if slow_source {
            self.max_prefetch_tasks = 1;
            self.prefetch_queue.clear_pending();
        }
        // 快速连翻时队列会积压，丢掉离当前位置超过 3 张的过期项
        let idx_now = self.index;
        let imgs = &self.images;
        // images 始终按路径有序（insert_level_sorted / find_image_index 都依赖这一点）。
        // 用二分替代逐项线性 position：几十万张图时每次翻页少做 O(N) 全表比较。
        self.prefetch_queue.retain_pending(|p| {
            let i = imgs.partition_point(|x| natural_path_cmp(x.as_ref(), p.as_path()).is_lt());
            i < imgs.len() && imgs[i].as_ref() == p.as_path() && i.abs_diff(idx_now) <= 3
        });
        let deltas = viewport::prefetch_offsets(slow_source);
        for &delta in deltas {
            let idx = viewport::next_index(self.images.len(), self.index, delta);
            let path = self.images[idx].to_path_buf();
            // 压缩包不是图片：翻到它时才展开，不预取
            if archive::is_archive(&path) {
                continue;
            }
            let cached = self
                .cache
                .iter()
                .any(|(p, _)| p.as_path() == path.as_path());
            if !cached && !self.in_flight.contains(&path) {
                self.spawn_load(path, false, cx);
            }
        }
    }

    /// 打开新的浏览根目录（位置区点击 / 拖入目录）：
    /// 重置状态 → 建根节点 → 只扫根的第一层
    pub(crate) fn open_root(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.reset_state();
        self.seed_root(path, cx);
        cx.notify();
    }

    /// 打开压缩包（zip/7z/rar）：包内图片成为浏览列表（虚拟路径），
    /// 导航 / 随机 / 幻灯片全部限定在该压缩包内。
    /// 侧边栏仍显示压缩包所在目录的目录树，保留原有浏览能力。
    pub(crate) fn open_archive(&mut self, archive_path: PathBuf, cx: &mut Context<Self>) {
        self.reset_state();
        match archive::list_images(&archive_path) {
            Ok(names) if !names.is_empty() => {
                self.images = names
                    .iter()
                    .map(|n| Arc::<Path>::from(virtual_path(&archive_path, n)))
                    .collect();
                self.index = 0;
                self.archive_scope = Some(archive_path.clone());
                self.archive_expanded.insert(archive_path.clone());
                self.archive_counts
                    .insert(archive_path.clone(), names.len());
                let pkg = archive_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| archive_path.display().to_string());
                self.archive_info = Some(format!("📦 {pkg} › {} 张", names.len()));
                if let Some(root) = archive_path.parent().map(Path::to_path_buf) {
                    self.seed_root(root, cx);
                }
                self.goto(0, cx);
            }
            Ok(_) => {
                self.error = Some("压缩包内没有图片".into());
            }
            Err(e) => {
                self.error = Some(format!("打开压缩包失败: {e}"));
            }
        }
        cx.notify();
    }

    /// 清空浏览状态（图片列表、缓存、幻灯片），保留窗口设置
    pub(crate) fn reset_state(&mut self) {
        self.images.clear();
        self.index = 0;
        self.current = None;
        self.error = None;
        self.cache.clear();
        // cancel 只置取消位、任务仍留在 active map 与 in_flight 里占槽。
        // 切根目录必须两者都清空，否则新目录的图会因"in_flight 已满"排队。
        self.active_tasks.clear();
        self.in_flight.clear();
        self.prefetch_queue.clear_pending();
        self.thumb_gen += 1;
        self.slideshow = false;
        self.slideshow_gen += 1;
        self.nav_target = None;
        self.tree_reveal = None;
        self.history.clear();
        self.note = None;
        self.archive_scope = None;
        self.archive_info = None;
        self.archive_expanded.clear();
        self.archive_failed.clear();
        self.archive_counts.clear();
        self.stop_animation();
        self.info_visible = false;
        self.info_loading = false;
        self.info_state = None;
        self.info_gen += 1;
        if let Some((_, w)) = self.watch.take() {
            w.stop();
        }
        self.refreshing.clear();
        self.clear_roi();
    }

    /// 建立根节点并扫描其第一层（目录树惰性展开的起点）
    pub(crate) fn seed_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.scan_generation += 1;
        self.tree = DirTree::new();
        let root_id = self.tree.ensure_dir(&root);
        // 展开"盘符根 → 浏览根"整条链：只 set_expanded 浏览根的话，
        // 祖先全是收起态，侧边栏就只剩一行 "C://"，看不到任何子目录。
        self.tree.expand_to(root_id);
        self.scan_level(root_id, cx);
    }

    /// 惰性扫描目录 `id` 的直接一层（子目录 + 图片），后台执行不阻塞 UI
    pub(crate) fn scan_level(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.tree.is_scanned(id) {
            return; // 已扫描/已派发
        }
        self.tree.set_scanned(id); // 立即置位防重复派发
        self.tree.set_loading(id, true); // 箭头保留但淡显，扫完再恢复
        let path = self.tree.path_of(id).to_path_buf();
        self.pending_levels += 1;
        let generation = self.scan_generation;

        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = cx
                .background_executor()
                .spawn(
                    async move { scan_one_level(&path, SUPPORTED_EXTENSIONS, ARCHIVE_EXTENSIONS) },
                )
                .await;
            view.update(cx, |v, cx| {
                v.pending_levels = v.pending_levels.saturating_sub(1);
                if v.scan_generation == generation {
                    v.on_level_scanned(id, result, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 一层扫描完成：子目录进树（未扫描态）、图片进全局有序列表
    pub(crate) fn on_level_scanned(
        &mut self,
        id: usize,
        level: turboview::scanner::DirLevel,
        cx: &mut Context<Self>,
    ) {
        if !self.tree.is_alive(id) {
            return;
        }
        let turboview::scanner::DirLevel {
            subdirs,
            images,
            archives,
        } = level;
        self.tree.set_loading(id, false); // 扫描结束：箭头恢复常态
        self.tree.add_subdirs(id, &subdirs);
        self.tree.add_images(&images);
        self.tree.add_archives(&archives);
        // 直接打开压缩包时：目录树仅作定位/切换入口，不把同目录图片或压缩包
        // 合并进 self.images，否则上一张/下一张会跑出包外，且翻到包占位项会重复展开。
        if self.archive_scope.is_none() {
            let was_empty = self.images.is_empty();
            // 图片与压缩包合并成一个有序批次：压缩包在列表里占位，
            // 翻到它时内联展开，包内图紧随其后
            let mut batch = images;
            batch.extend(archives);
            self.insert_level_sorted(batch);

            // 点击未扫描目录后的跳转：该层扫完自动落到它的第一张图
            if self.nav_target == Some(id) {
                self.nav_target = None;
                if let Some(p) = self.tree.first_image(id).cloned() {
                    if let Some(i) = self.find_image_index(&p) {
                        self.goto(i, cx);
                    }
                }
            } else if was_empty && self.current.is_none() && !self.images.is_empty() {
                // 打开根目录后的首图
                self.goto(0, cx);
            }
        }
        self.prefetch(cx);
    }

    /// 把一层扫描结果（图片 + 压缩包）按序合并进全局列表。
    /// 列表恒有序、重复扫描自动去重；落在替换区间内的**虚拟条目**
    /// （已内联展开的压缩包内容）会被保留，避免重扫后包内图丢失。
    pub(crate) fn insert_level_sorted(&mut self, batch: Vec<PathBuf>) {
        if batch.is_empty() {
            return;
        }
        let mut batch = batch;
        batch.sort_unstable_by(|a, b| natural_path_cmp(a, b));
        let cur = self.current_path().map(Path::to_path_buf); // 合并会移动元素，先记下当前图
        let lo = self
            .images
            .partition_point(|p| natural_path_cmp(p.as_ref(), batch[0].as_path()).is_lt());
        let hi = self.images.partition_point(|p| {
            natural_path_cmp(p.as_ref(), batch[batch.len() - 1].as_path()).is_le()
        });
        let keep: HashSet<&PathBuf> = batch.iter().collect();
        let preserved: Vec<PathBuf> = self.images[lo..hi]
            .iter()
            .filter(|p| split_virtual(p).is_some_and(|(a, _)| keep.contains(&a)))
            .map(|p| p.to_path_buf())
            .collect();
        batch.extend(preserved);
        batch.sort_unstable_by(|a, b| natural_path_cmp(a, b));
        self.images
            .splice(lo..hi, batch.into_iter().map(Arc::<Path>::from));
        if let Some(c) = cur {
            if let Some(i) = self.find_image_index(&c) {
                self.index = i;
            }
        }
        if !self.images.is_empty() && self.index >= self.images.len() {
            self.index = 0;
        }
    }

    pub(crate) fn set_image(
        &mut self,
        render: Arc<RenderImage>,
        width: u32,
        height: u32,
        src_width: u32,
        src_height: u32,
        orientation: u32,
    ) {
        self.stop_animation();
        self.current = Some(LoadedImage {
            render,
            width,
            height,
            src_width,
            src_height,
            orientation,
            preloaded: false,
        });
        // 「原图」开关打开时保持 1:1：按这一帧的纹理尺寸重算缩放，
        // 等最终质量帧落地后会自动再算一次（归一化到原始像素）。
        if self.original_view {
            let (sw, _) = turbo::oriented_dims(orientation, src_width, src_height);
            self.zoom = if width == 0 {
                1.0
            } else {
                (sw as f32 / width as f32).clamp(ZOOM_MIN, ZOOM_MAX)
            };
            self.fit = false;
            self.recenter = true;
        } else {
            self.fit = true;
            self.zoom = 1.0;
        }
        self.offset = point(px(0.), px(0.));
        self.note = None;
        self.clear_roi();
        self.bench_on_set_image();
    }

    /// 清空 ROI 状态（切图时调用）；在途结果由代际守卫丢弃
    pub(crate) fn clear_roi(&mut self) {
        self.roi_overlay = None;
        self.roi_wanted = None;
        self.roi_gen += 1;
        // 旧解码可能还要几百 ms；不复位的话新图的 ROI 会被它一直挡在门外
        self.roi_inflight = false;
    }

    /// 以 `cursor` 为锚点缩放
    pub(crate) fn zoom_at(&mut self, cursor: Point<Pixels>, factor: f32) {
        let old = if self.fit {
            self.effective_zoom
        } else {
            self.zoom
        };
        let new = (old * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        if (new - old).abs() < 1e-6 {
            return;
        }
        let k = new / old;
        self.zoom = new;
        self.fit = false;
        // 手动缩放后就不再是"原图 1:1"了，状态栏开关跟着关掉
        self.original_view = false;
        self.recenter = false;
        let (ox, oy) = viewport::zoom_offset(
            (f32::from(self.offset.x), f32::from(self.offset.y)),
            (f32::from(cursor.x), f32::from(cursor.y)),
            k,
        );
        self.offset = point(px(ox), px(oy));
    }

    // ---------- 动态 GIF 播放 ----------

    /// 停止并丢弃当前动图（切图、重置、删除时调用）；旧解码/轮播循环由代际守卫退出
    pub(crate) fn stop_animation(&mut self) {
        self.animation = None;
        self.animation_target = None;
        self.animation_load_gen += 1;
        self.animation_play_gen += 1;
    }

    /// 当前静态首帧上屏后调用：是 GIF 则后台解码完整帧序列（预取/缓存不碰这里）
    pub(crate) fn maybe_load_animation(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !turboview::animation::is_gif_path(&path) {
            return;
        }
        if self.animation_target.as_ref() == Some(&path) {
            return;
        }
        if self.animation.is_some() && self.current_path() == Some(path.as_path()) {
            return;
        }
        self.animation_load_gen += 1;
        let gen_id = self.animation_load_gen;
        self.animation_target = Some(path.clone());
        self.animation = None;
        let max_dim = self.decode_max_dim();
        let decode_path = path.clone();
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = cx
                .background_executor()
                .spawn(async move { decode_animation_any(&decode_path, max_dim) })
                .await;
            view.update(cx, |v, cx| {
                if v.animation_load_gen != gen_id || v.current_path() != Some(path.as_path()) {
                    return;
                }
                v.animation_target = None;
                match result {
                    Ok(Some(anim)) if anim.is_animated() => {
                        v.install_animation(anim, cx);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        v.note = Some(format!("动态 GIF 解码失败，已按静态图显示：{e:#}"));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 安装动图帧：首帧立即上屏，其余帧按延时由播放循环切换
    pub(crate) fn install_animation(
        &mut self,
        anim: turboview::animation::Animation,
        cx: &mut Context<Self>,
    ) {
        if anim.frames.len() <= 1 || self.current.is_none() {
            return;
        }
        let src_width = anim.src_width;
        let src_height = anim.src_height;
        let mut frames = Vec::with_capacity(anim.frames.len());
        let mut delays_ms = Vec::with_capacity(anim.frames.len());
        for frame in anim.frames {
            let decoded = DecodedImage {
                width: frame.width,
                height: frame.height,
                pixels: turbo::bgra_from_rgba(&frame.rgba),
                src_width,
                src_height,
                orientation: 1,
                roi_x: 0,
                roi_y: 0,
                read_ms: 0.0,
                decode_ms: 0.0,
                fast: false,
            };
            delays_ms.push(frame.delay_ms);
            frames.push(AnimFrame {
                render: make_render_image(decoded),
                width: frame.width,
                height: frame.height,
            });
        }
        if frames.len() <= 1 {
            return;
        }
        if let Some(cur) = self.current.as_mut() {
            let first = &frames[0];
            cur.render = first.render.clone();
            cur.width = first.width;
            cur.height = first.height;
            cur.src_width = src_width;
            cur.src_height = src_height;
            cur.orientation = 1;
        }
        self.animation = Some(LoadedAnimation {
            frames,
            delays_ms,
            frame_index: 0,
        });
        // 动图帧替换首帧后 ROI 覆盖层没有意义
        self.clear_roi();
        if self.animate_playing {
            self.restart_animation_player(cx);
        } else {
            self.animation_play_gen += 1;
            self.note = Some("⏸ 动图已暂停（按 A 播放）".into());
        }
        cx.notify();
    }

    /// 启动/重启当前动图的定时轮播循环
    pub(crate) fn restart_animation_player(&mut self, cx: &mut Context<Self>) {
        self.animation_play_gen += 1;
        let generation = self.animation_play_gen;
        let Some(anim) = self.animation.as_ref() else {
            return;
        };
        if !self.animate_playing || anim.frames.len() <= 1 {
            return;
        }
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let delay = match view.update(cx, |v, _| {
                    if v.animation_play_gen != generation || !v.animate_playing {
                        return None;
                    }
                    let anim = v.animation.as_ref()?;
                    if anim.frames.len() <= 1 {
                        return None;
                    }
                    anim.delays_ms.get(anim.frame_index).copied()
                }) {
                    Ok(Some(delay)) => delay,
                    _ => break,
                };
                cx.background_executor()
                    .timer(Duration::from_millis(u64::from(delay)))
                    .await;
                let alive = view
                    .update(cx, |v, cx| {
                        if v.animation_play_gen != generation || !v.animate_playing {
                            return false;
                        }
                        let Some(anim) = v.animation.as_mut() else {
                            return false;
                        };
                        if anim.frames.len() <= 1 {
                            return false;
                        }
                        let next = (anim.frame_index + 1) % anim.frames.len();
                        anim.frame_index = next;
                        let Some(frame) = anim.frames.get(next) else {
                            return false;
                        };
                        let (render, width, height) =
                            (frame.render.clone(), frame.width, frame.height);
                        if let Some(cur) = v.current.as_mut() {
                            cur.render = render;
                            cur.width = width;
                            cur.height = height;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// A 键 / 状态栏徽标：暂停或继续当前动图
    pub(crate) fn toggle_animation(&mut self, cx: &mut Context<Self>) {
        if self
            .animation
            .as_ref()
            .is_none_or(|anim| anim.frames.len() <= 1)
        {
            return;
        }
        self.animate_playing = !self.animate_playing;
        if self.animate_playing {
            self.note = Some("▶ 动图继续播放".into());
            self.restart_animation_player(cx);
        } else {
            self.animation_play_gen += 1;
            self.note = Some("⏸ 动图已暂停（按 A 继续）".into());
        }
        cx.notify();
    }
}
