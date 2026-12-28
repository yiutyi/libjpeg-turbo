//! 动态 GIF 解码（跨平台，可脱离 GPUI/Windows 单测）。
//!
//! 只负责把 GIF 解析为已合成、已按最长边降采样的 RGBA 帧序列；
//! 播放节奏、暂停/继续与纹理上传由桌面端 UI 负责。
//! 帧数和像素内存都有硬上限，避免大动图把低配机内存吃满。

use anyhow::{Context as _, Result, bail};
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, DynamicImage, ImageDecoder};
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::Path;

/// 单个 GIF 最多保留的帧数（超过则按静态首帧显示）
pub const MAX_ANIMATION_FRAMES: usize = 300;
/// 动图所有帧的 RGBA 像素总内存上限
pub const MAX_ANIMATION_BYTES: usize = 64 * 1024 * 1024;
/// 动图源画布像素上限（GIF 解码器需要先合成完整画布，避免超大尺寸直接吃满内存）
pub const MAX_ANIMATION_SOURCE_PIXELS: u64 = 64_000_000;
/// 读取 GIF 文件本身的字节上限（与压缩包条目上限一致）
pub const MAX_ANIMATION_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// GIF 帧延时低于等于该值时按浏览器惯例用默认值（很多 0ms/10ms 帧实际意为 100ms）
const SHORT_DELAY_THRESHOLD_MS: u64 = 10;
/// 缺省/过短帧延时
pub const DEFAULT_FRAME_DELAY_MS: u32 = 100;
/// 帧延时下限与上限，避免异常元数据导致忙循环或长时间卡住
pub const MIN_FRAME_DELAY_MS: u32 = 20;
pub const MAX_FRAME_DELAY_MS: u32 = 60_000;

/// 已合成并缩放到显示尺寸的一帧
#[derive(Clone, Debug)]
pub struct AnimationFrame {
    pub width: u32,
    pub height: u32,
    /// RGBA8，长度 = width * height * 4
    pub rgba: Vec<u8>,
    pub delay_ms: u32,
}

/// 解码后的完整动图帧序列
#[derive(Clone, Debug)]
pub struct Animation {
    /// 原始 GIF 逻辑画布尺寸（缩放前）
    pub src_width: u32,
    pub src_height: u32,
    /// 降采样后的统一显示尺寸
    pub width: u32,
    pub height: u32,
    pub frames: Vec<AnimationFrame>,
}

impl Animation {
    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    pub fn total_bytes(&self) -> usize {
        self.frames.iter().map(|f| f.rgba.len()).sum()
    }
}

/// 按扩展名判断是否 GIF（压缩包虚拟路径 `a.zip|dir/x.gif` 也能正确取到扩展名）。
pub fn is_gif_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"))
}

/// GIF 原始帧延时（毫秒有理数）归一化为实际播放间隔。
pub fn frame_delay_ms(numerator_ms: u32, denominator_ms: u32) -> u32 {
    let denom = denominator_ms.max(1) as u64;
    let raw = (u64::from(numerator_ms) + denom / 2) / denom;
    if raw <= SHORT_DELAY_THRESHOLD_MS {
        DEFAULT_FRAME_DELAY_MS
    } else {
        raw.clamp(u64::from(MIN_FRAME_DELAY_MS), u64::from(MAX_FRAME_DELAY_MS)) as u32
    }
}

/// 从本地文件解码动态 GIF。文件大小/尺寸/帧数/内存均有上限。
pub fn decode_gif_path(path: &Path, max_dim: u32) -> Result<Animation> {
    let meta = std::fs::metadata(path)
        .with_context(|| format!("无法读取 GIF 文件信息 {}", path.display()))?;
    if meta.len() > MAX_ANIMATION_FILE_BYTES {
        bail!(
            "GIF 文件超过 {} MB 上限",
            MAX_ANIMATION_FILE_BYTES / (1024 * 1024)
        );
    }
    let file = File::open(path).with_context(|| format!("无法打开 GIF 文件 {}", path.display()))?;
    let reader = BufReader::new(file);
    decode_gif_reader(reader, max_dim, MAX_ANIMATION_FRAMES, MAX_ANIMATION_BYTES)
        .with_context(|| format!("无法解码动态 GIF {}", path.display()))
}

