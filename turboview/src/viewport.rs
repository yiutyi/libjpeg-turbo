//! 与 UI 框架无关的纯几何/策略计算：缩放、适应窗口、ROI、翻页、预取策略。
//!
//! 这些函数不依赖 GPUI / Win32，任何主机都能跑 `cargo test --lib`。

/// 解码输出的最长边上限。实际值按窗口物理尺寸自适应（见 [`decode_dim_for`]）。
pub const MAX_DECODE_DIM_CAP: u32 = 4096;
/// 解码尺寸下限：再小的话"适应窗口"都会糊（有 ROI 兜底，可以偏激进）。
pub const MIN_DECODE_DIM: u32 = 1024;
/// 超出视口多少倍才值得多解一些（视口 + 20% 余量）。
pub const DECODE_DIM_HEADROOM: f64 = 1.2;

/// 图片的原始分辨率矩形（显示方向坐标系，像素）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoiRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// 按视口物理尺寸算解码最长边上限。
pub fn decode_dim_for(viewport_px: (f32, f32)) -> u32 {
    let longest = viewport_px.0.max(viewport_px.1);
    ((longest as f64 * DECODE_DIM_HEADROOM).ceil() as u32).clamp(MIN_DECODE_DIM, MAX_DECODE_DIM_CAP)
}

/// "适应窗口"模式下的缩放：图片区宽扣 16px 边距，取宽高比例较小值。
pub fn fit_zoom(area_w: f32, area_h: f32, img_w: f32, img_h: f32) -> f32 {
    if img_w <= 0.0 || img_h <= 0.0 {
        return 1.0;
    }
    ((area_w - 16.0) / img_w).min(area_h / img_h).max(0.01)
}

/// "适应窗口"模式下图片左上角偏移：图片区水平、垂直居中且不出现负偏移。
pub fn fit_offset(area_w: f32, area_h: f32, img_w: f32, img_h: f32) -> (f32, f32) {
    (
        ((area_w - img_w) / 2.0).max(0.0),
        ((area_h - img_h) / 2.0).max(0.0),
    )
}

/// 原图 1:1 模式下的居中偏移（水平允许负值，保持与旧行为一致）。
pub fn recenter_offset(area_w: f32, area_h: f32, img_w: f32, img_h: f32) -> (f32, f32) {
    ((area_w - img_w) / 2.0, ((area_h - img_h) / 2.0).max(0.0))
}

/// 以 `cursor` 为锚点缩放后图片左上角的新偏移：光标指向的图片点在缩放前后保持不动。
pub fn zoom_offset(offset: (f32, f32), cursor: (f32, f32), ratio: f32) -> (f32, f32) {
    (
        cursor.0 - (cursor.0 - offset.0) * ratio,
        cursor.1 - (cursor.1 - offset.1) * ratio,
    )
}

/// 环形翻页索引（支持负 delta）。
pub fn next_index(len: usize, index: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (index as isize + delta).rem_euclid(len as isize) as usize
}

/// 预取偏移策略：网络盘/机械盘只取 +1，SSD 前后各取两张。
pub fn prefetch_offsets(slow_source: bool) -> &'static [isize] {
    if slow_source { &[1] } else { &[1, -1, 2, -2] }
}

/// 缓存字节预算：总内存 1/32 与可用内存 1/8 取小，再夹到 [floor, cap]。
pub fn cache_budget(total_mem: u64, avail_mem: u64, floor: usize, cap: usize) -> usize {
    (total_mem / 32)
        .min(avail_mem / 8)
        .clamp(floor as u64, cap as u64) as usize
}

/// 预取并发上限：核数减一（给当前图与 UI 留余量），夹在 [1, 4]。
pub fn max_prefetch_tasks(cores: usize) -> usize {
    cores.saturating_sub(1).clamp(1, 4)
}

