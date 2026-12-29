//! 侧边栏渲染：目录树工具栏、面包屑路径条、快速访问与虚拟化行列表。
//!
//! 参考资源管理器 / VS Code / Zed 的侧边栏设计：
//! - 顶部是稳定的工具栏与图片计数徽标；
//! - 路径条是可点击的面包屑，可直接跳到任意祖先目录；
//! - "快速访问"以双列磁贴展示常用位置与盘符；
//! - 目录树使用缩进参考线、选中强调条、计数徽标与扫描中状态。

use super::*;
use gpui::prelude::*;

/// 侧边栏独立调色板：不依赖 GPUI 默认刺眼的蓝色选中块，
/// 用低对比表面、半透明强调色与柔和分隔线适配明暗主题。
#[derive(Clone, Copy)]
struct SidebarPalette {
    surface: gpui::Rgba,
    border: gpui::Rgba,
    text: gpui::Rgba,
    muted: gpui::Rgba,
    faint: gpui::Rgba,
    accent: gpui::Rgba,
    selected_bg: gpui::Rgba,
    selected_fg: gpui::Rgba,
    hover: gpui::Rgba,
    badge: gpui::Rgba,
    badge_selected: gpui::Rgba,
    tile: gpui::Rgba,
    tile_hover: gpui::Rgba,
    guide: gpui::Rgba,
    chevron: gpui::Rgba,
}

impl SidebarPalette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                surface: gpui::rgb(0x1E1F22),
                border: gpui::rgba(0xFFFFFF14),
                text: gpui::rgb(0xE8EAED),
                muted: gpui::rgb(0x9AA0A6),
                faint: gpui::rgb(0x6B7280),
                accent: gpui::rgb(0x8AB4F8),
                selected_bg: gpui::rgba(0x8AB4F824),
                selected_fg: gpui::rgb(0xE8F0FE),
                hover: gpui::rgba(0xFFFFFF0D),
                badge: gpui::rgba(0xFFFFFF0F),
                badge_selected: gpui::rgba(0x8AB4F82E),
                tile: gpui::rgba(0xFFFFFF08),
                tile_hover: gpui::rgba(0xFFFFFF12),
                guide: gpui::rgba(0xFFFFFF12),
                chevron: gpui::rgb(0xC9CDD2),
            }
        } else {
            Self {
                surface: gpui::rgb(0xF7F8FA),
                border: gpui::rgba(0x00000014),
                text: gpui::rgb(0x202124),
                muted: gpui::rgb(0x5F6368),
                faint: gpui::rgb(0x80868B),
                accent: gpui::rgb(0x1A73E8),
                selected_bg: gpui::rgba(0x1A73E81A),
                selected_fg: gpui::rgb(0x174EA6),
                hover: gpui::rgba(0x0000000A),
                badge: gpui::rgba(0x0000000A),
                badge_selected: gpui::rgba(0x1A73E824),
                tile: gpui::rgba(0x00000005),
                tile_hover: gpui::rgba(0x0000000D),
                guide: gpui::rgba(0x00000010),
                chevron: gpui::rgb(0x5F6368),
            }
        }
    }
}

impl ImageViewer {
    /// 文件侧边栏：资源管理器（Explorer）风格目录树
    ///
    /// 自上而下：工具栏 → 面包屑路径条 → "快速访问"磁贴 → 树。
    /// 树行走 uniform_list 虚拟化，百万目录也只渲染可见行：
    /// 每行 = 缩进参考线 + 展开箭头 + 文件夹图标 + 名称 + 计数徽标。
    pub(crate) fn render_sidebar(
        &mut self,
        _colors: &gpui::colors::Colors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = SidebarPalette::new(self.dark_mode);
        let row_count = self.tree.rows().len();

        // 当前图片所在目录（压缩包条目定位到压缩包所在目录；选中行高亮）
        let current_real = self.current_path().map(real_path);
        let current_dir_path = current_real
            .as_deref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf);
        let selected = current_dir_path
            .as_deref()
            .and_then(|d| self.tree.lookup(d));
        let current_dir_text = current_dir_path
            .as_ref()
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

