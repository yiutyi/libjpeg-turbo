//! 自然排序：让 `img2.jpg` 排在 `img10.jpg` 之前。
//!
//! 全应用只使用这里的两条比较规则，保证 `images` 列表排序、二分查找、
//! 侧边栏目录顺序、压缩包条目顺序与预取队列的“有序”假设完全一致。

use std::cmp::Ordering;
use std::path::Path;

/// 大小写不敏感的零分配自然序比较（ASCII 数字按数值比较）。
pub fn natural_cmp(left: &str, right: &str) -> Ordering {
    let lb = left.as_bytes();
    let rb = right.as_bytes();
    let mut i = 0;
    let mut j = 0;

    while i < lb.len() && j < rb.len() {
        let a = lb[i];
        let b = rb[j];
        if a.is_ascii_digit() && b.is_ascii_digit() {
            let start_a = i;
            while i < lb.len() && lb[i].is_ascii_digit() {
                i += 1;
            }
            let start_b = j;
            while j < rb.len() && rb[j].is_ascii_digit() {
                j += 1;
            }
            let num_a = &lb[start_a..i];
            let num_b = &rb[start_b..j];
            let trim_a = trim_leading_zeros(num_a);
            let trim_b = trim_leading_zeros(num_b);

            let cmp = trim_a
                .len()
                .cmp(&trim_b.len())
                .then_with(|| trim_a.cmp(trim_b))
                .then_with(|| num_a.len().cmp(&num_b.len()));
            if cmp != Ordering::Equal {
                return cmp;
            }
            continue;
        }

        if a.is_ascii() && b.is_ascii() {
            let cmp = a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase());
            if cmp != Ordering::Equal {
                return cmp;
            }
            i += 1;
            j += 1;
            continue;
        }

        let Some(ca) = left[i..].chars().next() else {
            break;
        };
        let Some(cb) = right[j..].chars().next() else {
            break;
        };
        let cmp = ca.to_lowercase().cmp(cb.to_lowercase());
        if cmp != Ordering::Equal {
            return cmp;
        }
        i += ca.len_utf8();
        j += cb.len_utf8();
    }

    (lb.len() - i).cmp(&(rb.len() - j))
}

/// 文件/目录/压缩包虚拟路径的统一比较器。
///
/// 按路径组件逐段比较自然序，而不是直接比较整条字符串：这样 `C:\\root\\a.jpg`
/// 与 `C:\\root2\\a.jpg` 仍分属各自目录的连续区间。侧边栏的子树定位与
/// `images` 的增量合并都依赖“同一目录的条目在有序列表中连续”这一性质。
pub fn natural_path_cmp(left: &Path, right: &Path) -> Ordering {
    let mut a = left.components();
    let mut b = right.components();
    loop {
        match (a.next(), b.next()) {
            (Some(ca), Some(cb)) => {
                let sa = ca.as_os_str().to_string_lossy();
                let sb = cb.as_os_str().to_string_lossy();
                let ord = natural_cmp(&sa, &sb).then_with(|| sa.cmp(&sb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => return Ordering::Equal,
        }
    }
}

fn trim_leading_zeros(digits: &[u8]) -> &[u8] {
    let first_non_zero = digits
        .iter()
        .position(|b| *b != b'0')
        .unwrap_or(digits.len());
    &digits[first_non_zero..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn numeric_runs_compare_by_value() {
        assert_eq!(natural_cmp("img2.jpg", "img10.jpg"), Ordering::Less);
        assert_eq!(natural_cmp("img01.jpg", "img1.jpg"), Ordering::Greater);
        assert_eq!(natural_cmp("IMG10.jpg", "img10.jpg"), Ordering::Equal);
        assert_eq!(natural_cmp("page9", "page10"), Ordering::Less);
        assert_eq!(natural_cmp("a1b2", "a1b10"), Ordering::Less);
        assert_eq!(natural_cmp("a", "a"), Ordering::Equal);
    }

    #[test]
    fn path_order_keeps_numeric_directories_together() {
        let a = PathBuf::from(if cfg!(windows) {
            r"C:\pics\dir2\img10.jpg"
        } else {
            "/pics/dir2/img10.jpg"
        });
        let b = PathBuf::from(if cfg!(windows) {
            r"C:\pics\dir2\img2.jpg"
        } else {
            "/pics/dir2/img2.jpg"
        });
        let c = PathBuf::from(if cfg!(windows) {
            r"C:\pics\dir10\img1.jpg"
        } else {
            "/pics/dir10/img1.jpg"
        });
        assert_eq!(natural_path_cmp(&b, &a), Ordering::Less);
        assert_eq!(natural_path_cmp(&a, &c), Ordering::Less);
    }

    #[test]
    fn directory_subtree_stays_contiguous() {
        // root 的所有后代必须排在 root 与 root2 之间，侧边栏前缀定位依赖此性质。
        let root = PathBuf::from("C:/root");
        let child = PathBuf::from("C:/root/img10.jpg");
        let sibling = PathBuf::from("C:/root2/img1.jpg");
        assert_eq!(natural_path_cmp(&root, &child), Ordering::Less);
        assert_eq!(natural_path_cmp(&child, &sibling), Ordering::Less);
    }

    #[test]
    fn ties_are_deterministic_for_distinct_paths() {
        let lower = PathBuf::from("a.jpg");
        let upper = PathBuf::from("A.jpg");
        assert_ne!(natural_path_cmp(&lower, &upper), Ordering::Equal);
        assert_eq!(
            natural_path_cmp(&lower, &upper),
            natural_path_cmp(&upper, &lower).reverse()
        );
    }
}