/// 计算当前视口需要的 ROI（显示方向源坐标系、原始分辨率）。
///
/// 触发条件：纹理是降采样版、源→屏幕比例不低于 `scale_threshold`、
/// 可见区域（含 30% 余量）面积不超过 `max_pixels`。
#[allow(clippy::too_many_arguments)]
pub fn roi_rect(
    zoom_now: f32,
    offset: (f32, f32),
    area_w: f32,
    vp_h: f32,
    tex_w: u32,
    tex_h: u32,
    src_w: u32,
    src_h: u32,
    scale_threshold: f32,
    max_pixels: u64,
) -> Option<RoiRect> {
    if src_w == 0 || src_h == 0 || tex_w == 0 || tex_h == 0 || zoom_now <= 0.0 {
        return None;
    }
    // 纹理已是原始分辨率（小图）→ 基础纹理即完整细节
    if tex_w >= src_w && tex_h >= src_h {
        return None;
    }
    let s = zoom_now * tex_w as f32 / src_w as f32; // 源像素 → 屏幕像素
    if s < scale_threshold {
        return None;
    }
    let tw = tex_w as f32;
    let th = tex_h as f32;
    let fx = |v: f32| v.max(0.0).min(tw);
    let fy = |v: f32| v.max(0.0).min(th);
    let sx0 = fx(-offset.0 / zoom_now) * src_w as f32 / tw;
    let sx1 = fx((area_w - offset.0) / zoom_now) * src_w as f32 / tw;
    let sy0 = fy(-offset.1 / zoom_now) * src_h as f32 / th;
    let sy1 = fy((vp_h - offset.1) / zoom_now) * src_h as f32 / th;
    // 四周加 30% 余量（平移时不必频繁重解码）并夹取到图内
    let mx = (sx1 - sx0).abs() * 0.3;
    let my = (sy1 - sy0).abs() * 0.3;
    let sx0 = (sx0 - mx).max(0.0);
    let sy0 = (sy0 - my).max(0.0);
    let sx1 = (sx1 + mx).min(src_w as f32);
    let sy1 = (sy1 + my).min(src_h as f32);
    let w = (sx1 - sx0).ceil() as u64;
    let h = (sy1 - sy0).ceil() as u64;
    if w == 0 || h == 0 || w * h > max_pixels {
        return None;
    }
    Some(RoiRect {
        x: sx0 as u32,
        y: sy0 as u32,
        w: w as u32,
        h: h as u32,
    })
}

