use crate::remote::env::path::{PathFlavor, posix, win32};

use crate::remote::connection::node_platform;

use super::RemoteInfo;

// 以下四个函数把路径规则按远端平台分派到 `crate::remote::env::path` 的 posix/win32 实现。
// 它们只在已经取得 `PathFlavor` 之后使用；取得平台本身要经过 `remote_path`（一次 `info` 请求）。

pub(super) fn path_join(flavor: PathFlavor, parts: &[&str]) -> String {
    match flavor {
        PathFlavor::Posix => posix::join(parts),
        PathFlavor::Win32 => win32::join(parts),
    }
}

pub(super) fn path_basename(flavor: PathFlavor, path: &str) -> String {
    match flavor {
        PathFlavor::Posix => posix::basename(path, None),
        PathFlavor::Win32 => win32::basename(path, None),
    }
}

fn path_is_absolute(flavor: PathFlavor, path: &str) -> bool {
    match flavor {
        PathFlavor::Posix => posix::is_absolute(path),
        PathFlavor::Win32 => win32::is_absolute(path),
    }
}

/// TS 的 `paths.resolve(parts)`：所有参数都是相对路径时，最后一级回退是**客户端进程**的 cwd
/// （Node 的 `process.cwd()`），不是远端 daemon 的 `info.cwd`。无盘符的 win32 根路径（`\foo`）
/// 也由它补盘符，因此客户端的平台与 cwd 都会影响结果。
pub(super) fn path_resolve(flavor: PathFlavor, parts: &[&str]) -> String {
    match flavor {
        PathFlavor::Posix => posix::resolve_string(parts),
        PathFlavor::Win32 => win32::resolve_string(parts),
    }
}

/// `fileURLToPath(url, { windows })`；失败时返回 `None`，调用方保留原字符串（与 Node 一致）。
///
/// 复刻 Node `internal/url` 的校验（WHATWG 解析由 `url` crate 完成）：
/// - 路径里不允许编码的分隔符：`%2f`（两种平台），Windows 还拒绝 `%5c`；
/// - POSIX：host 必须为空（`localhost` 已被 WHATWG 归一为空串），否则 `ERR_INVALID_FILE_URL_HOST`；
/// - Windows：非空 host 组成 UNC 路径 `\\host\path`；否则要求盘符绝对路径（去掉前导 `\`），
///   没有盘符就抛 `ERR_INVALID_FILE_URL_PATH`；
/// - `decodeURIComponent` 的失败（坏的 `%` 转义、非法 UTF-8）同样对应 `None`。
///
/// WHATWG 的路径状态还把首段的 `C|` 归一成 `C:`（Node 的 URL 解析器做了，`url` crate 没有）。
/// 唯一没有复刻的细节：Node 对 UNC host 调 `domainToUnicode`（punycode → Unicode），这里保留
/// `url` crate 的 punycode 拼写（需要 `idna` 依赖，不在本 crate 的允许清单里）。
pub(super) fn file_url_to_path(text: &str, windows: bool) -> Option<String> {
    let url = url::Url::parse(text).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    let pathname = url.path();
    if has_encoded_separator(pathname, windows) {
        return None;
    }
    // `file:///C|/x` 的 URL 路径是 `/C:/x`：首段恰好是 `<letter>|` 时把 `|` 当作盘符冒号。
    let pathname = if is_drive_pipe_segment(pathname) {
        let mut normalized = pathname.to_owned();
        normalized.replace_range(2..3, ":");
        normalized
    } else {
        pathname.to_owned()
    };
    let host = url.host_str().unwrap_or("");
    if !windows {
        // `file://server/share` 在 POSIX 上抛 `ERR_INVALID_FILE_URL_HOST`。
        if !host.is_empty() {
            return None;
        }
        return decode_percent(&pathname);
    }
    // Node 先把 `/` 换成 `\` 再解码；编码的 `\`/`/` 已经在上面被拒绝。
    let path = decode_percent(&pathname.replace('/', "\\"))?;
    if !host.is_empty() {
        // UNC：路径以 `\` 开头（来自前导 `/`），拼成 `\\host\share\…`。
        return Some(format!("\\\\{host}{path}"));
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'\\' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        return Some(path[1..].to_owned());
    }
    // 相对路径（没有盘符）在 Windows 上抛 `ERR_INVALID_FILE_URL_PATH`。
    None
}

/// 路径首段是否恰好是 `<ASCII 字母>|`（WHATWG 会把其中的 `|` 归一成 `:`）。
fn is_drive_pipe_segment(pathname: &str) -> bool {
    let bytes = pathname.as_bytes();
    bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b'|'
        && (bytes.len() == 3 || bytes[3] == b'/')
}

