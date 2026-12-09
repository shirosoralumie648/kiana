use std::time::{SystemTime, UNIX_EPOCH};

use crate::oauth::errors::OAuthFailure;
use crate::oauth::flow::CredentialKind;
#[cfg(doc)]
use crate::oauth::flow::OAuthClientProvider;
use crate::oauth::types::{OAuthDiscoveryState, OAuthTokens, js_number};

use super::McpOAuthProvider;

impl McpOAuthProvider {
    /// `state()`：已有 `oauthState` 就复用，否则生成 32 随机字节的 hex 并**先保存**。
    ///
    /// 并发调用没有去重（§30.18）：两次调用可能各自生成并写入，后写者覆盖先写者，先返回的
    /// 调用方手里就是一个已经失效的 state（TS 同样如此）。这是 [`OAuthClientProvider`] 的
    /// 原生版本，总是返回 `String`；trait 实现把它包成 `Some`。
    pub async fn state(&self) -> Result<String, OAuthFailure> {
        if let Some(existing) = self
            .load()
            .await?
            .oauth_state
            .filter(|state| !state.is_empty())
        {
            return Ok(existing);
        }
        let state = random_state()?;
        let saved = state.clone();
        self.update(move |mut value| {
            value.oauth_state = Some(saved);
            value.clear_explicit_null("oauthState");
            value
        })
        .await?;
        Ok(state)
    }

    /// `tokens()`：读取已保存的令牌。
    ///
    /// 走 `load()`，因此受 URL 绑定与写链毒化约束。
    pub async fn tokens(&self) -> Result<Option<OAuthTokens>, OAuthFailure> {
        Ok(self.load().await?.tokens)
    }

    /// `saveTokens(tokens)`：同时写入/删除 `tokensExpireAt`。
    ///
    /// - `expires_in` 属性存在（包括显式 `null`）→ 写 `Date.now() + ToNumber(expires_in) * 1000`；
    ///   无法做数值转换时得到 `NaN`，序列化成 JSON `null`。
    /// - 属性缺失（`undefined`）→ 从状态里删除 `tokensExpireAt`（原有的显式 `null` 也一并删掉）。
    ///
    /// `tokens` 按值整体替换；本方法走 `update`，失败会毒化写链。
    pub async fn save_tokens(&self, tokens: &OAuthTokens) -> Result<(), OAuthFailure> {
        // TS 直接读属性并做 `tokens.expires_in * 1000`（JS `ToNumber`）：
        // `null`/`false` → 0、数字字符串/布尔按 `Number()`、无法转换 → `NaN`（JSON 写成 `null`）。
        // 只有属性**不存在**（`undefined`）才删除 `tokensExpireAt`。
        let expires_at = tokens
            .fields()
            .get("expires_in")
            .map(|expires_in| now_ms() + js_number(expires_in) * 1000.0);
        let tokens = tokens.clone();
        self.update(move |mut value| {
            value.tokens = Some(tokens);
            value.clear_explicit_null("tokens");
            // `delete next.tokensExpireAt` / `next.tokensExpireAt = expiresAt`：两种情况都清掉
            // 显式 null 标记（写入的 Some 本来就优先于标记）。
            value.tokens_expire_at = expires_at;
            value.clear_explicit_null("tokensExpireAt");
            value
        })
        .await
    }

    /// `saveCodeVerifier(verifier)`。
    ///
    /// 空串会原样写入存储，但随后的 `code_verifier()` 会把它当作缺失并报错（TS 的真值判断
    /// 同样把 `""` 视为没有 verifier）。走 `update`，失败会毒化写链。
    pub async fn save_code_verifier(&self, verifier: &str) -> Result<(), OAuthFailure> {
        let verifier = verifier.to_owned();
        self.update(move |mut value| {
            value.code_verifier = Some(verifier);
            value.clear_explicit_null("codeVerifier");
            value
        })
        .await
    }

