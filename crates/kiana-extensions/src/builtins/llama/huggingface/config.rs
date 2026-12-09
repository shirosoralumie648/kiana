use super::DEFAULT_HUGGING_FACE_URL;

pub(super) fn resolve_base_url(explicit: Option<&str>, endpoint: Option<&str>) -> String {
    let mirror = || {
        let endpoint = endpoint?.trim();
        let (scheme, _) = endpoint.split_once("://")?;
        let url = url::Url::parse(endpoint).ok()?;
        if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        Some(url.to_string())
    };
    explicit
        .map(str::to_owned)
        .or_else(mirror)
        .unwrap_or_else(|| DEFAULT_HUGGING_FACE_URL.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

/// 进程环境（`None` 表示读取 `process.env`）。
///
/// `Some(map)` 时只查 map、不读进程环境（测试与需要确定性的调用方使用）；`None` 走
/// `std::env::var_os`，非 UTF-8 的值经 `to_string_lossy` 有损替换为 `String`。
fn env_value(env: Option<&indexmap::IndexMap<String, String>>, name: &str) -> Option<String> {
    match env {
        Some(values) => values.get(name).cloned(),
        None => std::env::var_os(name).map(|value| value.to_string_lossy().into_owned()),
    }
}

/// `readToken(path)`：读文件 + trim；任何错误 → `None`。
///
/// 用 [`kiana_json::js_string::js_trim`] 而不是 `str::trim`：JS 的 `String.prototype.trim`
/// 与 Rust 的空白字符集合不同（例如 U+FEFF 在 JS 里算空白）。文件不存在、无权限、不是
/// UTF-8 或 trim 后为空都折叠成 `None`，调用方无法区分这些情况，只会尝试下一个候选路径。
async fn read_token(path: &str) -> Option<String> {
    let token = tokio::fs::read_to_string(path).await.ok()?;
    let token = kiana_json::js_string::js_trim(&token);
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

/// `findHuggingFaceToken(env = process.env)`。
///
/// 顺序（去重、保序）：`HF_TOKEN`（trim 后非空）→ `HF_TOKEN_PATH` → `$HF_HOME/token` →
/// `$XDG_CACHE_HOME/huggingface/token` → `~/.cache/huggingface/token`。
///
/// `env = None` 读真实进程环境；`Some(map)` 只查该 map 里的 `HF_TOKEN`/`HF_TOKEN_PATH`/
/// `HF_HOME`/`XDG_CACHE_HOME`。注意最后的 `~/.cache/huggingface/token` 仍来自
/// `dirs::home_dir()`（读取真实的 home），传自定义 map 也绕不开它——与 TS 传自定义 `env`
/// 时仍调用 `homedir()` 一致。路径列表按 `new Set(paths)` 去重：同一路径出现多次只读一次，
/// 但相对顺序不变。拿不到 home 时最后一项被跳过。
/// 函数只做文件 IO，不返回错误——所有失败都表现为继续下一个候选，最终 `None`。
pub async fn find_huggingface_token(
    env: Option<&indexmap::IndexMap<String, String>>,
) -> Option<String> {
    if let Some(from_environment) = env_value(env, "HF_TOKEN") {
        let trimmed = kiana_json::js_string::js_trim(&from_environment);
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    let mut paths: Vec<String> = Vec::new();
    if let Some(path) = env_value(env, "HF_TOKEN_PATH")
        && !path.is_empty()
    {
        paths.push(path);
    }
    if let Some(home) = env_value(env, "HF_HOME")
        && !home.is_empty()
    {
        paths.push(
            std::path::Path::new(&home)
                .join("token")
                .to_string_lossy()
                .into_owned(),
        );
    }
    if let Some(cache) = env_value(env, "XDG_CACHE_HOME")
        && !cache.is_empty()
    {
        paths.push(
            std::path::Path::new(&cache)
                .join("huggingface")
                .join("token")
                .to_string_lossy()
                .into_owned(),
        );
    }
    if let Some(home) = dirs::home_dir() {
        paths.push(
            home.join(".cache")
                .join("huggingface")
                .join("token")
                .to_string_lossy()
                .into_owned(),
        );
    }

    // `new Set(paths)`：去重且保留首次出现顺序。
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| seen.insert(path.clone()));
    for path in paths {
        if let Some(token) = read_token(&path).await {
            return Some(token);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_only_valid_hugging_face_mirrors() {
        assert_eq!(
            resolve_base_url(None, Some(" https://mirror.example/hf/// ")),
            "https://mirror.example/hf"
        );
        assert_eq!(
            resolve_base_url(None, Some("http://localhost:8080/")),
            "http://localhost:8080"
        );
        assert_eq!(
            resolve_base_url(
                Some("https://explicit.example/"),
                Some("https://mirror.example")
            ),
            "https://explicit.example"
        );
        for endpoint in [
            None,
            Some("   "),
            Some("https://"),
            Some("http:missing-slashes.example"),
            Some("file:///path"),
            Some("https://user:pass@mirror.example"),
            Some("https://mirror.example?mode=invalid"),
            Some("https://mirror.example#fragment"),
        ] {
            assert_eq!(resolve_base_url(None, endpoint), DEFAULT_HUGGING_FACE_URL);
        }
    }
}
