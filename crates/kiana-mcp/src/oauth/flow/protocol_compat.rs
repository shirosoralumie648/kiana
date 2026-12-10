//! 提供 OAuth 各阶段共享的 HTTP 客户端、端点校验和 URL 工具。
//! 保留 JavaScript 在属性取值、空白切分和表单参数设置上的语义。

use std::sync::Arc;

use kiana_json::js_string::js_string;
use serde_json::Value;
use url::Url;

use crate::auth_provider::{
    FetchInit, FetchResponse, McpFetch, McpTransportError, ReqwestFetch, validate_endpoint,
};
use crate::oauth::discovery::{invalid_url, js_url};
use crate::oauth::errors::{OAuthFailure, OAuthInsecureEndpointError};

// ---------------------------------------------------------------------------
// 内部工具
// ---------------------------------------------------------------------------

/// 默认的 `McpFetch`（TS 的 `globalThis.fetch`；Rust 侧是 [`ReqwestFetch`]）。
///
/// `OnceLock` 保证进程内只构造一次：所有未显式传 `fetch` 的调用共享同一个实例；测试通过
/// `OAuthFlowOptions::fetch` 等选项注入自己的 [`McpFetch`]。
pub(super) fn default_fetch() -> Arc<dyn McpFetch> {
    use std::sync::OnceLock;
    static DEFAULT: OnceLock<Arc<dyn McpFetch>> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| ReqwestFetch::new().shared()))
}

/// Keeps the configured MCP server as the trust source for all OAuth requests.
pub(super) struct SourceScopedFetch {
    pub(super) source: Url,
    pub(super) inner: Arc<dyn McpFetch>,
}

impl SourceScopedFetch {
    async fn validate_hop(&self, source: &Url, target: &Url) -> Result<(), McpTransportError> {
        validate_endpoint(source, target).map_err(McpTransportError::network)?;
        let source_origin = source.origin();
        if source_origin != self.source.origin() && source_origin != target.origin() {
            self.inner.validate_target(source, target).await?;
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl McpFetch for SourceScopedFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        self.inner.fetch_with_source(&self.source, url, init).await
    }

    async fn validate_target(&self, source: &Url, target: &Url) -> Result<(), McpTransportError> {
        self.validate_hop(source, target).await?;
        self.inner.validate_target(&self.source, target).await
    }

    async fn fetch_with_source(
        &self,
        source: &Url,
        target: &Url,
        init: FetchInit,
    ) -> Result<FetchResponse, McpTransportError> {
        self.validate_hop(source, target).await?;
        self.fetch(target, init).await
    }
}

/// 使用 WHATWG 语义解析绝对 URL。
pub(super) fn new_url(input: &str, field: &str) -> Result<Url, OAuthFailure> {
    js_url::parse(input).map_err(|_| invalid_url(field))
}

/// 使用 WHATWG 语义从基础地址解析默认 OAuth 端点。
pub(super) fn new_url_relative(base: &Url, relative: &str) -> Result<Url, OAuthFailure> {
    js_url::parse_relative(base, relative).map_err(|_| invalid_url("authorization server base URL"))
}

/// `value ?? fallback`：只有 `undefined`/`null` 是 nullish（JS 的 `??` 不会跳过 `""`、`0`、`false`）。
pub(super) fn js_nullish(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| !value.is_null())
}

/// `new URL(value)`：参数先经 `String(value)` 强制转换（`new URL(5)`、`new URL(["https://x"])`）。
///
/// TS 的 `metadata?.token_endpoint ?? new URL("/token", …)` 把原始属性值直接交给 `new URL`；
/// 只有 nullish 才走回退路径（见 [`js_nullish`]）。
pub(super) fn new_url_from_js(value: &Value, field: &str) -> Result<Url, OAuthFailure> {
    new_url(&js_string(Some(value)), field)
}

/// 兼容数组中的精确匹配和旧服务端以字符串声明能力时的子串匹配。
pub(super) fn js_includes(
    value: Option<&Value>,
    needle: &str,
    field: &str,
) -> Result<bool, OAuthFailure> {
    let problem = match value {
        None => "is missing",
        Some(Value::Null) => "is null",
        Some(Value::String(text)) => return Ok(text.contains(needle)),
        Some(Value::Array(items)) => {
            return Ok(items.iter().any(|item| item.as_str() == Some(needle)));
        }
        Some(_) => "has an unexpected type",
    };
    Err(OAuthFailure::type_error(format!(
        "The authorization server returned invalid OAuth metadata. The {field} field {problem}. Ask the server administrator to publish {field} as an array of strings."
    )))
}

