//! `oauth/provider.ts`：`McpOAuthProvider`、`McpOAuthState` 与状态存储抽象。
//!
//! TS 源：`packages/mcp/src/oauth/provider.ts`（`docs/wiki/reference/spec/telemetry-mcp.md` §18.5、§20.4、§30.17、§30.18）。
//!
//! `mcp-auth.json` 的持久化形状就是 [`McpOAuthState`]（camelCase、`undefined` 字段省略）；
//! 嵌入方（coding-agent）把它存成 `Record<string, McpOAuthState>`，本 crate **不**写文件。
//!
//! # 在系统中的位置
//!
//! `oauth/flow.ts` 侧的流程（`authorizeMcp`、`runFlow`、`adaptOAuthProvider` 等）只依赖
//! [`crate::oauth::flow::OAuthClientProvider`] trait，通过 `&dyn`/`Arc<dyn>` 使用任意实现
//! （包括本类型）；`refreshAuthorization`（`flow.rs` 里的 `refresh_authorization`）是纯 token
//! 端点请求，只接收授权服务器 URL 与 `RefreshAuthorizationOptions`，签名里没有 provider，
//! 不经过该 trait。本类型由嵌入方构造（工作区里是 `kiana-extensions::builtins` 的
//! `create_provider`）。需要持久化时由嵌入方提供 [`McpOAuthStateStore`]：本模块自带的
//! [`MemoryOAuthStateStore`] 只在进程内保存一份状态，不做文件 IO，也不负责 `mcp-auth.json`
//! 的并发与加锁；工作区里真正的文件存储由 `kiana-extensions::builtins` 的 `McpOAuthServerStore`
//! 按"命名空间 + 规范化 URL"分键实现。
//!
//! # 逐字复刻的语义（不要"改进"）
//!
//! - **服务器 URL 绑定**：`McpOAuthProvider::own` 只接受 `serverUrl` 与自身**规范化 href 逐字相等**
//!   的状态，否则返回 `{serverUrl}` 一个空状态。凭据绝不跨服务器 URL 泄漏
//!   （`binds persisted credentials to the exact MCP server URL`）。
//! - **配置的客户端不可变**：构造时给了非空 `clientId` 就得到 `configuredClient`，
//!   此时 `saveClientInformation` 是 no-op（`hasSaveClientInformation` 仍为 `true`，因为 TS 的
//!   方法存在）。
//! - **`state()`**：已有非空 `oauthState` 直接返回；否则 32 个随机字节的**小写 hex**（64 字符），
//!   **先**经 `update` 持久化再返回。TS 里两个并发 `state()` 会各自生成、后者覆盖前者（§30.18）；
//!   这里是同样的简单实现（`update` 串行化但不合并），未做去重。
//! - **`saveTokens`**：`tokensExpireAt = Date.now() + expires_in*1000`（JS `ToNumber`：
//!   `null`/`false` → 0、`"3600"` → 3600、`true` → 1、`"abc"` → `NaN` 写成 JSON `null`）；
//!   `expires_in` 属性不存在（`undefined`）时**删除**该键。`Date.now()` 用系统时钟的纪元毫秒。
//! - 同一 provider 的状态读写使用 [`tokio::sync::Mutex`] 串行化。存储故障返回给当次调用，
//!   后续操作重新读取实际持久化的状态。
//! - **`invalidateCredentials`**：`all` 清除 clientInformation/tokens/tokensExpireAt/codeVerifier/
//!   discovery/oauthState；`tokens` 同时清 tokens 与 tokensExpireAt；`oauthState` **只**在 `all`
//!   时清除。
//! - **`codeVerifier()`**：缺失或空串都报 `Error("No OAuth PKCE code verifier is stored")`。
//! - **`MemoryOAuthStateStore`** 的 `structuredClone` 语义：[`McpOAuthState`] 的 `Clone` 是深拷贝
//!   （字段全是拥有所有权的值），`load`/`save` 各克隆一次。
//! - **持久化 JSON 的 `null` 与未知嵌套键**：TS 的 `{...value}` 浅拷贝会保留已知键的显式
//!   `null`（例如 `"tokensExpireAt": null`，消费者用 `!== undefined` 判断"有值"）以及
//!   `discovery` 里未知的嵌套属性。Rust 用 [`McpOAuthState::null_keys`] 与
//!   [`McpOAuthState::discovery_raw`] 记录这两类信息，并在下一次写入时原样写回。
//!
//! # 与 TS 的已知偏差
//!
//! - `onRedirect` 在 TS 里可以返回 Promise；Rust 侧是返回 [`BoxFuture`] 的闭包，
//!   `redirect_to_authorization` 会 await 它。同步回调写成 `Box::pin(async move { Ok(()) })`。
//! - `new URL(options.serverUrl)` 失败在 TS 里是构造期抛 `TypeError("Invalid URL")`；
//!   Rust 的 [`McpOAuthProvider::new`] 返回 `Err`（同样的 `name`/消息）。
//! - `tokensExpireAt` 写成 JSON 数字时按 JS 的整数样式（`1700000000000`，不是
//!   `1700000000000.0`）；超出 ±2^53 或非整数的值退化为 `serde_json` 的浮点写法
//!   （`Date.now()` + `expires_in` 的现实中不会出现）。
//! - 已知键在 JSON 里类型不符时按缺席读取（TS 会原样保留任意值）；这是 typed struct 的
//!   固有限制，解析器/线上路径不会产生这种状态。`discovery` 是例外：非 null 的任意值都
//!   保存在 [`McpOAuthState::discovery_raw`] 里原样写回，但 [`McpOAuthProvider::discovery_state`]
//!   仍只能返回能解析成 [`OAuthDiscoveryState`] 的对象（TS 会返回任意值）。
//! - 已知键的显式 `null` 在 typed getter 里读作 `None`（TS 返回 `null`）；两者在 truthiness
//!   判断下等价，持久化 JSON 的形状由 [`McpOAuthState::null_keys`] 保留。唯一语义差异是
//!   `tokensExpireAt`（见该字段文档）。
//!
//! # 并发模型与锁范围
//!
//! - `McpOAuthProvider.writes` 是串行化存储操作的 [`tokio::sync::Mutex`]。
//!   用 tokio 的互斥量而不是 `std::sync::Mutex`，是因为 guard 必须跨 `store.load()` /
//!   `store.save()` 的 `.await` 持有；持锁范围覆盖整段 read-modify-write，所以同一 provider
//!   上的 `update` 严格串行，`load` 也要先取得同一把锁（会等在途写完成）。
//! - 锁只覆盖"状态存储的读改写"：`on_redirect` 在锁外 await；不读取状态存储的 getter
//!   （`server_url()`/`redirect_url()`/`client_metadata()`，以及配置了客户端时的
//!   `client_information()`）不取锁；`tokens()`/`code_verifier()`/`discovery_state()` 与
//!   未配置客户端时的 `client_information()` 都走 `load()`，会取同一把写锁（等在途写完成）。
//!   因此回调执行得慢不会阻塞状态读写。
//! - **取消与任务生命周期**：provider 不创建任务，`load`/`update` 的进度完全由调用方的 future
//!   驱动。调用方 drop 尚未完成的 future 时，`writes.lock().await` 取得的 guard 是 `load`/
//!   `update` 的局部变量，随 future 一起释放。若取消恰好发生在 `store.load`/`store.save` 的 await
//!   中，存储侧是否留下半完成的副作用由具体实现决定；本 crate 的 [`MemoryOAuthStateStore`] 与
//!   工作区的 `McpOAuthServerStore` 的 `load`/`save` 内部都没有 await 点（同步完成读写后直接
//!   返回），对它们而言取消不会在半途打断一次存储操作。
//! - 配置了客户端时，`client_information()` 走短路、`save_client_information()` 直接返回
//!   `Ok(())`，两者都不取锁（对应 TS 的 `configuredClient ?? …`）。
//! - [`McpOAuthStateStore`] 的方法是在写锁内被 await 的：实现里不得回调同一个 provider
//!   （例如在 `save` 里调用 `provider.tokens()`），否则会自锁。

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_core::future::BoxFuture;
use serde_json::{Map, Value};
use url::Url;

