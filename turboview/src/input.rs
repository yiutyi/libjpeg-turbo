//! 文件操作、鼠标/滚轮/拖放输入与目录树交互。

use super::*;
use gpui::prelude::*;

impl ImageViewer {
    // ---------- 文件操作 ----------

    /// Del：删除当前图片到回收站，然后自动跳到同位置的下一张
    pub(crate) fn on_delete_image(
        &mut self,
        _: &DeleteImage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_current_image(cx);
    }

    /// 状态栏删除按钮 / Delete 键共用：把当前图片移入回收站，并前进到相邻位置。
    pub(crate) fn delete_current_image(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        // 压缩包内条目没有独立磁盘文件，无法删除
        if let Some((archive, _)) = split_virtual(&path) {
            self.note = Some(format!("压缩包内条目不可删除（包: {}）", archive.display()));
            cx.notify();
            return;
        }
        match win32::delete_to_recycle_bin(&path) {
            Ok(()) => {
                self.cache.retain(|(p, _)| p != &path);
                self.active_tasks.cancel(&path);
                if let Some(i) = self.find_image_index(&path) {
                    self.images.remove(i);
                }
                if self.images.is_empty() {
                    self.current = None;
                    self.index = 0;
                    self.stop_animation();
                    self.clear_roi();
                } else {
                    self.index = self.index.min(self.images.len() - 1);
                    self.goto(self.index, cx);
                }
                // note 在 goto 之后设置（set_image 会清空旧反馈）
                self.note = Some("🗑 已移入回收站".into());
            }
            Err(e) => {
                self.error = Some(format!("删除失败: {e}"));
            }
        }
        cx.notify();
    }

    /// Ctrl+C：把当前显示内容复制为 CF_DIB 到剪贴板
    pub(crate) fn on_copy_image(&mut self, _: &CopyImage, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(cur) = self.current.as_ref() {
            if let Some(bytes) = cur.render.as_bytes(0) {
                match win32::copy_dib_to_clipboard(bytes, cur.width, cur.height) {
                    Ok(()) => {
                        self.note = Some(format!("📋 已复制图片 ({}x{})", cur.width, cur.height))
                    }
                    Err(e) => self.note = Some(format!("复制失败: {e}")),
                }
            }
        }
        cx.notify();
    }

