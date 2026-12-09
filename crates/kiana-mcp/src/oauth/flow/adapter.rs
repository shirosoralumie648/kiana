//! 将 OAuth 客户端提供方接入 MCP 传输层的认证接口。
//! 在多个未授权请求之间共享刷新任务，并在需要时发起权限升级。

use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use futures::FutureExt as _;
use kiana_json::js_string::{is_truthy, js_string};
use serde_json::Value;

use crate::auth_provider::{AuthProvider, McpTransportError, UnauthorizedContext};
use crate::oauth::discovery::parse_www_authenticate;
use crate::oauth::errors::{McpOAuthAuthorizationRequiredError, OAuthFailure};
use crate::oauth::types::{OAuthChallenge, OAuthTokens};

use super::orchestration::{OAuthFlowOptions, OAuthFlowResult, authorize_mcp};
use super::provider_contract::OAuthClientProvider;
use super::token::step_up_scope;

/// `granted?.scope` 的**原始值**（`OAuthTokens` 是宽松对象，`scope` 可以不是字符串）。
///
/// TS 把 `granted?.scope` 直接交给 `stepUpScope`：`scope?.split(/\s+/)` 只对 `null`/缺失
/// 短路，其他非字符串值返回 TypeError 并指出无效的权限字段。类型化的
/// [`OAuthTokens::scope`] 把非字符串读成 `None`，会静默忽略——这里改为返回错误（评审
/// finding 5）。
///
/// TS: `oauth/flow.ts#stepUpScope`（`scope?.split(/\s+/)`）。
fn raw_scope_value(tokens: Option<&OAuthTokens>) -> Result<Option<String>, McpTransportError> {
    match tokens.and_then(|tokens| tokens.get("scope")) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(scope)) => Ok(Some(scope.clone())),
        Some(_) => Err(McpTransportError::network(
            "The saved OAuth scope is invalid. Kiana needs a space-separated scope string to request additional permissions. Sign in again to refresh the credentials and check that the provider returns scope as a string.",
        )),
    }
}

