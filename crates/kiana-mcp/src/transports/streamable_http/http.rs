use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use http::Method;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth_provider::{
    FetchBody, FetchInit, FetchResponse, JsHeaders, MAX_HTTP_ERROR_BODY_BYTES, McpTransportError,
    UnauthorizedContext,
};

use super::{ERROR_MESSAGE_BODY_CHARS, HttpSession, MAX_ERROR_BODY_BYTES, TransportInner};

// ---------------------------------------------------------------------------
// 辅助函数（§17.2）
// ---------------------------------------------------------------------------

/// 401，或带 `insufficient_scope` bearer challenge 的 403（step-up 授权）。
///
/// 正则逐字：`/(?:^|[\s,])error="?insufficient_scope"?/i`（§17.2、§27 的实测向量）：
/// `xerror="insufficient_scope"` 不匹配；`Bearer,error="insufficient_scope"` 匹配；引号可选；
/// 无尾边界（`error=insufficient_scopeX` 匹配）；`=` 旁有空格不匹配。
///
/// `\s` 展开成 **JS 的**空白集合，而不是 Rust `regex` 的 `\s`（Unicode `White_Space`）：
/// 两者在两个方向上都不同——JS 含 U+FEFF、不含 U+0085（NEL）。头值经 latin1 解码，
/// 所以 U+0085 是可达的：服务器发一个裸 0x85 字节就得到 `"Bearer\u{85}error=…"`。
/// 用 Rust 的 `\s` 会在这里匹配（多一次授权往返），JS 不会（§17.2 的「实际头值不含 BOM」
/// 只覆盖了 U+FEFF 方向，反方向是可观测的）。
///
/// 展开后的字符类 = `\t \n \x0B \x0C \r 空格 U+00A0 U+1680 U+2000–U+200A U+2028 U+2029
/// U+202F U+205F U+3000 U+FEFF` 加逗号。
pub(super) fn needs_authorization(response: &FetchResponse) -> bool {
    if response.status() == 401 {
        return true;
    }
    if response.status() != 403 {
        return false;
    }
    insufficient_scope_challenge(&response.header("www-authenticate").unwrap_or_default())
}

/// `needsAuthorization` 的正则部分（`www-authenticate` 的值；缺失视为 `""`）。
///
/// 单独拆出来是为了能用任意字符串测 `\s` 的集合——头值经 latin1 解码，`U+FEFF` 这种码位
/// 从网络字节走不到这里（`EF BB BF` 会变成三个 latin1 码位），但正则本身按 JS 的集合写。
pub(super) fn insufficient_scope_challenge(challenge: &str) -> bool {
    static REGEX: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let regex = REGEX.get_or_init(|| {
        regex::Regex::new(
            r#"(?i)(?:^|[\x09\x0A\x0B\x0C\x0D \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF},])error="?insufficient_scope"?"#,
        )
        .expect("the pattern is a literal and compiles")
    });
    regex.is_match(challenge)
}

/// `response.body !== null`。
///
/// fetch 的规范把 101/103/204/205/304 定为「无体状态」，`Response.body` 对这些状态总是 `null`
/// （Node 26 实测：204/205/304 都是 `null`），与服务器是否真的发了字节无关；其余状态总有一个
/// （可能立刻结束的）流。TS 的两处判定都写作 `!response.body`（`send` 的 SSE 分支与
/// `openSseStream`），因此 [`FetchResponse::has_body`] 还要叠上这个状态集合。
pub(super) fn response_has_body(response: &FetchResponse) -> bool {
    response.has_body() && !matches!(response.status(), 101 | 103 | 204 | 205 | 304)
}

/// `contentType(response)` = `headers.get("content-type")?.split(";", 1)[0]?.trim().toLowerCase()`。
///
/// 不能用 [`FetchResponse::content_type`]：那个辅助函数（在共享的 `auth_provider.rs` 里）用的是
/// Rust 的 `str::trim()` 与 `to_ascii_lowercase()`，而 JS 的 `trim()`/`toLowerCase()` 集合不同：
/// - `trim()`：JS 含 U+FEFF、**不含 U+0085（NEL）**；Rust `char::is_whitespace` 正好相反。
///   undici 把头字节按 latin1 解码，服务器发一个裸 0x85 字节，应用看到的是
///   `"text/event-stream\u{85}"`：JS 不 trim 它 → 与 `"text/event-stream"` 不等 → 抛
///   `Unsupported MCP response content type: text/event-stream`（Node 26 实测）；Rust 的
///   `str::trim()` 会 trim 掉 → 误判成 SSE。
/// - `toLowerCase()`：头值落在 latin1 域，JS 会把 `À`–`Þ`（`×` 除外）小写成 `à`–`þ`，
///   `to_ascii_lowercase()` 不会。JS 自身对这些字符的小写映射正好是 +0x20（已实测
///   `U+00C0..U+00DE` 全表），与 `A`–`Z` 的规则相同。
///
/// `split(";", 1)[0]` 的语义与 `str::split(';').next()` 一致（首个分号之前的部分，
/// 没有分号时整串）。
pub(super) fn content_type(response: &FetchResponse) -> Option<String> {
    let raw = response.header("content-type")?;
    let first = raw.split(';').next().unwrap_or("");
    Some(js_latin1_lowercase(kiana_json::js_string::js_trim(first)))
}

