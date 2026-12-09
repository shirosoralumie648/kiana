use std::path::PathBuf;

use super::super::posix::normalize_string;
use super::{
    CHAR_BACKWARD_SLASH, CHAR_COLON, is_path_separator, is_windows_device_root, unc_root, win32_cwd,
};

/// `path.win32.resolve(...parts)`；返回 [`PathBuf`] 以匹配骨架冻结的签名。
///
/// 从右往左扫描 `parts`：一旦某段被判定为绝对，它左边的段就不再贡献尾部；带设备的绝对段
/// （`C:\...`、UNC）还会结束扫描（若扫描已处于绝对状态，该段只贡献设备、其尾部被丢弃）。
/// 无设备的绝对段（如 `\foo`）不会结束扫描，盘符由左侧参数或 cwd 提供；只有所有参数都
/// 不是绝对段时才整体以 cwd 为根（盘符相对段 `C:a` 也会用 cwd 或环境变量 `=C:` 补全）。
/// 结果已归一化（`.`/`..` 与分隔符都已折叠）。`PathBuf` 只是包装，**不会**按 Rust 的路径
/// 规则再做处理；除经 `resolve_string` 取一次进程 cwd 外不访问文件系统（因此不解析符号
/// 链接、不检查存在性）。
///
/// 更精确的语义见 [`resolve_string_with_cwd`]。
pub fn resolve(parts: &[&str]) -> PathBuf {
    PathBuf::from(resolve_string(parts))
}

/// [`resolve`] 的字符串形式（供 [relative](super::relative()) 复用）。
///
/// 使用进程 cwd 与编译目标平台的 `cfg!(windows)`；cwd 取不到时由 `win32_cwd` 回退 `\`，
/// 不会 panic。
pub fn resolve_string(parts: &[&str]) -> String {
    resolve_string_with_cwd(parts, &win32_cwd(), cfg!(windows))
}

