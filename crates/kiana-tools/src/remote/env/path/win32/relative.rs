use super::{CHAR_BACKWARD_SLASH, resolve_string_with_cwd, win32_cwd};

/// `path.win32.relative(from, to)`。
///
/// 使用进程 cwd 与编译目标平台（`cfg!(windows)`）；cwd 取不到时由 `win32_cwd` 回退 `\`。
pub fn relative(from: &str, to: &str) -> String {
    relative_with_cwd(from, to, &win32_cwd(), cfg!(windows))
}

/// [`relative`]，但 cwd 与 `isWindows` 由调用方给出（黄金测试用）。
///
/// 两侧先各自 [`resolve_string_with_cwd`] 解析后比较。默认包装的 `cwd` 来自 `win32_cwd()`
/// （绝对路径），因此相对参数通常解析成绝对路径，`cwd` 参与比较；直接传相对 `cwd` 时两侧
/// 结果可能仍是相对路径（例如 `cwd` 为 `foo` 时 `a`、`b` 分别解析为 `foo\a`、`foo\b`），
/// 比较结果不再有保证。`from`/`to` 本身是带设备的绝对路径时，该侧的 resolve 会提前
/// `break`，不依赖 `cwd`。
///
/// 约束：`cwd` 应为绝对路径；某一侧本身是带设备的绝对路径时，该侧不依赖 `cwd`（另一侧仍
/// 按上述规则参与解析）。解析后相等（包括仅大小写不同）返回空串。两侧没有任何公共分隔符
/// （典型是不同盘符）时返回 `to` 的解析结果，例如 `C:\a` 对 `D:\a` 得到 `D:\a`。
///
/// 比较分两条路径：
/// - 常规路径：按 UTF-16 码元逐位比较（Windows 路径不区分大小写），记住最后一个公共 `\`
///   的位置，前面用 `..` 逐级回退、后面接 `to` 的原始段；`i == 2` 的设备根特判依赖码元下标。
/// - `to_lowercase()` 改变 UTF-16 长度时：退回按 `\` 切段、逐段比较的简化实现。
///
/// 返回值保留 `to` 一侧的原始大小写。截取落在代理对中间时 `utf16_slice` 会用 U+FFFD 顶替
/// （Node 产生孤立代理项，Rust 的 `String` 无法表示），这是表示能力导致的差异。
///
/// # Panics
///
/// `from == to` 在解析前直接返回空串，`cwd` 为空也不会 panic。除此之外，`cwd` 为空时，
/// 相对路径、无盘符的根相对 `\a`、以及 `=C:` 未设置时的盘符相对 `C:a`，只要出现在 `from`
/// 或 `to` 任一侧，就会让该侧的 [`resolve_string_with_cwd`] panic（判定条件与该函数相同）；
/// 带设备的绝对路径（`C:\a`、UNC）那一侧会提前 `break`，不受影响。
pub fn relative_with_cwd(from: &str, to: &str, cwd: &str, is_windows: bool) -> String {
    if from == to {
        return String::new();
    }
    // 先解析成绝对、归一化后的形式；后续比较都基于它们，但返回时用 `to_orig` 的原文以保留
    // 大小写。
    let from_orig = resolve_string_with_cwd(&[from], cwd, is_windows);
    let to_orig = resolve_string_with_cwd(&[to], cwd, is_windows);
    if from_orig == to_orig {
        return String::new();
    }
    let from_lower = from_orig.to_lowercase();
    let to_lower = to_orig.to_lowercase();
    if from_lower == to_lower {
        return String::new();
    }

    // Node 的 `String#length` 是 UTF-16 码元数；astral 字符占两个码元。
    // 这里对应 Node 的 `fromOrig.length !== fromOrig.toLowerCase().length`：小写化改变了
    // UTF-16 长度时，码元下标无法与原文一一对应，只能走下面的分段回退实现。
    if from_orig.encode_utf16().count() != from_lower.encode_utf16().count()
        || to_orig.encode_utf16().count() != to_lower.encode_utf16().count()
    {
        return relative_by_segment(&from_orig, &to_orig);
    }

    // 该分支在 UTF-16 码元上工作（`i === 2` 的“设备根”判断依赖码元计数），
    // 因此比较与下标都使用 u16 序列；写回 `to_orig` 时再换算成字节下标。
    let from_units: Vec<u16> = from_lower.encode_utf16().collect();
    let to_units: Vec<u16> = to_lower.encode_utf16().collect();
    let backslash = CHAR_BACKWARD_SLASH as u16;

    let (from_start, from_end) = trim_separators(&from_units, backslash);
    let from_len = from_end - from_start;
    let (to_start, to_end) = trim_separators(&to_units, backslash);
    let to_len = to_end - to_start;

    let length = from_len.min(to_len);
    let mut last_common_sep: isize = -1;
    let mut i = 0usize;
    while i < length {
        let from_code = from_units[from_start + i];
        if from_code != to_units[to_start + i] {
            break;
        } else if from_code == backslash {
            last_common_sep = i as isize;
        }
        i += 1;
    }

    if i != length {
        // 在第一个公共分隔符之前就不匹配：返回原始 `to`。
        if last_common_sep == -1 {
            return to_orig;
        }
    } else {
        if to_len > length {
            if to_units.get(to_start + i) == Some(&backslash) {
                // `from` 是 `to` 的精确基路径。
                return utf16_slice(&to_orig, to_start + i + 1, to_units.len());
            }
            if i == 2 {
                // `from` 是设备根。
                return utf16_slice(&to_orig, to_start + i, to_units.len());
            }
        }
        if from_len > length {
            if from_units.get(from_start + i) == Some(&backslash) {
                last_common_sep = i as isize;
            } else if i == 2 {
                last_common_sep = 3;
            }
        }
        if last_common_sep == -1 {
            last_common_sep = 0;
        }
    }

    // 每遇到 from 的一个剩余分隔符就输出一级 `..`；`index == from_end` 让最后一段（没有
    // 尾随分隔符）也算一级。
    let mut out = String::new();
    let mut index = (from_start as isize + last_common_sep + 1) as usize;
    while index <= from_end {
        if index == from_end || from_units[index] == backslash {
            if out.is_empty() {
                out.push_str("..");
            } else {
                out.push_str("\\..");
            }
        }
        index += 1;
    }

    // 公共分隔符之后的 `to` 原文保留大小写；out 为空时跳过 `to` 开头的一个 `\`，避免
    // 结果以分隔符开头。
    let to_start = (to_start as isize + last_common_sep) as usize;
    if !out.is_empty() {
        return format!("{out}{}", utf16_slice(&to_orig, to_start, to_end));
    }
    let mut to_start = to_start;
    if to_units.get(to_start) == Some(&backslash) {
        to_start += 1;
    }
    utf16_slice(&to_orig, to_start, to_end)
}