    /// Ctrl+Shift+C：复制当前文件完整路径（压缩包条目复制 "包路径\条目名"）
    pub(crate) fn on_copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.current_path() {
            let text = match split_virtual(path) {
                Some((archive, entry)) => {
                    format!("{}\\{}", archive.display(), entry.replace('/', "\\"))
                }
                None => path.to_string_lossy().into_owned(),
            };
            match win32::copy_text_to_clipboard(&text) {
                Ok(()) => self.note = Some("📋 已复制路径".into()),
                Err(e) => self.note = Some(format!("复制失败: {e}")),
            }
        }
        cx.notify();
    }

    /// Ctrl+E：在资源管理器中定位当前文件（压缩包条目定位到压缩包本身）
    pub(crate) fn on_reveal_in_explorer(
        &mut self,
        _: &RevealInExplorer,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.current_path() {
            let target = match split_virtual(path) {
                Some((archive, _)) => archive,
                None => path.to_path_buf(),
            };
            if let Err(e) = win32::reveal_in_explorer(&target) {
                self.note = Some(format!("定位失败: {e}"));
            }
        }
        cx.notify();
    }

    /// 在 images 里定位路径：列表恒有序（insert_images_sorted 保证），二分 O(log N)
    pub(crate) fn find_image_index(&self, path: &Path) -> Option<usize> {
        let i = self
            .images
            .partition_point(|p| natural_path_cmp(p.as_ref(), path).is_lt());
        if i < self.images.len() && self.images[i].as_ref() == path {
            Some(i)
        } else {
            None
        }
    }

    /// 侧边栏行：箭头点击 = 展开/收起（未扫描的目录先扫该层）。
    /// 收起时保留后代的展开状态，与资源管理器一致：再展开原样恢复。
    pub(crate) fn dir_toggle(&mut self, id: usize, cx: &mut Context<Self>) {
        if !self.tree.is_scanned(id) {
            self.tree.set_expanded(id, true);
            self.scan_level(id, cx);
        } else {
            self.tree.toggle(id);
        }
        cx.notify();
    }

    /// 侧边栏行：名字点击 = 跳到该目录（子树）第一张图并展开；
    /// 该层未扫描时先派发扫描，扫完自动跳转（nav_target）
    pub(crate) fn dir_navigate(&mut self, id: usize, cx: &mut Context<Self>) {
        // 直接打开压缩包时列表只含包内条目；点击侧边栏目录意味着离开压缩包，
        // 切换到该目录的常规目录浏览模式。
        if self.archive_scope.is_some() {
            let path = self.tree.path_of(id).to_path_buf();
            self.open_root(path, cx);
            cx.notify();
            return;
        }
        self.tree.expand_to(id);
        if let Some(p) = self.tree.first_image(id).cloned() {
            if let Some(i) = self.find_image_index(&p) {
                self.goto(i, cx);
                cx.notify();
                return;
            }
        }
        if self.tree.is_scanned(id) {
            // 已扫描过、子树里确实没有图：不再派发扫描，给个明确反馈
            // （否则 nav_target 会一直挂着，等一个永远不会到来的扫描结果）
            self.nav_target = None;
            self.note = Some("该目录下还没有找到图片".into());
            cx.notify();
            return;
        }
        self.nav_target = Some(id);
        self.scan_level(id, cx);
        cx.notify();
    }

    /// 当前图片所在目录 → 展开祖先链并标记"待滚动定位"。
    ///
    /// 资源管理器里选中节点会自动滚进视野；这里在每次切换图片后置位，
    /// 由 `render_sidebar` 消费一次（避免每帧都强制滚动，用户手动拖动不被打断）。
    pub(crate) fn reveal_current_dir(&mut self) {
        let Some(dir) = self
            .current_path()
            .map(real_path)
            .and_then(|p| p.parent().map(Path::to_path_buf))
        else {
            return;
        };
        // 压缩包条目定位到包所在目录（真实目录才能命中目录树）
        if let Some(id) = self.tree.lookup(&dir) {
            self.tree.expand_to(id);
            self.tree_reveal = Some(id);
        }
    }

    /// 工具栏"定位"：把当前目录展开并滚到可见处（不改变浏览位置）
    pub(crate) fn reveal_now(&mut self, cx: &mut Context<Self>) {
        match self
            .current_path()
            .map(real_path)
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .and_then(|d| self.tree.lookup(&d))
        {
            Some(id) => {
                self.tree.expand_to(id);
                self.tree_reveal = Some(id);
                self.note = Some("已定位到当前目录".into());
            }
            None => self.note = Some("当前目录不在树中".into()),
        }
        cx.notify();
    }

    /// 工具栏"全部折叠"：保留根展开，其余收起
    pub(crate) fn collapse_tree(&mut self, cx: &mut Context<Self>) {
        self.tree.collapse_all();
        self.tree_reveal = None;
        cx.notify();
    }

    /// 工具栏"刷新"：重扫当前浏览目录这一层（增删项增量合并）
    pub(crate) fn refresh_current_dir(&mut self, cx: &mut Context<Self>) {
        // 压缩包条目的目录归属是包所在目录；刷新包外目录不会更新包内列表
        if self
            .current_path()
            .is_some_and(|p| split_virtual(p).is_some())
        {
            self.note = Some("压缩包内条目请重新打开压缩包刷新".into());
            cx.notify();
            return;
        }
        // 还没打开图片时退回树的根，保证按钮任何时候都有意义
        let Some(dir) = self
            .current_path()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.tree.root_path())
        else {
            return;
        };
        let Some(id) = self.tree.lookup(&dir) else {
            return;
        };
        if !self.tree.is_scanned(id) {
            return; // 该层还没扫过：首次扫描本身就是最新结果
        }
        self.refresh_dir(dir, cx);
        cx.notify();
    }

    /// 工具栏"在资源管理器中打开"：当前图（压缩包内则定位压缩包）；
    /// 还没有图时退到目录树的根，保证按钮任何时候都有意义。
    pub(crate) fn open_in_explorer(&mut self, cx: &mut Context<Self>) {
        let target = match self.current_path() {
            Some(path) => match split_virtual(path) {
                Some((archive, _)) => archive,
                None => path.to_path_buf(),
            },
            None => match self.tree.root_path() {
                Some(root) => root,
                None => return,
            },
        };
        if let Err(e) = win32::reveal_in_explorer(&target) {
            self.note = Some(format!("打开失败: {e}"));
        }
        cx.notify();
    }

    /// 图片区中心（缩放快捷键的锚点；图片区坐标系）
    pub(crate) fn image_center(&self, window: &Window) -> Point<Pixels> {
        let vp = window.viewport_size();
        let sb = if self.sidebar_visible {
            px(SIDEBAR_WIDTH)
        } else {
            px(0.)
        };
        point((vp.width - sb) / 2.0, vp.height / 2.0)
    }

    pub(crate) fn on_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        cx.quit();
    }

    /// 左键按下：记录拖拽起点；右键按下：上一张（随机模式下退回历史）；
    /// 中键按下：切换全屏（与 F / 状态栏全屏按钮共用同一状态）。
    pub(crate) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.button {
            MouseButton::Left => self.drag = Some((event.position, self.offset)),
            MouseButton::Right => self.nav_prev(cx),
            MouseButton::Middle => self.toggle_fullscreen(window, cx),
            _ => {}
        }
    }

    pub(crate) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((start_mouse, start_offset)) = self.drag {
            self.offset = point(
                start_offset.x + (event.position.x - start_mouse.x),
                start_offset.y + (event.position.y - start_mouse.y),
            );
            cx.notify();
        }
    }

    /// 左键抬起只结束拖拽；翻页由 GPUI 的 ClickEvent 处理，
    /// 不再依赖 MouseDown/MouseUp 必须在同一命中节点成对到达。
    pub(crate) fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left {
            self.drag = None;
            cx.notify();
        }
    }

    /// 每次左键点击都翻到下一张；连续点击和双击不做节流或合并。
    pub(crate) fn on_image_click(
        &mut self,
        _event: &ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.images.is_empty() {
            self.nav_next(cx);
        }
    }

    /// 滚轮 = 翻页（向下滚下一张，向上滚上一张）；Ctrl+滚轮 = 以光标为锚点缩放
    pub(crate) fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.images.is_empty() {
            return;
        }
        if event.modifiers.control {
            // 平滑缩放：像素增量过指数映射，每次滚动限制在 0.6x-1.6x
            let dy = match event.delta {
                ScrollDelta::Pixels(p) => f32::from(p.y),
                ScrollDelta::Lines(l) => l.y * 40.0,
            };
            let factor = (dy / 240.0f32).exp().clamp(0.6, 1.6);
            // event.position 是窗口坐标；offset 以图片区（侧边栏右侧）为原点
            let sb = if self.sidebar_visible {
                SIDEBAR_WIDTH
            } else {
                0.0
            };
            self.zoom_at(point(event.position.x - px(sb), event.position.y), factor);
            cx.notify();
            return;
        }
        let down = match event.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) < 0.0,
            ScrollDelta::Lines(l) => l.y < 0.0,
        };
        if down {
            self.nav_next(cx);
        } else {
            self.nav_prev(cx);
        }
        cx.notify();
    }

    pub(crate) fn on_file_drop(
        &mut self,
        paths: &ExternalPaths,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = paths.paths().first().cloned() else {
            return;
        };
        self.cache.clear();
        if path.is_dir() {
            // 拖入目录：切换浏览根（惰性扫第一层）
            self.open_root(path, cx);
        } else if archive::is_archive(&path) {
            // 拖入压缩包：包内图片成为浏览列表
            self.open_archive(path, cx);
        } else {
            // 拖入文件：立即显示，同时惰性扫其所在目录
            let root = path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| path.clone());
            self.reset_state();
            self.images = vec![Arc::<Path>::from(path)];
            self.goto(0, cx);
            self.seed_root(root, cx);
        }
        cx.notify();
    }
}
