//! 统一解码入口与 image crate 回退路径。

use super::*;
use anyhow::{Context as _, Result};

/// 压缩包条目解压 + 解码串行闸：同一时刻最多一份 256 MB 的解压缓冲在途。
/// 并发预取多个大条目时，总解压内存因此被钳在 MAX_ENTRY_BYTES + 一份解码结果内。
static ARCHIVE_DECODE_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

// 像素上限与校验函数放在跨平台库模块里，JPEG 与 image crate 两条路径共用。
use turboview::limits::check_dimensions;

fn check_dimensions_path(path: &Path) -> Result<()> {
    let reader = image::ImageReader::open(path)
        .with_context(|| format!("无法读取图片 {}", path.display()))?
        .with_guessed_format()
        .context("无法识别图片真实格式")?;
    let (w, h) = reader
        .into_dimensions()
        .with_context(|| format!("无法读取图片尺寸 {}", path.display()))?;
    check_dimensions(w, h)
}

fn check_dimensions_bytes(data: &[u8]) -> Result<()> {
    let reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .context("无法识别图片真实格式")?;
    let (w, h) = reader.into_dimensions().context("无法读取图片尺寸")?;
    check_dimensions(w, h)
}
pub(crate) fn looks_like_jpeg(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("jpg") | Some("jpeg")
    )
}

/// libjpeg 的"数据没走完"类错误：文件被截断，或还在下载/拷贝中。
/// 这类失败值得等一下重试，而不是当成"这不是张图"。
pub(crate) fn is_truncated_jpeg_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("premature end") || m.contains("corrupt jpeg data")
}

/// 视口物理尺寸的下限估算：窗口启动即最大化，主显示器工作区减去
/// 标题栏/状态栏就是可视区的上界。首次 render 之前用它算首图解码尺寸。
pub(crate) fn estimate_viewport_px() -> (f32, f32) {
    match win32::screen_work_area() {
        Some((w, h)) => (w as f32 * 0.97, h as f32 * 0.93),
        None => (1600.0, 900.0),
    }
}

/// 由视口物理尺寸推解码最长边上限（自适应降采样的核心公式，纯逻辑在库中可测）
pub(crate) fn decode_dim_for(viewport_px: (f32, f32)) -> u32 {
    turboview::viewport::decode_dim_for(viewport_px)
}

/// Windows WIC 原生解码 + 解码阶段缩放（仅本地文件；压缩包内条目没有路径）。
/// WIC 不支持的格式/编解码器缺失时返回 None，由调用方回退 image crate。
#[cfg(all(target_os = "windows", feature = "wic-decode"))]
fn decode_with_wic(path: &Path, max_dim: u32) -> Option<Result<DecodedImage>> {
    let start = Instant::now();
    match wic::decode_scaled(path, max_dim) {
        Ok((src_width, src_height, width, height, pixels)) => Some(Ok(DecodedImage {
            width,
            height,
            pixels,
            src_width,
            src_height,
            orientation: 1,
            roi_x: 0,
            roi_y: 0,
            read_ms: 0.0,
            decode_ms: start.elapsed().as_secs_f64() * 1000.0,
            fast: false,
        })),
        Err(e) => {
            logging::trace(&format!("wic fallback for {}: {e:#}", path.display()));
            None
        }
    }
}

/// 原生 libwebp 解码：解码器内部缩放 + 直接输出 BGRA。
/// 动图 WebP、损坏数据或不支持的 WebP 返回 None，由 WIC / image crate 回退。
#[cfg(all(target_os = "windows", feature = "webp-native"))]
fn decode_with_webp(data: &[u8], read_ms: f64, max_dim: u32) -> Option<Result<DecodedImage>> {
    let start = Instant::now();
    match turboview::webp_native::decode_scaled(data, max_dim) {
        Ok((src_width, src_height, width, height, pixels)) => Some(Ok(DecodedImage {
            width,
            height,
            pixels,
            src_width,
            src_height,
            orientation: 1,
            roi_x: 0,
            roi_y: 0,
            read_ms,
            decode_ms: start.elapsed().as_secs_f64() * 1000.0,
            fast: false,
        })),
        Err(e) => {
            logging::trace(&format!("libwebp fallback: {e:#}"));
            None
        }
    }
}