/// `access_token` 的 JS 归一化（[`AuthProvider::token`] 的 `Option<String>` 近似）。
///
/// TS 的 `AuthProvider.token` 类型是 `string | undefined`，但存储（`mcp-auth.json` / 自定义
/// store）是手写 JSON，运行期值可以是任意类型：传输层按**真值**决定是否加 `Authorization`
/// 头，`String()` 只发生在模板字符串里。Rust 的 `Option<String>` 只能表达两态——
/// 真值（非字符串经 `String()` 归一）与"没有令牌"（假值）。
fn normalized_access_token(tokens: &OAuthTokens) -> Option<String> {
    match tokens.get("access_token") {
        Some(Value::String(token)) => Some(token.clone()),
        // 非字符串真值经传输层的模板字符串转换；假值（`0`/`false`/`null`）当作没有令牌。
        Some(value) if is_truthy(Some(value)) => Some(js_string(Some(value))),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// adaptOAuthProvider
// ---------------------------------------------------------------------------

/// 共享的一次刷新：并发 401 都 await 同一个 `Shared` future。
type SharedFlight =
    futures::future::Shared<futures::future::BoxFuture<'static, Result<(), McpTransportError>>>;

/// `adaptOAuthProvider(provider)` 返回的 [`AuthProvider`]。
///
/// `in_flight` 最多保存一次进行中的刷新：第一个 401 在锁内放入，后续并发 401 克隆同一个
/// `Shared` future 并等待。锁内只读写槽位；首个 flight 的构造（`start_flight`，含
/// `Handle::try_current()` 与 `Handle::spawn`）也在锁内，但锁内不 `await`，`flight.await`
/// 在锁外；槽位由 flight 自己在结束时清空（有 tokio 运行时时，后台驱动任务持有一份
/// clone，发起者被丢弃也不会漏掉这次刷新）。
struct AdaptedOAuthProvider {
    provider: Arc<dyn OAuthClientProvider>,
    in_flight: Arc<Mutex<Option<SharedFlight>>>,
}

/// 取 `in_flight` 槽位；互斥锁中毒时继续使用内部值。
///
/// 这个锁保护的只是 `Option<SharedFlight>` 的读取、替换与清空；首个 flight 的构造与后台
/// spawn 也发生在持锁期间（见 `AdaptedOAuthProvider::start_flight`），但锁内从不 `await`。
/// 槽位没有需要回滚的中间状态，因此某个持有者 panic 后没有理由拒绝后续调用（TS 没有锁，
/// 也不会出现这种状态）。
fn lock_in_flight(slot: &Mutex<Option<SharedFlight>>) -> MutexGuard<'_, Option<SharedFlight>> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl AdaptedOAuthProvider {
    /// 启动一次共享的 `authorizeMcp` 链（`Promise.resolve(...).then(...).finally(...)`）。
    fn start_flight(
        &self,
        context: UnauthorizedContext,
        insufficient_scope: bool,
        challenge: OAuthChallenge,
    ) -> SharedFlight {
        let provider = Arc::clone(&self.provider);
        let slot = Arc::clone(&self.in_flight);
        let server_url = context.server_url.as_str().to_owned();
        let fetch = context.fetch;
        let resource_metadata_url = challenge.resource_metadata_url;
        let challenge_scope = challenge.scope;
        let work = async move {
            // `Promise.resolve(insufficientScope ? provider.tokens() : undefined)`
            let granted = if insufficient_scope {
                provider.tokens().await.map_err(McpTransportError::from)?
            } else {
                None
            };
            let scope = if insufficient_scope {
                // TS 的 `stepUpScope(granted?.scope, challenge.scope)`：`if (!challenged) return
                // undefined` 在**读取 granted 之前**短路，所以只有 challenged 非空时才会碰
                // `granted.scope`（非字符串在那里抛 TypeError）。
                match challenge_scope.as_deref().filter(|scope| !scope.is_empty()) {
                    Some(challenged) => step_up_scope(
                        raw_scope_value(granted.as_ref())?.as_deref(),
                        Some(challenged),
                    ),
                    None => None,
                }
            } else {
                challenge_scope
            };
            let options = OAuthFlowOptions {
                server_url,
                authorization_code: None,
                iss: None,
                scope,
                resource_metadata_url,
                authorization_server_metadata_url: None,
                fetch: Some(fetch),
                signal: None,
                skip_issuer_validation: false,
                skip_refresh: insufficient_scope,
                accept_unadvertised_iss: false,
            };
            match authorize_mcp(provider.as_ref(), &options).await {
                Ok(OAuthFlowResult::Authorized) => Ok(()),
                Ok(OAuthFlowResult::Redirect) => Err(McpTransportError::from(OAuthFailure::from(
                    McpOAuthAuthorizationRequiredError::new(),
                ))),
                Err(error) => Err(McpTransportError::from(error)),
            }
        };
        // `.finally(() => { inFlight = undefined })`：flight 结束后清空槽位（只可能是它自己）。
        let flight = async move {
            let result = work.await;
            *lock_in_flight(&slot) = None;
            result
        }
        .boxed()
        .shared();
        // TS 的 `inFlight` 是**已经启动**的 promise（`Promise.resolve(...).then(...)`）：即使
        // 发起它的 `onUnauthorized` 被丢弃（请求被 abort），刷新与 `saveTokens` 也会跑完。
        // Rust 的 future 是惰性的，因此用一个后台任务驱动共享 future；没有 tokio 运行时时
        // 退回惰性语义（与修复前一致）。
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let driver = flight.clone();
            handle.spawn(async move {
                let _ = driver.await;
            });
        }
        flight
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl AuthProvider for AdaptedOAuthProvider {
    /// `token: async () => (await provider.tokens())?.access_token`。
    ///
    /// 兼容旧的可选值接口。HTTP 传输使用 `try_token` 获取存储错误。
    /// 非字符串的 `access_token` 走 JS 真值与 `String()` 语义：真值经传输层的模板字符串
    /// 转换，假值（`0`、`false`、`null`）在这里变成 `None`；空串仍以 `Some("")` 返回，由传输层
    /// `headers()` 的 `!token.is_empty()` 过滤掉（对出站请求等同于没有令牌，§30.14）。
    async fn token(&self) -> Option<String> {
        self.try_token().await.ok().flatten()
    }

    async fn try_token(&self) -> Result<Option<String>, McpTransportError> {
        let tokens = self
            .provider
            .tokens()
            .await
            .map_err(McpTransportError::from)?;
        Ok(tokens.as_ref().and_then(normalized_access_token))
    }

    /// 401 处理器：并发 401 共享一次刷新；令牌已被别的请求换掉时不重复刷新；
    /// `insufficient_scope` 走 step-up 授权；需要用户交互时抛
    /// [`McpOAuthAuthorizationRequiredError`] 等价的传输错误。
    async fn on_unauthorized(&self, context: UnauthorizedContext) -> Result<(), McpTransportError> {
        let challenge = parse_www_authenticate(context.header("www-authenticate").as_deref());
        let insufficient_scope = challenge.error.as_deref() == Some("insufficient_scope");
        // TS 的顺序：先看有没有 in-flight，再读当前令牌。
        if !insufficient_scope && !self.has_in_flight() && context.token.is_some() {
            let current = self
                .provider
                .tokens()
                .await
                .map_err(McpTransportError::from)?;
            // TS：`const current = (await provider.tokens())?.access_token;`
            //     `if (current !== undefined && current !== context.token) return;`
            // `current !== undefined` 是**属性存在**（值可以是 `null`/数字/对象），不是
            // "非空字符串"：修复前用 `access_token()` 读，非字符串值被当成缺失，于是多刷新
            // 一次（评审 finding 5）。这里先看原始键是否存在，再按 [`Self::token`] 的同一套
            // 归一化与 `context.token` 比较。
            let current_defined = current
                .as_ref()
                .is_some_and(|tokens| tokens.fields().contains_key("access_token"));
            if current_defined {
                let current = current.as_ref().and_then(normalized_access_token);
                // 另一个请求已经刷新过：当前令牌与刚被拒的不同，直接重试即可。
                if current != context.token {
                    return Ok(());
                }
            }
        }
        let flight = {
            let mut slot = lock_in_flight(&self.in_flight);
            match slot.as_ref() {
                Some(flight) => flight.clone(),
                None => {
                    let flight = self.start_flight(context, insufficient_scope, challenge);
                    *slot = Some(flight.clone());
                    flight
                }
            }
        };
        flight.await
    }

    fn has_on_unauthorized(&self) -> bool {
        true
    }
}

impl AdaptedOAuthProvider {
    fn has_in_flight(&self) -> bool {
        lock_in_flight(&self.in_flight).is_some()
    }
}

/// `adaptOAuthProvider(provider)`：把 [`OAuthClientProvider`] 适配成传输层的 [`AuthProvider`]。
///
/// 并发 401 共享**一次**刷新（`inFlight`），令牌已被替换时直接返回；`insufficient_scope`
/// 用 step-up 授权并跳过刷新；`REDIRECT` → [`McpOAuthAuthorizationRequiredError`]。
///
/// TS: `oauth/flow.ts#adaptOAuthProvider`。
pub fn adapt_oauth_provider(provider: Arc<dyn OAuthClientProvider>) -> Arc<dyn AuthProvider> {
    Arc::new(AdaptedOAuthProvider {
        provider,
        in_flight: Arc::new(Mutex::new(None)),
    })
}