fn trim_separators(units: &[u16], separator: u16) -> (usize, usize) {
    let mut start = 0;
    while start < units.len() && units[start] == separator {
        start += 1;
    }
    // 尾随反斜杠只出现在 UNC 根；保留至少一个非前导码元。
    let mut end = units.len();
    while end > start + 1 && units[end - 1] == separator {
        end -= 1;
    }
    (start, end)
}

fn relative_by_segment(from_orig: &str, to_orig: &str) -> String {
    // 回退实现：按 `\` 切段、逐段做大小写不敏感比较；resolved 路径若以分隔符结尾
    // （UNC 根）会多出一个空段，先去掉。
    let mut from_split: Vec<&str> = from_orig.split('\\').collect();
    let mut to_split: Vec<&str> = to_orig.split('\\').collect();
    if from_split.last() == Some(&"") {
        from_split.pop();
    }
    if to_split.last() == Some(&"") {
        to_split.pop();
    }
    let from_len = from_split.len();
    let to_len = to_split.len();
    let length = from_len.min(to_len);
    let mut i = 0usize;
    while i < length {
        if from_split[i].to_lowercase() != to_split[i].to_lowercase() {
            break;
        }
        i += 1;
    }
    // 第一段就不同（典型是不同盘符）：没有公共根，直接返回 `to` 的解析结果。
    if i == 0 {
        return to_orig.to_owned();
    } else if i == length {
        // 一方是另一方的前缀：`to` 更长就返回剩余段；`from` 更长就按剩余层数输出 `..`。
        if to_len > length {
            return to_split[i..].join("\\");
        }
        if from_len > length {
            return format!("{}{}", "..\\".repeat(from_len - 1 - i), "..");
        }
        return String::new();
    }
    format!(
        "{}{}",
        "..\\".repeat(from_len - i),
        to_split[i..].join("\\")
    )
}

/// UTF-16 码元下标对应的字节下标；若该下标切断了代理对则返回 `None`。
///
/// `unit_index` 恰好等于码元总数时返回 `s.len()`，超出时返回 `None`。
fn byte_offset_for_utf16_index(s: &str, unit_index: usize) -> Option<usize> {
    let mut units = 0usize;
    for (byte_index, ch) in s.char_indices() {
        if units == unit_index {
            return Some(byte_index);
        }
        units += ch.len_utf16();
        if units > unit_index {
            return None;
        }
    }
    (units == unit_index).then_some(s.len())
}

/// 按 UTF-16 码元区间截取字符串。切到代理对中间时用 U+FFFD 顶替
/// （Node 会产出孤立代理项，Rust 的 `String` 无法表示）。
///
/// 两个下标都能换算成字节下标且顺序合法时直接按字节切片后复制（不经过 UTF-16 转换）；
/// 否则退回 `from_utf16_lossy`（会把半个代理对替换成 U+FFFD）。只有 `relative` 的码元下标
/// 回写会用到这个函数。
fn utf16_slice(s: &str, start: usize, end: usize) -> String {
    if let (Some(b0), Some(b1)) = (
        byte_offset_for_utf16_index(s, start),
        byte_offset_for_utf16_index(s, end),
    ) && b0 <= b1
    {
        return s[b0..b1].to_owned();
    }
    let units: Vec<u16> = s.encode_utf16().collect();
    let start = start.min(units.len());
    let end = end.min(units.len()).max(start);
    String::from_utf16_lossy(&units[start..end])
}