pub(crate) fn decode_any(path: &Path, fast: bool, max_dim: u32) -> Result<DecodedImage> {
    if let Some((archive, entry)) = split_virtual(path) {
        return decode_archive_entry(&archive, &entry, fast, max_dim);
    }
    check_dimensions_path(path)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg") | Some("jpeg") => match turbo::decode_jpeg(path, fast, max_dim) {
            Ok(decoded) => Ok(decoded),
            Err(jpeg_error) => {
                // 扩展名不可信：例如 WebP 被错误改名为 .jpg。
                // image crate 的 ImageReader 按文件头识别真实格式；正常 JPEG 仍走
                // libjpeg-turbo SIMD 快路径，只有 JPEG 解码失败才付出回退成本。
                decode_with_image_crate(path, max_dim).or(Err(jpeg_error))
            }
        },
        Some("png") => match turbo::decode_png_fast(path, max_dim) {
            Some(d) => Ok(d),
            None => {
                // 16 位/调色板/隔行等快路径不支持的情况：优先让 WIC 边解码边缩放
                #[cfg(all(target_os = "windows", feature = "wic-decode"))]
                if let Some(d) = decode_with_wic(path, max_dim) {
                    return d;
                }
                decode_with_image_crate(path, max_dim)
            }
        },
        // WebP：原生 libwebp 在解码过程中缩放并直接输出 BGRA，避免 WIC 整帧
        // 解码 + 缩放器 + 格式转换；动图等不支持场景回退 WIC / image crate。
        Some("webp") => {
            #[cfg(all(target_os = "windows", feature = "webp-native"))]
            if let Ok(data) = std::fs::read(path)
                && let Some(d) = decode_with_webp(&data, 0.0, max_dim)
            {
                return d;
            }
            #[cfg(all(target_os = "windows", feature = "wic-decode"))]
            if let Some(d) = decode_with_wic(path, max_dim) {
                return d;
            }
            decode_with_image_crate(path, max_dim)
        }
        // BMP/TIFF：image crate 只能全尺寸解码后在内存里 thumbnail，
        // 4800×3200 会先分配 ~60MB RGBA 再缩放。WIC 可在解码器内部直接缩到
        // 目标尺寸（编码器支持时）；缺失 WIC 扩展等环境自动回退 image crate。
        Some("bmp") | Some("tif") | Some("tiff") => {
            #[cfg(all(target_os = "windows", feature = "wic-decode"))]
            if let Some(d) = decode_with_wic(path, max_dim) {
                return d;
            }
            decode_with_image_crate(path, max_dim)
        }
        _ => decode_with_image_crate(path, max_dim),
    }
}

/// 压缩包条目解码：只解压这一个条目到内存（耗时计入 read_ms），
/// 再按扩展名走与本地文件完全相同的 SIMD 解码路径，零临时文件。
pub(crate) fn decode_archive_entry(
    archive: &Path,
    entry: &str,
    fast: bool,
    max_dim: u32,
) -> Result<DecodedImage> {
    // 解压缓冲 + 解码同时只允许一份在途，给压缩包浏览一个确定的峰值内存预算
    // （MAX_ENTRY_BYTES 解压缓冲 + 一份降采样后解码结果）。
    let _gate = ARCHIVE_DECODE_GATE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let start = Instant::now();
    let bytes = archive::extract_entry(archive, entry)?;
    let extract_ms = start.elapsed().as_secs_f64() * 1000.0;
    let ext = entry.rsplit('.').next().map(|e| e.to_ascii_lowercase());
    decode_bytes(&bytes, ext.as_deref(), fast, max_dim, extract_ms)
}