/// `String.prototype.toLowerCase()` 在 **latin1 域**（U+0000..=U+00FF）的等价物。
///
/// 头值经 [`crate::auth_provider::header_joined`] 按 latin1 逐字节解码，只可能落在这一域内。
/// 该域内 JS 的小写映射只有两段：`A`–`Z` 与 `À`–`Þ`（`×` U+00D7 除外）；`µ`（U+00B5）、
/// `ß`（U+00DF）、`ÿ`（U+00FF）等都映射到自身（Node 26 实测）。
fn js_latin1_lowercase(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            'A'..='Z' => char::from(ch as u8 + 32),
            '\u{00C0}'..='\u{00DE}' if ch != '\u{00D7}' => char::from(ch as u32 as u8 + 32),
            other => other,
        })
        .collect()
}

/// `describeHttpFailure(status, body)`（摘要按 UTF-16 代码单元切成 497 + `...`）。
///
/// 先按 JS `String.prototype.trim()` 去空白；摘要为空时不加 `: ` 后缀。调用方传入的
/// `body` 已在 `check_response` 里被截到 [`MAX_ERROR_BODY_BYTES`] 个单元，这里的
/// [`ERROR_MESSAGE_BODY_CHARS`] 是第二级、更短的截断。
pub(super) fn describe_http_failure(status: u16, body: &str) -> String {
    let text = kiana_json::js_string::js_trim(body);
    let snippet = if utf16_len(text) > ERROR_MESSAGE_BODY_CHARS {
        format!("{}...", utf16_prefix(text, ERROR_MESSAGE_BODY_CHARS - 3))
    } else {
        text.to_owned()
    };
    if snippet.is_empty() {
        format!("MCP HTTP request failed with status {status}")
    } else {
        format!("MCP HTTP request failed with status {status}: {snippet}")
    }
}

/// `text.length`（UTF-16 代码单元）。
pub(super) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// JS `text.slice(0, max_units)`：按 UTF-16 代码单元截断。
///
/// 若截断点落在代理对中间，JS 会留下一个孤立代理项，编码成 UTF-8 时变成 U+FFFD，
/// 因此这里直接补 U+FFFD（`String` 装不下孤立代理项，见 §22 的说明）。
fn utf16_prefix(text: &str, max_units: usize) -> String {
    let mut used = 0usize;
    let mut out = String::new();
    for ch in text.chars() {
        let width = ch.len_utf16();
        if used + width > max_units {
            if used < max_units {
                out.push('\u{fffd}');
            }
            break;
        }
        used += width;
        out.push(ch);
    }
    out
}

/// `new McpAbortError()`（`name === "AbortError"`，消息 `MCP request aborted`）。
pub(super) fn aborted() -> McpTransportError {
    McpTransportError::from(crate::jsonrpc::McpError::aborted())
}

#[derive(Clone, Copy)]
pub(super) enum HttpRoute<'a> {
    Streamable,
    LegacyGet,
    LegacyPost(&'a Url),
}

impl TransportInner {
    /// `close()`（§17.5）：**不**问认证提供方（复用 `lastToken`），DELETE 1 秒超时且失败被忽略。
    ///
    /// 步骤：幂等检查（第二次调用直接返回，不重复 DELETE/`emit_close`）→ 取消令牌（在途
    /// fetch 与 SSE 读循环随之结束）→ 有会话时用旧 token 尽力发 DELETE → `emit_close`。
    /// DELETE 的任何失败都不会返回错误；但 `emit_close` 里监听器返回的错误会向上传播。
    pub(super) async fn close(&self) -> Result<(), McpTransportError> {
        if !self.begin_close() {
            return Ok(());
        }
        let session = self.session();
        if self.started.load(Ordering::SeqCst)
            && session.session_id().is_some()
            && session.legacy_endpoint.get().is_none()
            && !session.cancellation_error().is_session_expired()
        {
            // 只读记录，不调用 provider.token()：刷新可能要走网络，close 不能等它。
            let token = self.last_token.lock().ok().and_then(|token| token.clone());
            if let Ok((headers, _)) =
                self.build_headers(&session, HttpRoute::Streamable, &[], token.as_deref())
            {
                let init = FetchInit::with_method(Method::DELETE)
                    .with_headers(headers)
                    .with_timeout(Some(Duration::from_millis(1_000)));
                // 尽力而为：服务器上的会话本来也会过期，错误一律忽略。
                if let Ok(mut response) = self.fetch.fetch(&self.url, init).await {
                    response.discard().await;
                }
            }
        }
        // 无论 DELETE 是否发出、是否成功，都通知 close 监听器（emit_close 自身幂等）。
        self.events.emit_close()
    }

