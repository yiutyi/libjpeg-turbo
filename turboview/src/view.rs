//! Render trait 实现：主界面布局、图片区、状态栏、About 浮层与全屏退出按钮。

use super::*;
use crate::sidebar::sidebar_surface_color;
use gpui::prelude::*;

impl Render for ImageViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 首次渲染：抢占焦点（键盘事件才能派发到根节点）
        if !self.focus_requested {
            self.focus_requested = true;
            window.focus(&self.focus_handle, cx);
        }
        // 顶部标题同步：滚轮/键盘翻页、删除、切换目录后，左上角文件名立即跟随当前图。
        let title = self.current_window_title();
        if self.last_window_title != title {
            window.set_window_title(&title);
            self.last_window_title = title;
        }
        // 首次渲染：加载初始图片
        if !self.initial_load_started {
            trace("first render");
            logging::mark_first_frame();
            self.initial_load_started = true;
            // 冷启动预热帧已经上屏时不要再 goto 一次：重复走缓存命中会把
            // 状态栏的"解码 xx ms"覆盖成"缓存命中"，看着像没解码一样
            if !self.images.is_empty() && self.current.is_none() {
                let index = self.index;
                self.goto(index, cx);
            }
        }
        self.bench_on_render(window, cx);

        let viewport = window.viewport_size();
        // 记录视口物理尺寸：解码尺寸按它自适应（逻辑点 × DPI 缩放）
        let sf = window.scale_factor();
        self.viewport_px = (viewport.width.as_f32() * sf, viewport.height.as_f32() * sf);
        // 自建调色板：Windows 上 gpui 内置外观切换为 no-op，故由 dark_mode 驱动
        let colors = if self.dark_mode {
            gpui::colors::Colors::dark()
        } else {
            gpui::colors::Colors::light()
        };
        let sb_w = if self.sidebar_visible {
            px(SIDEBAR_WIDTH)
        } else {
            px(0.0)
        };
        let area_w = viewport.width - sb_w;
        // 状态栏走普通文档流（根 = 纵向 flex：内容行 flex_1 + 状态栏 30px），
        // 图片区高度 = 视口高 − 状态栏。以前用 absolute + bottom_0 定位状态栏，
        // 在部分环境下整条不渲染，改为文档流后不再依赖视口数学。
        let area_h = viewport.height - px(30.0);

        // 计算图片显示几何（先算好再赋值，避免借用冲突）
        // 注意：offset 以图片区（侧边栏右侧）为坐标系
        let (img_w, img_h, img_offset, zoom_now) = match &self.current {
            Some(image) => {
                let zoom = if self.fit {
                    viewport::fit_zoom(
                        area_w.as_f32(),
                        area_h.as_f32(),
                        image.width as f32,
                        image.height as f32,
                    )
                } else {
                    self.zoom
                };
                let w = px(image.width as f32 * zoom);
                let h = px(image.height as f32 * zoom);
                // 适应窗口时始终在图片区内水平、垂直居中。
                // 宽幅图、竖幅图和隐藏侧边栏的单图模式使用同一规则，
                // 避免宽幅图片贴顶或因侧边栏状态不同而产生视觉偏移。
                let offset = if self.fit {
                    let (ox, oy) = viewport::fit_offset(
                        area_w.as_f32(),
                        area_h.as_f32(),
                        f32::from(w),
                        f32::from(h),
                    );
                    point(px(ox), px(oy))
                } else {
                    self.offset
                };
                (w, h, offset, zoom)
            }
            None => (px(0.0), px(0.0), point(px(0.0), px(0.0)), self.zoom),
        };
        // 新图刚落地（原图模式跨翻页）：按 1:1 重新居中。居中要用视口尺寸，
        // set_image 拿不到，所以推迟到这一帧做。
        let img_offset = if self.recenter && !self.fit {
            self.recenter = false;
            let (ox, oy) = viewport::recenter_offset(
                area_w.as_f32(),
                area_h.as_f32(),
                f32::from(img_w),
                f32::from(img_h),
            );
            let o = point(px(ox), px(oy));
            self.offset = o;
            o
        } else {
            img_offset
        };
        // fit 模式下 offset 由上面按视口算出，但此前没有回写 self.offset，
        // 导致第一次滚轮缩放（以 self.offset 为锚点）会跳一下。这里统一回写。
        if self.fit {
            self.offset = img_offset;
        }
        self.effective_zoom = zoom_now;

        // ROI 渐进重解码：接近 100% 且纹理是降采样版时，请求原始分辨率可见区域
        self.maybe_request_roi(zoom_now, img_offset, area_w.as_f32(), area_h.as_f32(), cx);

        // ---------- 图片区 ----------
        // 普通 flex 子项（横向 flex 行内）：不再 absolute + 视口高度，
        // 高度由内容行决定（= 视口高 − 状态栏），侧边栏隐藏时自动铺满
        let mut image_area = div()
            .id("image-area")
            .flex_1()
            .h_full()
            .min_w_0()
            .relative()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            // 鼠标交互只挂图片区：侧边栏点击/滚轮不会干扰缩放平移
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_click(cx.listener(Self::on_image_click))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel));

        if let Some(image) = &self.current {
            image_area = image_area.child(
                img(ImageSource::Render(image.render.clone()))
                    .absolute()
                    .left(img_offset.x)
                    .top(img_offset.y)
                    .w(img_w)
                    .h(img_h)
                    .object_fit(ObjectFit::Fill),
            );
            // ROI 覆盖层：1/1 原始分辨率区域，按源坐标系映射到屏幕，
            // 与基础图恒几何对齐（平移缩放中也不会错位）
            if let Some(roi) = &self.roi_overlay {
                let (sw, _) =
                    turbo::oriented_dims(image.orientation, image.src_width, image.src_height);
                if sw > 0 {
                    let s = zoom_now * image.width as f32 / sw as f32;
                    image_area = image_area.child(
                        img(ImageSource::Render(roi.render.clone()))
                            .absolute()
                            .left(img_offset.x + px(roi.rect.x as f32 * s))
                            .top(img_offset.y + px(roi.rect.y as f32 * s))
                            .w(px(roi.rect.w as f32 * s))
                            .h(px(roi.rect.h as f32 * s))
                            .object_fit(ObjectFit::Fill),
                    );
                }
            }
        } else if !self.chrome_ready {
            // 快速首帧：不排任何文字（中文字形冷启动是启动最大开销）。
        } else if let Some(err) = &self.error {
            image_area = image_area.child(
                div()
                    .text_base()
                    .text_color(gpui::rgb(0xff6b6b))
                    .child(format!("⚠ {}", err)),
            );
        } else {
            image_area = image_area.child(div().text_base().text_color(colors.text).child(
                if self.images.is_empty() {
                    "把图片文件拖进窗口，或用命令行参数打开：turboview <图片路径>".to_string()
                } else {
                    "解码中…".to_string()
                },
            ));
        }

        // ---------- 状态栏：仅保留图标，不显示任何状态文字 ----------
        let mut badges: Vec<AnyElement> = Vec::new();

        // 状态栏只显示无文字图标；状态信息仍由主视图和侧栏承载。
        // 压缩包浏览信息
        if self.archive_info.is_some() {
            badges.push(
                div()
                    .h(px(18.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .px_1()
                    .text_xs()
                    .text_color(colors.text)
                    .child(
                        img(ImageSource::Render(
                            self.status_icons[self.dark_mode as usize][0].clone(),
                        ))
                        .w(px(15.0))
                        .h(px(15.0))
                        .flex_shrink_0(),
                    )
                    .into_any_element(),
            );
        }
        // 动态 GIF 播放/暂停：仅当前图有动画帧时出现，点击或按 A 切换。
        if self
            .animation
            .as_ref()
            .is_some_and(|anim| anim.frames.len() > 1)
        {
            let playing = self.animate_playing;
            badges.push(
                div()
                    .id("toggle-animation")
                    .h(px(18.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .px_1()
                    .rounded_sm()
                    .bg(if playing {
                        colors.selected
                    } else {
                        colors.container
                    })
                    .text_xs()
                    .text_color(colors.text)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.85))
                    .child(if playing { "⏸" } else { "▶" })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                            this.toggle_animation(cx);
                        }),
                    )
                    .into_any_element(),
            );
        }
        // 随机模式开关：常驻显示（开/关都可见），点击即切换。
        // 开启时用正常图标色，关闭时降到 disabled 色；无任何背景色块。
        badges.push(
            div()
                .h(px(18.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px_1()
                .text_xs()
                .rounded_sm()
                .bg(if self.random_mode {
                    colors.selected
                } else {
                    colors.container
                })
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .child(
                    img(ImageSource::Render(
                        self.status_icons[self.dark_mode as usize][1].clone(),
                    ))
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_shrink_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                        this.random_mode = !this.random_mode;
                        this.history.clear();
                        cx.notify();
                    }),
                )
                .into_any_element(),
        );
        // 幻灯片开关：常驻显示（开/关都可见），点击即开/关播放
        badges.push(
            div()
                .h(px(18.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px_1()
                .text_xs()
                .rounded_sm()
                .bg(if self.slideshow {
                    colors.selected
                } else {
                    colors.container
                })
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .child(
                    img(ImageSource::Render(
                        self.status_icons[self.dark_mode as usize][2].clone(),
                    ))
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_shrink_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                        let on = !this.slideshow;
                        this.set_slideshow(on, cx);
                    }),
                )
                .into_any_element(),
        );
        // 原图开关：开 = 1:1 原始像素，关 = 适应窗口（默认关）。
        // 与 `1` / `0` 键等价，给鼠标用户一个可点的入口。
        badges.push(
            div()
                .id("toggle-original")
                .h(px(18.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px_1()
                .text_xs()
                .rounded_sm()
                .bg(if self.original_view {
                    colors.selected
                } else {
                    colors.container
                })
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .child(
                    img(ImageSource::Render(
                        self.status_icons[self.dark_mode as usize][3].clone(),
                    ))
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_shrink_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, w, cx| {
                        let on = !this.original_view;
                        this.set_original_view(on, w, cx);
                    }),
                )
                .into_any_element(),
        );
        // 主题开关：与 T 键共用 toggle_theme。图标走启动时栅格化的位图，
        // 不依赖这套 Windows 后端不保证支持的 svg() 元素。
        badges.push(
            div()
                .id("toggle-theme")
                .h(px(18.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px_1()
                .text_xs()
                .text_color(colors.text)
                .cursor_pointer()
                .hover(|s| s.opacity(0.6))
                .child(
                    img(ImageSource::Render(
                        self.theme_icons[self.dark_mode as usize].clone(),
                    ))
                    .w(px(12.0))
                    .h(px(12.0))
                    .flex_shrink_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                        this.toggle_theme(cx);
                    }),
                )
                .into_any_element(),
        );
        // 图片信息按钮：打开尺寸 / EXIF 信息面板（I 键）。
        badges.push(
            div()
                .id("toggle-info")
                .h(px(22.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .px_1()
                .text_xs()
                .rounded_sm()
                .bg(if self.info_visible {
                    colors.selected
                } else {
                    colors.container
                })
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .child(
                    img(ImageSource::Render(
                        self.status_icons[self.dark_mode as usize][6].clone(),
                    ))
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_shrink_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                        this.toggle_info(cx);
                    }),
                )
                .into_any_element(),
        );

        // 全屏按钮：与 F 快捷键共用同一状态，ESC 也可退出。
        badges.push(
            div()
                .id("toggle-fullscreen")
                .h(px(22.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .px_1()
                .text_xs()
                .rounded_sm()
                .bg(if self.fullscreen {
                    colors.selected
                } else {
                    colors.container
                })
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .child(
                    img(ImageSource::Render(
                        self.status_icons[self.dark_mode as usize][4].clone(),
                    ))
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_shrink_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, w, cx| {
                        this.toggle_fullscreen(w, cx);
                    }),
                )
                .into_any_element(),
        );

        // 删除按钮：位于全屏按钮右侧，点击把当前图片移入回收站。
        // 没有当前图或当前是压缩包内条目（无独立磁盘文件）时置灰且不响应。
        let can_delete = self
            .current_path()
            .is_some_and(|path| split_virtual(path).is_none());
        badges.push(
            div()
                .id("delete-image")
                .h(px(22.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .px_1()
                .text_xs()
                .rounded_sm()
                .bg(colors.container)
                .opacity(if can_delete { 1.0 } else { 0.35 })
                .cursor_pointer()
                .hover(|s| s.opacity(if can_delete { 0.85 } else { 0.35 }))
                .child(
                    img(ImageSource::Render(
                        self.status_icons[self.dark_mode as usize][5].clone(),
                    ))
                    .w(px(15.0))
                    .h(px(15.0))
                    .flex_shrink_0(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _w, cx| {
                        if can_delete {
                            this.delete_current_image(cx);
                        }
                    }),
                )
                .into_any_element(),
        );

        // 目录树开/关按钮始终留在状态栏最左侧，避免按钮随状态消失。
        // B 键与按钮共用 toggle_sidebar，初始隐藏目录树时也能立即恢复。
        let status_leading: Vec<AnyElement> = vec![
            div()
                .id("sidebar-toggle")
                .h(px(22.0))
                .px_1()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(4.0))
                .rounded_sm()
                .text_color(if self.sidebar_visible {
                    colors.text
                } else {
                    colors.disabled
                })
                .cursor_pointer()
                .hover(|s| s.bg(colors.container).text_color(colors.text))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                        this.toggle_sidebar(cx);
                    }),
                )
                .child("◧")
                .into_any_element(),
        ];

        let status_bar = if !self.chrome_ready {
            div()
                .id("status-bar-placeholder")
                .w_full()
                .flex_shrink_0()
                .h(px(30.0))
                .bg(colors.container)
                .border_t_1()
                .border_color(colors.border)
        } else {
            div()
                .id("status-bar")
                .w_full()
                .flex_shrink_0()
                .h(px(30.0))
                .bg(colors.container)
                .border_t_1()
                .border_color(colors.border)
                .flex()
                .flex_row()
                .items_center()
                .px_3()
                .gap(px(10.0))
                .text_xs()
                .text_color(colors.text)
                .children(status_leading.into_iter())
                // 左侧：P 字 logo（品牌位图，彩色）；点击弹出 About
                .child(
                    div()
                        .id("about-toggle")
                        .cursor_pointer()
                        .rounded_sm()
                        .hover(|s| s.opacity(0.75))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                                this.about_visible = !this.about_visible;
                                cx.notify();
                            }),
                        )
                        .child(
                            img(ImageSource::Render(self.logo.clone()))
                                .w(px(17.0))
                                .h(px(17.0))
                                .flex_shrink_0(),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .children(badges.into_iter()),
                )
        };

        // ---------- 侧边栏 ----------
        let sidebar = if self.sidebar_visible {
            if !self.chrome_ready {
                Some(
                    div()
                        .w(px(SIDEBAR_WIDTH))
                        .h_full()
                        .flex_shrink_0()
                        .bg(sidebar_surface_color(self.dark_mode))
                        .into_any_element(),
                )
            } else {
                Some(self.render_sidebar(&colors, cx))
            }
        } else {
            None
        };

        // ---------- 全屏右上角 X 关闭按钮 ----------
        // 真全屏后无标题栏，需要一个可点击的退出入口；ESC/F 仍可用。
        let close_btn = if self.fullscreen && self.chrome_ready {
            Some(
                div()
                    .id("fullscreen-close")
                    .absolute()
                    .top(px(12.0))
                    .right(px(16.0))
                    .w(px(34.0))
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .bg(colors.container)
                    .cursor_pointer()
                    .hover(|s| s.bg(colors.selected))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, w, cx| {
                            this.toggle_fullscreen(w, cx);
                        }),
                    )
                    .child(
                        img(ImageSource::Render(
                            self.close_icons[self.dark_mode as usize].clone(),
                        ))
                        .w(px(18.0))
                        .h(px(18.0)),
                    ),
            )
        } else {
            None
        };

        // ---------- 图片信息浮层（I 键 / 状态栏 i 图标） ----------
        let info_layer = if self.info_visible && self.chrome_ready {
            let mut rows: Vec<(String, String)> = Vec::new();
            if let Some(path) = self.current_path() {
                rows.push(("文件".into(), display_name(path)));
                let dims = self
                    .info_state
                    .as_ref()
                    .and_then(
                        |s| match (s.metadata.pixel_width, s.metadata.pixel_height) {
                            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
                            _ => None,
                        },
                    )
                    .or_else(|| {
                        self.current
                            .as_ref()
                            .map(|c| turbo::oriented_dims(c.orientation, c.src_width, c.src_height))
                    });
                rows.push((
                    "尺寸".into(),
                    dims.map(|(w, h)| format!("{w} × {h}"))
                        .unwrap_or_else(|| "—".into()),
                ));
                let fmt = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_uppercase())
                    .unwrap_or_else(|| "—".into());
                rows.push(("格式".into(), fmt));
                let size = self
                    .info_state
                    .as_ref()
                    .and_then(|s| s.metadata.file_size)
                    .map(turboview::metadata::fmt_bytes)
                    .unwrap_or_else(|| {
                        if self.info_loading {
                            "读取中…".into()
                        } else {
                            "—".into()
                        }
                    });
                rows.push(("大小".into(), size));
                if let Some(info) = self.info_state.as_ref() {
                    for (label, value) in info.metadata.fields.iter().take(10) {
                        rows.push((label.clone(), value.clone()));
                    }
                }
            } else {
                rows.push(("提示".into(), "当前没有可查看的图片".into()));
            }

            let status_line = if self
                .info_state
                .as_ref()
                .is_some_and(|s| s.metadata.has_exif)
                || self
                    .info_state
                    .as_ref()
                    .is_some_and(|s| !s.metadata.fields.is_empty())
            {
                None
            } else if self.info_loading {
                Some("正在读取 EXIF…")
            } else {
                Some("此图片没有 EXIF 拍摄信息")
            };

            let top_px = if self.fullscreen { 58.0 } else { 14.0 };
            Some(
                div()
                    .id("info-panel")
                    .absolute()
                    .top(px(top_px))
                    .right(px(14.0))
                    .w(px(320.0))
                    .max_h(viewport.height - px(76.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .px_3()
                    .py_3()
                    .rounded_md()
                    .bg(colors.container)
                    .border_1()
                    .border_color(colors.border)
                    .text_color(colors.text)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _w, _cx| {
                            // 点面板本体不穿透到图片区
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(div().text_sm().child("图片信息"))
                            .child(
                                div()
                                    .id("info-close")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(colors.selected))
                                    .child("×")
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                                            this.toggle_info(cx);
                                        }),
                                    ),
                            ),
                    )
                    .children(rows.into_iter().map(|(label, value)| {
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(8.0))
                            .text_xs()
                            .child(
                                div()
                                    .w(px(52.0))
                                    .flex_shrink_0()
                                    .text_color(colors.disabled)
                                    .child(label),
                            )
                            .child(div().flex_1().min_w_0().child(value))
                            .into_any_element()
                    }))
                    .children(status_line.map(|line| {
                        div()
                            .text_xs()
                            .text_color(colors.disabled)
                            .child(line)
                            .into_any_element()
                    })),
            )
        } else {
            None
        };

        // ---------- About 浮层 ----------
        let about_layer = if self.about_visible {
            Some(
                div()
                    .id("about-layer")
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::rgba(0x00000066))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, _w, cx| {
                            this.about_visible = false;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .id("about-card")
                            .w(px(360.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .px_4()
                            .py_4()
                            .rounded_md()
                            .bg(colors.background)
                            .border_1()
                            .border_color(colors.border)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|_, _: &MouseDownEvent, _w, _cx| {
                                    // 点卡片本体不关闭（阻止冒泡到遮罩）
                                }),
                            )
                            .child(div().text_lg().text_color(colors.text).child("TurboView"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(colors.disabled)
                                    .child(format!("版本 {}", env!("CARGO_PKG_VERSION"))),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(colors.disabled)
                                    .child("史上最快图片浏览器 · Rust + GPUI + libjpeg-turbo SIMD"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(colors.disabled)
                                    .child("https://github.com/yiutyi/turboview"),
                            ),
                    ),
            )
        } else {
            None
        };

        // 根布局：纵向 flex —— 内容行（flex_1）+ 状态栏（固定 30px）。
        // 状态栏走普通文档流：以前 absolute + bottom_0 时在部分环境下整条不渲染。
        // 注意：必须给显式宽高。size_full()=100% 在此解析不到视口（父容器高度 auto），
        // flex 会整体塌缩；显式 viewport 尺寸后 flex_1 内容行才能拿到剩余高度。
        if !self.chrome_ready {
            self.boot_last_frame_had_image = self.current.is_some();
            // 首帧不排文字；先把已有图片单独画一帧上屏，再切完整界面。
            if !self.chrome_timer_started {
                self.chrome_timer_started = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if !this.chrome_ready {
                            this.chrome_ready = true;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            cx.on_next_frame(window, |this, _w, cx| {
                if !this.chrome_ready && this.current.is_some() {
                    if this.boot_last_frame_had_image {
                        // 这一帧已经带着图片上屏，下一帧再补齐文字界面。
                        this.chrome_ready = true;
                    }
                    cx.notify();
                }
            });
        } else if !self.ui_full_presented {
            cx.on_next_frame(window, |this, _w, cx| {
                if !this.ui_full_presented {
                    this.ui_full_presented = true;
                    this.bench_maybe_start_nav(cx);
                }
            });
        }
        div()
            .id("root")
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .flex_col()
            .bg(colors.background)
            .text_color(colors.text)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_next_image))
            .on_action(cx.listener(Self::on_prev_image))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_actual))
            .on_action(cx.listener(Self::on_zoom_fit))
            .on_action(cx.listener(Self::on_toggle_fast))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_animation))
            .on_action(cx.listener(Self::on_toggle_info))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_refresh_tree))
            .on_action(cx.listener(Self::on_toggle_fullscreen))
            .on_action(cx.listener(Self::on_exit_fullscreen))
            .on_action(cx.listener(Self::on_random))
            .on_action(cx.listener(Self::on_toggle_slideshow))
            .on_action(cx.listener(Self::on_quit))
            .on_action(cx.listener(Self::on_delete_image))
            .on_action(cx.listener(Self::on_copy_image))
            .on_action(cx.listener(Self::on_copy_path))
            .on_action(cx.listener(Self::on_reveal_in_explorer))
            .on_drop(cx.listener(Self::on_file_drop))
            // 内容行：侧边栏 + 图片区，吃掉状态栏以外的全部高度
            .child(
                div()
                    .id("content")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .relative()
                    .children(sidebar)
                    .child(image_area),
            )
            .child(status_bar)
            .children(close_btn)
            .children(info_layer)
            .children(about_layer)
    }
}