/// 从内存字节解码动态 GIF（压缩包条目走这里）。
pub fn decode_gif_bytes(data: &[u8], max_dim: u32) -> Result<Animation> {
    decode_gif_bytes_with_limits(data, max_dim, MAX_ANIMATION_FRAMES, MAX_ANIMATION_BYTES)
}

/// 可注入帧数/内存上限的解码入口，便于单元测试保护逻辑。
pub fn decode_gif_bytes_with_limits(
    data: &[u8],
    max_dim: u32,
    max_frames: usize,
    max_bytes: usize,
) -> Result<Animation> {
    decode_gif_reader(Cursor::new(data), max_dim, max_frames, max_bytes)
}

fn decode_gif_reader<R: Read + std::io::BufRead + Seek>(
    reader: R,
    max_dim: u32,
    max_frames: usize,
    max_bytes: usize,
) -> Result<Animation> {
    let decoder = GifDecoder::new(reader).context("无法解析 GIF 头信息")?;
    let (src_width, src_height) = decoder.dimensions();
    let source_pixels = u64::from(src_width) * u64::from(src_height);
    if source_pixels > MAX_ANIMATION_SOURCE_PIXELS {
        bail!(
            "GIF 画布过大（{}x{}，约 {:.0} 百万像素），超过动图 {} 百万像素上限",
            src_width,
            src_height,
            source_pixels as f64 / 1_000_000.0,
            MAX_ANIMATION_SOURCE_PIXELS / 1_000_000
        );
    }
    crate::limits::check_dimensions(src_width, src_height)?;
    let limit = max_dim.max(1);

    let mut frames: Vec<AnimationFrame> = Vec::new();
    let mut total_bytes = 0usize;
    for frame_result in decoder.into_frames() {
        if frames.len() >= max_frames {
            bail!("GIF 帧数超过上限（{} 帧）", max_frames);
        }
        let frame = frame_result.context("GIF 帧解码失败")?;
        let (delay_num, delay_den) = frame.delay().numer_denom_ms();
        let delay_ms = frame_delay_ms(delay_num, delay_den);
        let rgba_image = frame.into_buffer();
        // 与静态图路径保持同样的缩放策略与上限
        let rgba_image = if src_width.max(src_height) > limit {
            DynamicImage::ImageRgba8(rgba_image)
                .thumbnail(limit, limit)
                .into_rgba8()
        } else {
            rgba_image
        };
        let (width, height) = rgba_image.dimensions();
        let rgba = rgba_image.into_raw();
        let frame_bytes = rgba.len();
        if total_bytes.saturating_add(frame_bytes) > max_bytes {
            bail!("GIF 帧内存超过上限（{} MB）", max_bytes / (1024 * 1024));
        }
        total_bytes += frame_bytes;
        frames.push(AnimationFrame {
            width,
            height,
            rgba,
            delay_ms,
        });
    }
    if frames.is_empty() {
        bail!("GIF 没有可播放的帧");
    }
    let width = frames[0].width;
    let height = frames[0].height;
    Ok(Animation {
        src_width,
        src_height,
        width,
        height,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, Rgba, RgbaImage};

    fn encode_gif(frames: &[([u8; 3], u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new_with_speed(&mut bytes, 10);
            let gif_frames: Vec<Frame> = frames
                .iter()
                .map(|([r, g, b], delay)| {
                    let img = RgbaImage::from_pixel(4, 2, Rgba([*r, *g, *b, 255]));
                    Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(*delay, 1))
                })
                .collect();
            encoder
                .encode_frames(gif_frames)
                .expect("encode GIF test fixture");
        }
        bytes
    }

    #[test]
    fn decodes_all_frames_with_composited_pixels_and_delays() {
        let gif = encode_gif(&[([255, 0, 0], 100), ([0, 255, 0], 200), ([0, 0, 255], 0)]);
        let anim = decode_gif_bytes(&gif, 16).expect("decode animated GIF");

        assert_eq!((anim.src_width, anim.src_height), (4, 2));
        assert_eq!((anim.width, anim.height), (4, 2));
        assert_eq!(anim.frames.len(), 3);
        assert!(anim.is_animated());
        assert_eq!(
            anim.frames.iter().map(|f| f.delay_ms).collect::<Vec<_>>(),
            vec![100, 200, 100]
        );
        let expected = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
        for (frame, pixel) in anim.frames.iter().zip(expected) {
            assert_eq!(&frame.rgba[..4], &pixel);
            assert_eq!(frame.rgba.len(), 4 * 2 * 4);
        }
    }

    #[test]
    fn single_frame_gif_is_not_animated() {
        let gif = encode_gif(&[([12, 34, 56], 100)]);
        let anim = decode_gif_bytes(&gif, 16).expect("decode static GIF");
        assert_eq!(anim.frames.len(), 1);
        assert!(!anim.is_animated());
    }

    #[test]
    fn rejects_animation_over_frame_limit() {
        let gif = encode_gif(&[([255, 0, 0], 100), ([0, 255, 0], 100), ([0, 0, 255], 100)]);
        let err = decode_gif_bytes_with_limits(&gif, 16, 2, 1024 * 1024).unwrap_err();
        assert!(
            err.to_string().contains("帧数超过上限"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn rejects_animation_over_memory_budget() {
        let gif = encode_gif(&[([255, 0, 0], 100), ([0, 255, 0], 100), ([0, 0, 255], 100)]);
        // 每帧 4x2x4 = 32 字节，两帧共 64 字节；上限 64 时第三帧必须被拒绝
        let err = decode_gif_bytes_with_limits(&gif, 16, 300, 64).unwrap_err();
        assert!(
            err.to_string().contains("内存超过上限"),
            "unexpected: {err}"
        );
        assert!(decode_gif_bytes_with_limits(&gif, 16, 300, 96).is_ok());
    }

    #[test]
    fn scales_frames_to_requested_longest_edge() {
        let gif = encode_gif(&[([255, 0, 0], 100), ([0, 255, 0], 100)]);
        let anim = decode_gif_bytes(&gif, 2).expect("decode scaled GIF");
        assert_eq!((anim.src_width, anim.src_height), (4, 2));
        assert_eq!((anim.width, anim.height), (2, 1));
        for frame in &anim.frames {
            assert_eq!((frame.width, frame.height), (2, 1));
            assert_eq!(frame.rgba.len(), 2 * 4);
        }
    }

    #[test]
    fn normalizes_short_and_excessive_frame_delays() {
        assert_eq!(frame_delay_ms(0, 1), 100);
        assert_eq!(frame_delay_ms(10, 1), 100);
        assert_eq!(frame_delay_ms(20, 1), 20);
        assert_eq!(frame_delay_ms(120, 1), 120);
        assert_eq!(frame_delay_ms(120_000, 1), 60_000);
        assert_eq!(frame_delay_ms(100, 1), 100);
    }

    #[test]
    fn identifies_local_and_archive_gif_paths() {
        assert!(is_gif_path(Path::new("a.gif")));
        assert!(is_gif_path(Path::new("A.GIF")));
        assert!(is_gif_path(Path::new("a.zip|sub/pic.gif")));
        assert!(!is_gif_path(Path::new("a.png")));
        assert!(!is_gif_path(Path::new("a.zip|sub/noext")));
    }

    #[test]
    fn rejects_invalid_data() {
        assert!(decode_gif_bytes(b"not a gif", 16).is_err());
    }

    #[test]
    fn decodes_animated_gif_from_real_zip_entry() {
        use std::io::Write;

        let gif = encode_gif(&[([255, 0, 0], 100), ([0, 0, 255], 100)]);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "turboview-animated-gif-archive-{}-{nonce}.zip",
            std::process::id()
        ));
        {
            let file = File::create(&path).expect("create ZIP fixture");
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("sub/anim.gif", zip::write::SimpleFileOptions::default())
                .expect("start ZIP entry");
            writer.write_all(&gif).expect("write GIF ZIP entry");
            writer.finish().expect("finish ZIP fixture");
        }

        let names = crate::archive::list_images(&path).expect("list ZIP images");
        assert_eq!(names, vec!["sub/anim.gif".to_string()]);
        let bytes = crate::archive::extract_entry(&path, "sub/anim.gif").expect("extract GIF");
        let _ = std::fs::remove_file(&path);
        let anim = decode_gif_bytes(&bytes, 16).expect("decode GIF from ZIP entry");

        assert_eq!(anim.frames.len(), 2);
        assert_eq!(anim.frames[0].rgba[..4], [255, 0, 0, 255]);
        assert_eq!(anim.frames[1].rgba[..4], [0, 0, 255, 255]);
    }
}
