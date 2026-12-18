//! `node:path.win32` 的函数级移植（与 [`super::posix`] 同为唯一实现，见 `docs/wiki/reference/ARCHITECTURE.md` §4.9 / §8 第 23 条）。
//!
//! 逐函数对齐 Node 的 `lib/path.js`（Node 26）：盘符（`C:`）、UNC（`\\server\share`）、设备路径
//! （`\\.\`、`\\?\`）、盘符相对路径（`C:foo`）、保留设备名（`CON`/`COM1`/…，含 CVE-2024-36139 的
//! `.\` 前缀规则）、大小写保留（比较用 lowercase）、`/` 与 `\` 都接受为分隔符。
//!
//! **运行平台**：`resolve` 的 cwd 回落与 Node 的 `isWindows` 分支一致（Linux 上把 cwd 的 `/` 换成 `\`），
//! 用 `cfg!(windows)` 表达。
//!
//! # 这个文件解决什么问题
//!
//! Rust 的 `std::path` 面向宿主平台，不提供 JS `path.win32` 的纯字符串语义：`normalize` 的 `..`
//! 折叠、盘符相对路径（`C:foo`）、尾随分隔符保留、`//` 折叠，以及用 `.\` 前缀阻止结果被 Windows
//! 当作绝对路径。这里按 Node 的算法逐函数移植，目标是同一输入得到逐字节相同的字符串；已知
//! 例外是 [`relative_with_cwd`] 在截取落在代理对中间时用 U+FFFD 替代 Node 的孤立代理项
//! （Rust 的 `String` 无法表示，详见该函数文档）。
//!
//! # 在系统中的位置
//!
//! 调用方：`env::node` 的平台分派（`cfg!(windows)` 时选 win32）、`env::node_watch` 的相对路径
//! 计算，以及 `kiana_tools::remote` 的 `PathFlavor::Win32`（远端 daemon 是 Windows 时）。黄金测试
//! `path/mod.rs` 的 `golden` 用 `tests/fixtures/path_corpus.json`（Node 26 生成）逐例对拍。
//!
//! # 主要流程：根匹配
//!
//! `resolve` 与 `normalize` 的根匹配结构相近（`normalize` 多一个保留设备名分支，见下）：
//! 先确定 `device`（盘符 `C:` 或 UNC `\\server\share`）、根长度 `root_end` 与 `is_absolute`，
//! 再把剩余尾部交给 `posix::normalize_string`（分隔符换成 `\`）折叠 `.`/`..`。根的形式按
//! 优先级是：
//! 1. 单字符分隔符（`resolve` 视为根；`normalize` 直接返回 `\`）；
//! 2. 前两个字节都是分隔符：`\\server\share` 是 UNC 设备；`\\.\`/`\\?\` 是设备命名空间，
//!    根固定占 4 字节，`normalize` 还会把紧随其后的保留设备名（如 `\\?\CON:`）整段并入设备；
//! 3. `[A-Za-z]:`：盘符；第三个字节是分隔符才是绝对路径，否则是盘符相对（`C:foo`）；
//! 4. 非分隔符开头且冒号前是保留设备名（**仅 `normalize`**，如 `CON:`、`COM1:`）：名字连同
//!    冒号作为 `device`，根长为冒号 + 1；`resolve` 没有这一分支，同样输入按相对尾部处理；
//! 5. 其余：没有设备，根长为 0。
//!
//! `dirname` 只对 UNC/盘符两种前缀做简化扫描（不构造 `device` 字符串），`basename` 只跳过
//! 两字节盘符；两者都不折叠 `..`。
//!
//! # 重要约束
//!
//! - **输出由语料锁定，不是"大致兼容"**：语料覆盖尾随 `\`、`.\` 前缀、`CON:` 等
//!   保留设备名的输出，改动任何分支前先核对 corpus。已知例外：`relative` 在代理对中间截断时
//!   用 U+FFFD 顶替 Node 的孤立代理项（Rust 的 `String` 无法表示），见 [`relative_with_cwd`]。
//! - 输入按 UTF-8 字节扫描。大部分判定只比较 `\`、`/`、`:` 与 ASCII 字母，切片点落在
//!   分隔符或字符串两端；`basename` 的后缀比较逐字节进行，`relative` 则按 UTF-16 码元比较、
//!   最后用 `utf16_slice` 换算回字节下标。
//! - 除默认包装 `resolve_string` / `relative` 读取一次进程 cwd、以及解析盘符相对路径时
//!   查询一次同名环境变量（`=C:`）外，全部是纯字符串运算：不检查路径是否存在、不解析符号
//!   链接。
//! - `resolve_string_with_cwd` 与 `relative_with_cwd` 要求 `cwd` 非空：`cwd` 为空时，相对
//!   参数、无盘符的根相对参数（如 `\a`）、以及 `=C:` 未设置时的盘符相对参数（如 `C:a`）都会
//!   让根匹配索引 `path.as_bytes()[0]` 而 panic；带设备的绝对路径（`C:\a`、UNC）会在扫描中
//!   提前 `break`，`parts` 为空时走开头的快路径直接返回，这两类不受影响。默认包装
//!   `resolve_string` / `relative` 用 `win32_cwd()`（失败回退 `\`），直接调用 `*_with_cwd`
//!   的代码需自行保证。

