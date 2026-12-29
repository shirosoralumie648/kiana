//! 保存服务器配置与执行运维动作。
//! 处理登录、退出、重连、启停及暴露模式更新。

#[cfg(any(test, feature = "tui"))]
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use kiana_ext_api::LocalBoxFuture;
use kiana_mcp::oauth::McpOAuthStateStore;
use tokio_util::sync::CancellationToken;

#[cfg(feature = "tui")]
use crate::builtins::mcp::config::McpExposure;
#[cfg(any(test, feature = "tui"))]
use crate::builtins::mcp::config::{
    McpServerConfigPatch, McpServerScope, UpdateMcpServerConfigOptions, update_mcp_server_config,
};
use crate::builtins::mcp::oauth::{
    McpSignInError, McpSignInOptions, McpSignInPrompt, sign_in_mcp_server,
};

#[cfg(any(test, feature = "tui"))]
use super::connection::start_connection;
#[cfg(any(test, feature = "tui"))]
use super::state_helpers::emit_change;
use super::state_helpers::{
    credentials_for, find_server, new_ready, start_is_current, track, wait_ready,
};
#[cfg(any(test, feature = "tui"))]
use super::tool_registration::register_tools;
use super::tool_registration::register_tools_if_ready;
use super::{LocalOnly, SharedState, lock};
#[cfg(any(test, feature = "tui"))]
use super::{McpExtensionOptions, McpUpdateConfigFn};

// ---------------------------------------------------------------------------
// 保存与连接动作
// ---------------------------------------------------------------------------

/// 缺省的 `updateConfig`：编辑 `override ?? source` 指向的 `mcp.json`。
///
/// `override_` 为 true 时允许把条目作为项目覆盖加入，而不是只修改已有条目。
#[cfg(any(test, feature = "tui"))]
fn default_update_config() -> McpUpdateConfigFn {
    Arc::new(|entry, patch| {
        let path = entry.override_.as_deref().unwrap_or(entry.source.as_str());
        update_mcp_server_config(
            Path::new(path),
            &entry.name,
            patch,
            UpdateMcpServerConfigOptions {
                override_: entry.override_.is_some(),
            },
        )
        .map_err(|error| error.to_string())
    })
}

/// 保存配置改动。返回错误消息表示文件无法更新。TS: `saveConfig`。
///
/// `in_project` 为 true 时把改动落到受信任项目的 `mcp.json`（条目的 `override_` 会被设成
/// 该路径，即使原来没有）；扩展注册的条目（`scope == Extension`）不写文件，只改内存。
/// 写文件失败时返回逐字错误文案，并且**不**更新内存里的 entry；服务器不存在时返回
/// `None`，调用方无法区分成功与服务器不存在；后续步骤多数按无此服务器而成为空操作，
/// 但并非提前返回。
#[cfg(any(test, feature = "tui"))]
fn save_config(
    state: &SharedState,
    options: &McpExtensionOptions,
    name: &str,
    patch: McpServerConfigPatch,
    in_project: bool,
) -> Option<String> {
    let (mut entry, project_config) = {
        let guard = lock(state);
        let server = guard
            .servers
            .iter()
            .find(|server| server.entry.name == name)?;
        (server.entry.clone(), guard.project_config.clone())
    };
    let override_ = if in_project {
        project_config
    } else {
        entry.override_.clone()
    };
    if let Some(override_) = override_ {
        entry.override_ = Some(override_);
    }
    if entry.scope != Some(McpServerScope::Extension) {
        let update = options
            .update_config
            .clone()
            .unwrap_or_else(default_update_config);
        if let Err(message) = update(&entry, &patch) {
            let target = entry.override_.as_deref().unwrap_or(entry.source.as_str());
            return Some(format!("Could not update {target}: {message}"));
        }
    }
    if let Some(enabled) = patch.enabled {
        entry.config.base_mut().enabled = Some(enabled);
    }
    if let Some(exposure) = patch.exposure {
        entry.config.base_mut().exposure = Some(exposure);
    }
    if let Some(server) = lock(state)
        .servers
        .iter_mut()
        .find(|server| server.entry.name == name)
    {
        if entry != server.entry
            && server.project_approval
                == Some(crate::builtins::mcp::approval::ProjectApprovalStatus::Approved)
        {
            server.project_approval =
                Some(crate::builtins::mcp::approval::ProjectApprovalStatus::Pending);
        }
        server.entry = entry;
    }
    None
}

