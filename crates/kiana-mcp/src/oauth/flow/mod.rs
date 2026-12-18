//! 提供 MCP OAuth 的授权、动态客户端注册、令牌请求和凭据接口。
//! 串联发现与授权流程，并为传输层提供并发刷新适配器。

/*!
`oauth/flow.ts`：PKCE、授权 URL、令牌请求、动态客户端注册、`runFlow` 与
`adaptOAuthProvider`（`docs/wiki/reference/spec/telemetry-mcp.md` §18.4、§25 第 12–13 条、§27.3、§29）。

TS 源：`packages/mcp/src/oauth/flow.ts`
（改编自 `modelcontextprotocol/typescript-sdk` v1.29.0 `src/client/auth.ts`，MIT，
见 `oauth` 模块文档的许可声明）。

# 契约面（`oauth/index.ts` 的 13 个名字）

[`OAuthClientProvider`]（异步 trait，`oauth-provider` 实现它）、[`OAuthClientMetadataDocument`]、
[`OAuthFlowOptions`]、[`OAuthFlowResult`]、[`TokenRequestOptions`]、
[`AddClientAuthentication`]、[`start_authorization`]、[`register_client`]、
[`exchange_authorization_code`]、[`refresh_authorization`]、[`step_up_scope`]、
[`authorize_mcp`]、[`adapt_oauth_provider`]。

模块内（**不**进包根再导出，§30.1）：[`loopback`]、[`application_type`]、[`secure_endpoint`]、
[`select_client_auth_method`]、[`apply_client_authentication`]、[`pkce`]、[`token_request`]、
[`with_scope`]、[`run_flow`]，以及它们用到的选项/结果结构体与 [`ClientAuthMethod`]、
[`CredentialKind`]、[`Pkce`]。

# 逐字复刻的怪癖（不要"改进"）

- **PKCE**：32 随机字节（`crypto.getRandomValues`）→ verifier = 这些字节的 base64url（无
  padding，43 字符）；challenge = base64url(SHA-256(UTF-8(verifier)))。`getrandom` + `sha2`。
- **授权 URL 的查询串**：顺序为 `response_type`、`client_id`、`code_challenge`、
  `code_challenge_method`、`redirect_uri`，然后按真值追加 `state`、`scope`、
  `prompt=consent`（仅当 `scope` 按 `/\s+/` 切分后含 `offline_access`）、`resource`。
  全部走 `URLSearchParams.set` 语义：同名参数**原位**替换（保持位置），新参数追加。
  这里用 [`search_params_set`] 复刻（`url` crate 没有等价 API）。
- **`\s` 是 JS 正则的集合**（`is_js_whitespace`），不是 Rust 的 `char::is_whitespace`
  （`U+0085` 在 JS 里不是空白，`U+FEFF` 是）。
- **JSON body 的键序/键位**：DCR 体是 `{...clientMetadata, application_type: …,
  ...(scope ? {scope} : {})}`，JS 的对象字面量对已存在的键只改值、保持位置；`refresh_token`
  的合并是 `{refresh_token: old, ...serverTokens}`，服务端返回的 rotate 后的 token **覆盖**
  传入值、但键仍在第一位（`shares one refresh … when refresh tokens rotate` 依赖它）。
  写出必须用 `kiana_json::js_object::stringify`（整数样式键前置、`1.0` → `1`、`-0` → `0`），
  不能用 `serde_json::to_string`。
- **原始属性值的 JS 强制转换**：`??` 只跳过 `undefined`/`null`（`js_nullish`）；
  `.includes` 对字符串是子串、对数组是严格相等（`js_includes`）；`.length` 只对
  字符串/数组存在（`js_length`）；`new URL(v)`、模板字符串与 `URLSearchParams.set` 都做
  `String(v)`；`if (x)` 是 JS 真值（[`kiana_json::js_string::is_truthy`]）。这些语义用于
  手工构造/损坏的元数据、客户端信息与令牌，错误文案逐字复刻 V8 的 TypeError。
- **令牌错误优先级**：body 里的 `error` 字符串先于 HTTP 状态判定
  （`OAuthError(error, error_description ?? error, error_uri ?? undefined)`），否则非 ok →
  `OAuthError("server_error", \`HTTP {status}: {text}\`)`。
- **`||` 而不是 `??` 的 scope 回退**：`options.scope || scopes_supported.join(" ") ||
  clientMetadata.scope`；空串（含 `scopes_supported: []` 拼出的 `""`）会继续下落。
- **`iss` 矩阵（RFC 9207）**：`iss !== undefined || metadata?
  .authorization_response_iss_parameter_supported` 时校验 `iss === metadata?.issuer`；
  没有元数据时 `expected` 是 `undefined`，任何 `iss` 都不匹配。
- **刷新失败的下落规则**：重新抛出的只有 signal 已 abort、`OAuthInsecureEndpointError`、
  以及 code 不是 `server_error` 的 `OAuthError`；其余错误（`server_error`、
  [`OAuthFailure::Transport`] 传输/网络错误、令牌解析失败或 URL 强转产生的普通
  `Error`/`TypeError`）都回落到新授权。
- **`authorizeMcp` 只重试一次**：`invalid_client`/`unauthorized_client` →
  `invalidateCredentials("all")`；`invalid_grant` → `invalidateCredentials("tokens")`。
- **`adaptOAuthProvider`**：并发 401 共享**同一个** `inFlight` future；令牌已被别的请求换掉时
  直接返回（不再刷新）；`insufficient_scope` 用 [`step_up_scope`] 合并旧 scope 并
  `skipRefresh`；`REDIRECT` → [`McpOAuthAuthorizationRequiredError`]。TS 的 `inFlight` 是
  **已启动**的 promise：发起它的请求被 abort 后刷新仍会跑完（含 `saveTokens`），因此 Rust
  侧用一个后台任务驱动共享 future（见 `AdaptedOAuthProvider::start_flight`）。

# 执行流程（[`run_flow`]）

两条入口最终都落到 [`run_flow`]：[`authorize_mcp`] 供嵌入方直接调用
（`kiana-extensions::builtins` 的 MCP OAuth 登录和刷新路径）。[`adapt_oauth_provider`] 把
provider 适配成传输层的 [`AuthProvider`]（`streamable_http` 在 401 或
`insufficient_scope` 403 时调用 `on_unauthorized`）。`run_flow` 的阶段：

1. **元数据地址预检**：配置了 `authorization_server_metadata_url` 时先过
   [`secure_endpoint`]；非 https 且非 loopback 在这里就失败，之后才可能发出 HTTP 请求。
2. **发现**：配置了该 URL 时不读、也不写发现缓存；否则读
   `provider.discovery_state()`（`authorization_server_url` 为空串视同没有缓存）。
   缓存命中但缺授权服务器元数据时只补授权服务器发现；没有缓存时
   `discover_oauth_server_info(server_url)` 还会做受保护资源发现。未配置 URL 时**每次都**
   调用 `save_discovery_state`（即使结果完全来自缓存）。
3. **resource 与 scope**：`select_resource` 校验受保护资源并给出 RFC 8707 的 `resource`；
   scope 按 `options.scope` → `scopes_supported.join(" ")` → `clientMetadata.scope` 回退
   （`||` 语义：空串/假值继续下落）。
4. **客户端身份**：已存储的 `clientInformation` 优先；否则取 `clientMetadataDocument`
   （CIMD，URL 必须 https 且 path 不是 `/`）。仍然没有时：有授权码直接报
   `OAuth client information is missing during code exchange`；`saveClientInformation`
   缺失时报 `OAuth client information cannot be persisted`；否则动态注册并持久化。随后决定
   重定向 URI：CIMD 的 `redirectUrl` 优先，否则 `provider.redirectUrl()`。
5. **三个互斥分支**：
   - 有 `authorizationCode`：先按 RFC 9207 校验 `iss`（`iss` 存在或服务器声明支持时，必须
     与元数据 `issuer` 逐字相等；没有元数据时任何 `iss` 都不匹配），再取
     `codeVerifier()` 发起 code exchange，`withScope` 后 `saveTokens`，返回 `AUTHORIZED`。
   - 否则，若未 `skipRefresh` 且存储的令牌带**真值** `refresh_token`：刷新并保存
     （响应缺 `scope` 时沿用旧令牌的原始 `scope` 值）；成功返回 `AUTHORIZED`。失败时仅
     「signal 已取消」「非 HTTPS 端点」「非 `server_error` 的 `OAuthError`」重新抛出，
     其余（`server_error`、传输/网络错误、普通 `Error`/`TypeError`）继续走下一分支。
   - 否则：`start_authorization` 生成 PKCE 授权 URL，依次 `saveCodeVerifier`、
     `redirectToAuthorization`，返回 `REDIRECT`。回调换令牌依赖这里保存的 verifier。

# 阅读顺序

先看 [`OAuthClientProvider`]（外部要实现的凭据面），再看单步协议
[`start_authorization`]/[`token_request`]/[`register_client`]，然后按上面的阶段读
[`run_flow`]，最后看 [`authorize_mcp`] 的重试与 [`adapt_oauth_provider`] 的并发 401 适配。

# 改动影响面

公开名字/路径受 `tests/api_surface.rs` 的编译期 `use` 清单约束（`OAuthFlowOptions` 等 13 个
在 `oauth` 的再导出面，`run_flow`/`token_request` 等按 `oauth::flow` 路径导入）。行为测试在
`tests/oauth.rs` 与本文件的 `tests` 子模块。仓库内走 OAuth 流程的生产实现是
`kiana-extensions::builtins` 的 `McpAuthProvider`（由 `create_mcp_auth_provider` 构造，
其刷新直接调用 [`authorize_mcp`]）；`streamable_http` 只依赖 [`AuthProvider`] trait。
[`adapt_oauth_provider`] 是公开适配器，本仓库目前只有测试使用（如 `tests/oauth.rs`）。

# `AbortSignal` → [`CancellationToken`]

所有请求都带 `signal`；被取消时 `fetch` 层报 `AbortError`。`runFlow` 的刷新分支在
`signal.is_cancelled()` 时重新抛出（**不**回落到授权重定向），与 TS 的
`stops when its signal aborts, without falling back to a redirect` 一致。

# 令牌读取失败

HTTP 传输调用 [`AuthProvider::try_token`]，把令牌存储错误传回调用方，便于区分凭据缺失与存储故障。
[`AuthProvider::token`] 继续提供返回 `Option<String>` 的兼容接口。

# `OAuthClientProvider` 的形状

TS 的接口方法可选/可抛异常；Rust 侧：返回 `Result<_, OAuthFailure>`（抛出的异常原样穿过
`authorizeMcp`）。可选方法用 trait 缺省实现表达「未提供」，唯一需要显式判别的是
`saveClientInformation`（`runFlow` 在它缺失时报 `OAuth client information cannot be
persisted`），对应 [`OAuthClientProvider::has_save_client_information`]。
`addClientAuthentication` 在 Rust 侧是 [`OAuthClientProvider::add_client_authentication`]
返回的 [`AddClientAuthentication`] 对象（TS 里是一个函数属性）。
*/