mod normalize;
mod relative;
mod resolve;

pub use normalize::normalize;
pub use relative::{relative, relative_with_cwd};
pub use resolve::{resolve, resolve_string, resolve_string_with_cwd};

/// `path.win32.sep`。
pub const SEP: char = '\\';

const CHAR_FORWARD_SLASH: u8 = b'/';
const CHAR_BACKWARD_SLASH: u8 = b'\\';
const CHAR_COLON: u8 = b':';

/// Node 的 `isPathSeparator`：Windows 上 `/` 与 `\` 都算分隔符（非 ASCII 字节不会命中）。
fn is_path_separator(code: u8) -> bool {
    code == CHAR_FORWARD_SLASH || code == CHAR_BACKWARD_SLASH
}

/// Node 的 `isWindowsDeviceRoot`：盘符只认 ASCII 字母，`é:`、`_:` 都不是设备根。
fn is_windows_device_root(code: u8) -> bool {
    code.is_ascii_uppercase() || code.is_ascii_lowercase()
}

/// 扫描双分隔符后的 server 与 share；结果含 share 末尾字节下标。
fn unc_root(path: &str) -> Option<(&str, &str, usize)> {
    let server_end = 2 + path[2..].bytes().position(is_path_separator)?;
    if server_end == 2 {
        return None;
    }
    let share_start = server_end
        + path[server_end..]
            .bytes()
            .position(|byte| !is_path_separator(byte))?;
    let share_end = path[share_start..]
        .bytes()
        .position(is_path_separator)
        .map_or(path.len(), |offset| share_start + offset);
    Some((
        &path[2..server_end],
        &path[share_start..share_end],
        share_end,
    ))
}

/// Node 的 `WINDOWS_RESERVED_NAMES`。
const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

/// `String.prototype.slice(0, end)` 的等价物（`end` 为负时从末尾计数）。
///
/// 按字节取前缀后再退到 UTF-8 字符边界，保证返回的 `&str` 合法；`end` 超出长度时夹紧。
/// `is_windows_reserved_name` 依赖负 `end` 的 JS `slice(0, -1)` 语义。
fn slice_to(path: &str, end: isize) -> &str {
    let len = path.len() as isize;
    let end = if end < 0 {
        (len + end).max(0)
    } else {
        end.min(len)
    } as usize;
    let mut end = end.min(path.len());
    while end > 0 && !path.is_char_boundary(end) {
        end -= 1;
    }
    &path[..end]
}

