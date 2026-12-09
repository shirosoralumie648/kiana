use super::*;

fn platform_is_absolute(path: &str) -> bool {
    if cfg!(windows) {
        win32::is_absolute(path)
    } else {
        posix::is_absolute(path)
    }
}

pub(super) fn platform_join(parts: &[&str]) -> String {
    if cfg!(windows) {
        win32::join(parts)
    } else {
        posix::join(parts)
    }
}

pub(super) fn platform_resolve(parts: &[&str], cwd: &str) -> String {
    if cfg!(windows) {
        win32::resolve_string_with_cwd(parts, cwd, cfg!(windows))
    } else {
        posix::resolve_string_with_cwd(parts, cwd)
    }
}

pub(super) fn platform_basename(path: &str) -> String {
    if cfg!(windows) {
        win32::basename(path, None)
    } else {
        posix::basename(path, None)
    }
}

pub(super) fn platform_dirname(path: &str) -> String {
    if cfg!(windows) {
        win32::dirname(path)
    } else {
        posix::dirname(path)
    }
}

/// `os.homedir()`。
fn home_dir() -> String {
    match dirs::home_dir() {
        Some(path) => path.to_string_lossy().into_owned(),
        None => String::new(),
    }
}

/// `os.tmpdir()`（libuv `uv_os_tmpdir`：空值被跳过）。
pub(super) fn temp_dir() -> String {
    temp_dir_from_env(|name| {
        std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
    })
}

/// `uv_os_tmpdir` 的变量顺序：POSIX 是 `TMPDIR` → `TMP` → `TEMP` → `/tmp`；
/// Windows 是 `TMP` → `TEMP` → `USERPROFILE` → `%SystemRoot%\Temp`。
///
/// 空字符串与未设置等价（libuv 会跳过），因此 `TMPDIR=""` 不会得到空路径；Windows
/// 连 `SystemRoot` 都没有时使用字面量 `C:\Windows\Temp`。`get` 由调用方注入，单测据此
/// 不修改进程环境。
pub(super) fn temp_dir_from_env(get: impl Fn(&str) -> Option<String>) -> String {
    let lookup = |name: &str| get(name).filter(|value| !value.is_empty());
    #[cfg(windows)]
    {
        for name in ["TMP", "TEMP", "USERPROFILE"] {
            if let Some(value) = lookup(name) {
                return value;
            }
        }
        if let Some(root) = lookup("SystemRoot") {
            return platform_join(&[&root, "Temp"]);
        }
        "C:\\Windows\\Temp".to_owned()
    }
    #[cfg(not(windows))]
    {
        for name in ["TMPDIR", "TMP", "TEMP"] {
            if let Some(value) = lookup(name) {
                return value;
            }
        }
        "/tmp".to_owned()
    }
}

/// `fileURLToPath(url)`；不是合法的 `file:` URL 时返回 `None`（保留原字符串）。
///
/// Node 在 POSIX 上返回 `decodeURIComponent(url.pathname)`：编码的 `/`（`%2f`）抛
/// `ERR_INVALID_FILE_URL_PATH`，非法百分号转义或非法 UTF-8 抛 `URIError`，宿主不是空串或
/// `localhost` 时抛 `ERR_INVALID_FILE_URL_HOST`。`url::Url::to_file_path` 会静默解码 `%2F`
/// 并用替换字符处理非法 UTF-8，因此先按 Node 的规则校验 pathname。
fn file_url_to_path(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    node_file_url_pathname(parsed.path())?;
    parsed
        .to_file_path()
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

/// `getPathFromURLPosix` / `getPathFromURLWin32` 对 pathname 的校验与解码；失败返回 `None`。
fn node_file_url_pathname(pathname: &str) -> Option<String> {
    let bytes = pathname.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            decoded.push(bytes[index]);
            index += 1;
            continue;
        }
        // `decodeURIComponent` 对截断或非十六进制的转义抛 `URIError`。
        let high = hex_digit(*bytes.get(index + 1)?)?;
        let low = hex_digit(*bytes.get(index + 2)?)?;
        let byte = (high << 4) | low;
        // 编码的路径分隔符：POSIX 拒绝 `%2f`；Windows 还拒绝 `%5c`。
        if byte == b'/' || (cfg!(windows) && byte == b'\\') {
            return None;
        }
        decoded.push(byte);
        index += 3;
    }
    String::from_utf8(decoded).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `process.cwd()`：`path.resolve` 用它作为相对路径的起点。
pub(super) fn process_cwd() -> String {
    match std::env::current_dir() {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(_) => String::new(),
    }
}

/// `resolvePath(cwd, path)`：`~`、`file://` 展开，然后按平台解析为绝对路径。
///
/// 展开是有条件的，且按固定顺序：
/// 1. 恰好 `~` 或 `~/`（Windows 上还有 `~\`）开头才替换为 home；路径中间的 `~` 原样保留。
/// 2. 只有 `file://` **且** `file_url_to_path` 接受时才转换；被 Node 拒绝的 URL
///    （编码的 `/`、非法转义、非法 UTF-8、非 localhost 宿主）保留原字符串，随后按
///    相对路径解析——这正是 `keeps_file_urls_that_node_rejects_as_relative_paths`
///    锁定的行为。
/// 3. 相对 `cwd` 本身也以 `process.cwd()` 为起点解析，而不会把相对 `cwd` 再前置一次；
///    这就是 `resolves_a_relative_cwd_against_the_process_cwd` 的回归点。
pub(in crate::remote) fn resolve_path(cwd: &str, path: &str) -> String {
    let mut normalized = path.to_owned();
    if normalized == "~" {
        normalized = home_dir();
    } else if normalized.starts_with("~/") || (cfg!(windows) && normalized.starts_with("~\\")) {
        let rest = normalized[2..].to_owned();
        let home = home_dir();
        normalized = platform_join(&[&home, &rest]);
    } else if normalized.starts_with("file://")
        && let Some(converted) = file_url_to_path(&normalized)
    {
        normalized = converted;
    }
    // TS 的 `resolve(cwd, normalized)` 在 `cwd` 相对时也以 `process.cwd()` 为起点，而不是把
    // 相对 `cwd` 再前置一次。
    let base = process_cwd();
    if platform_is_absolute(&normalized) {
        platform_resolve(&[normalized.as_str()], &base)
    } else {
        platform_resolve(&[cwd, normalized.as_str()], &base)
    }
}