/// 当前图为 GIF 时额外解码完整动画帧序列（仅在当前图落地后调用，
/// 预取邻图仍只解首帧，避免动图帧占满缓存/内存）。
pub(crate) fn decode_animation_any(
    path: &Path,
    max_dim: u32,
) -> Result<Option<turboview::animation::Animation>> {
    if !turboview::animation::is_gif_path(path) {
        return Ok(None);
    }
    if let Some((archive, entry)) = split_virtual(path) {
        // 与普通压缩包条目解码共用串行闸，避免动图解码期间再叠一份大解压缓冲
        let _gate = ARCHIVE_DECODE_GATE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let bytes = archive::extract_entry(&archive, &entry)?;
        let anim = turboview::animation::decode_gif_bytes(&bytes, max_dim)?;
        Ok(Some(anim))
    } else {
        let anim = turboview::animation::decode_gif_path(path, max_dim)?;
        Ok(Some(anim))
    }
}

/// 内存字节统一解码（decode_any 的内存版，策略一致）
pub(crate) fn decode_bytes(
    data: &[u8],
    ext: Option<&str>,
    fast: bool,
    max_dim: u32,
    read_ms: f64,
) -> Result<DecodedImage> {
    check_dimensions_bytes(data)?;
    match ext {
        Some("jpg") | Some("jpeg") => {
            match turbo::decode_jpeg_bytes(data, fast, max_dim, read_ms) {
                Ok(d) => Ok(d),
                Err(e) => {
                    // 12-bit 精度等当前 libjpeg-turbo 构建不支持的 JPEG，回退 image crate
                    decode_bytes_with_image_crate(data, read_ms, max_dim).or(Err(e))
                }
            }
        }
        Some("png") => match turbo::decode_png_fast_bytes(data, read_ms, max_dim) {
            Some(d) => Ok(d),
            None => decode_bytes_with_image_crate(data, read_ms, max_dim), // 16 位/调色板/隔行等回退
        },
        Some("webp") => {
            #[cfg(all(target_os = "windows", feature = "webp-native"))]
            if let Some(d) = decode_with_webp(data, read_ms, max_dim) {
                return d;
            }
            decode_bytes_with_image_crate(data, read_ms, max_dim)
        }
        _ => decode_bytes_with_image_crate(data, read_ms, max_dim),
    }
}

