//! 会话资源路径的显示格式与 Node 路径语义。

use kiana_core::source_info::SourceInfo;

use super::InteractiveMode;

/// `process.cwd()`。
fn current_process_cwd() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string())
}

/// `encodeURIComponent(value)`。
pub(crate) fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric()
            || matches!(ch, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')')
        {
            out.push(ch);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// Node `path.basename(p)`（当前平台的路径分隔符语义）。
///
/// Windows 上 Node 的 `win32SplitPath` 把盘符（`C:`，仅 ASCII 字母 + `:`）视为 root：
/// `path.win32.basename("C:")`、`"C:\\"`、`"C:/"` 都返回 `""`，而 `"C:foo"` 返回 `"foo"`。
/// （`"1:foo"` / `"ab:cd"` 不是盘符，Node 返回完整字符串。）
pub(crate) fn path_basename(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let bytes = path.as_bytes();
    let content_start = if cfg!(windows)
        && bytes.len() >= 2
        && bytes[1] == b':'
        && bytes[0].is_ascii_alphabetic()
    {
        2
    } else {
        0
    };
    let is_sep = |byte: u8| byte == b'/' || (cfg!(windows) && byte == b'\\');
    let mut end = bytes.len();
    while end > content_start && is_sep(bytes[end - 1]) {
        end -= 1;
    }
    let mut start = end;
    while start > content_start && !is_sep(bytes[start - 1]) {
        start -= 1;
    }
    path[start..end].to_string()
}

/// `^(.*\/node_modules)\/(@?[^/]+(?:\/[^/]+)?)$` 的第一捕获组。
fn npm_root_of(path: &str) -> Option<&str> {
    static REGEX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(.*/node_modules)/(@?[^/]+(?:/[^/]+)?)$")
            .expect("npm root regex is valid")
    });
    REGEX
        .captures(path)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str())
}

/// `node_modules\/(@?[^/]+(?:\/[^/]+)?)\/(.*)` 的第二捕获组。
fn node_modules_match(path: &str) -> Option<&str> {
    static REGEX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"node_modules/(@?[^/]+(?:/[^/]+)?)/(.*)")
            .expect("node_modules regex is valid")
    });
    REGEX
        .captures(path)
        .and_then(|captures| captures.get(2))
        .map(|matched| matched.as_str())
}

/// `git\/[^/]+\/[^/]+\/(.*)` 的第一捕获组。
fn git_path_match(path: &str) -> Option<&str> {
    static REGEX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"git/[^/]+/[^/]+/(.*)").expect("git path regex is valid")
    });
    REGEX
        .captures(path)
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str())
}

/// `path.posix.relative(from, to)`（两个参数都是 `/` 分隔的绝对路径）。
pub(super) fn posix_relative(from: &str, to: &str) -> String {
    let from_parts: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let to_parts: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_parts.len() {
        parts.push("..".to_string());
    }
    for part in &to_parts[common..] {
        parts.push((*part).to_string());
    }
    if parts.is_empty() {
        // Node `path.posix.relative(a, a) === ""`（不是 "."）。
        String::new()
    } else {
        parts.join("/")
    }
}

/// `path.resolve` 的等价选项：Node 的 `path` 不展开 `~`（`kiana_core::paths::resolve_path`
/// 的默认值会展开，必须显式关掉）。
pub(super) fn node_path_options() -> kiana_core::paths::PathInputOptions {
    kiana_core::paths::PathInputOptions {
        expand_tilde: false,
        ..Default::default()
    }
}

/// `path.resolve(a)`（以进程 cwd 为基准）。
fn resolve_native(path: &str) -> String {
    kiana_core::paths::resolve_path(path, &current_process_cwd(), &node_path_options())
}

/// `path.relative(resolve(from), resolve(to))`（只覆盖 `to` 在 `from` 内的情况；
/// 不在内部时返回以 `..` 开头的路径）。
fn native_relative(from: &str, to: &str) -> String {
    let from = resolve_native(from);
    let to = resolve_native(to);
    let from_path = std::path::Path::new(&from);
    let to_path = std::path::Path::new(&to);
    match to_path.strip_prefix(from_path) {
        Ok(relative) => {
            let text = relative.to_string_lossy().into_owned();
            if text.is_empty() {
                ".".to_string()
            } else {
                text
            }
        }
        Err(_) => {
            let mut parts: Vec<String> = Vec::new();
            for _ in from_path.components().skip(1) {
                parts.push("..".to_string());
            }
            parts.push(to);
            parts.join(std::path::MAIN_SEPARATOR_STR)
        }
    }
}