/// `value.length`：数组是元素数，字符串是 UTF-16 码元数；其余类型没有 `length`（`undefined`）。
pub(super) fn js_length(value: Option<&Value>) -> Option<usize> {
    match value {
        Some(Value::Array(items)) => Some(items.len()),
        Some(Value::String(text)) => Some(text.encode_utf16().count()),
        _ => None,
    }
}

/// `\s`（JS 正则，不含 `u` 标志）：`[\t\n\v\f\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}
/// \u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]`。
///
/// 与 Rust 的 `char::is_whitespace` 不同：`U+0085`（NEL）**不是** JS 的 `\s`，`U+FEFF` 是。
/// 与 `oauth::discovery` 里的同名私有函数一致（避免跨单元改别人文件）。
fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `text.split(/\s+/)` 的等价物（空串得到空列表；JS 得到 `[""]`，但调用点都过滤空串或做
/// `includes`，两者等价）。
pub(super) fn split_js_whitespace(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    for (index, ch) in text.char_indices() {
        if is_js_whitespace(ch) {
            if let Some(begin) = start.take() {
                parts.push(&text[begin..index]);
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(begin) = start {
        parts.push(&text[begin..]);
    }
    parts
}

/// `URLSearchParams.set(name, value)`：同名参数原位替换第一个、删除其余；不存在则追加。
pub(super) fn params_set(params: &mut Vec<(String, String)>, name: &str, value: impl Into<String>) {
    let value = value.into();
    let mut replaced = false;
    params.retain_mut(|(key, item)| {
        if key == name {
            if replaced {
                return false;
            }
            replaced = true;
            *item = value.clone();
        }
        true
    });
    if !replaced {
        params.push((name.to_owned(), value));
    }
}

/// `url.searchParams.set(name, value)`：解析现有查询、`params_set` 后重新序列化
/// （`application/x-www-form-urlencoded`：空格写 `+`，`~!*'()` 等转义）。
///
/// `URLSearchParams` 的 `set` 会重写**整个**查询串，因此这里也必须解码后重新编码
/// （`%20` → `+`、`%2D` → `-`），而不是字符串拼接。
pub fn search_params_set(url: &mut Url, name: &str, value: &str) {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, item)| (key.into_owned(), item.into_owned()))
        .collect();
    params_set(&mut pairs, name, value);
    if pairs.is_empty() {
        url.set_query(None);
        return;
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(
            pairs
                .iter()
                .map(|(key, item)| (key.as_str(), item.as_str())),
        )
        .finish();
    url.set_query(Some(&query));
}

/// 识别 localhost、IPv4 回环网段和 IPv6 回环地址。
pub fn loopback(hostname: &str) -> bool {
    let hostname = hostname.strip_suffix('.').unwrap_or(hostname);
    let unbracketed = hostname
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(hostname);
    hostname.eq_ignore_ascii_case("localhost")
        || unbracketed
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// `applicationType(redirect_uris)`：无法解析的 URI 被跳过；任一已解析 URI 的 scheme 非
/// http(s) 或 hostname 是 loopback → `"native"`，否则 `"web"`（MCP SEP-837）。
///
/// TS: `oauth/flow.ts#applicationType`（模块内）。
pub fn application_type(redirect_uris: &[&str]) -> &'static str {
    let native = redirect_uris.iter().any(|uri| {
        let Ok(url) = js_url::parse(uri) else {
            return false;
        };
        !matches!(url.scheme(), "http" | "https") || loopback(url.host_str().unwrap_or(""))
    });
    if native { "native" } else { "web" }
}

/// `secureEndpoint(value)`：非 https 且非 loopback → [`OAuthInsecureEndpointError`]。
///
/// TS: `oauth/flow.ts#secureEndpoint`（模块内）。
pub fn secure_endpoint(value: &str) -> Result<Url, OAuthFailure> {
    let url = new_url(value, "endpoint URL")?;
    if url.scheme() != "https"
        && !(url.scheme() == "http" && loopback(url.host_str().unwrap_or("")))
    {
        return Err(OAuthFailure::from(OAuthInsecureEndpointError::new(
            url.as_str(),
        )));
    }
    Ok(url)
}