use crate::oauth::errors::OAuthFailure;
use crate::oauth::flow::OAuthClientMetadataDocument;
use crate::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformationMixed, OAuthClientMetadata,
    OAuthDiscoveryState, OAuthTokens,
};

mod client;
mod credentials;
mod state;
mod store;

/// `clientMetadataDocument(metadata)`：没有存储的客户端信息时，用一个 CIMD URL 充当 `client_id`
/// 而不是动态注册。
///
/// TS 的签名是 `(metadata: AuthorizationServerMetadata | undefined) => OAuthClientMetadataDocument | undefined`，
/// **同步**且可以抛异常。
pub type ClientMetadataDocumentFn = Arc<
    dyn Fn(
            Option<&AuthorizationServerMetadata>,
        ) -> Result<Option<OAuthClientMetadataDocument>, OAuthFailure>
        + Send
        + Sync,
>;

/// `onRedirect(url)`：`(url: URL) => void | Promise<void>`（TS 允许同步或异步）。
pub type OnRedirectFn =
    Arc<dyn Fn(Url) -> BoxFuture<'static, Result<(), OAuthFailure>> + Send + Sync>;

/// `McpOAuthState`：一个 MCP 服务器 URL 的持久化状态（`mcp-auth.json` 的值形状）。
///
/// `undefined` 字段省略；`serverUrl` 缺失时反序列化成空串——它不会等于任何 provider 的
/// 规范化 href，于是 `own()` 会把它当作"别的服务器的状态"清空（与 TS 对损坏文件的处理一致）。
///
/// # 键序与未知键（TS 的 spread 语义）
///
/// TS 的 `update` 用 `{...value, key: …}`，所以持久化对象的键序是**操作历史**：已有键保持
/// 原位，新键追加到末尾（`delete` 之后重新添加也追加）。[`key_order`](Self::key_order) 记录
/// 这个顺序：反序列化时取 JSON 的键序，`update` 时按修改前/后的差异维护（见
/// `reconcile_key_order`）。序列化先按 `key_order` 输出，仍未覆盖的已知键按接口顺序、
/// 未知键按原相对顺序补齐。
///
/// 未知键保存在 [`extra`](Self::extra)：TS 的 spread 会把它们原样带进下一次写入，
/// 这里同样在 `load` → `update` → `save` 之间保留并写回。
///
/// 显式 `null` 的已知键记录在 [`null_keys`](Self::null_keys)：TS 的 `{...value}` 保留
/// `"tokensExpireAt": null` 这样的键（消费者用 `!== undefined` 判断"有值"，null 算有值），
/// Rust 的 `Option` 无法区分"缺席"和 `null`，因此单独记录并在序列化时写回 `null`。
/// `discovery` 的原始 JSON 保存在 [`discovery_raw`](Self::discovery_raw)：TS 的浅拷贝会把
/// 未知的嵌套属性（包括 `authorizationServerMetadata` 里的）一起带进下一次写入。
#[derive(Clone, Default)]
pub struct McpOAuthState {
    /// `serverUrl`：状态所属的服务器 URL（规范化 href）。
    pub server_url: String,
    /// `clientInformation`：动态注册或配置的客户端。
    pub client_information: Option<OAuthClientInformationMixed>,
    /// `tokens`：已保存的令牌。
    pub tokens: Option<OAuthTokens>,
    /// `tokensExpireAt`：保存时按 `expires_in` 算出的过期时刻（纪元毫秒）。
    ///
    /// 持久化 JSON 里是显式 `null` 时这里是 `None` 且 [`null_keys`](Self::null_keys) 含该键——
    /// TS 的消费者（`tokensExpireAt !== undefined`）把 `null` 当作"有值且已过期"，Rust 消费者
    /// 需要同时检查 `null_keys` 才能复刻这一判断（`null - skew <= Date.now()` 恒为真）。
    pub tokens_expire_at: Option<f64>,
    /// `codeVerifier`：进行中的 PKCE verifier。
    pub code_verifier: Option<String>,
    /// `oauthState`：进行中的授权请求的 `state`。
    pub oauth_state: Option<String>,
    /// `discovery`：缓存的发现结果。
    pub discovery: Option<OAuthDiscoveryState>,
    /// 状态对象里**未知**的键（`{...value}` 原样保留，按原相对顺序写回）。
    pub extra: Map<String, Value>,
    /// 键的插入历史（`Object.keys()` 顺序），决定序列化时的键序；不参与相等比较。
    pub key_order: Vec<String>,
    /// 持久化 JSON 里值为显式 `null` 的已知可选键（TS 会原样保留这些键）。
    pub null_keys: Vec<String>,
    /// `discovery` 的原始 JSON 值（保留 TS 浅拷贝带过来的未知嵌套属性）。
    ///
    /// 只在 `discovery` 仍等于该原始值的 typed 投影时用于序列化；`saveDiscoveryState`
    /// 或 `invalidateCredentials` 会清掉它。不参与相等比较（与 `key_order` 一样是序列化细节）。
    pub discovery_raw: Option<Value>,
}

