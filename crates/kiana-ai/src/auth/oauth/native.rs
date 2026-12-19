//! Native authorization callback parsing and account payload utilities.
use super::{Url, Value, form_urldecode, js_trim, query_param};
use std::sync::LazyLock;

/// JS 二进制字符串（`atob` 的返回值）→ Rust `String`：每个字节映射为一个 U+00XX 字符。
pub(crate) fn latin1_string(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| *byte as char).collect()
}

/// `parseAuthorizationInput` 的结果（anthropic 与 openai-codex 共用同一解析形状，改动需两边同步）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParsedAuthorizationInput {
    /// `code`（缺失 → `None`；空串保留为 `Some("")`）。
    pub code: Option<String>,
    /// `state`（同上）。
    pub state: Option<String>,
}

/// anthropic / openai-codex 的 `parseAuthorizationInput`。
///
/// 顺序：绝对 URL → `#`（`split("#", 2)`，第三个及以后的 `#` 被丢弃）→ `code=` 的
/// `URLSearchParams` → 整串当 code。
///
/// 输入先经 [`js_trim`]，空串返回全 `None`。`code=` 分支用 [`form_urldecode`]，因此 `+`
/// 解码为空格、重复键取第一个。绝对 URL 分支用 `Url::parse`，与 `new URL(value)` 一样
/// 要求带 scheme。
pub(crate) fn parse_authorization_input(input: &str) -> ParsedAuthorizationInput {
    let value = js_trim(input);
    if value.is_empty() {
        return ParsedAuthorizationInput::default();
    }
    if let Ok(url) = Url::parse(value) {
        return ParsedAuthorizationInput {
            code: query_param(&url, "code"),
            state: query_param(&url, "state"),
        };
    }
    if let Some((code, rest)) = value.split_once('#') {
        // JS `value.split("#", 2)` 只保留前两段：后续 `#` 之后的内容被丢弃。
        let state = rest.split('#').next().unwrap_or("");
        return ParsedAuthorizationInput {
            code: Some(code.to_string()),
            state: Some(state.to_string()),
        };
    }
    if value.contains("code=") {
        let params = form_urldecode(value);
        let get = |name: &str| {
            params
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        return ParsedAuthorizationInput {
            code: get("code"),
            state: get("state"),
        };
    }
    ParsedAuthorizationInput {
        code: Some(value.to_string()),
        state: None,
    }
}

/// `getProviderEnvValue("KIANA_OAUTH_CALLBACK_HOST") || "127.0.0.1"`（每次调用读取）。
///
/// 对应 TS 的函数级 `getCallbackHost()`（openai-codex / openrouter）；空串按缺失处理，
/// 回落到 `127.0.0.1`（[`crate::utils::provider_env::get_provider_env_value`] 的 `||` 语义）。
pub(crate) fn oauth_callback_host() -> String {
    crate::utils::provider_env::get_provider_env_value("KIANA_OAUTH_CALLBACK_HOST", None)
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

/// 模块初始化时读取的 `KIANA_OAUTH_CALLBACK_HOST`（anthropic / openai-chatgpt）。
///
/// 对应 TS 的模块级 `const CALLBACK_HOST = ...`：`LazyLock` 在进程内第一次调用时求值，
/// 之后修改环境变量不再生效。测试若要覆盖，必须在同一进程第一次使用之前设置。
pub(crate) fn oauth_callback_host_at_init() -> &'static str {
    static HOST: LazyLock<String> = LazyLock::new(oauth_callback_host);
    HOST.as_str()
}

/// `Math.max(0, value)` 的时长转换（毫秒，非有限值按 0 处理）。
pub(crate) fn delay_duration_ms(delay_ms: f64) -> u64 {
    if !delay_ms.is_finite() || delay_ms <= 0.0 {
        0
    } else {
        delay_ms as u64
    }
}

/// 构造一个 `serde_json::Value::Object`（键序即插入序）。
///
/// 键序靠工作区 `serde_json` 的 `preserve_order` feature（根 `Cargo.toml`）；没有它
/// `serde_json::Map` 会退化成按字典序排序的 `BTreeMap`，`JSON.stringify` 的字节级输出就
/// 不再一致。
pub(crate) fn json_object(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = serde_json::Map::with_capacity(pairs.len());
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

/// `JSON.stringify(value)`（错误消息里用）。
pub(crate) fn json_stringify(value: &Value) -> String {
    kiana_json::js_object::stringify(value)
}

/// `JSON.stringify(value)`，其中 `None` 对应 TS `readJson` 的失败结果 `null`
/// （错误消息里显示 `"null"`）。
pub(crate) fn json_stringify_nullable(value: Option<&Value>) -> String {
    value
        .map(json_stringify)
        .unwrap_or_else(|| "null".to_string())
}

/// `value` 中名为 `name` 的属性（非对象 / 数组 → `None`，与 JS 属性访问一致）。
pub(crate) fn object_field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(name),
        _ => None,
    }
}

/// `typeof value === "object" && value !== null`（数组也算对象，与 JS 一致）。
pub(crate) fn is_object_like(value: &Value) -> bool {
    matches!(value, Value::Object(_) | Value::Array(_))
}

/// `typeof value === "number" && Number.isFinite(value)` 的数值视图。
pub(crate) fn finite_number(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_f64()?;
    if number.is_finite() {
        Some(number)
    } else {
        None
    }
}