/// 与 `session.signal` 合并的取消令牌（TS `AbortSignal.any`）。
///
/// 任一输入已取消时直接返回已取消的令牌；否则起一个本地任务，等任一输入取消后取消合并
/// 令牌。合并令牌的生命周期不依赖输入：任务持有它们的克隆。
fn combine_tokens(
    first: &CancellationToken,
    second: Option<&CancellationToken>,
) -> CancellationToken {
    let combined = CancellationToken::new();
    if first.is_cancelled() || second.is_some_and(CancellationToken::is_cancelled) {
        combined.cancel();
        return combined;
    }
    let target = combined.clone();
    let first = first.clone();
    let second = second.cloned();
    tokio::task::spawn_local(async move {
        match second {
            Some(second) => {
                tokio::select! {
                    () = first.cancelled() => {}
                    () = second.cancelled() => {}
                }
            }
            None => first.cancelled().await,
        }
        target.cancel();
    });
    combined
}

fn can_use_connection(state: &SharedState, server: &super::McpServer) -> bool {
    if !server.is_available() {
        return false;
    }
    let policy = super::current_policy(state);
    if super::policy_block_reason(&policy, &server.entry).is_some() {
        return false;
    }
    if server.project_approval.is_none() {
        return true;
    }
    let cwd = lock(state).session_cwd.clone();
    use crate::builtins::mcp::approval::ProjectApprovalStatus;
    ProjectApprovalStatus::evaluate(
        &server.entry,
        policy.as_ref().ok().and_then(|p| p.as_deref()),
        &kiana_core::config::get_agent_dir(),
        &cwd,
    ) == ProjectApprovalStatus::Approved
}

/// 登录，然后重连。返回错误消息。TS: `signIn`。
///
/// 顺序：取连接与 `oauthUrl`（缺失时返回 `"MCP server \"{name}\" does not use OAuth."`）→
/// 解析 OAuth 设置 → 合并会话信号与调用方取消信号 → 用 per-server 凭据存储运行
/// `sign_in_mcp_server`（通过 `track` 登记，确保这个本地 future 被驱动）→ 成功后清掉
/// `challenge` 并 `reconnect()`。
///
/// 取消映射为 `"Sign-in cancelled."`（UI 用 info 而不是 error 显示），其它失败是
/// `"Sign-in failed: …"`；登录成功但重连失败是 `"Signed in, but …"`——凭据已经保存，
/// 调用方不应把它当成登录失败。
pub(super) async fn sign_in(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    name: &str,
    prompt: Arc<dyn McpSignInPrompt>,
    cancel: Option<CancellationToken>,
) -> Option<String> {
    let server = find_server(state, name).filter(|server| can_use_connection(state, server));
    let Some(connection) = server.and_then(|server| server.connection) else {
        return Some(format!("MCP server \"{name}\" does not use OAuth."));
    };
    let Some(url) = connection.oauth_url().map(str::to_string) else {
        return Some(format!("MCP server \"{name}\" does not use OAuth."));
    };
    let settings = match connection.oauth_settings() {
        Ok(settings) => settings,
        Err(message) => return Some(format!("Sign-in failed: {message}")),
    };
    let session = lock(state).session.clone();
    let signal = combine_tokens(&session, cancel.as_ref());
    let signal = combine_tokens(&signal, Some(&connection.shutdown_signal()));
    let credentials = credentials_for(state);
    let store: Arc<dyn McpOAuthStateStore> =
        Arc::new(credentials.for_server_with_stored_issuer(name, &url));
    let operation: LocalBoxFuture<'static, Result<(), McpSignInError>> =
        Box::pin(sign_in_mcp_server(McpSignInOptions {
            server_url: url.clone(),
            store,
            settings,
            challenge: connection.challenge(),
            prompt,
            signal: Some(signal),
        }));
    let tracked = track(local, operation);
    match tracked.await {
        Ok(()) => {
            // issuer 隔离：登录写入 discovery 的 issuer 后，清掉其它 issuer 的旧凭据。
            let _ = credentials.invalidate_stored_issuer_mismatches(name, &url);
        }
        Err(McpSignInError::Cancelled(_)) => return Some("Sign-in cancelled.".to_string()),
        Err(error) => return Some(format!("Sign-in failed: {error}")),
    }
    if !find_server(state, name).is_some_and(|server| {
        server
            .connection
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &connection))
            && can_use_connection(state, &server)
    }) {
        return Some("MCP approval or configuration changed during sign-in.".into());
    }
    *connection
        .challenge
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    if let Err(error) = connection.reconnect().await {
        return Some(format!("Signed in, but {error}"));
    }
    None
}

