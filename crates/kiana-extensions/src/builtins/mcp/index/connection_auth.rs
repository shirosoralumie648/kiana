//! 记录等待 OAuth 登录时的凭据摘要。
//! 检测登录凭据变化并重新连接对应的服务器。

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use futures::future::join_all;
use kiana_ext_api::types::ExtensionContextApi;
use serde_json::Value;

use crate::builtins::mcp::oauth::McpOAuthCredentialStore;
use crate::builtins::mcp::runtime::{McpServerConnection, ServerState};

use super::tool_registration::ensure_discovery_active;
use super::{LocalOnly, SharedState, lock};

/// 登录 token 快照（`JSON.stringify(tokens ?? null)`）。
fn stored_tokens(
    connection: &McpServerConnection,
    credentials: Option<&Arc<McpOAuthCredentialStore>>,
) -> String {
    let (Some(url), Some(credentials)) = (connection.oauth_url(), credentials) else {
        return "null".to_string();
    };
    match credentials.tokens(connection.name(), url) {
        Ok(Some(tokens)) => token_digest(tokens.fields()),
        Ok(None) => "null".to_string(),
        // TS 的读取会抛错；用不可能等于合法快照的值让下一次 turn 重试。
        Err(error) => format!("\u{0}error:{}", error.message()),
    }
}

pub(super) fn token_digest(fields: &serde_json::Map<String, Value>) -> String {
    use sha2::{Digest, Sha256};
    let json = kiana_json::stringify(&Value::Object(fields.clone()));
    hex::encode(Sha256::digest(json.as_bytes()))
}

/// 记录/清除等待登录的 token 快照。TS: `onConnectionChange` 的状态部分。
///
/// 由 `on_change` 回调在触发状态变化的线程上同步执行（不保证是扩展的 `LocalSet` 线程；
/// 与 TS 一样在状态变化时立即快照）。快照取的是**第一次**进入 `needs-auth` 时的
/// 凭据内容，`turn_start` 之后用它和磁盘上的内容比较，从而发现“别的进程完成了登录”。
/// `emitChange` 的重绘通知随后经桥任务送回扩展线程。
pub(super) fn apply_connection_change(
    state: &SharedState,
    connection: &McpServerConnection,
    attempt: u64,
) {
    // 凭据读取可能取文件锁；不要在持有 state 锁时做，避免与刷新线程交错时死锁。
    let needs_auth = connection.state() == ServerState::NeedsAuth;
    let snapshot = if needs_auth {
        let credentials = lock(state).credentials.clone();
        Some(stored_tokens(connection, credentials.as_ref()))
    } else {
        None
    };
    let mut guard = lock(state);
    if !needs_auth {
        guard
            .tokens_at_sign_in
            .retain(|(stored_attempt, _, _)| *stored_attempt != attempt);
    } else if !guard
        .tokens_at_sign_in
        .iter()
        .any(|(stored_attempt, _, _)| *stored_attempt == attempt)
    {
        // 同一 attempt 的重复 change 回调不覆盖：基准必须保持第一次进入 needs-auth 时的
        // 快照。若更晚的回调在别处写入凭据之后又覆盖它，`turn_start` 的对比就检测不到变化。
        guard.tokens_at_sign_in.push((
            attempt,
            connection.clone(),
            snapshot.unwrap_or_else(|| "null".to_string()),
        ));
    }
}

/// 丢弃迟到的状态变化。
pub(super) fn drop_tokens_at_sign_in(state: &SharedState, attempt: u64) {
    lock(state)
        .tokens_at_sign_in
        .retain(|(stored_attempt, _, _)| *stored_attempt != attempt);
}

/// 服务器需要登录后（可能在别的进程）已写入凭据时重连。TS: `reconnectSignedIn`。
///
/// 只处理快照内容发生变化的服务器；重连前先按 attempt 删除快照，避免同一台服务器被下一次
/// `turn_start` 重复处理。成功或失败都不阻止其它服务器（`join_all`，对应 TS 的
/// `Promise.allSettled`），结束后再激活一次 discovery 工具。
pub(super) async fn reconnect_signed_in(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    ctx: &dyn ExtensionContextApi,
) {
    let credentials = lock(state).credentials.clone();
    // 快照对比要读凭据文件：先克隆条目、在锁外比较，再删除已登录的条目。
    let entries: Vec<(u64, McpServerConnection, String)> = lock(state).tokens_at_sign_in.clone();
    // 快照不同通常表示凭据文件被改过（如别的进程完成了登录），这台服务器需要重连；
    // 凭据读取失败时 `stored_tokens` 返回的错误哨兵值也会与快照不同，因此同样会触发
    // 重连重试。
    let signed_in: Vec<(u64, McpServerConnection)> = entries
        .iter()
        .filter(|(_, connection, snapshot)| {
            stored_tokens(connection, credentials.as_ref()) != *snapshot
        })
        .map(|(attempt, connection, _)| (*attempt, connection.clone()))
        .collect();
    if signed_in.is_empty() {
        return;
    }
    let signed_attempts: HashSet<u64> = signed_in.iter().map(|(attempt, _)| *attempt).collect();
    lock(state)
        .tokens_at_sign_in
        .retain(|(attempt, _, _)| !signed_attempts.contains(attempt));
    // TS: `Promise.allSettled(signedIn.map(([c]) => c.reconnect()))` —— 并发重连，
    // 单个服务器慢/失败不会推迟其余服务器。
    join_all(
        signed_in
            .iter()
            .map(|(_, connection)| connection.reconnect()),
    )
    .await;
    ensure_discovery_active(local, state, ctx);
}
