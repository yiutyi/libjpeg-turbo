//! 输入动作与视图操作：导航、缩放快捷键、全屏、主题、幻灯片。

use super::*;
use gpui::prelude::*;

impl ImageViewer {
    // ---------- 事件处理 ----------

    /// "下一张"：随机模式下随机跳转（记入历史），否则线性前进
    pub(crate) fn nav_next(&mut self, cx: &mut Context<Self>) {
        if self.images.is_empty() {
            return;
        }
        if self.random_mode {
            self.next_random(cx);
        } else {
            let next = viewport::next_index(self.images.len(), self.index, 1);
            self.goto(next, cx);
        }
    }

    /// "上一张"：随机模式下优先退回历史记录，否则线性后退
    pub(crate) fn nav_prev(&mut self, cx: &mut Context<Self>) {
        if self.images.is_empty() {
            return;
        }
        if self.random_mode {
            if let Some(i) = self.history.pop() {
                self.goto(i, cx);
                return;
            }
        }
        let prev = viewport::next_index(self.images.len(), self.index, -1);
        // back = true：经过压缩包时向前越过，而不是掉进包里
        self.goto_dir(prev, true, cx);
    }

    /// 随机跳一张（当前图压栈，供右键退回）
    pub(crate) fn next_random(&mut self, cx: &mut Context<Self>) {
        if self.images.len() < 2 {
            return;
        }
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize ^ (d.as_secs() as usize) << 13)
            .unwrap_or(0);
        let mut idx = (n ^ self.index.wrapping_mul(2654435761)) % self.images.len();
        if idx == self.index {
            idx = (idx + 1) % self.images.len();
        }
        self.history.push(self.index);
        self.goto(idx, cx);
    }

    /// 真全屏切换：gpui 移除标题栏并占满当前显示器，同时隐藏目录树；退出时恢复。
    /// ESC / F / 右上角 X 均走这里，保证平台窗口与 UI 状态同步翻转。
    pub(crate) fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fullscreen = !self.fullscreen;
        if self.fullscreen {
            self.sidebar_before_fullscreen = self.sidebar_visible;
            self.sidebar_visible = false;
        } else {
            self.sidebar_visible = self.sidebar_before_fullscreen;
        }
        window.toggle_fullscreen();
        cx.notify();
    }

    pub(crate) fn on_next_image(&mut self, _: &NextImage, _: &mut Window, cx: &mut Context<Self>) {
        self.nav_next(cx);
    }

    pub(crate) fn on_prev_image(&mut self, _: &PrevImage, _: &mut Window, cx: &mut Context<Self>) {
        self.nav_prev(cx);
    }

    pub(crate) fn on_zoom_in(&mut self, _: &ZoomIn, window: &mut Window, cx: &mut Context<Self>) {
        let center = self.image_center(window);
        self.zoom_at(center, 1.25);
        cx.notify();
    }

    pub(crate) fn on_zoom_out(&mut self, _: &ZoomOut, window: &mut Window, cx: &mut Context<Self>) {
        let center = self.image_center(window);
        self.zoom_at(center, 0.8);
        cx.notify();
    }

    pub(crate) fn on_zoom_actual(
        &mut self,
        _: &ZoomActual,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_original_view(true, window, cx);
    }

    /// 「原图」开关：开 = 1:1 原始像素（居中），关 = 适应窗口。
    /// 状态栏按钮与 `1` / `0` 键共用这一处逻辑。
    pub(crate) fn set_original_view(
        &mut self,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.original_view = on;
        if !on {
            self.fit = true;
            self.zoom = 1.0;
            self.recenter = false;
            cx.notify();
            return;
        }
        // zoom=1 是"一解码像素一屏幕像素"。解码时按窗口降采样过，所以
        // "原始大小"要按原始像素算：目标缩放 = 显示方向原始宽 / 解码宽。
        // 这同时让 ROI 触发条件（s = zoom*解码宽/原始宽）达到 1.0，补上细节。
        let (dw, dh, sw) = match self.current.as_ref() {
            Some(c) => {
                let (sw, _) = turbo::oriented_dims(c.orientation, c.src_width, c.src_height);
                (c.width, c.height, sw)
            }
            // 还没有图（首帧未落地）：记下开关，等 set_image 时应用
            None => {
                cx.notify();
                return;
            }
        };
        if dw == 0 || dh == 0 || sw == 0 {
            cx.notify();
            return;
        }
        let target = (sw as f32 / dw as f32).clamp(ZOOM_MIN, ZOOM_MAX);
        // 直接居中，而不是"保持光标处不动"：从 fit 跳到 1:1 时缩放比很大，
        // 沿用旧 offset 会把图推到一边、露出大片空白（旧实现的既有问题）。
        let vp = window.viewport_size();
        let sb = if self.sidebar_visible {
            px(SIDEBAR_WIDTH)
        } else {
            px(0.0)
        };
        let aw = vp.width - sb;
        let ah = vp.height - px(26.0);
        self.zoom = target;
        self.fit = false;
        self.recenter = false;
        self.offset = point(
            (aw - px(dw as f32 * target)) / 2.0,
            (ah - px(dh as f32 * target)) / 2.0,
        );
        cx.notify();
    }

    pub(crate) fn on_zoom_fit(&mut self, _: &ZoomFit, window: &mut Window, cx: &mut Context<Self>) {
        self.set_original_view(false, window, cx);
    }

    pub(crate) fn on_toggle_fast(
        &mut self,
        _: &ToggleFastMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fast_mode = !self.fast_mode;
        // 清缓存 + 换代：在途任务的结果会被丢弃，不会把旧 fast 模式的图写回缓存
        self.decode_gen += 1;
        self.thumb_gen += 1; // 同时作废旧 fast 模式的预览帧
        self.cache.clear();
        self.active_tasks.clear();
        self.in_flight.clear();
        self.prefetch_queue.clear_pending();
        let index = self.index;
        self.goto(index, cx);
    }

    /// 切换目录树显隐（点汉堡按钮 / B 键共用；双击图片区不触发）
    pub(crate) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        cx.notify();
    }

    /// A 键：暂停/继续当前动态 GIF（静态图无操作）
    pub(crate) fn on_toggle_animation(
        &mut self,
        _: &ToggleAnimation,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_animation(cx);
    }

    pub(crate) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_sidebar(cx);
    }

    /// 切换明暗主题：翻转 dark_mode 标记，并用本标记驱动自建调色板；
    /// 同时调用平台外观设置（macOS 上让原生窗口边框同步，Windows 为 no-op）。
    pub(crate) fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.dark_mode = !self.dark_mode;
        let appearance = if self.dark_mode {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        };
        cx.set_window_appearance(Some(appearance));
        cx.notify();
    }

    pub(crate) fn on_toggle_theme(
        &mut self,
        _: &ToggleTheme,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_theme(cx);
    }

    /// F5：重扫当前目录这一层（与资源管理器一致）
    pub(crate) fn on_refresh_tree(
        &mut self,
        _: &RefreshTree,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_current_dir(cx);
    }

    pub(crate) fn on_random(&mut self, _: &RandomImage, _: &mut Window, cx: &mut Context<Self>) {
        // R = 切换随机模式；进入时清空历史，"下一张"变为随机跳转
        self.random_mode = !self.random_mode;
        self.history.clear();
        cx.notify();
    }

    pub(crate) fn on_toggle_slideshow(
        &mut self,
        _: &ToggleSlideshow,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_slideshow(!self.slideshow, cx);
    }

    /// 幻灯片开关（S 键 / 状态栏徽标点击共用）。开启时启动定时循环，
    /// 代际守卫保证旧循环不会干扰新一轮。
    pub(crate) fn set_slideshow(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.slideshow {
            return;
        }
        self.slideshow = on;
        if on {
            self.slideshow_gen += 1;
            let generation = self.slideshow_gen;
            cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_secs(SLIDESHOW_INTERVAL))
                        .await;
                    let mut stop = false;
                    view.update(cx, |v, cx| {
                        if !v.slideshow || v.slideshow_gen != generation || v.images.is_empty() {
                            stop = true;
                            return;
                        }
                        let next = (v.index + 1) % v.images.len();
                        if v.random_mode {
                            v.next_random(cx);
                        } else {
                            v.goto(next, cx);
                        }
                    })
                    .ok();
                    if stop {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub(crate) fn on_toggle_fullscreen(
        &mut self,
        _: &ToggleFullscreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_fullscreen(window, cx);
    }

    /// ESC：优先关 About；否则仅在全屏时退出（非全屏按 ESC 不进入全屏）
    pub(crate) fn on_exit_fullscreen(
        &mut self,
        _: &ExitFullscreen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.about_visible {
            self.about_visible = false;
            cx.notify();
        } else if self.fullscreen {
            self.toggle_fullscreen(window, cx);
        }
    }
}