pub(crate) fn decode_with_image_crate(path: &Path, max_dim: u32) -> Result<DecodedImage> {
    let start = Instant::now();
    check_dimensions_path(path)?;
    let reader = image::ImageReader::open(path)
        .with_context(|| format!("无法读取图片 {}", path.display()))?
        .with_guessed_format()
        .context("无法识别图片真实格式")?;
    let img = reader
        .decode()
        .with_context(|| format!("无法解码 {}", path.display()))?;
    let (src_width, src_height) = img.dimensions();
    // 通用解码器目前不提供与 TurboJPEG 等价的原生降采样接口；
    // 至少在交给 GPU/缓存前限制输出尺寸，避免超大纹理长期占用内存。
    let limit = max_dim.max(1);
    let img = if src_width.max(src_height) > limit {
        img.thumbnail(limit, limit)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let bgra = turbo::bgra_from_rgba(rgba.as_raw());
    Ok(DecodedImage {
        width,
        height,
        pixels: bgra,
        src_width,
        src_height,
        orientation: 1,
        roi_x: 0,
        roi_y: 0,
        read_ms: 0.0,
        decode_ms: start.elapsed().as_secs_f64() * 1000.0,
        fast: false,
    })
}

/// 把 BGRA 像素缓冲包装成 GPUI 的 RenderImage（零拷贝）
pub(crate) fn make_render_image(decoded: DecodedImage) -> Arc<RenderImage> {
    let buffer = RgbaImage::from_raw(decoded.width, decoded.height, decoded.pixels)
        .expect("像素缓冲长度与尺寸不匹配");
    // 注意：Frame 的缓冲区实际是 BGRA（GPUI 约定），类型参数仅为字节容器
    Arc::new(RenderImage::new(vec![Frame::new(buffer)]))
}

pub(crate) fn decode_bytes_with_image_crate(
    data: &[u8],
    read_ms: f64,
    max_dim: u32,
) -> Result<DecodedImage> {
    let start = Instant::now();
    check_dimensions_bytes(data)?;
    let img = image::load_from_memory(data).context("无法解码图片数据")?;
    let (src_width, src_height) = img.dimensions();
    let limit = max_dim.max(1);
    let img = if src_width.max(src_height) > limit {
        img.thumbnail(limit, limit)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let bgra = turbo::bgra_from_rgba(rgba.as_raw());
    Ok(DecodedImage {
        width,
        height,
        pixels: bgra,
        src_width,
        src_height,
        orientation: 1,
        roi_x: 0,
        roi_y: 0,
        read_ms,
        decode_ms: start.elapsed().as_secs_f64() * 1000.0,
        fast: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimension_limit_accepts_highres_and_rejects_decompression_bombs() {
        assert!(check_dimensions(8000, 6000).is_ok());
        assert!(check_dimensions(16384, 10240).is_ok());
        let err = check_dimensions(50000, 50000).unwrap_err();
        assert!(err.to_string().contains("像素上限"), "unexpected: {err}");
        assert!(check_dimensions(0, 100).is_err());
    }

    #[test]
    fn decodes_webp_content_even_when_extension_is_jpg() {
        let mut encoded = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
            .encode(&[255, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .expect("encode WebP test fixture");

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "turboview-webp-mislabeled-{}-{nonce}.jpg",
            std::process::id()
        ));
        std::fs::write(&path, encoded).expect("write WebP fixture");

        let decoded = decode_any(&path, false, 1024);
        let _ = std::fs::remove_file(&path);
        let decoded = decoded.expect("WebP content should decode despite .jpg suffix");

        assert_eq!((decoded.width, decoded.height), (1, 1));
    }

    #[test]
    fn decodes_mislabeled_webp_from_archive_bytes() {
        let mut encoded = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
            .encode(&[0, 255, 0, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .expect("encode WebP test fixture");

        let decoded = decode_bytes(&encoded, Some("jpg"), false, 1024, 0.0)
            .expect("WebP bytes should decode despite .jpg entry suffix");

        assert_eq!((decoded.width, decoded.height), (1, 1));
    }

    #[test]
    fn generic_webp_fallback_respects_decode_dimension_limit() {
        let (source_width, source_height, limit) = (2048u32, 1024u32, 512u32);
        let pixels = vec![127u8; (source_width * source_height * 4) as usize];
        let mut encoded = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
            .encode(
                &pixels,
                source_width,
                source_height,
                image::ExtendedColorType::Rgba8,
            )
            .expect("encode large WebP fixture");

        let decoded = decode_bytes(&encoded, Some("webp"), false, limit, 0.0)
            .expect("decode WebP through generic fallback");

        assert_eq!(
            (decoded.src_width, decoded.src_height),
            (source_width, source_height)
        );
        assert_eq!((decoded.width, decoded.height), (limit, limit / 2));

        // 同一尺寸限制也必须覆盖本地文件路径，而不只是压缩包内存路径。
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "turboview-webp-dimension-limit-{}-{nonce}.webp",
            std::process::id()
        ));
        std::fs::write(&path, &encoded).expect("write WebP fixture");
        let local = decode_any(&path, false, limit);
        let _ = std::fs::remove_file(&path);
        let local = local.expect("decode local WebP with dimension limit");
        assert_eq!(
            (local.src_width, local.src_height),
            (source_width, source_height)
        );
        assert_eq!((local.width, local.height), (limit, limit / 2));
    }

    #[test]
    fn decodes_mislabeled_webp_from_real_zip_entry() {
        use std::io::Write;

        let mut encoded = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
            .encode(&[0, 0, 255, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .expect("encode WebP test fixture");

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "turboview-webp-archive-{}-{nonce}.zip",
            std::process::id()
        ));

        let file = std::fs::File::create(&path).expect("create ZIP fixture");
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("mislabelled.jpg", zip::write::SimpleFileOptions::default())
            .expect("start ZIP entry");
        writer.write_all(&encoded).expect("write WebP ZIP entry");
        writer.finish().expect("finish ZIP fixture");

        let result = archive::extract_entry(&path, "mislabelled.jpg")
            .and_then(|bytes| decode_bytes(&bytes, Some("jpg"), false, 1024, 0.0));
        let _ = std::fs::remove_file(&path);
        let decoded = result.expect("WebP inside a real ZIP entry should decode");

        assert_eq!((decoded.width, decoded.height), (1, 1));
    }
}