        // 工具栏小图标按钮（26x26 点按区）。
        // 图标用文字字形而非 SVG：gpui_windows 未实现 SvgRenderer，
        // svg() 元素在这套后端上画不出任何东西（状态栏那组图标同理）。
        let tool_hover = palette.hover;
        let tool_muted = palette.muted;
        let tool = |glyph: &'static str, id: (&'static str, usize)| {
            div()
                .id(id)
                .w(px(26.0))
                .h(px(26.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .text_color(tool_muted)
                .hover(move |s| s.bg(tool_hover))
                .child(glyph)
        };

        let count_label = if scanning {
            format!("{}+ 张", fmt_count(total_images))
        } else {
            format!("{} 张", fmt_count(total_images))
        };
        let count_pill = div()
            .h(px(18.0))
            .px(px(6.0))
            .rounded_sm()
            .flex()
            .items_center()
            .bg(if scanning {
                palette.badge_selected
            } else {
                palette.badge
            })
            .text_xs()
            .text_color(if scanning {
                palette.accent
            } else {
                palette.muted
            })
            .child(count_label);

        let header =
            div()
                .h(px(40.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(2.0))
                .pl(px(10.0))
                .pr(px(6.0))
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .w(px(3.0))
                        .h(px(14.0))
                        .rounded_full()
                        .bg(palette.accent),
                )
                .child(
                    div()
                        .ml(px(5.0))
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(palette.text)
                        .child("目录"),
                )
                .child(div().ml(px(5.0)).child(count_pill))
                .child(div().flex_1())
                .child(tool("↻", ("tv-tool-refresh", 0)).on_click(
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

        // ---------- 面包屑路径条 ----------
        // 祖先链从目录树取，路径分段可点击；层级过深时保留根 + … + 最后两级。
        let chain = selected
            .map(|id| self.tree.ancestors(id))
            .unwrap_or_default();
        let mut crumbs: Vec<Option<usize>> = Vec::new();
        if chain.len() <= 4 {
            crumbs.extend(chain.iter().copied().map(Some));
        } else {
            crumbs.push(Some(chain[0]));
            crumbs.push(None);
            crumbs.push(Some(chain[chain.len() - 2]));
            crumbs.push(Some(chain[chain.len() - 1]));
        }

        let up_target: Option<PathBuf> = match selected.and_then(|id| self.tree.parent_of(id)) {
            Some(parent_id) => Some(self.tree.path_of(parent_id).to_path_buf()),
            None => current_dir_path
                .as_ref()
                .and_then(|d| d.parent())
                .map(Path::to_path_buf)
                .filter(|p| {
                    !p.as_os_str().is_empty() && Some(p.as_path()) != current_dir_path.as_deref()
                }),
        };
        let up_btn = if let Some(target) = up_target {
            div()
                .id("tv-crumb-up")
                .w(px(22.0))
                .h(px(22.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .cursor_pointer()
                .text_sm()
                .text_color(palette.muted)
                .hover(move |s| s.bg(palette.hover).text_color(palette.text))
                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.open_root(target.clone(), cx);
                }))
                .child("↑")
                .into_any_element()
        } else {
            div()
                .w(px(22.0))
                .h(px(22.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(palette.faint)
                .opacity(0.35)
                .child("↑")
                .into_any_element()
        };

        let mut crumb_items: Vec<AnyElement> = Vec::new();
        if crumbs.is_empty() {
            crumb_items.push(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_xs()
                    .text_color(palette.muted)
                    .child(current_dir_text.unwrap_or_else(|| "未打开目录".into()))
                    .into_any_element(),
            );
        } else {
            let last_crumb = crumbs.len().saturating_sub(1);
            for (ix, crumb) in crumbs.into_iter().enumerate() {
                if ix > 0 {
                    crumb_items.push(
                        div()
                            .flex_shrink_0()
                            .px(px(1.0))
                            .text_xs()
                            .text_color(palette.faint)
                            .child("›")
                            .into_any_element(),
                    );
                }
                match crumb {
                    None => {
                        crumb_items.push(
                            div()
                                .flex_shrink_0()
                                .px(px(2.0))
                                .text_xs()
                                .text_color(palette.faint)
                                .child("…")
                                .into_any_element(),
                        );
                    }
                    Some(id) => {
                        let name = self.tree.name_of(id).to_string();
                        let is_current = Some(id) == selected;
                        let is_last = ix == last_crumb;
                        let base = div()
                            .id(("tv-crumb", id))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .rounded_sm()
                            .text_xs()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(name),
                            );
                        let seg = if is_current {
                            base.flex_1()
                                .min_w_0()
                                .px(px(6.0))
                                .bg(palette.selected_bg)
                                .text_color(palette.selected_fg)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .into_any_element()
                        } else {
                            let target = self.tree.path_of(id).to_path_buf();
                            let seg = base
                                .flex_shrink_0()
                                .max_w(px(78.0))
                                .px(px(4.0))
                                .cursor_pointer()
                                .text_color(palette.muted)
                                .hover(move |s| s.bg(palette.hover).text_color(palette.text))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                                    this.open_root(target.clone(), cx);
                                }));
                            // 末段若不是当前选中（如当前目录不在树里）也允许省略
                            let seg = if is_last { seg.flex_1().min_w_0() } else { seg };
                            seg.into_any_element()
                        };
                        crumb_items.push(seg);
                    }
                }
            }
        }

        let path_bar = div()
            .h(px(34.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(1.0))
            .px(px(8.0))
            .border_b_1()
            .border_color(palette.border)
            .child(up_btn)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(1.0))
                    .overflow_hidden()
                    .children(crumb_items),
            );

        let list: AnyElement = if row_count == 0 {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .p_4()
                .text_center()
                .child(div().text_xl().text_color(palette.faint).child("▤"))
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.muted)
                        .child(if scanning {
                            "正在扫描目录…"
                        } else {
                            "没有可显示的目录"
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.faint)
                        .child(if scanning {
                            "请稍候"
                        } else {
                            "拖入文件夹或图片，或用命令行参数打开"
                        }),
                )
                .into_any_element()
        } else {
            let dark = self.dark_mode as usize;
            let guide = palette.guide;
            div()
                .flex_1()
                .min_h_0()
                .pt(px(4.0))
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
                                let row_fg = if is_selected {
                                    palette.selected_fg
                                } else {
                                    palette.text
                                };

                                // 缩进参考线：只给“还有后续兄弟”的祖先列画淡竖线，
                                // 深层目录不再是一整片空白；末位分支不画线。
                                let mut indent = div().h_full().flex_shrink_0().flex();
                                for level in 0..row.depth.min(24) {
                                    let has_line = (row.last_flags & (1u64 << level)) == 0;
                                    indent = indent.child(
                                        div()
                                            .w(px(TREE_INDENT))
                                            .h_full()
                                            .flex()
                                            .justify_center()
                                            .child(if has_line {
                                                div().w(px(1.0)).h_full().bg(guide)
                                            } else {
                                                div().w(px(1.0)).h_full()
                                            }),
                                    );
                                }

                                // 展开箭头：点击只切换展开态（stop_propagation 防止触发行点击跳转）
                                let chevron: AnyElement = if has_toggle {
                                    div()
                                        .id(("tv-arrow", row.id))
                                        .w(px(18.0))
                                        .h_full()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .text_color(if is_selected {
                                            palette.selected_fg
                                        } else {
                                            palette.chevron
                                        })
                                        .text_xs()
                                        // 子目录未知 / 扫描中：箭头淡显
                                        .opacity(if row.scanned && !row.loading {
                                            0.78
                                        } else {
                                            0.4
                                        })
                                        .hover(move |s| s.bg(palette.hover))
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
                                        .w(px(18.0))
                                        .h_full()
                                        .flex_shrink_0()
                                        .into_any_element()
                                };

                                // 图标：根节点用驱动器样式，其余用启动时栅格化的文件夹图标
                                // （gpui_windows 没有 SvgRenderer，不用 emoji 保持主题统一）
                                let icon: AnyElement = if row.depth == 0 {
                                    div()
                                        .w(px(18.0))
                                        .h_full()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_sm()
                                        .text_color(if is_selected {
                                            palette.selected_fg
                                        } else {
                                            palette.muted
                                        })
                                        .child("▰")
                                        .into_any_element()
                                } else {
                                    div()
                                        .w(px(18.0))
                                        .h_full()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            img(ImageSource::Render(
                                                this.folder_icons[dark][usize::from(row.expanded)]
                                                    .clone(),
                                            ))
                                            .w(px(15.0))
                                            .h(px(15.0)),
                                        )
                                        .into_any_element()
                                };

                                // 名称：超宽走省略号；整行可点（单击跳转 / 双击展开）
                                let name = div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_color(row_fg)
                                    .child(row.name.to_string());

                                // 计数徽标：0 张不显示；扫描中显示省略号；压缩包与图片合并提示
                                let count_text =
                                    if row.loading && row.count == 0 && row.archives == 0 {
                                        "…".to_string()
                                    } else if row.count == 0 && row.archives == 0 {
                                        String::new()
                                    } else if row.archives > 0 {
                                        format!("{} · {} 包", fmt_count(row.count), row.archives)
                                    } else {
                                        fmt_count(row.count)
                                    };

                                let mut row_el = div()
                                    .id(("tv-row", row.id))
                                    .relative()
                                    .h(px(ROW_HEIGHT))
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .pl(px(4.0))
                                    .pr(px(6.0))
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
                                        .bg(palette.selected_bg)
                                        .text_color(palette.selected_fg)
                                } else {
                                    row_el.hover(move |s| s.bg(palette.hover))
                                };

                                if is_selected {
                                    row_el = row_el.child(
                                        div()
                                            .absolute()
                                            .left(px(0.0))
                                            .top(px(6.0))
                                            .w(px(2.0))
                                            .h(px(ROW_HEIGHT - 12.0))
                                            .rounded_full()
                                            .bg(palette.accent),
                                    );
                                }
                                row_el =
                                    row_el.child(indent).child(chevron).child(icon).child(name);
                                if !count_text.is_empty() {
                                    row_el = row_el.child(
                                        div()
                                            .h(px(18.0))
                                            .px(px(5.0))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .rounded_sm()
                                            .bg(if is_selected {
                                                palette.badge_selected
                                            } else {
                                                palette.badge
                                            })
                                            .text_xs()
                                            .text_color(if is_selected {
                                                palette.selected_fg
                                            } else {
                                                palette.muted
                                            })
                                            .child(count_text),
                                    );
                                }

                                items.push(row_el.into_any_element());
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
            .bg(palette.surface)
            .border_r_1()
            .border_color(palette.border)
            // 滚轮在侧边栏上只滚列表，不缩放图片
            .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }))
            .child(header)
            .child(path_bar)
            .children(self.render_places(cx))
            .child(list)
            .into_any_element()
    }

    /// 侧边栏"快速访问"区：常用用户目录 + 本机盘符，双列磁贴。
    /// 可折叠（标题行点击），盘符多时不会把目录树挤没。
    pub(crate) fn render_places(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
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

        let palette = SidebarPalette::new(self.dark_mode);
        let open = self.places_open;
        let root_now = self.tree.root_path();
        let current_dir = self
            .current_path()
            .map(real_path)
            .and_then(|p| p.parent().map(Path::to_path_buf));

        let mut section = div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .py(px(4.0))
            .border_b_1()
            .border_color(palette.border)
            .child(
                div()
                    .id("tv-places-head")
                    .h(px(28.0))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px_2()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(palette.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.hover))
                    .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                        this.places_open = !this.places_open;
                        cx.notify();
                    }))
                    .child(if open { "▾" } else { "▸" })
                    .child("快速访问"),
            );

        if !open {
            return Some(section.into_any_element());
        }

        let mut grid = div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .px(px(8.0))
            .pb(px(6.0));
        let tile_w = (SIDEBAR_WIDTH - 22.0) / 2.0;
        for (ix, (kind, label, path)) in entries.into_iter().enumerate() {
            let active = root_now.as_deref() == Some(path.as_path())
                || current_dir.as_deref() == Some(path.as_path());
            let icon: AnyElement = if kind == 1 {
                div()
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(if active {
                        palette.accent
                    } else {
                        palette.muted
                    })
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
                .h(px(28.0))
                .w(px(tile_w))
                .flex()
                .items_center()
                .gap(px(5.0))
                .px(px(6.0))
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .bg(if active {
                    palette.selected_bg
                } else {
                    palette.tile
                })
                .text_color(if active {
                    palette.selected_fg
                } else {
                    palette.text
                })
                .hover(move |s| {
                    s.bg(if active {
                        palette.selected_bg
                    } else {
                        palette.tile_hover
                    })
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _w, cx| {
                    this.open_root(path.clone(), cx);
                }))
                .child(icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                );
            grid = grid.child(row);
        }
        section = section.child(grid);
        Some(section.into_any_element())
    }
}
