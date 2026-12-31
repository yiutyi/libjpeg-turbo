//! 按需读取图片 EXIF 元数据，供 "图片信息" 面板展示。
//!
//! 只在用户打开信息面板时调用，不在启动或翻图主路径上；读不到 EXIF
//! 的格式（BMP/GIF 等）静默返回空字段，面板仍显示尺寸/体积等基础信息。

use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::Path;

use exif::{Exif, In, Tag, Value};

#[derive(Clone, Debug, Default)]
pub struct ImageMetadata {
    /// 磁盘文件大小；压缩包内条目为解压后的字节数。
    pub file_size: Option<u64>,
    /// 面向展示的 (标签, 值) 列表，已按拍摄信息优先级排序。
    pub fields: Vec<(String, String)>,
    /// 是否解析到 EXIF 块（不代表每个字段都有值）。
    pub has_exif: bool,
    /// EXIF 记录的像素尺寸（若存在）。
    pub pixel_width: Option<u32>,
    pub pixel_height: Option<u32>,
}

/// 从文件读取 EXIF；错误不影响基础信息展示。
pub fn read_file(path: &Path) -> ImageMetadata {
    let file_size = std::fs::metadata(path).ok().map(|m| m.len());
    let mut out = ImageMetadata {
        file_size,
        ..Default::default()
    };
    let Ok(file) = File::open(path) else {
        return out;
    };
    let mut reader = BufReader::new(file);
    if let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) {
        out.has_exif = true;
        out.pixel_width = numeric_u32(&exif, Tag::PixelXDimension);
        out.pixel_height = numeric_u32(&exif, Tag::PixelYDimension);
        out.fields = collect_fields(&exif);
    }
    out
}

/// 从内存字节（压缩包条目）读取 EXIF；只解析容器头与 EXIF 块。
pub fn read_bytes(bytes: &[u8]) -> ImageMetadata {
    let mut out = ImageMetadata {
        file_size: Some(bytes.len() as u64),
        ..Default::default()
    };
    let mut reader = Cursor::new(bytes);
    if let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) {
        out.has_exif = true;
        out.pixel_width = numeric_u32(&exif, Tag::PixelXDimension);
        out.pixel_height = numeric_u32(&exif, Tag::PixelYDimension);
        out.fields = collect_fields(&exif);
    }
    out
}

fn collect_fields(exif: &Exif) -> Vec<(String, String)> {
    let mut fields = Vec::new();

    let make = field(exif, Tag::Make);
    let model = field(exif, Tag::Model);
    if let Some(camera) = join_camera(make, model) {
        fields.push(("相机".into(), camera));
    }
    if let Some(v) = field(exif, Tag::LensModel) {
        fields.push(("镜头".into(), v));
    }
    if let Some(v) = field(exif, Tag::FocalLength) {
        fields.push(("焦距".into(), v));
    }
    if let Some(v) = field(exif, Tag::FNumber) {
        fields.push(("光圈".into(), v));
    }
    if let Some(v) = field(exif, Tag::ExposureTime) {
        fields.push(("快门".into(), v));
    }
    if let Some(v) = field(exif, Tag::PhotographicSensitivity)
        .or_else(|| field(exif, Tag::ISOSpeed))
        .or_else(|| numeric_first(exif, Tag::StandardOutputSensitivity))
        .or_else(|| numeric_first(exif, Tag::RecommendedExposureIndex))
    {
        fields.push(("ISO".into(), v.trim().trim_end_matches(" ISO").to_string()));
    }
    if let Some(v) = field(exif, Tag::DateTimeOriginal)
        .or_else(|| field(exif, Tag::DateTimeDigitized))
        .or_else(|| field(exif, Tag::DateTime))
    {
        fields.push(("拍摄时间".into(), v));
    }
    if let Some(v) = field(exif, Tag::Software) {
        fields.push(("软件".into(), v));
    }
    if let Some(v) = field(exif, Tag::Artist) {
        fields.push(("作者".into(), v));
    }
    if let Some(v) = field(exif, Tag::ImageDescription) {
        fields.push(("描述".into(), truncate_chars(v, 160)));
    }

    // 未在上方命名的其他常见信息（例如相机序列号/版权）保持简短。
    for (label, tag) in [
        ("版权", Tag::Copyright),
        ("机身序列号", Tag::BodySerialNumber),
    ] {
        if let Some(v) = field(exif, tag) {
            fields.push((label.into(), truncate_chars(v, 80)));
        }
    }
    fields
}

fn field(exif: &Exif, tag: Tag) -> Option<String> {
    let f = exif.get_field(tag, In::PRIMARY)?;
    let text = f.display_value().with_unit(exif).to_string();
    let text = text.trim().trim_matches('"').trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn numeric_first(exif: &Exif, tag: Tag) -> Option<String> {
    let f = exif.get_field(tag, In::PRIMARY)?;
    match &f.value {
        Value::Short(v) => v.first().map(|x| x.to_string()),
        Value::Long(v) => v.first().map(|x| x.to_string()),
        Value::Rational(v) => v.first().map(|x| format!("{}", x.to_f64())),
        _ => None,
    }
}

fn numeric_u32(exif: &Exif, tag: Tag) -> Option<u32> {
    let f = exif.get_field(tag, In::PRIMARY)?;
    match &f.value {
        Value::Short(v) => v.first().map(|x| *x as u32),
        Value::Long(v) => v.first().copied(),
        _ => None,
    }
}

fn join_camera(make: Option<String>, model: Option<String>) -> Option<String> {
    match (make, model) {
        (Some(a), Some(b)) => {
            let make_first = a.split_whitespace().next().unwrap_or(&a).to_lowercase();
            if b.to_lowercase().contains(&make_first) {
                Some(b)
            } else {
                Some(format!("{a} {b}"))
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn truncate_chars(mut s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    s = s.chars().take(max.saturating_sub(1)).collect();
    s.push('…');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_unknown_bytes_return_metadata_without_panicking() {
        let empty = read_bytes(&[]);
        assert!(!empty.has_exif);
        assert!(empty.fields.is_empty());
        let junk = read_bytes(b"not an image at all");
        assert!(!junk.has_exif);
        assert_eq!(junk.file_size, Some(b"not an image at all".len() as u64));
    }

    #[test]
    fn camera_join_avoids_duplicating_make() {
        assert_eq!(
            join_camera(Some("Canon".into()), Some("Canon EOS R5".into())).as_deref(),
            Some("Canon EOS R5")
        );
        assert_eq!(
            join_camera(Some("NIKON CORPORATION".into()), Some("NIKON D850".into())).as_deref(),
            Some("NIKON D850")
        );
        assert_eq!(
            join_camera(Some("Apple".into()), Some("iPhone 15 Pro".into())).as_deref(),
            Some("Apple iPhone 15 Pro")
        );
    }

    #[test]
    fn byte_formatting_is_human_readable() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2.0 KB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024), "3.00 MB");
    }

    #[test]
    fn long_description_is_truncated() {
        let s = "啊".repeat(200);
        let out = truncate_chars(s, 20);
        assert_eq!(out.chars().count(), 20);
        assert!(out.ends_with('…'));
    }
}

/// 人类可读的文件大小（信息面板用）。
pub fn fmt_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