/// 删除存储的凭据；返回是否删除了东西。读取/解析/写入错误按 TS 的抛错路径上报，
/// 此时不会执行 `connection.signOut()`。TS: `signOut`。
pub(super) async fn sign_out(state: &SharedState, name: &str) -> Result<bool, String> {
    let connection = find_server(state, name).and_then(|server| server.connection);
    let Some(connection) = connection else {
        return Ok(false);
    };
    let Some(url) = connection.oauth_url().map(str::to_string) else {
        return Ok(false);
    };
    let removed = credentials_for(state)
        .remove(name, &url)
        .map_err(|error| error.message())?;
    connection.sign_out().await;
    Ok(removed)
}

/// 重连。返回错误消息。TS: `reconnect`。
///
/// 先发布新的 `ready`，再等旧的 `ready` 结束，然后才真正 `reconnect()`：这样对该服务器的
/// 两个并发等待（旧尝试 / 新尝试）都能结束。
///
/// 只有 attempt 仍当前时才重新注册工具：被禁用或替换过的服务器不应该把旧工具带回来。
/// `ready` 总会发送；返回的错误只是给人看的消息，重连失败时状态已由 runtime 写成 failed。
pub(super) async fn reconnect(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    name: &str,
) -> Option<String> {
    let Some(server) = find_server(state, name).filter(|server| can_use_connection(state, server))
    else {
        return Some(format!("MCP server \"{name}\" is disabled."));
    };
    let Some(connection) = server.connection else {
        return Some(format!("MCP server \"{name}\" is disabled."));
    };
    let attempt = server.attempt;
    let previous_ready = server.ready.as_ref().map(|(_, receiver)| receiver.clone());
    let (ready_id, ready_sender, ready_receiver) = new_ready();
    if let Some(server) = lock(state)
        .servers
        .iter_mut()
        .find(|server| server.entry.name == name)
    {
        server.ready = Some((ready_id, ready_receiver));
    }
    if let Some(previous) = previous_ready {
        wait_ready(&previous).await;
    }
    if !find_server(state, name).is_some_and(|server| {
        server
            .connection
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &connection))
            && can_use_connection(state, &server)
    }) {
        let _ = ready_sender.send(true);
        return Some("MCP approval or configuration changed before reconnecting.".into());
    }
    let result = connection.reconnect().await;
    let _ = ready_sender.send(true);
    if attempt.is_some_and(|attempt| start_is_current(state, name, attempt)) {
        register_tools_if_ready(&local.api(), state);
    }
    result.err().map(|error| error.to_string())
}