    /// `authorizedFetch(method, init, signal?)`（§17.6、§30.14）。
    ///
    /// `signal` 只阻止**派发**：拿 token 或恢复授权可能要等，期间被调用方放弃的请求不得再上线；
    /// 它不会中止共享的恢复。出站 fetch 用 transport 自己的令牌。
    ///
    /// 重试上限是一次：只有第一轮（`attempt == 0`）的 401 / `insufficient_scope` 403 会交给
    /// provider；provider 返回 `Err` 时直接抛给调用方。每轮都重新走 `headers()`，因为
    /// provider 可能在 `on_unauthorized` 里刷新了 token。
    ///
    /// 被拒响应的前 64 KiB 读入 `UnauthorizedContext`，读取失败时交付空体。
    pub(super) async fn authorized_fetch(
        &self,
        session: &HttpSession,
        route: HttpRoute<'_>,
        method: Method,
        extra_headers: Vec<(String, String)>,
        body: Option<String>,
        signal: Option<&CancellationToken>,
    ) -> Result<(FetchResponse, bool), McpTransportError> {
        tokio::select! {
            biased;
            _ = session.cancel.cancelled() => Err(session.cancellation_error()),
            result = self.fetch_with_auth(session, route, method, extra_headers, body, signal) => result,
        }
    }

    async fn fetch_with_auth(
        &self,
        session: &HttpSession,
        route: HttpRoute<'_>,
        method: Method,
        extra_headers: Vec<(String, String)>,
        body: Option<String>,
        signal: Option<&CancellationToken>,
    ) -> Result<(FetchResponse, bool), McpTransportError> {
        // `const onUnauthorized = this.options.authProvider?.onUnauthorized?.bind(...)`：在循环**之前**
        // 决定一次。TS 用 `onUnauthorized === undefined` 区分「没实现」，Rust 的 `on_unauthorized`
        // 缺省是 no-op，因此用 `has_on_unauthorized()` 判别（不能只看 `is_some()`）。
        let provider = self
            .options
            .auth_provider
            .as_ref()
            .filter(|provider| provider.has_on_unauthorized());
        let mut attempt = 0usize;
        loop {
            let token = self.token().await?;
            let (headers, sent_session) =
                self.build_headers(session, route, &extra_headers, token.as_deref())?;
            // 取 token 之后、发请求之前检查：已取消的请求不再上线；`signal` 不会中止已经发出
            // 的请求（那由 transport 令牌负责）。
            if signal.is_some_and(CancellationToken::is_cancelled) {
                return Err(aborted());
            }
            let mut init = FetchInit::with_method(method.clone())
                .with_headers(headers)
                .with_signal(Some(session.cancel.clone()));
            if let Some(body) = &body {
                init = init.with_body(FetchBody::Text(body.clone()));
            }
            let mut response = match route {
                HttpRoute::LegacyPost(endpoint) => {
                    self.fetch
                        .fetch_with_source(&self.url, endpoint, init)
                        .await?
                }
                HttpRoute::Streamable | HttpRoute::LegacyGet => {
                    self.fetch.fetch(&self.url, init).await?
                }
            };
            // `!onUnauthorized` 的分支：没有认证提供方（或它没实现 `on_unauthorized`）时直接返回
            // （401 → checkResponse 分类），**不**重试。
            let Some(provider) = provider else {
                return Ok((response, sent_session));
            };
            if attempt > 0 || !needs_authorization(&response) {
                return Ok((response, sent_session));
            }
            let body_bytes = response
                .read_truncated_bytes(MAX_HTTP_ERROR_BODY_BYTES)
                .await
                .unwrap_or_default();
            let context = UnauthorizedContext {
                status: response.status(),
                headers: response.headers().clone(),
                body: body_bytes,
                server_url: self.url.clone(),
                fetch: Arc::clone(&self.fetch),
                token: token.clone(),
            };
            response.discard().await;
            provider.on_unauthorized(context).await?;
            attempt += 1;
        }
    }

