//! 压缩包条目的虚拟路径 "<压缩包>|<条目>" 工具。

use super::*;

// ============================================================================
// 压缩包内图片的"虚拟路径"
//
// 压缩包场景下 images 列表仍保留完整路径，但底层使用 Arc 共享路径分配。
// "<压缩包路径>|<包内条目名>" 的虚拟路径。'|' 是 Windows 文件名非法字符，
// 真实路径中绝无可能出现，因此拆分绝无歧义；
// 缓存键、在途集合、当前图判断等全部逻辑无需改动即可复用。
// ============================================================================

pub(crate) const VIRTUAL_SEP: char = '|';

/// 构造虚拟路径：压缩包路径 + '|' + 包内条目名
pub(crate) fn virtual_path(archive: &Path, entry: &str) -> PathBuf {
    PathBuf::from(format!("{}{}{}", archive.display(), VIRTUAL_SEP, entry))
}

/// 拆分虚拟路径：虚拟路径 → Some((压缩包路径, 条目名))；本地文件 → None
pub(crate) fn split_virtual(path: &Path) -> Option<(PathBuf, String)> {
    let s = path.to_string_lossy();
    let (archive, entry) = s.split_once(VIRTUAL_SEP)?;
    if entry.is_empty() {
        return None;
    }
    Some((PathBuf::from(archive), entry.to_string()))
}

/// 虚拟路径对应的真实磁盘路径（压缩包条目 → 压缩包本身；普通路径原样返回）
pub(crate) fn real_path(path: &Path) -> PathBuf {
    match split_virtual(path) {
        Some((archive, _)) => archive,
        None => path.to_path_buf(),
    }
}

/// 状态栏/提示用的显示名：本地文件显示文件名；压缩包条目显示 "包名 › 条目名"
pub(crate) fn display_name(path: &Path) -> String {
    if let Some((archive, entry)) = split_virtual(path) {
        let a = archive
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| archive.display().to_string());
        let e = entry.rsplit(['/', '\\']).next().unwrap_or(&entry);
        format!("{a} › {e}")
    } else {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    }
}
