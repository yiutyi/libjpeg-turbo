//! ROI 渐进重解码：根据视口计算原始分辨率区域并按代际守卫调度解码。

use super::*;
use gpui::prelude::*;

impl ImageViewer {
    // ---------- ROI 渐进重解码 ----------

    /// 根据当前视口计算期望的 ROI（显示方向源坐标系、原始分辨率）；
    /// 不需要时返回 None。触发条件：纹理是降采样版、源→屏幕比例接近 100%、
    /// 可见区域面积在 ROI_MAX_PIXELS 以内。
    pub(crate) fn compute_roi_rect(
        &self,
        zoom_now: f32,
        img_offset: Point<Pixels>,
        area_w: f32,
        vp_h: f32,
    ) -> Option<RoiRect> {
        let cur = self.current.as_ref()?;
        let (sw, sh) = turbo::oriented_dims(cur.orientation, cur.src_width, cur.src_height);
        viewport::roi_rect(
            zoom_now,
            (f32::from(img_offset.x), f32::from(img_offset.y)),
            area_w,
            vp_h,
            cur.width,
            cur.height,
            sw,
            sh,
            ROI_SCALE_THRESHOLD,
            ROI_MAX_PIXELS,
        )
    }

    /// 已有覆盖层是否盖住期望区域（显示坐标系）。
    /// iMCU 最大边长 32px（见 turbo.rs 的 TJ_MCU_WIDTH/HEIGHT），裁剪区向下对齐，
    /// 返回矩形恒为 want 的子集，最多少一个 iMCU。若要求严格包含则永远为 false：
    /// 解码完成 → cx.notify() → 下一帧再次 roi_kick → 静止画面反复重解码，
    /// 在低配机上把翻页任务挤到队尾。四边界统一留 32px 容差即可打断该循环，
    /// 缺口落在 want 自带 30% 余量内，不影响可见区域清晰度。
    pub(crate) fn roi_covers(&self, want: &RoiRect) -> bool {
        const MCU_TOLERANCE: u32 = 32;
        viewport::roi_covers(
            self.roi_overlay.as_ref().map(|o| &o.rect),
            want,
            MCU_TOLERANCE,
        )
    }

    /// 渲染时调用：更新期望区域，需要时派发（防抖 + 代际守卫）
    pub(crate) fn maybe_request_roi(
        &mut self,
        zoom_now: f32,
        img_offset: Point<Pixels>,
        area_w: f32,
        vp_h: f32,
        cx: &mut Context<Self>,
    ) {
        if self.current.is_none() || self.current_path().is_none() {
            return;
        }
        // 动态 GIF 的帧缓冲由播放循环接管，不做 JPEG ROI 重解码
        if self.animation.is_some() {
            return;
        }
        // 压缩包条目没有本地文件可做 ROI 重解码（基础纹理已完整可用）
        if self
            .current_path()
            .is_some_and(|p| split_virtual(p).is_some())
        {
            return;
        }
        let want = self.compute_roi_rect(zoom_now, img_offset, area_w, vp_h);
        self.roi_wanted = want.clone();
        if let Some(r) = want {
            // 被覆盖就不解码（打断静止画面的重解码循环）。未被覆盖时即使
            // 上一个 ROI 还在途也允许抢占：新的 gen 会让旧结果作废。
            if !self.roi_covers(&r) {
                self.roi_kick(cx);
            }
        }
    }

    /// 派发一次 ROI 解码（背景线程 → 150ms 防抖 → 解码 → 代际校验 → 上屏）
    ///
    /// latest-wins：每次请求都递增代际并派发，旧请求在防抖结束时发现代际
    /// 已落后就直接退出，不占用解码器。不再有"一个 busy worker 串行等待"。
    pub(crate) fn roi_kick(&mut self, cx: &mut Context<Self>) {
        let Some(rect) = self.roi_wanted.clone() else {
            return;
        };
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        // 压缩包条目：decode_jpeg_roi 需要本地文件，直接跳过
        if split_virtual(&path).is_some() {
            return;
        }
        let Some(cur) = self.current.as_ref() else {
            return;
        };
        self.roi_inflight = true;
        self.roi_gen += 1;
        let gen_id = self.roi_gen;
        let orientation = cur.orientation;
        let raw_w = cur.src_width;
        let raw_h = cur.src_height;
        let fast = self.fast_mode;
        let path_for_check = path.clone();

        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(ROI_DEBOUNCE).await;
            // 防抖期内已被新请求抢占：直接退出，不占解码器。这是抢占相对
            // 串行的关键收益——快速缩放/平移时只解最后一帧区域的 ROI。
            let stale = view
                .update(cx, |view, _| view.roi_gen != gen_id)
                .unwrap_or(true);
            if stale {
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    turbo::decode_jpeg_roi(&path, orientation, raw_w, raw_h, rect, fast)
                })
                .await;
            view.update(cx, |view, cx| {
                // 解码期间又来了新请求：丢弃旧结果。新请求自己会负责落地。
                if view.roi_gen != gen_id {
                    cx.notify();
                    return;
                }
                view.roi_inflight = false;
                let still_current = view.current_path().is_some_and(|p| *p == path_for_check);
                if still_current {
                    match result {
                        Ok(decoded) => {
                            let rect = RoiRect {
                                x: decoded.roi_x,
                                y: decoded.roi_y,
                                w: decoded.width,
                                h: decoded.height,
                            };
                            let render = make_render_image(decoded);
                            view.roi_overlay = Some(RoiOverlay { render, rect });
                        }
                        Err(_) => {} // 静默失败：基础降采样图仍完整可用
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
