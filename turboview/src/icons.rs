//! 内嵌 SVG 图标与启动期栅格化（含状态栏彩色 P 字 logo）。

use super::*;

// ============================================================================
// 状态栏 SVG 单色图标（24x24 viewBox，stroke 风格）
// gpui 的 SVG 走 alpha mask + MonochromeSprite：颜色自动取 style.text.color，
// 因此亮色主题下呈黑色、暗色主题下呈白色，无需为两套主题各存一份。
// ============================================================================

/// 随机模式（交叉箭头 + 两个箭头头部）
pub(crate) const ICON_RANDOM: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M16 3h5v5"/><path d="M4 20 21 3"/><path d="M21 16v5h-5"/><path d="M15 15l6 6"/><path d="M4 4l5 5"/></svg>"##;
/// 幻灯片（圆角矩形框 + 播放三角）
pub(crate) const ICON_SLIDESHOW: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="4" width="19" height="13" rx="2"/><path d="M10 8.5l5 2.5-5 2.5z" fill="#000"/><path d="M8 21h8"/></svg>"##;
/// 压缩包（徽标：盒子里一张图）
pub(crate) const ICON_ARCHIVE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 7.5h17v13h-17z"/><path d="M3.5 7.5 12 3l8.5 4.5"/><path d="M10.5 7.5v2.5h3V7.5"/></svg>"##;
/// 原图 1:1（像素网格 + 角标：每格 = 一个原始像素）
pub(crate) const ICON_ORIGINAL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="1.5"/><path d="M9 3v18M15 3v18M3 9h18M3 15h18"/></svg>"##;
/// 全屏（四角向外展开）
pub(crate) const ICON_FULLSCREEN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H5a2 2 0 0 0-2 2v3M16 3h3a2 2 0 0 1 2 2v3M3 16v3a2 2 0 0 0 2 2h3M21 16v3a2 2 0 0 1-2 2h-3"/></svg>"##;
/// 删除（垃圾桶）：状态栏删除当前图片到回收站
pub(crate) const ICON_DELETE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16"/><path d="M9 7V4.5h6V7"/><path d="M6.5 7l1 13h9l1-13"/><path d="M10 11v5M14 11v5"/></svg>"##;
/// 图片信息（圆圈 + i）：状态栏打开 EXIF 信息面板
pub(crate) const ICON_INFO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 11v6"/><circle cx="12" cy="7.5" r="1" fill="#000" stroke="none"/></svg>"##;
/// 关闭（X）：全屏时右上角退出按钮
pub(crate) const ICON_CLOSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6l12 12M18 6L6 18"/></svg>"##;
/// 文件夹（闭合）：单色矢量轮廓，启动时按主题栅格化
pub(crate) const ICON_FOLDER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.9" stroke-linejoin="round"><path d="M3 6.5h6l2 2.5h10v10.5H3z"/></svg>"##;
/// 文件夹（展开）
pub(crate) const ICON_FOLDER_OPEN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.9" stroke-linejoin="round"><path d="M3 8.5h6l2 2.5h9.5L19 19H3z"/></svg>"##;
/// 主题切换：太阳（当前亮色）/ 月亮（当前暗色）
pub(crate) const ICON_THEME_SUN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M18.7 5.3l-1.4 1.4M6.7 17.3l-1.4 1.4"/></svg>"##;
pub(crate) const ICON_THEME_MOON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linejoin="round"><path d="M20 14.2A8.5 8.5 0 0 1 9.8 4 8.5 8.5 0 1 0 20 14.2z"/></svg>"##;

/// 把内置单色 SVG 栅格化为位图。gpui_windows 不保证 svg() 元素能画出来
/// （工具栏已因此改用字形），这里用 gpui 自带 SvgRenderer 在启动时栅格化
/// 一次，之后每帧只是 Arc 克隆；颜色按明暗主题分别生成，不再依赖 alpha mask。
pub(crate) fn make_mono_icon(svg: &[u8], px_size: i32, rgb: u32) -> Arc<RenderImage> {
    let renderer = SvgRenderer::new(Arc::new(()));
    let source = String::from_utf8_lossy(svg).replace("#000", &format!("#{rgb:06X}"));
    let parsed = renderer
        .parse_svg(source.as_bytes())
        .expect("builtin icon svg must parse");
    renderer
        .render_parsed(
            &parsed,
            SvgSize::ExactSize(size(DevicePixels(px_size), DevicePixels(px_size))),
        )
        .expect("builtin icon svg must rasterize")
}

// ============================================================================
// P 字 logo（品牌位图）
//
// gpui 的 svg() 走 alpha mask 单色化，无法呈现彩色 logo，
// 因此这里用纯 Rust 手绘栅格化：圆角方牌（蓝紫→青对角渐变）+ 白色 P 字形，
// 4x 超采样 + SDF 抗锯齿，输出 64x64 BGRA（GPUI 帧缓冲字节序）。
// 启动时生成一次，之后每帧只是 Arc 克隆。
// ============================================================================