    /// `codeVerifier()`：缺失或空串报 `No OAuth PKCE code verifier is stored`。
    pub async fn code_verifier(&self) -> Result<String, OAuthFailure> {
        self.load()
            .await?
            .code_verifier
            .filter(|verifier| !verifier.is_empty())
            .ok_or_else(|| OAuthFailure::error("No OAuth PKCE code verifier is stored"))
    }

    /// `invalidateCredentials(kind)`：按 [`CredentialKind`] 清除持久化字段。
    ///
    /// - `All`：clientInformation、tokens、tokensExpireAt、codeVerifier、discovery、oauthState；
    /// - `Client`：只清 clientInformation；
    /// - `Tokens`：清 tokens 与 tokensExpireAt；
    /// - `Verifier`：只清 codeVerifier；
    /// - `Discovery`：清 discovery（连同原始 JSON 一起丢弃）。
    ///
    /// `oauthState` 只在 `All` 时清除，`serverUrl` 永不删除。走 `update`，失败会毒化写链。
    pub async fn invalidate_credentials(&self, kind: CredentialKind) -> Result<(), OAuthFailure> {
        self.update(move |mut value| {
            if matches!(kind, CredentialKind::All | CredentialKind::Client) {
                value.client_information = None;
                value.clear_explicit_null("clientInformation");
            }
            if matches!(kind, CredentialKind::All | CredentialKind::Tokens) {
                value.tokens = None;
                value.tokens_expire_at = None;
                value.clear_explicit_null("tokens");
                value.clear_explicit_null("tokensExpireAt");
            }
            if matches!(kind, CredentialKind::All | CredentialKind::Verifier) {
                value.code_verifier = None;
                value.clear_explicit_null("codeVerifier");
            }
            if matches!(kind, CredentialKind::All | CredentialKind::Discovery) {
                value.discovery = None;
                value.discovery_raw = None;
                value.clear_explicit_null("discovery");
            }
            if matches!(kind, CredentialKind::All) {
                value.oauth_state = None;
                value.clear_explicit_null("oauthState");
            }
            value
        })
        .await
    }

    /// `saveDiscoveryState(discovery)`。
    ///
    /// 用新对象整体替换旧 discovery，同时丢弃旧 JSON 里的未知嵌套属性（TS 的
    /// `{...value, discovery}` 也是整体替换）。走 `update`，失败会毒化写链。
    pub async fn save_discovery_state(
        &self,
        discovery: &OAuthDiscoveryState,
    ) -> Result<(), OAuthFailure> {
        let discovery = discovery.clone();
        self.update(move |mut value| {
            value.discovery = Some(discovery);
            // `{...value, discovery}` 整体替换：原始 JSON 里未知的嵌套属性随旧对象消失。
            value.discovery_raw = None;
            value.clear_explicit_null("discovery");
            value
        })
        .await
    }

    /// `discoveryState()`：读取 typed 发现结果。
    ///
    /// 只返回能解析成 [`OAuthDiscoveryState`] 的部分；`discovery_raw` 里保留的未知嵌套属性
    /// 是序列化细节，从本方法看不到。走 `load()`，受 URL 绑定与毒化约束。
    pub async fn discovery_state(&self) -> Result<Option<OAuthDiscoveryState>, OAuthFailure> {
        Ok(self.load().await?.discovery)
    }
}

/// `Date.now()`：纪元毫秒。
pub(super) fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as f64)
        .unwrap_or(0.0)
}

/// `crypto.getRandomValues(new Uint8Array(32))` → 小写 hex（64 字符）。
///
/// 熵来自 `getrandom`（操作系统的 CSPRNG）；失败被包成 [`OAuthFailure::Error`]（消息以
/// `Failed to generate random bytes:` 开头），而不是 `TypeError`。
fn random_state() -> Result<String, OAuthFailure> {
    use std::fmt::Write as _;

    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| {
        OAuthFailure::error(format!("Failed to generate random bytes: {error}"))
    })?;
    let mut out = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}