/// 启用/禁用服务器。返回等待连接/关闭完成的 future。
///
/// 同步前缀（保存配置、登记新 attempt 或解绑连接并登记 closing）在**返回 future 之前**执行，
/// 与 TS 调用 `operation()` 时 async 函数体跑到第一个 `await` 的语义一致：`runInBackground`
/// 随后捕获的 `server.attempt`、以及 `runAction` 随后的 `ensureDiscoveryActive` 都看到改动后的
/// 状态。TS: `setEnabled`。
///
/// 禁用时把 `attempt` 置空：旧连接之后发来的 `on_tools`/`on_change` 都不再属于当前尝试，
/// 会被 `start_is_current` 丢弃。
#[cfg(any(test, feature = "tui"))]
pub(super) fn set_enabled(
    local: Rc<LocalOnly>,
    state: SharedState,
    options: Arc<McpExtensionOptions>,
    name: String,
    enabled: bool,
    in_project: bool,
) -> LocalBoxFuture<'static, Option<String>> {
    let failed = save_config(
        &state,
        &options,
        &name,
        McpServerConfigPatch {
            enabled: Some(enabled),
            exposure: None,
        },
        in_project,
    );
    if failed.is_some() {
        return Box::pin(async move { failed });
    }
    if !enabled {
        let Some((connection, previous_ready)) = ({
            let mut guard = lock(&state);
            guard
                .servers
                .iter_mut()
                .find(|server| server.entry.name == name)
                .map(|server| {
                    server.attempt = None;
                    let connection = server.connection.take();
                    let previous = server.ready.as_ref().map(|(_, receiver)| receiver.clone());
                    (connection, previous)
                })
        }) else {
            return Box::pin(async { None });
        };
        // `server.closing = Promise.all([connection.close(), server.ready])`：先登记再解绑，
        // 这样紧接着的 enable 会等待这次关闭。`close()` 与 ready 的等待**并发**（TS 的
        // `Promise.all` 先调用 `connection.close()`），关闭会立即中止进行中的连接。
        let closing = match connection {
            Some(connection) => {
                let (closing_id, closing_sender, closing_receiver) = new_ready();
                if let Some(server) = lock(&state)
                    .servers
                    .iter_mut()
                    .find(|server| server.entry.name == name)
                {
                    server.closing = Some((closing_id, closing_receiver.clone()));
                }
                tokio::task::spawn_local(async move {
                    let close = connection.close();
                    let previous_ready = async move {
                        if let Some(previous) = previous_ready {
                            wait_ready(&previous).await;
                        }
                    };
                    let ((), ()) = tokio::join!(close, previous_ready);
                    let _ = closing_sender.send(true);
                });
                Some((closing_id, closing_receiver))
            }
            None => None,
        };
        register_tools(&local.api(), &state);
        emit_change(&local);
        let Some((closing_id, closing_receiver)) = closing else {
            return Box::pin(async { None });
        };
        return Box::pin(async move {
            wait_ready(&closing_receiver).await;
            if let Some(server) = lock(&state)
                .servers
                .iter_mut()
                .find(|server| server.entry.name == name)
                && server
                    .closing
                    .as_ref()
                    .is_some_and(|(current_id, _)| *current_id == closing_id)
            {
                server.closing = None;
            }
            None
        });
    }
    let after = lock(&state)
        .servers
        .iter()
        .find(|server| server.entry.name == name)
        .and_then(|server| {
            server
                .closing
                .as_ref()
                .map(|(_, receiver)| receiver.clone())
        });
    let started = start_connection(&local, &state, &options, name, after);
    Box::pin(async move {
        started.await;
        None
    })
}

/// 保存 exposure 并按新预算重新发布 MCP 工具列表。
#[cfg(feature = "tui")]
pub(super) fn set_exposure(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    name: &str,
    exposure: McpExposure,
) -> Option<String> {
    let failed = save_config(
        state,
        options,
        name,
        McpServerConfigPatch {
            enabled: None,
            exposure: Some(exposure),
        },
        false,
    );
    if failed.is_some() {
        return failed;
    }
    let detached = {
        let mut guard = lock(state);
        guard
            .servers
            .iter_mut()
            .find(|server| server.entry.name == name && !server.is_available())
            .and_then(|server| {
                server.attempt = None;
                server.ready = None;
                server.connection.take()
            })
    };
    if let Some(connection) = detached {
        drop(track(
            local,
            Box::pin(async move { connection.close().await }),
        ));
    }
    register_tools(&local.api(), state);
    emit_change(local);
    None
}