/// `McpOAuthStateStore`：一个服务器 URL 的状态存储。
///
/// TS 允许同步或异步；Rust 侧一律异步，失败按抛异常处理（`OAuthFailure`）。
/// `load`/`save` 的失败返回给当次调用，随后调用重新读取存储。
///
/// # 实现契约
///
/// - 实现应按服务器 URL 隔离状态（构造时绑定一个 URL，或按 URL 分键存放）；provider 仍会用
///   `serverUrl` 逐字比对，不匹配就当作空状态（避免共享/串号的存储把凭据泄漏给别的服务器）。
/// - 方法会在 [`McpOAuthProvider`] 的写锁内被 await：实现里不得回调同一个 provider，
///   否则会自锁。
/// - 错误消息应当可读，避免包含凭据。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait McpOAuthStateStore: Send + Sync {
    /// `load()`：读取状态；没有时 `None`。
    async fn load(&self) -> Result<Option<McpOAuthState>, OAuthFailure>;

    /// `save(state)`：整体替换状态。
    async fn save(&self, state: McpOAuthState) -> Result<(), OAuthFailure>;
}

/// `MemoryOAuthStateStore`：进程内的状态存储，`load`/`save` 都做 `structuredClone` 深拷贝。
#[derive(Debug, Default)]
pub struct MemoryOAuthStateStore {
    value: Mutex<Option<McpOAuthState>>,
}