/// [`resolve_string`]，但 cwd 与 `isWindows` 由调用方给出（等价于 Node 里覆盖 `process.cwd` /
/// 平台；黄金测试用它固定与平台无关的期望值）。
///
/// # 参数
///
/// - `cwd`：没有带设备的绝对段时的根回退——完全相对路径整体接在 `cwd` 下，根相对/盘符
///   相对路径用 `cwd` 补盘符或补全；对应 Node 的 `process.cwd()`；必须非空。
/// - `is_windows`：只影响快路径里是否把 cwd 的 `/` 换成 `\`（Node 的 `isWindows`），**不会**
///   切换成 posix 语义；黄金测试传 `false` 以复现 Linux 上生成的期望值。
///
/// # 结果
///
/// 绝对路径拼成 `device\tail`；`device` 为空但 `is_absolute` 为真时（如根相对路径 `\foo`
/// 配上没有盘符的 cwd）输出 `\tail`。只有相对结果才拼成 `device+tail`；盘符相对参数
/// （`C:a`）会继续用 cwd 补全，例如 `=C:` 未设置、cwd 为 `/cwd` 时 `C:a` 得到 `C:\cwd\a`，
/// 而不是 `C:a`（corpus 中同一分支的 `["C:a", "b/c"]` 结果为 `C:\cwd\a\b\c`，单参数结果由
/// 该分支推得）。结果为空时返回 `.`。所有段最后统一折叠 `.`/`..`。
///
/// # Panics
///
/// `cwd` 为空时，相对路径（如 `["foo"]`）、无盘符的根相对路径（如 `["\a"]`）、以及
/// `=C:` 环境变量未设置时的盘符相对路径（如 `["C:a"]`）都会在根匹配处索引空字符串而 panic；
/// 带设备的绝对路径（`C:\a`、UNC）会提前 `break`，`parts` 为空时走开头的快路径直接返回，
/// 这两类不受影响。直接调用本函数的代码必须保证 `cwd` 非空。
pub fn resolve_string_with_cwd(parts: &[&str], cwd: &str, is_windows: bool) -> String {
    let mut resolved_device = String::new();
    let mut resolved_tail = String::new();
    let mut resolved_absolute = false;

    // 从右往左扫描：一旦某段被判定为绝对，它左边的段就不再贡献尾部；带设备的绝对段会结束
    // 扫描（扫描已在绝对状态时只贡献设备）。无设备的绝对段（`\foo`）不结束扫描，盘符由
    // 左侧参数或 cwd 提供；空参数按 Node 的语义跳过。
    let mut i = parts.len() as isize - 1;
    while i >= -1 {
        let mut path: String;
        if i >= 0 {
            let arg = parts[i as usize];
            if arg.is_empty() {
                i -= 1;
                continue;
            }
            path = arg.to_owned();
        } else if resolved_device.is_empty() {
            path = cwd.to_owned();
            // 快路径（与 Node 相同）：没有参数、或只有一个空/`.` 参数，且 cwd 本身以分隔符
            // 开头时，结果就是 cwd，不必再走根匹配。非 Windows 宿主上把 `/` 换成 `\`。
            let fast = parts.is_empty()
                || (parts.len() == 1
                    && (parts[0].is_empty() || parts[0] == ".")
                    && path
                        .as_bytes()
                        .first()
                        .is_some_and(|code| is_path_separator(*code)));
            if fast {
                if !is_windows {
                    path = path.replace('/', "\\");
                }
                return path;
            }
        } else {
            // Windows 的盘符相对 cwd：`=C:` 环境变量，否则进程 cwd；不匹配该盘符时退回盘符根。
            // 这里的前导 `=` 是环境变量名的一部分（不是比较运算）；取不到时统一走 `_` 分支
            // 用调用方传入的 `cwd`。
            path = match std::env::var(format!("={resolved_device}")) {
                Ok(value) if !value.is_empty() => value,
                _ => cwd.to_owned(),
            };
            let first_two = path.get(0..2).unwrap_or("");
            let third = path.as_bytes().get(2).copied();
            if first_two.to_lowercase() != resolved_device.to_lowercase()
                && third == Some(CHAR_BACKWARD_SLASH)
            {
                path = format!("{resolved_device}\\");
            }
        }

        let (root_end, device, is_absolute) = resolve_root(&path);

        if let Some(device) = device {
            if !resolved_device.is_empty() {
                if device.to_lowercase() != resolved_device.to_lowercase() {
                    // 指向另一个设备，不适用。
                    // 比较不区分大小写；这一段被丢弃，但更左边的参数仍可能属于同一设备。
                    i -= 1;
                    continue;
                }
            } else {
                resolved_device = device;
            }
        }

        // 把当前段（去掉根）压到已解析尾部的左边。`resolved_tail` 始终以 `\` 连接，最后统一
        // 归一化；一旦拿到"带设备的绝对路径"，左边的参数不可能再影响结果，直接结束扫描。
        // 注意"绝对但没有设备"（根相对 `\foo`）不会提前结束：cwd 仍可能补上盘符。
        if resolved_absolute {
            if !resolved_device.is_empty() {
                break;
            }
        } else {
            resolved_tail = format!("{}\\{resolved_tail}", &path[root_end..]);
            resolved_absolute = is_absolute;
            if is_absolute && !resolved_device.is_empty() {
                break;
            }
        }
        i -= 1;
    }

    // 只有结果仍是相对路径时才允许 `..` 越过起点；绝对路径的 `..` 不能越过根。
    let resolved_tail =
        normalize_string(&resolved_tail, !resolved_absolute, '\\', is_path_separator);

    // 绝对值一定有前导 `\`（即使设备为空）；相对值直接拼设备前缀（`C:` + `foo` = `C:foo`），
    // 全空才回退 `.`。
    if resolved_absolute {
        format!("{resolved_device}\\{resolved_tail}")
    } else {
        let result = format!("{resolved_device}{resolved_tail}");
        if result.is_empty() {
            ".".to_owned()
        } else {
            result
        }
    }
}

fn resolve_root(path: &str) -> (usize, Option<String>, bool) {
    let bytes = path.as_bytes();
    let code = bytes[0];
    if is_path_separator(code) {
        if !bytes.get(1).is_some_and(|&byte| is_path_separator(byte)) {
            return (1, None, true);
        }
        return match unc_root(path) {
            // 设备命名空间的根固定到第 4 字节（含其后的分隔符）。
            Some((server @ ("." | "?"), _, _)) => (4, Some(format!("\\\\{server}")), true),
            Some((server, share, end)) => (end, Some(format!("\\\\{server}\\{share}")), true),
            None => (0, None, true),
        };
    }
    if is_windows_device_root(code) && bytes.get(1) == Some(&CHAR_COLON) {
        // 第三个字节是分隔符时才是绝对路径；否则是盘符相对路径（C:foo）。
        let is_absolute = bytes.get(2).is_some_and(|&byte| is_path_separator(byte));
        let end = if is_absolute { 3 } else { 2 };
        return (end, Some(path[..2].to_owned()), is_absolute);
    }
    (0, None, false)
}
