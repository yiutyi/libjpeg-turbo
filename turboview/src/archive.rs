//! 压缩包图片浏览（ZIP / 7z / RAR）
//!
//! 设计原则（地表最强速度）：
//! - 打开压缩包只读目录/中央目录（ZIP 秒开、7z 只解析头、RAR 走官方 UnRAR DLL 封装），
//!   不整包解压、不落临时文件；
//! - 浏览某一图片时只解压该条目到内存，直接喂 SIMD 解码器，
//!   与本地文件走同一条解码路径（libjpeg-turbo / libdeflate / image crate）；
//! - 条目列表按名称排序，导航 / 随机 / 幻灯片全部限制在压缩包内。

use anyhow::{Context as _, Result};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::natural::natural_cmp;

/// 支持的图片扩展名（目录扫描与压缩包条目过滤共用）
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "bmp", "gif", "webp", "tif", "tiff", "ico", "tga", "pnm", "ppm", "pgm",
    "pbm", "qoi",
];

/// 支持的压缩包扩展名（目录扫描用）
pub const ARCHIVE_EXTENSIONS: &[&str] = &["zip", "7z", "rar"];

/// 单个压缩包条目解压到内存的字节上限（防 zip bomb / 伪造长度字段）。
pub const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// 单个压缩包列出的图片条目数上限（防百万条目拖垮侧边栏/列表内存）。
pub const MAX_IMAGE_ENTRIES: usize = 100_000;

/// 条目名是否安全：拒绝绝对路径、盘符前缀和含 `..` 的路径段。
/// 本程序只把条目解到内存，但仍用统一规则过滤畸形/恶意路径名。
fn is_safe_entry_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('/') || name.starts_with('\\') {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    name.split(['/', '\\']).all(|part| part != "..")
}

/// 带字节上限地读取：超过 `limit` 立即返回错误，而不是先吃满内存。
fn read_capped<R: Read>(reader: &mut R, limit: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .context("读取压缩包条目数据失败")?;
    if buf.len() as u64 > limit {
        anyhow::bail!("压缩包条目解压后超过上限（{} MB）", limit / (1024 * 1024));
    }
    Ok(buf)
}

/// 判断路径是否是受支持的压缩包（按扩展名）
pub fn is_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| matches!(e.as_str(), "zip" | "7z" | "rar"))
}

/// 条目名是否为受支持的图片
fn is_image_name(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    IMAGE_EXTENSIONS.contains(&ext.as_str())
}

/// 压缩包格式
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Zip,
    SevenZ,
    Rar,
}

impl Format {
    fn of(path: &Path) -> Option<Self> {
        match path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
        {
            Some("zip") => Some(Self::Zip),
            Some("7z") => Some(Self::SevenZ),
            Some("rar") => Some(Self::Rar),
            _ => None,
        }
    }
}

/// 列出压缩包内的图片条目名（按名称排序、去重）
pub fn list_images(archive: &Path) -> Result<Vec<String>> {
    let Some(format) = Format::of(archive) else {
        anyhow::bail!("不支持的压缩包格式: {}", archive.display());
    };
    let mut names = match format {
        Format::Zip => list_zip(archive)?,
        Format::SevenZ => list_7z(archive)?,
        Format::Rar => list_rar(archive)?,
    };
    names.sort_unstable_by(|a, b| natural_cmp(a, b).then_with(|| a.cmp(b)));
    names.dedup();
    if names.len() > MAX_IMAGE_ENTRIES {
        names.truncate(MAX_IMAGE_ENTRIES);
    }
    Ok(names)
}

/// 把压缩包内的指定条目解压到内存（只解这一个，零临时文件）
pub fn extract_entry(archive: &Path, name: &str) -> Result<Vec<u8>> {
    let Some(format) = Format::of(archive) else {
        anyhow::bail!("不支持的压缩包格式: {}", archive.display());
    };
    match format {
        Format::Zip => extract_zip(archive, name),
        Format::SevenZ => extract_7z(archive, name),
        Format::Rar => extract_rar(archive, name),
    }
}