/// Node 的 `isWindowsReservedName(path, colonIndex)`。
///
/// 取 `path[..colon_index]` 大写后与保留名表比较（大小写不敏感）。注意 `colon_index < 0` 时
/// `slice_to` 按 JS 负索引语义从末尾计数：例如 `CONx` 会截成 `CON` 而命中，这不是笔误，
/// 改前先对照 Node 的输出。
fn is_windows_reserved_name(path: &str, colon_index: isize) -> bool {
    let device_part = slice_to(path, colon_index).to_uppercase();
    WINDOWS_RESERVED_NAMES.contains(&device_part.as_str())
}

/// 进程当前目录；取不到时回退到根 `\`。
///
/// Node 的 `process.cwd()` 在这种情况会抛错，Rust 侧没有异常通道，而错误模型不允许用 panic
/// 表达环境失败（与 `posix` 侧回退 `/` 同理），因此返回一个仍然绝对、归一化结果确定的值。
fn win32_cwd() -> String {
    match std::env::current_dir() {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(_) => "\\".to_owned(),
    }
}

/// `path.win32.isAbsolute(path)`：`\`、`/`、`C:\`、`C:/`、`\\server`。
///
/// 只看前三个字节，不访问文件系统：`C:`/`C:a` 是盘符相对路径，返回 `false`；根相对 `\a` 与
/// UNC 前缀 `\\server` 返回 `true`（不论路径是否存在）。
pub fn is_absolute(path: &str) -> bool {
    let len = path.len();
    if len == 0 {
        return false;
    }
    let code = path.as_bytes()[0];
    is_path_separator(code)
        || (len > 2
            && is_windows_device_root(code)
            && path.as_bytes()[1] == CHAR_COLON
            && is_path_separator(path.as_bytes()[2]))
}

/// `path.win32.join(...parts)`。
///
/// 空 `parts` 或全为空串时返回 `.`；空串参数被忽略。非空段先用 `\` 拼起来，然后：
/// 1. 若开头有多个分隔符且首段不是 UNC（`//server`），只留一个 `\`，否则 `normalize` 会把
///    普通拼接误当成 UNC 根；
/// 2. 任一分段的冒号前缀是保留设备名（`CON:` 等）时**跳过**归一化，只把 `/` 换成 `\` 后
///    返回；
/// 3. 其余情况交给 [`normalize`] 折叠 `.`/`..`。
///
/// 不访问文件系统；也不做绝对化——中间出现绝对段不会清空前面的段（那是 [`resolve()`] 的职责）。
pub fn join(parts: &[&str]) -> String {
    if parts.is_empty() {
        return ".".to_owned();
    }
    let non_empty: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|part| !part.is_empty())
        .collect();
    if non_empty.is_empty() {
        return ".".to_owned();
    }
    let first_part = non_empty[0];
    let mut joined = non_empty.join("\\");

    // 统计开头连续的分隔符。首段若形如 `//server`（第三个字节不是分隔符）就是真正的 UNC，
    // 原样保留；否则拼接后要把多余的前导分隔符折成一个，避免 normalize 误判成 UNC。
    let mut needs_replace = true;
    let mut slash_count = 0usize;
    if is_path_separator(first_part.as_bytes()[0]) {
        slash_count += 1;
        let first_len = first_part.len();
        if first_len > 1 && is_path_separator(first_part.as_bytes()[1]) {
            slash_count += 1;
            if first_len > 2 {
                if is_path_separator(first_part.as_bytes()[2]) {
                    slash_count += 1;
                } else {
                    // 第一部分本身就是 UNC 路径。
                    needs_replace = false;
                }
            }
        }
    }
    if needs_replace {
        while slash_count < joined.len() && is_path_separator(joined.as_bytes()[slash_count]) {
            slash_count += 1;
        }
        if slash_count >= 2 {
            joined = format!("\\{}", &joined[slash_count..]);
        }
    }

    // 设备保留名在场时跳过归一化。
    // 把 joined 按单个 `\` 切成段（连续分隔符跳过），逐段检查冒号前的名字。
    let mut parts_vec: Vec<&str> = Vec::new();
    let joined_bytes = joined.as_bytes();
    let mut part_start: Option<usize> = None;
    let mut index = 0usize;
    while index < joined_bytes.len() {
        if joined_bytes[index] == CHAR_BACKWARD_SLASH {
            if let Some(start) = part_start {
                parts_vec.push(&joined[start..index]);
            }
            part_start = None;
            while index + 1 < joined_bytes.len() && joined_bytes[index + 1] == CHAR_BACKWARD_SLASH {
                index += 1;
            }
        } else if part_start.is_none() {
            part_start = Some(index);
        }
        index += 1;
    }
    if let Some(start) = part_start {
        parts_vec.push(&joined[start..]);
    }

    let has_reserved = parts_vec.iter().any(|part| {
        part.find(':')
            .map(|colon| is_windows_reserved_name(part, colon as isize))
            .unwrap_or(false)
    });
    // 任一段命中保留设备名就不能交给 normalize：normalize 会把 `CON:` 当设备并输出
    // `.\CON:.`，而 join 的语义是普通拼接（corpus 锁定 `join("CON:", "b") == "CON:\b"`）。
    if has_reserved {
        return joined.replace('/', "\\");
    }
    normalize(&joined)
}