    /// `headers(extra)`：取 token（可能刷新）并记录 `lastToken`。
    ///
    /// 返回供本次请求使用的头与 token。副作用是更新 `last_token`（每次请求都写，含 `None`），
    /// 这是 `close()` 的 DELETE 唯一的 token 来源。并发请求各自写这个槽，最后写入者胜出。
    async fn token(&self) -> Result<Option<String>, McpTransportError> {
        // `...(token ? { token } : {})`：空串在 JS 里是假值，等同于没有 token（§30.14）。
        let token = match &self.options.auth_provider {
            Some(provider) => provider
                .try_token()
                .await?
                .filter(|token| !token.is_empty()),
            None => None,
        };
        if let Ok(mut slot) = self.last_token.lock() {
            *slot = token.clone();
        }
        Ok(token)
    }

    /// `buildHeaders(extra, token)`（§30.19 的顺序）：options.headers → extra → session →
    /// protocol version → Authorization。
    ///
    /// `options.headers` 先按 WHATWG `Headers` 的构造语义合并（同名 `append` 成 `", "`），其余
    /// 各层用 `set`：后写的同名头覆盖先写的（`JsHeaders` 保留该名字第一次出现的位置）。
    /// 任何非法头名/头值都会返回错误，从而让本次请求在发出去之前失败。
    fn build_headers(
        &self,
        session: &HttpSession,
        route: HttpRoute<'_>,
        extra: &[(String, String)],
        token: Option<&str>,
    ) -> Result<(JsHeaders, bool), McpTransportError> {
        let mut headers = match &self.options.headers {
            Some(pairs) => JsHeaders::from_pairs(
                pairs
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone())),
            )?,
            None => JsHeaders::new(),
        };
        for (name, value) in extra {
            headers.set(name.clone(), value.clone())?;
        }
        if matches!(route, HttpRoute::Streamable)
            && let Some(session_id) = session.session_id()
        {
            headers.set("Mcp-Session-Id", session_id)?;
        }
        if matches!(route, HttpRoute::Streamable)
            && let Some(version) = session
                .protocol_version
                .lock()
                .ok()
                .and_then(|slot| slot.clone())
                // TS 是 `if (this.protocolVersion)`——空串在 JS 里是假值，因此不发这个头
                // （`setProtocolVersion("")` 等价于没设置过；`McpClient` 不会传空串，但传输层
                // 可以被直接驱动，头是否出现是可观察的）。
                .filter(|version| !version.is_empty())
        {
            headers.set("MCP-Protocol-Version", version)?;
        }
        if let Some(token) = token {
            headers.set("Authorization", format!("Bearer {token}"))?;
        }
        let sent_session = matches!(route, HttpRoute::Streamable) && headers.has("Mcp-Session-Id");
        Ok((headers, sent_session))
    }

    /// `checkResponse(response)`（§17.7、§30.7、§30.13）。
    ///
    /// 调用点必须在本函数**之后**才 `capture_session`：404 的 `McpSessionExpiredError` 判定用的是
    /// **旧的** session id。
    ///
    /// 分类：401 → `McpAuthRequiredError`（没有 `WWW-Authenticate` 时该字段为 `None`）；
    /// 404 且已有会话 → `McpSessionExpiredError`；其余非 2xx → `McpHttpError`，消息里的摘要由
    /// `describe_http_failure` 生成。体读取失败被当作空串，不影响状态码分类。
    pub(super) async fn check_response(
        response: &mut FetchResponse,
        sent_session: bool,
    ) -> Result<(), McpTransportError> {
        if response.ok() {
            return Ok(());
        }
        let text = response
            .read_truncated_text(MAX_HTTP_ERROR_BODY_BYTES)
            .await
            .unwrap_or_default();
        // `${text.slice(0, 8192)} `.slice(0, -1)：等价于 8192 个 UTF-16 代码单元的副本。
        let body = utf16_prefix(&text, MAX_ERROR_BODY_BYTES);
        let status = response.status();
        if status == 401 {
            return Err(McpTransportError::auth_required(
                response.header("www-authenticate"),
                body,
            ));
        }
        if status == 404 && sent_session {
            return Err(McpTransportError::session_expired(body));
        }
        Err(McpTransportError::http(
            status,
            describe_http_failure(status, &body),
            body,
        ))
    }
}

impl HttpSession {
    /// Only keep a non-empty identifier from a response belonging to this session generation.
    pub(super) fn capture_session(&self, response: &FetchResponse) {
        if let Some(session_id) = response.header("mcp-session-id")
            && !session_id.is_empty()
            && let Ok(mut slot) = self.session_id.lock()
        {
            *slot = Some(session_id);
        }
    }
}