/// 已有覆盖层是否盖住期望区域（四边界统一留 `tolerance` 容差，打断 iMCU 对齐
/// 导致的静止画面反复重解码循环）。
pub fn roi_covers(existing: Option<&RoiRect>, want: &RoiRect, tolerance: u32) -> bool {
    existing.is_some_and(|o| {
        // 左/上边界允许 existing 比 want 少覆盖至多 tolerance 像素
        o.x <= want.x.saturating_add(tolerance)
            && o.y <= want.y.saturating_add(tolerance)
            && o.x.saturating_add(o.w).saturating_add(tolerance) >= want.x.saturating_add(want.w)
            && o.y.saturating_add(o.h).saturating_add(tolerance) >= want.y.saturating_add(want.h)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_dim_adapts_to_viewport_with_clamps() {
        assert_eq!(decode_dim_for((1600.0, 900.0)), 1920);
        assert_eq!(decode_dim_for((640.0, 480.0)), MIN_DECODE_DIM);
        assert_eq!(decode_dim_for((8000.0, 4000.0)), MAX_DECODE_DIM_CAP);
    }

    #[test]
    fn fit_geometry_centers_image_inside_area() {
        let z = fit_zoom(1600.0, 900.0, 4000.0, 3000.0);
        assert!((z - 0.3).abs() < 1e-6);
        let (x, y) = fit_offset(1600.0, 900.0, 1200.0, 600.0);
        assert_eq!((x, y), (200.0, 150.0));
        // 图片比区域大时偏移夹到 0，不产生负原点
        assert_eq!(fit_offset(800.0, 600.0, 1600.0, 1200.0), (0.0, 0.0));
        // 退化尺寸不除零
        assert_eq!(fit_zoom(800.0, 600.0, 0.0, 100.0), 1.0);
    }

    #[test]
    fn recenter_keeps_horizontal_centering_behavior() {
        assert_eq!(
            recenter_offset(800.0, 600.0, 1000.0, 400.0),
            (-100.0, 100.0)
        );
    }

    #[test]
    fn zoom_offset_keeps_cursor_anchor_stable() {
        // 光标(100,100)，原偏移(10,20)，放大 2 倍：光标下的图片点保持不动
        let off = zoom_offset((10.0, 20.0), (100.0, 100.0), 2.0);
        assert_eq!(off, (-80.0, -60.0));
        // 光标恰好在图片原点（与 offset 重合）时偏移不变
        assert_eq!(zoom_offset((15.0, 25.0), (15.0, 25.0), 3.0), (15.0, 25.0));
        // 光标在视口原点(0,0)放大 3 倍：原图左上角移到 (45,75)，
        // 缩放前位于原点下方的那个图片点仍停在原点
        assert_eq!(zoom_offset((15.0, 25.0), (0.0, 0.0), 3.0), (45.0, 75.0));
    }

    #[test]
    fn next_index_wraps_both_directions() {
        assert_eq!(next_index(5, 4, 1), 0);
        assert_eq!(next_index(5, 0, -1), 4);
        assert_eq!(next_index(5, 2, -1), 1);
        assert_eq!(next_index(0, 3, 1), 0);
    }

    #[test]
    fn prefetch_and_budget_policies_match_documented_rules() {
        assert_eq!(prefetch_offsets(true), &[1]);
        assert_eq!(prefetch_offsets(false), &[1, -1, 2, -2]);

        // 总内存/32 与可用内存/8 取小，再夹到 [floor, cap]
        let floor = 32 << 20;
        let cap = 256 << 20;
        assert_eq!(cache_budget(4 << 30, 2 << 30, floor, cap), 128 << 20);
        assert_eq!(cache_budget(8 << 30, 4 << 30, floor, cap), 256 << 20);
        assert_eq!(cache_budget(256 << 20, 128 << 20, floor, cap), floor);
        assert_eq!(cache_budget(64 << 30, 32 << 30, floor, cap), cap);
        // 可用内存吃紧时按可用/8 收紧
        assert_eq!(cache_budget(8 << 30, 1 << 30, floor, cap), 128 << 20);
        // 生产上限 96MB 会把 4GB 机器的 128MB 钳到 96MB
        assert_eq!(cache_budget(4 << 30, 2 << 30, 32 << 20, 96 << 20), 96 << 20);

        assert_eq!(max_prefetch_tasks(1), 1);
        assert_eq!(max_prefetch_tasks(2), 1);
        assert_eq!(max_prefetch_tasks(4), 3);
        assert_eq!(max_prefetch_tasks(32), 4);
    }

    #[test]
    fn roi_requires_downsampled_texture_and_near_100_percent() {
        // 纹理已是原始分辨率
        assert!(
            roi_rect(
                1.5,
                (0.0, 0.0),
                600.0,
                400.0,
                4000,
                2000,
                4000,
                2000,
                0.5,
                2_000_000
            )
            .is_none()
        );
        // 源像素→屏幕像素 = 0.49 < 阈值
        assert!(
            roi_rect(
                0.98,
                (0.0, 0.0),
                600.0,
                400.0,
                1000,
                500,
                2000,
                1000,
                0.5,
                2_000_000
            )
            .is_none()
        );
    }

    #[test]
    fn roi_rect_expands_by_30_percent_and_clamps_to_image() {
        // zoom=2 → 屏幕 600x400 看到纹理 300x200 → 源图 1200x800，再加 30% 余量
        let r = roi_rect(
            2.0,
            (0.0, 0.0),
            600.0,
            400.0,
            1000,
            1000,
            4000,
            4000,
            0.5,
            2_000_000,
        )
        .expect("roi expected");
        assert_eq!(
            r,
            RoiRect {
                x: 0,
                y: 0,
                w: 1560,
                h: 1040
            }
        );

        // 面积超过 ROI 上限时返回 None（基础纹理更划算）
        assert!(
            roi_rect(
                2.0,
                (0.0, 0.0),
                600.0,
                400.0,
                1000,
                1000,
                4000,
                4000,
                0.5,
                1_000_000
            )
            .is_none()
        );

        // 向右/下偏移后结果仍夹在源图边界内
        let r = roi_rect(
            2.0,
            (-500.0, -300.0),
            600.0,
            400.0,
            1000,
            1000,
            4000,
            1000,
            0.5,
            4_000_000,
        )
        .expect("roi expected");
        assert!(r.x + r.w <= 4000);
        assert!(r.y + r.h <= 1000);
    }

    #[test]
    fn roi_covers_uses_mcu_tolerance() {
        let want = RoiRect {
            x: 100,
            y: 100,
            w: 500,
            h: 400,
        };
        assert!(!roi_covers(None, &want, 32));
        // 缺口 32px 内视为覆盖，避免 iMCU 对齐导致的无限重解码
        let short = RoiRect {
            x: 108,
            y: 100,
            w: 492,
            h: 400,
        };
        assert!(roi_covers(Some(&short), &want, 32));
        // 缺口 60px 超过容差，需要重新请求
        let too_short = RoiRect {
            x: 160,
            y: 100,
            w: 440,
            h: 400,
        };
        assert!(!roi_covers(Some(&too_short), &want, 32));
    }
}