/// `path.win32.dirname(path)`。
///
/// 返回最后一个分隔符之前的部分，忽略尾随分隔符；没有父目录时返回 `.`。盘符与 UNC 前缀会被
/// 当成根：`C:`/`C:\` 原样保留，`\\server\share`（只有共享名）整体返回，带剩余部分的 UNC
/// 取到 `share` 后的分隔符（`\\server\share\a` → `\\server\share\`）。根相对的 `\foo` /
/// `/foo` 则返回那个分隔符本身。
///
/// 不折叠 `.`/`..`（`dirname("a/../b")` 是 `a/..`）。空串返回 `.`；单字符分隔符原样返回
/// （`/` 保持 `/`，不会被改写成 `\`）。
pub fn dirname(path: &str) -> String {
    let len = path.len();
    if len == 0 {
        return ".".to_owned();
    }
    let mut root_end: isize = -1;
    let mut offset = 0usize;
    let code = path.as_bytes()[0];

    // 单字符：分隔符原样返回，其它字符没有父目录。
    if len == 1 {
        return if is_path_separator(code) {
            path.to_owned()
        } else {
            ".".to_owned()
        };
    }

    if is_path_separator(code) {
        root_end = 1;
        offset = 1;
        if is_path_separator(path.as_bytes()[1]) {
            // UNC 根 `\\server\share`：server 与 share 都要非空；只有共享名时整体返回，
            // 带剩余部分时根包含 share 后的分隔符。
            let mut j = 2usize;
            let mut last = j;
            while j < len && !is_path_separator(path.as_bytes()[j]) {
                j += 1;
            }
            if j < len && j != last {
                last = j;
                while j < len && is_path_separator(path.as_bytes()[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_path_separator(path.as_bytes()[j]) {
                        j += 1;
                    }
                    if j == len {
                        // 只有 UNC 根。
                        return path.to_owned();
                    }
                    if j != last {
                        // 带剩余部分的 UNC 根：偏移 1 把 UNC 根后的分隔符也算作根。
                        root_end = j as isize + 1;
                        offset = j + 1;
                    }
                }
            }
        }
    } else if is_windows_device_root(code) && path.as_bytes()[1] == CHAR_COLON {
        // 盘符根 `C:` 或 `C:\`：offset 跳过盘符，使扫描不会把盘符后的分隔符当成可截断点。
        root_end = if len > 2 && is_path_separator(path.as_bytes()[2]) {
            3
        } else {
            2
        };
        offset = root_end as usize;
    }

    // 从末尾向前找最后一个"前面不是分隔符"的分隔符，即最后一段的起点；连续分隔符被跳过。
    let mut end: isize = -1;
    let mut matched_slash = true;
    let mut i = len as isize - 1;
    while i >= offset as isize {
        if is_path_separator(path.as_bytes()[i as usize]) {
            if !matched_slash {
                end = i;
                break;
            }
        } else {
            matched_slash = false;
        }
        i -= 1;
    }

    // 没找到可截断的分隔符：有根就返回根（`C:`、`C:\`、`\\server\share\`），否则 `.`。
    if end == -1 {
        if root_end == -1 {
            return ".".to_owned();
        }
        end = root_end;
    }
    path[..end as usize].to_owned()
}

/// `path.win32.basename(path, ext?)`。
///
/// 返回最后一段（忽略尾随分隔符）；盘符前缀会被跳过，因此 `basename("C:")` 是空串。
/// `ext` 非空且其 UTF-16 码元数不超过路径时，从尾部逐字节比较并剥离一次：
/// 比较区分大小写（`a.TXT` + `.txt` 不剥离），只影响结尾（`a.html.html` + `.html` →
/// `a.html`）。空路径返回空串；不带可剥离后缀时，只有分隔符/盘符的路径也返回空串。
pub fn basename(path: &str, ext: Option<&str>) -> String {
    let mut start = 0usize;
    let mut end: isize = -1;
    let mut matched_slash = true;

    // 跳过盘符，避免把其后的分隔符当成多余尾随分隔符。
    if path.len() >= 2
        && is_windows_device_root(path.as_bytes()[0])
        && path.as_bytes()[1] == CHAR_COLON
    {
        start = 2;
    }

    // 对应 Node 的 `ext && suffix.length <= path.length`；这里按 UTF-16 码元长度筛选，
    // 与 JS 的 `length` 对齐。
    if let Some(suffix) = ext
        && !suffix.is_empty()
        && suffix.encode_utf16().count() <= path.encode_utf16().count()
    {
        // 整个路径恰好等于后缀：返回空串。
        if suffix == path {
            return String::new();
        }
        let mut ext_idx = suffix.len() as isize - 1;
        let mut first_non_slash_end: isize = -1;
        let mut i = path.len() as isize - 1;
        // 从尾部逐字节回退后缀；一旦不匹配就停止剥离。`first_non_slash_end` 记录最后一段
        // 的末尾（跳过尾随分隔符），作为放弃剥离时的 `end`。
        while i >= start as isize {
            let code = path.as_bytes()[i as usize];
            if is_path_separator(code) {
                if !matched_slash {
                    start = i as usize + 1;
                    break;
                }
            } else {
                if first_non_slash_end == -1 {
                    matched_slash = false;
                    first_non_slash_end = i + 1;
                }
                if ext_idx >= 0 {
                    if code == suffix.as_bytes()[ext_idx as usize] {
                        ext_idx -= 1;
                        if ext_idx == -1 {
                            end = i;
                        }
                    } else {
                        ext_idx = -1;
                        end = first_non_slash_end;
                    }
                }
            }
            i -= 1;
        }
        // 最后一段恰好等于后缀（如 `C:.html` + `.html`）：退回完整最后一段，而不是空串。
        if start as isize == end {
            end = first_non_slash_end;
        } else if end == -1 {
            end = path.len() as isize;
        }
        return path[start..end as usize].to_owned();
    }
    // 没有可剥离的后缀：从末尾跳过连续分隔符，定位最后一段的起点。
    let mut i = path.len() as isize - 1;
    while i >= start as isize {
        if is_path_separator(path.as_bytes()[i as usize]) {
            if !matched_slash {
                start = i as usize + 1;
                break;
            }
        } else if end == -1 {
            matched_slash = false;
            end = i + 1;
        }
        i -= 1;
    }
    // 整个路径没有非分隔字符（如 `/`、`C:\`）：basename 为空。
    if end == -1 {
        return String::new();
    }
    path[start..end as usize].to_owned()
}

#[cfg(test)]
mod tests {
    //! 主要公开函数的代表性样例：空串、根、UNC、`..`、尾随分隔符与后缀剥离。
    //! `resolve` 系列（`resolve`、`resolve_string`、`resolve_string_with_cwd`）没有这里的
    //! 样例，只由 `path/mod.rs` 的 `golden` 测试（`tests/fixtures/path_corpus.json`）覆盖；
    //! 其余函数与 Node 的完整对拍也在该测试中。

    use super::*;

    #[test]
    fn normalize_examples() {
        assert_eq!(normalize(""), ".");
        assert_eq!(normalize("\\"), "\\");
        assert_eq!(normalize("/"), "\\");
        assert_eq!(normalize("a//b"), "a\\b");
        assert_eq!(normalize("C:\\a\\..\\b"), "C:\\b");
        assert_eq!(normalize("C:"), "C:.");
        assert_eq!(normalize("C:\\"), "C:\\");
        assert_eq!(normalize("C:a"), "C:a");
        assert_eq!(normalize("//server/share"), "\\\\server\\share\\");
        assert_eq!(normalize("//server/share/"), "\\\\server\\share\\");
        assert_eq!(normalize("//server/share/a"), "\\\\server\\share\\a");
        assert_eq!(normalize("\\\\server\\share\\a"), "\\\\server\\share\\a");
    }

    #[test]
    fn is_absolute_examples() {
        assert!(is_absolute("C:\\a"));
        assert!(is_absolute("C:/a"));
        assert!(is_absolute("\\\\server"));
        assert!(is_absolute("\\a"));
        assert!(!is_absolute("C:"));
        assert!(!is_absolute("C:a"));
        assert!(!is_absolute("a"));
        assert!(!is_absolute(""));
    }

    #[test]
    fn dirname_examples() {
        assert_eq!(dirname(""), ".");
        assert_eq!(dirname("/"), "/");
        assert_eq!(dirname("\\"), "\\");
        assert_eq!(dirname("C:\\a\\b"), "C:\\a");
        assert_eq!(dirname("C:\\a"), "C:\\");
        assert_eq!(dirname("C:"), "C:");
        assert_eq!(dirname("C:a"), "C:");
        assert_eq!(dirname("a"), ".");
        assert_eq!(dirname("C:\\a\\b\\"), "C:\\a");
    }

    #[test]
    fn basename_examples() {
        assert_eq!(basename("C:\\a\\b", None), "b");
        assert_eq!(basename("C:\\a\\b\\", None), "b");
        assert_eq!(basename("C:", None), "");
        assert_eq!(basename("C:\\", None), "");
        assert_eq!(basename("a.html", Some(".html")), "a");
        assert_eq!(basename("C:\\a.html", Some(".html")), "a");
        assert_eq!(basename("a.html", Some(".htm")), "a.html");
    }

    #[test]
    fn join_examples() {
        assert_eq!(join(&[]), ".");
        assert_eq!(join(&["a", "b"]), "a\\b");
        assert_eq!(join(&["a", "", "b"]), "a\\b");
        assert_eq!(join(&["//server", "share"]), "\\\\server\\share\\");
        assert_eq!(join(&["C:\\a", "..", "b"]), "C:\\b");
    }

    #[test]
    fn relative_examples() {
        assert_eq!(relative("C:\\a\\b", "C:\\a\\c"), "..\\c");
        assert_eq!(relative("C:\\a", "C:\\a"), "");
        assert_eq!(relative("C:\\a\\b", "C:\\a\\b"), "");
        assert_eq!(relative("C:\\", "C:\\a"), "a");
        assert_eq!(relative("C:\\a", "C:\\"), "..");
    }
}