pub(crate) fn make_logo_image() -> Arc<RenderImage> {
    const S: f32 = 256.0; // 超采样画布边长
    const OUT: usize = 64; // 输出边长
    let mut pixels = vec![0u8; OUT * OUT * 4];

    // 徽标圆角矩形（中心居中、半边长 92、圆角半径 54，256 坐标系）
    let half = 92.0f32;
    let radius = 54.0f32;
    let center = S / 2.0;
    // P 字形几何：竖条 + 圆环（碗），碗顶与条顶对齐（256 坐标系）
    // 状态栏里只显示 17px，笔画要够粗才不糊：竖条 40 宽、碗环厚 36。
    let stem = (82.0f32, 54.0f32, 122.0f32, 202.0f32); // x0,y0,x1,y1
    let bowl_c = (158.0f32, 108.0f32);
    let bowl_r_out = 54.0f32;
    let bowl_r_in = 18.0f32;

    // 圆角矩形 SDF：<0 在内
    let sdf_round_rect = |x: f32, y: f32| -> f32 {
        let qx = (x - center).abs() - (half - radius);
        let qy = (y - center).abs() - (half - radius);
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        outside + qx.max(qy).min(0.0) - radius
    };
    // 矩形 SDF（竖条）
    let sdf_rect = |x: f32, y: f32, r: (f32, f32, f32, f32)| -> f32 {
        let dx = (x - (r.0 + r.2) / 2.0).abs() - (r.2 - r.0) / 2.0;
        let dy = (y - (r.1 + r.3) / 2.0).abs() - (r.3 - r.1) / 2.0;
        let ax = dx.max(0.0);
        let ay = dy.max(0.0);
        (ax * ax + ay * ay).sqrt() + dx.max(dy).min(0.0)
    };
    // 圆环 SDF（碗）：返回到环形材料的距离，>0 在材料外
    let sdf_ring = |x: f32, y: f32| -> f32 {
        let d = ((x - bowl_c.0).powi(2) + (y - bowl_c.1).powi(2)).sqrt();
        if d > bowl_r_out {
            d - bowl_r_out
        } else if d < bowl_r_in {
            bowl_r_in - d
        } else {
            0.0
        }
    };
    // 覆盖率：SDF 距离（像素）→ 0..1，边缘 1px 平滑
    let cov = |d: f32| (0.5 - d).clamp(0.0, 1.0);

    let top = [0x5Bu8, 0x5C, 0xE2]; // 蓝紫
    let bottom = [0x22u8, 0xC1, 0xE8]; // 青

    for oy in 0..OUT {
        for ox in 0..OUT {
            let mut acc = [0f32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = ox as f32 * 4.0 + sx as f32 + 0.5;
                    let y = oy as f32 * 4.0 + sy as f32 + 0.5;
                    let badge = cov(sdf_round_rect(x, y));
                    if badge <= 0.0 {
                        continue;
                    }
                    // 对角渐变
                    let t = ((x / S) + (y / S)) / 2.0;
                    let r = top[0] as f32 + (bottom[0] as f32 - top[0] as f32) * t;
                    let g = top[1] as f32 + (bottom[1] as f32 - top[1] as f32) * t;
                    let b = top[2] as f32 + (bottom[2] as f32 - top[2] as f32) * t;
                    // P 字形（白色）覆盖在徽标上
                    let glyph = cov(sdf_rect(x, y, stem).min(sdf_ring(x, y)));
                    let (pr, pg, pb) = if glyph > 0.0 {
                        (
                            r + (255.0 - r) * glyph,
                            g + (255.0 - g) * glyph,
                            b + (255.0 - b) * glyph,
                        )
                    } else {
                        (r, g, b)
                    };
                    // 预乘到累加器（按 badge 覆盖率加权）
                    acc[0] += pb * badge;
                    acc[1] += pg * badge;
                    acc[2] += pr * badge;
                    acc[3] += 255.0 * badge;
                }
            }
            let n = 16.0f32; // 4x4 子采样
            let a = acc[3]; // Σ 255*badge（预乘 alpha 之和）
            let alpha = a / n;
            // 累加器是预乘的：直通颜色 = Σ(color*badge) / Σ(255*badge) * 255
            // （漏乘 255 会让整块 logo 变成近黑色 —— 之前就是这个 bug）
            let inv = if a > 0.0 { 255.0 / a } else { 0.0 };
            let i = (oy * OUT + ox) * 4;
            pixels[i] = (acc[0] * inv).round().clamp(0.0, 255.0) as u8; // B
            pixels[i + 1] = (acc[1] * inv).round().clamp(0.0, 255.0) as u8; // G
            pixels[i + 2] = (acc[2] * inv).round().clamp(0.0, 255.0) as u8; // R
            pixels[i + 3] = alpha.round().clamp(0.0, 255.0) as u8; // A
        }
    }

    let buffer =
        RgbaImage::from_raw(OUT as u32, OUT as u32, pixels).expect("logo 像素缓冲长度与尺寸不匹配");
    // 注意：缓冲区实际是 BGRA（GPUI 约定），类型参数仅为字节容器
    Arc::new(RenderImage::new(vec![Frame::new(buffer)]))
}
