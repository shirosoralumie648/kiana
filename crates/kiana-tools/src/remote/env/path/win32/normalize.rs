use super::super::posix::normalize_string;
use super::{
    CHAR_COLON, CHAR_FORWARD_SLASH, is_path_separator, is_windows_device_root,
    is_windows_reserved_name, unc_root,
};

/// `path.win32.normalize(path)`。
///
/// 根匹配与 [resolve](super::resolve()) 同源，另有下面三条规则需要注意：
/// - 保留输入末尾的分隔符（`a/` → `a\`）；
/// - 非绝对且含 `:` 的路径在可能被解释成设备/绝对路径时加 `.\` 前缀（CVE-2024-36139）；
/// - 只有 UNC 根时补一个尾随 `\`（`\\server\share` → `\\server\share\`）。
///
/// 空串返回 `.`；单字符 `/` 归一成 `\`，其余单字符原样返回。纯字符串运算，不访问文件系统。
pub fn normalize(path: &str) -> String {
    let len = path.len();
    if len == 0 {
        return ".".to_owned();
    }
    let mut root_end = 0usize;
    let mut device: Option<String> = None;
    let mut is_absolute = false;
    let code = path.as_bytes()[0];

    // 单字符提前返回：`/` 归一成 `\`，其余（包括 `C`、`.`、`\`）原样返回。
    if len == 1 {
        return if code == CHAR_FORWARD_SLASH {
            "\\".to_owned()
        } else {
            path.to_owned()
        };
    }
    if is_path_separator(code) {
        // 以分隔符开头：可能是 UNC/设备命名空间，也可能只是根相对路径。
        is_absolute = true;
        if is_path_separator(path.as_bytes()[1]) {
            if let Some((server, share, end)) = unc_root(path) {
                if server == "." || server == "?" {
                    let (name, end) = normalize_namespaced_device(path, server);
                    device = Some(name);
                    root_end = end;
                } else if end == len {
                    // 只有 UNC 根时补尾随分隔符。
                    return format!("\\\\{server}\\{share}\\");
                } else {
                    device = Some(format!("\\\\{server}\\{share}"));
                    root_end = end;
                }
            }
        } else {
            root_end = 1;
        }
    } else {
        // 非分隔符开头：先看是不是 `C:` 盘符（冒号在第 2 字节且首字节是 ASCII 字母），
        // 否则看冒号前是不是保留设备名（`CON:`、`COM1:`）；两者都要当作 device 处理。
        let colon_index = path.find(':').map(|value| value as isize).unwrap_or(-1);
        if colon_index > 0 {
            if is_windows_device_root(code) && colon_index == 1 {
                device = Some(path[0..2].to_owned());
                root_end = 2;
                if len > 2 && is_path_separator(path.as_bytes()[2]) {
                    is_absolute = true;
                    root_end = 3;
                }
            } else if is_windows_reserved_name(path, colon_index) {
                device = Some(path[..colon_index as usize + 1].to_owned());
                root_end = colon_index as usize + 1;
            }
        }
    }

    // 根之后的尾部折叠 `.`/`..`；相对路径允许越过起点（`..\a` 保留前导 `..`）。
    let mut tail = if root_end < len {
        normalize_string(&path[root_end..], !is_absolute, '\\', is_path_separator)
    } else {
        String::new()
    };
    // 只剩根且不是绝对路径时补 `.`（`C:` → `C:.`），这是 corpus 锁定的输出。
    if tail.is_empty() && !is_absolute {
        tail = ".".to_owned();
    }
    // normalize 会保留输入末尾的分隔符（`a/` → `a\`），但尾部为空时不补。
    if !tail.is_empty() && is_path_separator(path.as_bytes()[len - 1]) {
        tail.push('\\');
    }
    if !is_absolute && device.is_none() && path.contains(':') {
        // 原始路径不是绝对路径且无法解析到具体设备时，确保 tail 不会被 Windows 当作绝对路径
        // （CVE-2024-36139）。判定条件：tail 以 `X:` 开头，或某个冒号在路径末尾/后面紧跟
        // 分隔符——这类形态会被 Win32 API 解释成设备或盘符绝对路径；统一加 `.\` 固定为相对。
        if tail.len() >= 2
            && is_windows_device_root(tail.as_bytes()[0])
            && tail.as_bytes()[1] == CHAR_COLON
        {
            return format!(".\\{tail}");
        }
        let mut index = path.find(':').map(|value| value as isize);
        while let Some(current) = index {
            let next_is_separator = path
                .as_bytes()
                .get(current as usize + 1)
                .is_some_and(|code| is_path_separator(*code));
            if current as usize == len - 1 || next_is_separator {
                return format!(".\\{tail}");
            }
            index = path[current as usize + 1..]
                .find(':')
                .map(|value| value as isize + current + 1);
        }
    }
    // 保留设备名（`CON:`、`COM1:` 等）：加 `.\` 前缀，避免 Windows 把它当成设备而不是
    // 普通文件名。有冒号的命中已在前面把名字（含冒号）设为 device，这里原样拼回；无冒号的
    // 命中来自 `is_windows_reserved_name` 的负索引截断（`CONx` 截成 `CON`），此时 device
    // 为 None，用 `unwrap_or_default()` 拼出空串（这类输入本身并不是保留设备名）。
    let colon_index = path.find(':').map(|value| value as isize).unwrap_or(-1);
    if is_windows_reserved_name(path, colon_index) {
        return format!(".\\{}{tail}", device.unwrap_or_default());
    }
    match device {
        None => {
            if is_absolute {
                format!("\\{tail}")
            } else {
                tail
            }
        }
        Some(device) => {
            if is_absolute {
                format!("{device}\\{tail}")
            } else {
                format!("{device}{tail}")
            }
        }
    }
}

/// 设备命名空间的根固定为 4 字节。保留设备名（如 CON:）紧随其后时并入根。
fn normalize_namespaced_device(path: &str, server: &str) -> (String, usize) {
    let colon_index = path.find(':').map(|value| value as isize).unwrap_or(-1);
    let possible_device = slice_range(path, 4, colon_index + 1);
    if is_windows_reserved_name(possible_device, possible_device.len() as isize - 1) {
        (
            format!("\\\\?\\{possible_device}"),
            4 + possible_device.len(),
        )
    } else {
        (format!("\\\\{server}"), 4)
    }
}

/// `String.prototype.slice(start, end)`（非负 start、可能为负的 end；越界夹紧）。
///
/// 只有 `normalize` 的设备命名空间检查用它（`start = 4`、`end = 第一个冒号 + 1`）。起点不在
/// 字符边界时返回空串，终点回退到字符边界，避免切出非法 UTF-8。
fn slice_range(path: &str, start: usize, end: isize) -> &str {
    let len = path.len();
    if start > len || !path.is_char_boundary(start) {
        return "";
    }
    let end = if end < 0 {
        (len as isize + end).max(0) as usize
    } else {
        (end as usize).min(len)
    };
    if end <= start {
        return "";
    }
    let mut end = end;
    while end > start && !path.is_char_boundary(end) {
        end -= 1;
    }
    &path[start..end]
}
