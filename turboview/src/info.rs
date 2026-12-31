//! “图片信息”面板：按 `I` 或状态栏信息按钮打开，后台读取 EXIF，不阻塞翻图。

use super::*;
use turboview::metadata::{self, ImageMetadata};

impl ImageViewer {
    pub(crate) fn on_toggle_info(
        &mut self,
        _: &ToggleInfo,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_info(cx);
    }

    pub(crate) fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.info_visible = !self.info_visible;
        if self.info_visible {
            self.load_current_info(cx);
        } else {
            // 作废在途结果，避免关闭后迟到回调再改状态
            self.info_gen += 1;
            self.info_loading = false;
        }
        cx.notify();
    }

    /// 当前图变化或面板刚打开时调用：基础尺寸/路径每帧直接取当前图，
    /// EXIF 放到后台线程读取，结果带代际与路径双重校验。
    pub(crate) fn load_current_info(&mut self, cx: &mut Context<Self>) {
        self.info_gen += 1;
        let generation = self.info_gen;
        self.info_state = None;
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            self.info_loading = false;
            return;
        };
        self.info_loading = true;
        cx.spawn(async move |view: WeakEntity<Self>, cx: &mut AsyncApp| {
            let task_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { read_info(&task_path) })
                .await;
            view.update(cx, |v, cx| {
                if v.info_gen != generation || v.current_path() != Some(path.as_path()) {
                    return;
                }
                v.info_loading = false;
                if v.info_visible {
                    v.info_state = Some(InfoState { metadata: result });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

fn read_info(path: &Path) -> ImageMetadata {
    if let Some((archive, entry)) = split_virtual(path) {
        match archive::extract_entry(&archive, &entry) {
            Ok(bytes) => metadata::read_bytes(&bytes),
            Err(_) => ImageMetadata::default(),
        }
    } else {
        metadata::read_file(path)
    }
}