/// Node 在 `url.pathname` 里拒绝编码的分隔符：`%2f`，Windows 还有 `%5c`。
fn has_encoded_separator(pathname: &str, windows: bool) -> bool {
    let bytes = pathname.as_bytes();
    let mut index = 0usize;
    while index + 2 < bytes.len() {
        if bytes[index] == b'%' {
            let first = bytes[index + 1].to_ascii_lowercase();
            let second = bytes[index + 2].to_ascii_lowercase();
            if (first == b'2' && second == b'f') || (windows && first == b'5' && second == b'c') {
                return true;
            }
        }
        index += 1;
    }
    false
}

/// `decodeURIComponent` 的最小实现：只处理 `%HH` 转义，其余字节原样保留。
///
/// 坏的转义（不足两位、非十六进制）或解码后不是合法 UTF-8 时返回 `None`；Node 在这里抛
/// `URIError`，调用方把失败当成“不能转换的 file URL”。
fn decode_percent(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `^([a-zA-Z]:)(?![\\/])`：Windows 的盘符相对路径。
pub(super) fn drive_relative(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let next = bytes.get(2).copied();
        if next != Some(b'\\') && next != Some(b'/') {
            return Some(path[..2].to_owned());
        }
    }
    None
}

/// [`RemoteExecutionEnv::resolve`][super::RemoteExecutionEnv::resolve] 的纯计算部分：`info` 是 daemon 的报告，`cwd` 是本实例的工作
/// 目录（`set_cwd` 可改写）。
///
/// 规则按顺序应用：
/// 1. `~` → `info.home`；`~/…`（Windows 还有 `~\…`）→ `join(home, 剩余部分)`；
/// 2. `file://` 且 `file_url_to_path` 成功 → 转换结果；转换失败时保留原字符串，
///    继续走后面的规则（它不是绝对路径，最终会按相对路径拼到 `cwd` 上）；
/// 3. 绝对路径 → `path_resolve([normalized])`，最后回退是**客户端进程**的 cwd；
/// 4. Windows 的盘符相对路径（`D:foo`）且盘符与 `cwd` 不同 → 用 `info.drive_cwds["D:"]`
///    （缺失时退回 `info.cwd`）做基准；基准盘符仍不同且形如 `X:\…` 时，改用 `D:\`；
/// 5. 其余相对路径 → `path_resolve([cwd, normalized])`。
///
/// TS: packages/env/src/remote-env.ts#RemoteExecutionEnv.#resolve
pub(in crate::remote) fn resolve_path(info: &RemoteInfo, cwd: &str, path: &str) -> String {
    let windows = node_platform(info).platform == "win32";
    let flavor = PathFlavor::from_node_platform(&node_platform(info).platform);
    let mut normalized = path.to_owned();
    if normalized == "~" {
        normalized = info.home.clone();
    } else if normalized.starts_with("~/") || (windows && normalized.starts_with("~\\")) {
        normalized = path_join(flavor, &[&info.home, &normalized[2..]]);
    } else if normalized.starts_with("file://")
        && let Some(converted) = file_url_to_path(&normalized, windows)
    {
        normalized = converted;
    }
    if path_is_absolute(flavor, &normalized) {
        // TS: `if (paths.isAbsolute(normalized)) return paths.resolve(normalized);`
        // 回退基准是客户端进程的 `process.cwd()`，不是 daemon 报告的远端 cwd。
        return path_resolve(flavor, &[&normalized]);
    }
    if windows {
        // A drive-relative path on another drive: Node on Windows resolves it against that
        // drive's working directory (`=D:`), else its own working directory if on that drive,
        // else the drive's root.
        if let Some(drive) = drive_relative(&normalized) {
            let cwd_drive: String = cwd.chars().take(2).collect();
            if drive.to_lowercase() != cwd_drive.to_lowercase() {
                let mut base = info
                    .drive_cwds
                    .get(&drive.to_uppercase())
                    .cloned()
                    .unwrap_or_else(|| info.cwd.clone());
                let base_drive: String = base.chars().take(2).collect();
                if base_drive.to_lowercase() != drive.to_lowercase()
                    && base.as_bytes().get(2) == Some(&b'\\')
                {
                    base = format!("{drive}\\");
                }
                return path_resolve(flavor, &[&base, &normalized]);
            }
        }
    }
    path_resolve(flavor, &[cwd, &normalized])
}