/// `McpOAuthProviderOptions`：构造 [`McpOAuthProvider`] 的参数。
///
/// `clientMetadata` 是 `Omit<OAuthClientMetadata, "redirect_uris"> & { redirect_uris?: string[] }`，
/// Rust 侧用同一个 [`OAuthClientMetadata`]（`redirect_uris` 本就可选）。
pub struct McpOAuthProviderOptions {
    /// `serverUrl: string | URL`：会被规范化为 href。
    pub server_url: String,
    /// `redirectUrl: string | URL`：原样保存（`String(options.redirectUrl)`）。
    pub redirect_url: String,
    /// `clientMetadata`：其余字段按 TS 的默认值补齐。
    ///
    /// 补齐发生在 `McpOAuthProvider::new`：缺失或显式为 `null` 的键写入默认值，已有键保持
    /// 原位与原值；传入的对象本身不会被修改（`new` 先克隆 `fields()`）。
    pub client_metadata: OAuthClientMetadata,
    /// `clientMetadataDocument`：见 [`ClientMetadataDocumentFn`]。
    pub client_metadata_document: Option<ClientMetadataDocumentFn>,
    /// `clientId`：非空时构成不可变的配置客户端。
    pub client_id: Option<String>,
    /// `clientSecret`：与 `clientId` 一起构成配置客户端，并决定默认的认证方式。
    pub client_secret: Option<String>,
    /// `store`：缺省是新的 [`MemoryOAuthStateStore`]。
    pub store: Option<Arc<dyn McpOAuthStateStore>>,
    /// `onRedirect`：`redirectToAuthorization` 调它。
    pub on_redirect: OnRedirectFn,
}

/// 某个 MCP 服务器 URL 的有状态 provider（`OAuthClientProvider` 的默认实现）。
///
/// 本类型只负责凭据状态的存取与服务器 URL 绑定，不做网络 IO；授权/刷新流程在
/// `oauth::flow` 里，通过 `OAuthClientProvider` trait 使用它。
///
/// TS: `oauth/provider.ts#McpOAuthProvider`。
pub struct McpOAuthProvider {
    redirect_url: String,
    // 构造时已补齐 TS 默认值；getter 原样返回，不再计算。
    client_metadata: OAuthClientMetadata,
    client_metadata_document: Option<ClientMetadataDocumentFn>,
    // 规范化 href：与持久化状态里的 `serverUrl` 逐字比较，是凭据隔离的依据。
    server_url: String,
    // 有值表示 `clientId` 非空：客户端不可变，`save_client_information` 是 no-op。
    configured_client: Option<OAuthClientInformationMixed>,
    // 永不为 `None`：缺省时在 `new` 里换成 `MemoryOAuthStateStore`。
    store: Arc<dyn McpOAuthStateStore>,
    on_redirect: OnRedirectFn,
    // 串行化 store 的读改写。
    writes: tokio::sync::Mutex<()>,
}

#[cfg(test)]
mod tests;
