//! 侧边栏渲染：目录树工具栏、当前路径条、位置区与虚拟化行列表。

use super::*;
use gpui::prelude::*;

impl ImageViewer {
    /// 文件侧边栏：资源管理器（Explorer）风格目录树
    ///
    /// 自上而下：工具栏 → 当前路径条 → "位置"（常用目录 / 盘符）→ 树。
    /// 树行走 uniform_list 虚拟化，百万目录也只渲染可见行：
    /// 每行 = 缩进参考线 + 展开箭头 + 文件夹图标 + 名称（省略号截断）+ 图片数。
    pub(crate) fn render_sidebar(
        &mut self,
        colors: &gpui::colors::Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row_count = self.tree.rows().len();
        // 当前图片所在目录（压缩包条目定位到压缩包所在目录；选中行高亮）
        let current_real = self.current_path().map(real_path);
        let selected = current_real
            .as_deref()
            .and_then(|p| p.parent())
            .and_then(|d| self.tree.lookup(d));
        let current_dir = current_real
            .as_deref()
            .and_then(|p| p.parent())
            .map(|d| d.display().to_string())
            .or_else(|| self.tree.root_path().map(|d| d.display().to_string()));
        let total_images = self.images.len();
        let scanning = self.pending_levels > 0;

        // 消费一次"定位"请求（祖先链已展开）：把目标行滚进视野。
        // Nearest 策略：已可见则不动，不打断用户的手动滚动。
        if let Some(id) = self.tree_reveal.take() {
            if let Some(ix) = self.tree.row_index(id) {
                self.tree_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
        }

        let hover_bg = if self.dark_mode {
            gpui::rgba(0xFFFFFF12)
        } else {
            gpui::rgba(0x0000000D)
        };

        // 工具栏小图标按钮（24x24 点按区）。
        // 图标用文字字形而非 SVG：gpui_windows 未实现 SvgRenderer，
        // svg() 元素在这套后端上画不出任何东西（状态栏那组图标同理）。
        let tool = |glyph: &'static str, id: (&'static str, usize)| {
            div()
                .id(id)
                .w(px(24.0))
                .h(px(24.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .cursor_pointer()
                .text_sm()
                .text_color(colors.text)
                .opacity(0.62)
                .hover(|s| s.bg(hover_bg).opacity(1.0))
                .child(glyph)
        };

        let header =
            div()
                .h(px(36.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(1.0))
                .pl_2()
                .pr_1()
                .border_b_1()
                .border_color(colors.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(colors.disabled)
                        .child("文件夹"),
                )
                .child(tool("⟳", ("tv-tool-refresh", 0)).on_click(
                    cx.listener(|this, _: &ClickEvent, _w, cx| this.refresh_current_dir(cx)),
                ))
                .child(
                    tool("⊟", ("tv-tool-collapse", 0)).on_click(
                        cx.listener(|this, _: &ClickEvent, _w, cx| this.collapse_tree(cx)),
                    ),
                )
                .child(
                    tool("◎", ("tv-tool-locate", 0))
                        .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| this.reveal_now(cx))),
                )
                .child(tool("↗", ("tv-tool-reveal", 0)).on_click(
                    cx.listener(|this, _: &ClickEvent, _w, cx| this.open_in_explorer(cx)),
                ))
                .child(
                    tool("☰", ("tv-tool-hide", 0)).on_click(
                        cx.listener(|this, _: &ClickEvent, _w, cx| this.toggle_sidebar(cx)),
                    ),
                );

        // 当前浏览目录（中段省略，保留盘符与末尾目录名）+ 图片总数
        let path_bar = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px_2()
            .py(px(5.0))
            .border_b_1()
            .border_color(colors.border)
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .text_color(colors.text)
                    .opacity(0.7)
                    .child(current_dir.unwrap_or_else(|| "未打开目录".into())),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(colors.disabled)
                    .child(if scanning {
                        format!("{}+ 张", fmt_count(total_images))
                    } else {
                        format!("{} 张", fmt_count(total_images))
                    }),
            );

        let list: AnyElement = if row_count == 0 {
            div()
                .flex_1()
                .p_3()
                .text_xs()
                .text_color(colors.disabled)
                .child("目录树为空 —— 拖入目录，或用命令行参数打开")
                .into_any_element()
        } else {
            let colors_in = colors.clone();
            let dark = self.dark_mode as usize;
            div()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list("dir-list", row_count, {
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let mut items = Vec::with_capacity(range.end - range.start);
                            // 只读可见区间的行：原来每帧 to_vec() 复制整棵目录树（几十万 String），
                            // 现在按 range 借用，翻页/刷新不再做全量分配。
                            for ix in range {
                                let Some(row) = this.tree.rows().get(ix).cloned() else {
                                    continue;
                                };
                                let is_selected = selected == Some(row.id);
                                // 有子目录、或子目录未知 / 正在扫描时保留展开箭头
                                let has_toggle = row.has_children || !row.scanned || row.loading;

                                // 简洁缩进：不画贯穿整行的连接线，避免深层目录显得拥挤。
                                let indent = div()
                                    .w(px(TREE_INDENT * row.depth.min(24) as f32))
                                    .h_full()
                                    .flex_shrink_0();

                                // 计数/次要文字用淡色；箭头用正文色 + 透明度，更接近资源管理器
                                let fg = if is_selected {
                                    colors_in.selected_text
                                } else {
                                    colors_in.disabled
                                };
                                let arrow_fg = if is_selected {
                                    colors_in.selected_text
                                } else {
                                    colors_in.text
                                };

                                // 展开箭头：点击只切换展开态（stop_propagation 防止触发行点击跳转）
                                let chevron: AnyElement = if has_toggle {
                                    div()
                                        .id(("tv-arrow", row.id))
                                        .w(px(16.0))
                                        .h_full()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(arrow_fg)
                                        .text_xs()
                                        // 子目录未知 / 扫描中：箭头淡显
                                        .opacity(if row.scanned && !row.loading {
                                            0.55
                                        } else {
                                            0.3
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _w, cx| {
                                                cx.stop_propagation();
                                                this.dir_toggle(row.id, cx);
                                            },
                                        ))
                                        .child(if row.expanded { "▾" } else { "▸" })
                                        .into_any_element()
                                } else {
                                    // 无子目录：留同宽空位，保证同层名称左对齐
                                    div()
                                        .w(px(16.0))
                                        .h_full()
                                        .flex_shrink_0()
                                        .into_any_element()
                                };

                                // 文件夹图标：矢量轮廓在启动时按明暗各栅格化一套，
                                // 不再用 emoji（emoji 固定黄色，暗色主题下刺眼且不统一）
                                let folder = div()
                                    .w(px(16.0))
                                    .h_full()
                                    .flex_shrink_0()
                                    .mr(px(4.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        img(ImageSource::Render(
                                            this.folder_icons[dark][usize::from(row.expanded)]
                                                .clone(),
                                        ))
                                        .w(px(14.0))
                                        .h(px(14.0)),
                                    );

                                // 名称：超宽走省略号；整行可点（单击跳转 / 双击展开）
                                let name = div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(row.name.to_string());

                                // 计数：0 张的目录不显示（避免整屏 "0" 噪声）
                                let count_text = if row.count == 0 && row.archives == 0 {
                                    String::new()
                                } else if row.archives > 0 {
                                    format!("{} · {} 包", fmt_count(row.count), row.archives)
                                } else {
                                    fmt_count(row.count)
                                };
                                let count = div()
                                    .flex_shrink_0()
                                    .pl(px(6.0))
                                    .text_xs()
                                    .text_color(fg)
                                    .opacity(if is_selected { 0.85 } else { 1.0 })
                                    .child(count_text);

                                let mut row_el = div()
                                    .id(("tv-row", row.id))
                                    .h(px(ROW_HEIGHT))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .pl(px(6.0))
                                    .pr(px(8.0))
                                    .mx(px(4.0))
                                    .rounded_md()
                                    .text_sm()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, e: &ClickEvent, _w, cx| {
                                        if e.click_count() >= 2 {
                                            this.dir_toggle(row.id, cx);
                                        } else {
                                            this.dir_navigate(row.id, cx);
                                        }
                                    }));
                                row_el = if is_selected {
                                    row_el
                                        .bg(colors_in.selected)
                                        .text_color(colors_in.selected_text)
                                } else {
                                    row_el.hover(move |s| s.bg(hover_bg))
                                };

                                items.push(
                                    row_el
                                        .child(indent)
                                        .child(chevron)
                                        .child(folder)
                                        .child(name)
                                        .child(count)
                                        .into_any_element(),
                                );
                            }
                            items
                        })
                    })
                    .track_scroll(&self.tree_scroll)
                    .h_full()
                    .w_full(),
                )
                .into_any_element()
        };

        div()
            .id("sidebar")
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(colors.container)
            .border_r_1()
            .border_color(colors.border)
            // 滚轮在侧边栏上只滚列表，不缩放图片
            .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }))
            .child(header)
            .child(path_bar)
            .children(self.render_places(colors, cx))
            .child(list)
            .into_any_element()
    }

    /// 侧边栏"位置"区：常用用户目录 + 本机盘符，点击切换浏览根。
    /// 可折叠（标题行点击），盘符多时不会把目录树挤没。
    pub(crate) fn render_places(
        &mut self,
        colors: &gpui::colors::Colors,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // 0 = 常用目录（文件夹图标），1 = 驱动器
        let mut entries: Vec<(u8, String, PathBuf)> = Vec::new();
        for (label, path) in win32::user_places() {
            entries.push((0, label.to_string(), path));
        }
        for d in win32::drives() {
            entries.push((1, format!("{d}\\"), PathBuf::from(format!("{d}\\"))));
        }
        if entries.is_empty() {
            return None;
        }

        let hover_bg = if self.dark_mode {
            gpui::rgba(0xFFFFFF12)
        } else {
            gpui::rgba(0x0000000D)
        };
        let open = self.places_open;

        let mut section = div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .py(px(4.0))
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .id("tv-places-head")
                    .h(px(26.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px_2()
                    .text_xs()
                    .text_color(colors.disabled)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                        this.places_open = !this.places_open;
                        cx.notify();
                    }))
                    .child(if open { "▾" } else { "▸" })
                    .child("位置"),
            );

        if !open {
            return Some(section.into_any_element());
        }

        for (ix, (kind, label, path)) in entries.into_iter().enumerate() {
            let place_icon: AnyElement = if kind == 1 {
                div()
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(colors.disabled)
                    .child("▰")
                    .into_any_element()
            } else {
                img(ImageSource::Render(
                    self.folder_icons[self.dark_mode as usize][0].clone(),
                ))
                .w(px(14.0))
                .h(px(14.0))
                .flex_shrink_0()
                .into_any_element()
            };
            let row = div()
                .id(("tv-place", ix))
                .h(px(24.0))
                .w_full()
                .flex()
                .items_center()
                .gap(px(7.0))
                .px_3()
                .text_sm()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.open_root(path.clone(), cx);
                }))
                .child(place_icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                );
            section = section.child(row);
        }
        Some(section.into_any_element())
    }
}
