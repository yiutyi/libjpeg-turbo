//! 解码输入的安全上限（跨平台，可单测）。

use anyhow::Result;

/// 源图像像素上限：200 MP（解成 RGBA 约 800 MB 的极端上限；常见手机/相机
/// 最高 100–200 MP）。超过视为解压炸弹/畸形图片直接拒绝，避免先分配一整块
/// 像素缓冲把进程 OOM 掉。
pub const MAX_SOURCE_PIXELS: u64 = 200_000_000;

/// 校验源图像像素数，防止大尺寸解压炸弹在分配像素/解码前拖垮进程。
pub fn check_dimensions(width: u32, height: u32) -> Result<()> {
    let pixels = width as u64 * height as u64;
    if width == 0 || height == 0 {
        anyhow::bail!("图片尺寸非法: {}x{}", width, height);
    }
    if pixels > MAX_SOURCE_PIXELS {
        anyhow::bail!(
            "图片尺寸过大（{}x{}，约 {:.0} 百万像素），超过 {} 百万像素上限",
            width,
            height,
            pixels as f64 / 1_000_000.0,
            MAX_SOURCE_PIXELS / 1_000_000
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_highres_and_rejects_decompression_bombs() {
        assert!(check_dimensions(8000, 6000).is_ok());
        assert!(check_dimensions(16384, 10240).is_ok());
        let err = check_dimensions(50000, 50000).unwrap_err();
        assert!(err.to_string().contains("过大"));
        assert!(check_dimensions(0, 100).is_err());
        assert!(check_dimensions(100, 0).is_err());
        assert!(check_dimensions(u32::MAX, u32::MAX).is_err());
    }
}