// ---------------------------------------------------------------- ZIP

/// 打开 ZIP 归档。
///
/// zip 9 默认的 `ArchiveOffset::Detect` 会从文件头正向**整包扫描** `PK\x01\x02`
/// 签名来定位中央目录（1KB 窗口 + 无缓冲 File ≈ 每 MB 2 次系统调用，21MB 包要 90ms）。
/// 这里先用 `Known(0)` 快速路径——只在 EOCD 声明的偏移处读 4 字节校验签名，
/// 毫秒级；失败（自解压 / 前导垃圾 zip）再回退 Detect 全量探测，保证兼容。
fn open_zip(archive: &Path) -> Result<zip::ZipArchive<std::io::BufReader<File>>> {
    let file = File::open(archive).with_context(|| format!("无法打开 {}", archive.display()))?;
    let fast = zip::ZipArchive::with_config(
        zip::read::Config {
            archive_offset: zip::read::ArchiveOffset::Known(0),
        },
        std::io::BufReader::new(file),
    );
    if let Ok(zip) = fast {
        return Ok(zip);
    }
    let file = File::open(archive).with_context(|| format!("无法打开 {}", archive.display()))?;
    zip::ZipArchive::new(std::io::BufReader::new(file)).context("ZIP 中央目录损坏或不是有效 ZIP")
}

