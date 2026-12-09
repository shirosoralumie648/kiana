//! Node-compatible file URLs and POSIX and Windows path resolution.

/// `path.win32` 的 `isPathSeparator`（`/` 或 `\`）。
fn is_path_separator(code: u8) -> bool {
    code == b'/' || code == b'\\'
}

/// `path.win32` 的 `isWindowsDeviceRoot`（`a-zA-Z`）。
fn is_windows_device_root(code: u8) -> bool {
    code.is_ascii_alphabetic()
}

/// `process.cwd()`。
///
/// 在 Linux 上跑 Windows 分支（测试/对拍）时 Node 的 `process.cwd()` 也是 POSIX 路径，
/// 两者都由同一套 win32 解析器处理，所以这里直接用宿主平台的 cwd。
fn windows_cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `win32.resolve` 对单个路径的根匹配结果（Node 的 `rootEnd` / `device` / `isAbsolute`）。
struct WindowsRoot {
    device: String,
    root_end: usize,
    is_absolute: bool,
}

/// Node `win32.resolve` 中「Try to match a root」一段的逐行移植。
fn parse_windows_root(path: &str) -> WindowsRoot {
    let bytes = path.as_bytes();
    let len = bytes.len();
    let mut root_end = 0usize;
    let mut device = String::new();
    let mut is_absolute = false;

    if len == 1 {
        if is_path_separator(bytes[0]) {
            // `path` 只有一个分隔符。
            root_end = 1;
            is_absolute = true;
        }
    } else if len > 1 && is_path_separator(bytes[0]) {
        // 可能的 UNC 根。
        //
        // 以分隔符开头说明至少是某种绝对路径（UNC 或根相对）。
        is_absolute = true;
        if is_path_separator(bytes[1]) {
            // 开头是两个分隔符：依次匹配「非分隔符」「分隔符」「非分隔符」三段。
            let mut j = 2usize;
            let mut last = j;
            while j < len && !is_path_separator(bytes[j]) {
                j += 1;
            }
            if j < len && j != last {
                let first_part = path[last..j].to_string();
                last = j;
                while j < len && is_path_separator(bytes[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_path_separator(bytes[j]) {
                        j += 1;
                    }
                    if j == len || j != last {
                        if first_part != "." && first_part != "?" {
                            // 匹配到 UNC 根（`\\server\share`）。
                            device = format!("\\\\{}\\{}", first_part, &path[last..j]);
                            root_end = j;
                        } else {
                            // 匹配到设备根（`\\.\`、`\\?\`）。
                            device = format!("\\\\{}", first_part);
                            root_end = 4;
                        }
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else if len >= 2 && is_windows_device_root(bytes[0]) && bytes[1] == b':' {
        // 可能的盘符根。
        device = path[0..2].to_string();
        root_end = 2;
        if len > 2 && is_path_separator(bytes[2]) {
            // 盘符后跟分隔符视为绝对路径。
            is_absolute = true;
            root_end = 3;
        }
    }

    WindowsRoot {
        device,
        root_end,
        is_absolute,
    }
}

/// Node 的 `normalizeString(path, allowAboveRoot, "\\", isPathSeparator)`。
///
/// 逐行移植：按 `\` 或 `/` 切段，`.` 丢弃、`..` 弹掉上一段（`allow_above_root` 时在头部累积
/// `..`），空段丢弃。UNC 的 server/share 已在 [`windows_resolve`] 里作为 device 固定。
fn normalize_string(path: &str, allow_above_root: bool) -> String {
    let bytes = path.as_bytes();
    let mut res = String::new();
    let mut last_segment_length = 0usize;
    let mut last_slash: isize = -1;
    let mut dots: isize = 0;
    let mut code: u8 = 0;
    let mut i = 0usize;
    // 逐段刷新：到达末尾时，若最后一个字符不是分隔符，就把 `code` 当作一个虚拟的 `/`
    // 再走一轮，用来把最后一段也写进 `res`（Node 的原始实现用同样的哨兵）。
    loop {
        if i < bytes.len() {
            code = bytes[i];
        } else if is_path_separator(code) {
            break;
        } else {
            code = b'/';
        }

        if is_path_separator(code) {
            let start = (last_slash + 1) as usize;
            if last_slash == i as isize - 1 || dots == 1 {
                // 空段或 `.`：丢弃。
            } else if dots == 2 {
                let res_bytes = res.as_bytes();
                let tail_is_not_dotdot = res.len() < 2
                    || last_segment_length != 2
                    || res_bytes[res.len() - 1] != b'.'
                    || res_bytes[res.len() - 2] != b'.';
                if tail_is_not_dotdot {
                    if res.len() > 2 {
                        let last_slash_index =
                            res.len() as isize - last_segment_length as isize - 1;
                        if last_slash_index == -1 {
                            res.clear();
                            last_segment_length = 0;
                        } else {
                            res.truncate(last_slash_index as usize);
                            let sep = res.rfind('\\').map_or(-1, |p| p as isize);
                            last_segment_length = (res.len() as isize - 1 - sep) as usize;
                        }
                        last_slash = i as isize;
                        dots = 0;
                        i += 1;
                        continue;
                    } else if !res.is_empty() {
                        res.clear();
                        last_segment_length = 0;
                        last_slash = i as isize;
                        dots = 0;
                        i += 1;
                        continue;
                    }
                }
                if allow_above_root {
                    if res.is_empty() {
                        res.push_str("..");
                    } else {
                        res.push('\\');
                        res.push_str("..");
                    }
                    last_segment_length = 2;
                }
            } else {
                if res.is_empty() {
                    res.push_str(&path[start..i]);
                } else {
                    res.push('\\');
                    res.push_str(&path[start..i]);
                }
                last_segment_length = i - start;
            }
            last_slash = i as isize;
            dots = 0;
        } else if code == b'.' && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
        i += 1;
    }
    res
}

/// `path.win32.resolve(path)`（单参数调用；含 cwd 回退与 `=C:` 驱动器工作目录）。
fn windows_resolve(path: &str) -> String {
    let mut resolved_device = String::new();
    let mut resolved_tail = String::new();
    let mut resolved_absolute = false;

    // Node 对单参数路径走 i = 0（参数本身）与 i = -1（cwd）两轮。
    for i in [0i8, -1i8] {
        let input = if i >= 0 {
            if path.is_empty() {
                continue;
            }
            path.to_string()
        } else if resolved_device.is_empty() {
            let cwd = windows_cwd();
            // Fast path：参数为空或 `.` 且 cwd 以分隔符开头时直接返回（`!isWindows` 时把 `/` 换成 `\`）。
            let starts_with_sep = cwd
                .as_bytes()
                .first()
                .is_some_and(|byte| is_path_separator(*byte));
            if (path.is_empty() || path == ".") && starts_with_sep {
                return cwd.replace('/', "\\");
            }
            cwd
        } else {
            // Windows 的「驱动器专属当前目录」（`=C:`）。不存在或不属于该盘时回退到进程 cwd，
            // 再不合规就退到该盘根。
            let mut candidate = std::env::var_os(format!("={}", resolved_device))
                .map(|value| value.to_string_lossy().into_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(windows_cwd);
            let first_two: String = candidate.chars().take(2).collect();
            let third_is_backslash = candidate.as_bytes().get(2) == Some(&b'\\');
            if !first_two.to_lowercase().eq(&resolved_device.to_lowercase()) && third_is_backslash {
                candidate = format!("{}\\", resolved_device);
            }
            candidate
        };

        let root = parse_windows_root(&input);
        if !root.device.is_empty() {
            if !resolved_device.is_empty() {
                if !root
                    .device
                    .to_lowercase()
                    .eq(&resolved_device.to_lowercase())
                {
                    // 该路径指向另一个设备，不适用。
                    continue;
                }
            } else {
                resolved_device = root.device.clone();
            }
        }

        if resolved_absolute {
            if !resolved_device.is_empty() {
                break;
            }
        } else {
            // 与 Node 相同：后处理的一轮（cwd）拼到已累积 tail 的**前面**，最后统一化简。
            resolved_tail = format!("{}\\{}", &input[root.root_end..], resolved_tail);
            resolved_absolute = root.is_absolute;
            if root.is_absolute && !resolved_device.is_empty() {
                break;
            }
        }
    }

    let tail = normalize_string(&resolved_tail, !resolved_absolute);
    let resolved = if resolved_absolute {
        format!("{}\\{}", resolved_device, tail)
    } else {
        format!("{}{}", resolved_device, tail)
    };
    if resolved.is_empty() {
        ".".to_string()
    } else {
        resolved
    }
}

/// `pathToFileURL(filename).href`。
///
/// Node 26 的实现：先按平台 `resolve`（规范化 `.`/`..`/重复分隔符）再交给 WHATWG URL 的
/// 路径集合做百分号编码。编码表实测为：保留 `a-zA-Z0-9` 与 `!$&'()*+,-./:;=@_`，
/// 其余字符（含空格、`#`、`?`、`%`、`~`、非 ASCII）按 UTF-8 字节 `%XX`（大写十六进制）。
pub fn path_to_file_url(path: &str) -> String {
    if cfg!(windows) {
        return windows_path_to_file_url(path);
    }
    let resolved = resolve_path(path);
    let mut url = String::from("file://");
    // Node 在 POSIX 上对解析结果不做额外处理：`/a/b` → `file:///a/b`（解析结果恒以 `/` 开头）。
    if !resolved.starts_with('/') {
        url.push('/');
    }
    url.push_str(&percent_encode_path(&resolved));
    url
}

/// Windows 分支：`\\server\share\...` → `file://server/share/...`，盘符/根相对 → `file:///C:/...`。
///
/// 逐条对齐 Node 26 的 `pathToFileURL`：
/// - `isUNC = filepath.startsWith("\\\\")`（**原始输入**的两个反斜杠）；是则 `resolved = filepath`
///   不经 `resolve`，否则 `resolved = path.win32.resolve(filepath)`；
/// - 之后 `isUNC || resolved.startsWith("\\\\")` 走 UNC 分支：扩展前缀 `\\?\UNC\` 占 8 个字符、
///   其它占 2 个；host 是下一个 `\` 之前的部分（小写、百分号解码；空 host 允许，`hostnameEndIndex == 2`
///   的空 servername 在 Node 里抛错）；**剩余整段交给 WHATWG URL 解析器**——反斜杠转斜杠、去掉 `.`/`..`
///   段、`..` 能一路弹到根（`\\server\share\a\..\..\b` → `file://server/b`）；
/// - 其余是普通路径分支：`resolve` 已规范化，再按 URL 路径集合做百分号编码。
fn windows_path_to_file_url(path: &str) -> String {
    // Node：`isUNC` 只看原始输入是否以**两个反斜杠**开头（`//server/share` 不算，先 resolve）。
    let is_unc = path.starts_with("\\\\");
    let resolved = if is_unc {
        path.to_string()
    } else {
        windows_resolve(path)
    };
    if is_unc || resolved.starts_with("\\\\") {
        return windows_unc_url(&resolved);
    }

    let mut resolved = resolved;
    // 真 Windows 上 `path.sep` 是 `\\`：原路径以分隔符结尾而解析结果不以 `\\` 结尾时补一个。
    if (path.ends_with('/') || path.ends_with('\\')) && !resolved.ends_with('\\') {
        resolved.push('\\');
    }
    let body = resolved.replace('\\', "/");
    // 根相对（`\\x` 解析成 `\\x`，无盘符）时 body 以 `/` 开头，`file://` + body 才是 `file:///x`。
    if body.starts_with('/') {
        format!("file://{}", percent_encode_path(&body))
    } else {
        format!("file:///{}", percent_encode_path(&body))
    }
}

/// Windows 版 [`path_to_file_url`]（供测试在任意平台直接验证）。
///
/// 生产代码里由 [`path_to_file_url`] 在 `cfg(windows)` 下调用；单独暴露是为了在 Linux CI 上
/// 也能对拍 Node 的 `pathToFileURL(p, { windows: true })`。
#[doc(hidden)]
pub fn path_to_file_url_windows(path: &str) -> String {
    windows_path_to_file_url(path)
}

/// UNC 分支（`resolved` 以 `\\\\` 开头）：拆出 host，剩余段按 WHATWG URL 路径解析。
///
/// Node 在这里把 `resolved.slice(hostnameEndIndex)` 当 URL 输入、把 host 当 base：
/// `new URL("\\share\\a\\..\\b", "server")` → `file://server/share/b`。因此 `\.\C:\...`
/// 的 host 是 `.`（保留），`\\?\C:\...` 的 host 是 `?`（URL 解析时被当作 query 分隔符丢弃，host 变空）。
fn windows_unc_url(resolved: &str) -> String {
    let extended_unc = resolved.starts_with("\\\\?\\UNC\\");
    let prefix_length = if extended_unc { 8 } else { 2 };
    let Some(hostname_end) = resolved[prefix_length..]
        .find('\\')
        .map(|i| prefix_length + i)
    else {
        // Node: ERR_INVALID_ARG_VALUE 'Missing UNC resource path'。这里退化为本地路径文本（绝不 panic）。
        return fallback_windows_url(resolved);
    };
    if hostname_end == 2 {
        // Node: ERR_INVALID_ARG_VALUE 'Empty UNC servername'。
        return fallback_windows_url(resolved);
    }
    // Node 用 `new URL(resolved.slice(hostnameEndIndex), hostname)`：hostname 串本身按 `file:` URL
    // 解析（`sérver/C:` 的 host 是 `sérver`、路径是 `/C:`），而输入以 `\\` 开头总是根相对引用，
    // 会把 base 的路径整段替换掉——所以这里只需要 host 部分（`?`/`#` 之后被 URL 丢弃）。
    let hostname = &resolved[prefix_length..hostname_end];
    let host_part = hostname.split(['/', '?', '#']).next().unwrap_or(hostname);
    let Some(host) = normalize_url_host(host_part) else {
        return fallback_windows_url(resolved);
    };
    let path = &resolved[hostname_end..];
    format!("file://{host}{}", encode_url_path_with_dot_segments(path))
}

/// Node 抛 `ERR_INVALID_*` 的退化输出：保留可读的 `file:///` 文本。
///
/// TS 侧这些输入会让 `pathToFileURL` 抛异常并经 `imageFallback` 冒出；Rust 的
/// [`image_fallback`] 冻结签名是 `-> String`（没有错误通道），故只能退化，见模块文档「已知偏差」。
fn fallback_windows_url(resolved: &str) -> String {
    format!(
        "file:///{}",
        percent_encode_path(resolved.replace('\\', "/").trim_start_matches('/'))
    )
}

/// WHATWG URL 的 host 解析（file 特殊 scheme）：用 [`url::Url`] 解析 `file://<hostname>/`。
///
/// 这一步覆盖 Node 的全部特殊规则：`?`/`#` 在 host 里是分隔符（`\\?\C:\x` 的 host 是 `?`，
/// 解析后为空），百分号转义解码（`%41` → `a`），IDNA/punycode（`sérver` → `xn--srver-bsa`），
/// IPv6 字面量保留（`[::1]`），大小写折叠。
///
/// 返回 `None` 表示 Node 会抛 `ERR_INVALID_URL`（空格、非法主机名等）——调用方退化。
fn normalize_url_host(hostname: &str) -> Option<String> {
    // URL 解析器在输入预处理阶段删除所有 ASCII tab/LF/CR（实测 `\\a\tb\share` 的 host 是 `ab`；
    // 空格与其它控制字符则留在 host 里按 forbidden code point 拒绝）。
    let cleaned: String = hostname
        .chars()
        .filter(|ch| !matches!(ch, '\t' | '\n' | '\r'))
        .collect();
    let hostname = cleaned.as_str();
    // `?`/`#` 在 host 里是分隔符：`\\?\C:\x` 的 host 是 `?`，解析后为空。
    let hostname = hostname.split(['?', '#']).next().unwrap_or(hostname);
    if hostname.is_empty() {
        return Some(String::new());
    }
    match url::Host::parse(hostname) {
        Ok(url::Host::Domain(domain)) => Some(domain),
        Ok(url::Host::Ipv4(ip)) => Some(ip.to_string()),
        Ok(url::Host::Ipv6(ip)) => Some(format!("[{ip}]")),
        Err(_) => {
            // `url` crate 对 ASCII 主机名做 punycode 校验（`xn--x` 被拒），而 WHATWG 的 host parser
            // 对纯 ASCII 输入只做小写化与 forbidden code point 检查（`xn--x` 原样保留，实测 Node 26）。
            let mut decoded = Vec::with_capacity(hostname.len());
            let bytes = hostname.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'%'
                    && i + 2 < bytes.len()
                    && let Ok(byte) = u8::from_str_radix(&hostname[i + 1..i + 3], 16)
                {
                    decoded.push(byte);
                    i += 3;
                    continue;
                }
                decoded.push(bytes[i]);
                i += 1;
            }
            if decoded
                .iter()
                .any(|byte| !byte.is_ascii() || !is_host_code_point(*byte))
            {
                return None;
            }
            Some(String::from_utf8(decoded).ok()?.to_ascii_lowercase())
        }
    }
}

/// WHATWG 的 forbidden domain code point（host parser 的拒绝集合）。
///
/// 含 C0 控制字符、DEL、空格、`?`、`@`、`:`、`[`、`\`、`%` 等（`%` 只会在百分号解码
/// 失败、原样留下时出现，Node 同样判为非法）。
fn is_host_code_point(byte: u8) -> bool {
    byte >= 0x20
        && byte != 0x7F
        && !matches!(
            byte,
            b' ' | b'#'
                | b'/'
                | b':'
                | b'<'
                | b'>'
                | b'?'
                | b'@'
                | b'['
                | 0x5C
                | b']'
                | b'^'
                | b'|'
                | b'%'
        )
}

/// WHATWG 的 `is a Windows drive letter`（`C:` 形式，仅 ASCII 字母 + 冒号）。
fn is_windows_drive_letter(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// WHATWG URL 的 path state：切段、`.` 丢弃、`..` 弹段、末段带尾斜杠。
///
/// 与 JS 的 `new URL(path, host)` 一致：`\\` 视作 `/`、空段保留（`a//b` 保留双斜杠）、
/// `..` 弹掉上一段（可以一路弹到根），末尾的 `.`/`..` 产生尾斜杠。**唯一的保护**是 WHATWG
/// 的 `shorten a url's path`：路径只剩一段且该段是盘符（`C:`）时 `..` 不弹它（`/C:/..` → `/C:/`）。
fn encode_url_path_with_dot_segments(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut segments: Vec<&str> = normalized.split('/').collect();
    // 前导 `/` 由 split 产生的首个空串表示；这里去掉它，末尾自己补 `/`。
    if segments.first() == Some(&"") {
        segments.remove(0);
    }
    let mut out: Vec<&str> = Vec::with_capacity(segments.len());
    let count = segments.len();
    for (index, segment) in segments.iter().enumerate() {
        let is_last = index + 1 == count;
        match *segment {
            "." => {
                if is_last {
                    out.push("");
                }
            }
            ".." => {
                let protected = out.len() == 1 && is_windows_drive_letter(out[0]);
                if !protected {
                    out.pop();
                }
                if is_last {
                    out.push("");
                }
            }
            other => out.push(other),
        }
    }
    let mut encoded = String::new();
    for (index, segment) in out.iter().enumerate() {
        if index > 0 {
            encoded.push('/');
        }
        encoded.push_str(&percent_encode_path(segment));
    }
    format!("/{encoded}")
}

/// WHATWG URL 路径集合的百分号编码（保留字符以外一律 `%XX`）。
fn percent_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &byte in path.as_bytes() {
        if is_url_path_byte(byte) {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// WHATWG URL 路径集合的保留字符（实测 Node 26）。
fn is_url_path_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b'-'
                | b'.'
                | b'/'
                | b':'
                | b';'
                | b'='
                | b'@'
                | b'_'
        )
}

/// `path.posix.resolve(path)` 的等价物。
///
/// Node 的 `resolve` 会规范化 `.`、`..`、重复分隔符；相对路径基于 `process.cwd()` 解析。
/// [`path_to_file_url`] 另有一条**独立**的尾斜杠规则：原路径以分隔符结尾且解析结果不以分隔符
/// 结尾时补一个（所以 `/tmp/a/../` → `file:///tmp/`，而 `/tmp/a/..` → `file:///tmp`）。
fn resolve_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut segments: Vec<String> = Vec::new();
    // 相对路径先垫上 cwd 的段，再统一按绝对路径规则弹栈——这样 `..` 也能越过 cwd 边界。
    if !absolute && let Ok(cwd) = std::env::current_dir() {
        let cwd = cwd.to_string_lossy().into_owned();
        for segment in cwd.split('/') {
            if !segment.is_empty() && segment != "." {
                segments.push(segment.to_string());
            }
        }
    }
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other.to_string()),
        }
    }
    let mut out = String::from("/");
    out.push_str(&segments.join("/"));
    if path.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    out
}