#[cfg(doc)]
use tokio_util::sync::CancellationToken;

#[cfg(doc)]
use crate::auth_provider::AuthProvider;
#[cfg(doc)]
use crate::oauth::errors::{McpOAuthAuthorizationRequiredError, OAuthFailure};

mod adapter;
mod authorization;
mod client_auth;
mod options;
mod orchestration;
mod protocol_compat;
mod provider_contract;
mod registration;
mod revocation;
mod token;

#[cfg(test)]
mod tests;

pub use adapter::adapt_oauth_provider;
pub use authorization::{
    Pkce, StartAuthorizationOptions, StartAuthorizationResult, pkce, start_authorization,
};
pub use client_auth::{ClientAuthMethod, apply_client_authentication, select_client_auth_method};
pub use orchestration::{OAuthFlowOptions, OAuthFlowResult, authorize_mcp, run_flow};
pub use protocol_compat::{application_type, loopback, search_params_set, secure_endpoint};
pub use provider_contract::{
    AddClientAuthentication, CredentialKind, OAuthClientMetadataDocument, OAuthClientProvider,
};
pub use registration::{RegisterClientOptions, register_client};
pub use revocation::{
    RevokeServerTokensOptions, RevokeServerTokensResult, RevokeTokenOptions, TokenTypeHint,
    revoke_server_tokens, revoke_token,
};
pub use token::{
    ExchangeAuthorizationCodeOptions, RefreshAuthorizationOptions, TokenRequestOptions,
    exchange_authorization_code, refresh_authorization, step_up_scope, token_request, with_scope,
};