/// `path.isAbsolute(p)`（当前平台）。
fn native_is_absolute(path: &str) -> bool {
    if cfg!(windows) {
        let bytes = path.as_bytes();
        path.starts_with('\\') || path.starts_with('/') || (bytes.len() >= 2 && bytes[1] == b':')
    } else {
        path.starts_with('/')
    }
}

impl InteractiveMode {
    /// `formatDisplayPath(p)`。
    ///
    /// home 目录为空时原样返回；否则按**字符串前缀**匹配（不检查路径分量边界），命中后
    /// 把前缀替换成 `~`。
    pub(crate) fn format_display_path(&self, path: &str) -> String {
        let home = dirs::home_dir()
            .map(|home| home.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !home.is_empty() && path.starts_with(&home) {
            return format!("~{}", &path[home.len()..]);
        }
        path.to_string()
    }

    /// `formatExtensionDisplayPath(path)`。
    pub(crate) fn format_extension_display_path(&self, path: &str) -> String {
        let result = self.format_display_path(path);
        let result = result.strip_suffix("/index.ts").unwrap_or(&result);
        let result = result.strip_suffix("/index.js").unwrap_or(result);
        result.to_string()
    }

    /// `formatContextPath(p)`。
    ///
    /// TS 用 `path.resolve` / `path.isAbsolute`，Node **从不**展开 `~`；这里因此关闭
    /// `resolve_path` 的 `expand_tilde`（默认开启）——`~/x` 在 TS 里就是 cwd 下名为 `~`
    /// 的目录，而不是 home。
    pub(crate) fn format_context_path(&self, path: &str) -> String {
        let options = node_path_options();
        let cwd = kiana_core::paths::resolve_path(
            self.session_manager().get_cwd(),
            &current_process_cwd(),
            &options,
        );
        let absolute_path = kiana_core::paths::resolve_path(path, &cwd, &options);
        match kiana_core::paths::get_cwd_relative_path(&absolute_path, &cwd) {
            Some(relative) => relative,
            None => self.format_display_path(&absolute_path),
        }
    }

    /// `isPackageSource(sourceInfo)`。
    pub(crate) fn is_package_source(&self, source_info: Option<&SourceInfo>) -> bool {
        let source = source_info.map(|info| info.source.as_str()).unwrap_or("");
        source.starts_with("npm:") || source.starts_with("git:")
    }

    /// `getShortPath(fullPath, sourceInfo)`。
    ///
    /// 按顺序尝试四种缩短方式，全部路径先统一成 `/` 分隔：
    /// 1. 包来源（`npm:` / `git:`）且有 `base_dir`：能从 `.../node_modules` 根算出相对
    ///    路径时直接返回；
    /// 2. 包来源且有 `base_dir`：`native_relative` 的结果在目录内（不以 `..` 开头、不是
    ///    绝对路径）时返回；
    /// 3. `npm:` 来源：取路径里 `node_modules/<pkg>/` 之后的部分；
    /// 4. `git:` 来源：取路径里 `git/<host>/<repo>/` 之后的部分。
    ///
    /// 都不匹配时退回 [`Self::format_display_path`]（home 目录替换为 `~`）。
    pub(crate) fn get_short_path(
        &self,
        full_path: &str,
        source_info: Option<&SourceInfo>,
    ) -> String {
        let normalized_full_path = full_path.replace('\\', "/");
        if let Some(info) = source_info
            && let Some(base_dir) = info.base_dir.as_deref()
            && self.is_package_source(Some(info))
        {
            let normalized_base_dir = base_dir.replace('\\', "/");
            if let Some(npm_root) = npm_root_of(&normalized_base_dir)
                && normalized_full_path.starts_with(&format!("{npm_root}/"))
            {
                return posix_relative(&normalized_base_dir, &normalized_full_path);
            }
            let relative = native_relative(base_dir, full_path);
            if !relative.is_empty()
                && relative != "."
                && !relative.starts_with("..")
                && !native_is_absolute(&relative)
            {
                return relative.replace('\\', "/");
            }
        }

        let source = source_info.map(|info| info.source.as_str()).unwrap_or("");
        if let Some(captures) = node_modules_match(&normalized_full_path)
            && source.starts_with("npm:")
        {
            return captures.to_string();
        }
        if let Some(captures) = git_path_match(&normalized_full_path)
            && source.starts_with("git:")
        {
            return captures.to_string();
        }
        self.format_display_path(full_path)
    }
}