fn list_zip(archive: &Path) -> Result<Vec<String>> {
    // 只读中央目录元数据，巨包也是毫秒级
    let zip = open_zip(archive)?;
    let mut out = Vec::new();
    for i in 0..zip.len() {
        // by_index_data 只读中央目录、不解析本地头：
        // 本地头损坏的 zip（合成/截断样本）依然能列出条目，解压时再按单图报错
        let entry = zip.by_index_data(i).context("读取 ZIP 条目失败")?;
        if entry.is_dir() {
            continue;
        }
        // name() 返回 ZipResult（编码异常的条目直接跳过）
        let Ok(name) = entry.name() else {
            continue;
        };
        let name = name.to_string();
        if is_image_name(&name) && is_safe_entry_name(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

fn extract_zip(archive: &Path, name: &str) -> Result<Vec<u8>> {
    let mut zip = open_zip(archive)?;
    // 先按中央目录元数据确认条目存在（本地头损坏的合成样本也能给出准确提示）
    let mut exists = false;
    for i in 0..zip.len() {
        if let Ok(entry) = zip.by_index_data(i) {
            if let Ok(n) = entry.name() {
                if n == name {
                    exists = true;
                    break;
                }
            }
        }
    }
    if !exists {
        anyhow::bail!("ZIP 中不存在条目 {name}");
    }
    let mut entry = zip
        .by_name(name)
        .with_context(|| format!("解压 ZIP 条目 {name} 失败（条目数据可能损坏）"))?;
    if entry.size() > MAX_ENTRY_BYTES {
        anyhow::bail!(
            "ZIP 条目 {name} 解压后 {} 字节，超过 {} MB 上限",
            entry.size(),
            MAX_ENTRY_BYTES / (1024 * 1024)
        );
    }
    // 不信任中央目录声明的大小：最多读 上限+1 字节，超出即报错。
    read_capped(&mut entry, MAX_ENTRY_BYTES)
        .with_context(|| format!("读取 ZIP 条目 {name} 数据失败"))
}

// ---------------------------------------------------------------- 7z

fn list_7z(archive: &Path) -> Result<Vec<String>> {
    // SevenZReader::open 只解析头部元数据，不解压任何数据流
    let mut reader = sevenz_rust::SevenZReader::open(archive, sevenz_rust::Password::empty())
        .with_context(|| format!("无法打开 7z {}", archive.display()))?;
    let mut out = Vec::new();
    reader
        .for_each_entries(|entry, _| {
            if !entry.is_directory && is_image_name(&entry.name) && is_safe_entry_name(&entry.name)
            {
                out.push(entry.name.clone());
            }
            Ok(true)
        })
        .context("读取 7z 条目列表失败")?;
    Ok(out)
}

fn extract_7z(archive: &Path, name: &str) -> Result<Vec<u8>> {
    let mut reader = sevenz_rust::SevenZReader::open(archive, sevenz_rust::Password::empty())
        .with_context(|| format!("无法打开 7z {}", archive.display()))?;
    let mut found: Option<Vec<u8>> = None;
    let mut limit_error = false;
    reader
        .for_each_entries(|entry, src| {
            if entry.name == name {
                if entry.size > MAX_ENTRY_BYTES {
                    limit_error = true;
                    return Ok(false);
                }
                let mut buf = Vec::new();
                src.take(MAX_ENTRY_BYTES.saturating_add(1))
                    .read_to_end(&mut buf)?;
                if buf.len() as u64 > MAX_ENTRY_BYTES {
                    limit_error = true;
                    return Ok(false);
                }
                found = Some(buf);
                Ok(false) // 命中即停，后续 folder 不再解码
            } else {
                // 关键：跳过的条目也必须排空。7z 可以是 solid 包——同一 folder 内
                // 多个文件共享一条解压流，不排空当前条目，下一条目就会读到错位数据。
                let mut sink = std::io::sink();
                std::io::copy(src, &mut sink)?;
                Ok(true)
            }
        })
        .with_context(|| format!("解压 7z 条目 {name} 失败"))?;
    if limit_error {
        anyhow::bail!(
            "7z 条目 {name} 解压后超过 {} MB 上限",
            MAX_ENTRY_BYTES / (1024 * 1024)
        );
    }
    found.ok_or_else(|| anyhow::anyhow!("7z 中不存在条目 {name}"))
}

// ---------------------------------------------------------------- RAR

fn list_rar(archive: &Path) -> Result<Vec<String>> {
    // List 模式迭代器自动跳过数据流，只读头部，巨包也是毫秒级
    let listing = unrar::Archive::new(archive)
        .open_for_listing()
        .with_context(|| format!("无法打开 RAR {}", archive.display()))?;
    let mut out = Vec::new();
    for item in listing {
        let header = item.context("读取 RAR 条目失败")?;
        let name = header.filename.to_string_lossy();
        if !header.is_directory() && is_image_name(&name) && is_safe_entry_name(&name) {
            out.push(name.into_owned());
        }
    }
    Ok(out)
}

fn extract_rar(archive: &Path, name: &str) -> Result<Vec<u8>> {
    let mut open = unrar::Archive::new(archive)
        .open_for_processing()
        .with_context(|| format!("无法打开 RAR {}", archive.display()))?;
    loop {
        match open.read_header().context("读取 RAR 条目失败")? {
            Some(entry) => {
                if entry.entry().filename.to_string_lossy() == name {
                    if entry.entry().unpacked_size > MAX_ENTRY_BYTES {
                        anyhow::bail!(
                            "RAR 条目 {name} 解压后 {} 字节，超过 {} MB 上限",
                            entry.entry().unpacked_size,
                            MAX_ENTRY_BYTES / (1024 * 1024)
                        );
                    }
                    let (buf, next) = entry.read().context("解压 RAR 条目失败")?;
                    let _ = next;
                    if buf.len() as u64 > MAX_ENTRY_BYTES {
                        anyhow::bail!(
                            "RAR 条目 {name} 解压后超过 {} MB 上限",
                            MAX_ENTRY_BYTES / (1024 * 1024)
                        );
                    }
                    return Ok(buf);
                }
                open = entry.skip().context("跳过 RAR 条目失败")?;
            }
            None => anyhow::bail!("RAR 中不存在条目 {name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn temp_zip_path() -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "turboview-archive-test-{}-{nonce}.zip",
            std::process::id()
        ))
    }

    fn write_zip(entries: &[(&str, &[u8])]) -> std::path::PathBuf {
        let path = temp_zip_path();
        let file = File::create(&path).expect("create zip fixture");
        let mut writer = zip::ZipWriter::new(file);
        for (name, data) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("start zip entry");
            writer.write_all(data).expect("write zip entry");
        }
        writer.finish().expect("finish zip fixture");
        path
    }

    #[test]
    fn archive_extension_detection_is_case_insensitive() {
        assert!(is_archive(Path::new("a.zip")));
        assert!(is_archive(Path::new("A.ZIP")));
        assert!(is_archive(Path::new(r"dir\b.7z")));
        assert!(is_archive(Path::new("c.Rar")));
        assert!(!is_archive(Path::new("d.jpg")));
        assert!(!is_archive(Path::new("zip")));
    }

    #[test]
    fn image_name_filter_is_case_insensitive() {
        assert!(is_image_name("a.JPG"));
        assert!(is_image_name("dir/pic.jpeg"));
        assert!(is_image_name("x.webp"));
        assert!(!is_image_name("notes.txt"));
        assert!(!is_image_name("noext"));
        assert!(!is_image_name(""));
    }

    #[test]
    fn unsafe_entry_names_are_rejected() {
        assert!(is_safe_entry_name("dir/pic.jpg"));
        assert!(is_safe_entry_name("a/b/c.png"));
        assert!(!is_safe_entry_name("../evil.jpg"));
        assert!(!is_safe_entry_name("dir/../../evil.jpg"));
        assert!(!is_safe_entry_name("/abs.png"));
        assert!(!is_safe_entry_name(r"\abs.png"));
        assert!(!is_safe_entry_name("C:/drive.bmp"));
        assert!(!is_safe_entry_name("c:\\drive.bmp"));
        assert!(!is_safe_entry_name(""));
    }

    #[test]
    fn read_capped_accepts_exact_limit_and_rejects_overflow() {
        let exact = vec![7u8; 32];
        let mut cursor = Cursor::new(exact.as_slice());
        assert_eq!(read_capped(&mut cursor, 32).unwrap().len(), 32);

        let oversized = vec![0u8; 33];
        let mut cursor = Cursor::new(oversized.as_slice());
        let err = read_capped(&mut cursor, 32).unwrap_err();
        assert!(
            err.to_string().contains("超过上限"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn list_images_sorts_filters_and_rejects_unsafe_names() {
        let path = write_zip(&[
            ("b.JPG", b"b"),
            ("a.png", b"a"),
            ("page10.png", b"10"),
            ("page2.png", b"2"),
            ("note.txt", b"x"),
            ("../evil.jpg", b"e"),
            ("/abs.gif", b"g"),
            ("C:/drive.bmp", b"d"),
            ("dir/c.webp", b"c"),
        ]);
        let names = list_images(&path).expect("list zip images");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            names,
            vec!["a.png", "b.JPG", "dir/c.webp", "page2.png", "page10.png"]
        );
    }

    #[test]
    fn extract_entry_round_trips_zip_member() {
        let payload = b"hello turboview";
        let path = write_zip(&[("dir/pic.jpg", payload), ("other.txt", b"no")]);
        let bytes = extract_entry(&path, "dir/pic.jpg").expect("extract zip entry");
        assert_eq!(bytes, payload);
        assert!(extract_entry(&path, "missing.jpg").is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unsupported_archive_extension_is_rejected() {
        let err = list_images(Path::new("not-an-archive.txt")).unwrap_err();
        assert!(err.to_string().contains("不支持的压缩包格式"));
        let err = extract_entry(Path::new("not-an-archive.txt"), "a.jpg").unwrap_err();
        assert!(err.to_string().contains("不支持的压缩包格式"));
    }
}
