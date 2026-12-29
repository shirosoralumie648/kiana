//! Management for the exact MCP runtime attached to an active session.
//! Match the resolved command by identity. A command supplied by another
//! extension or another session can never redirect a management action.
pub use super::login_ui::RedirectRequest;
use super::project_review;
pub use super::project_review::ApprovalDetails;
use super::*;
use crate::builtins::mcp::diagnostic::safe_diagnostic;
use crate::builtins::mcp::{approval, config, runtime::ServerState};
#[cfg(feature = "tui")]
use kiana_ext_api::types::ArgumentCompletionsFn;
use kiana_ext_api::types::{CommandHandler, ExtensionCommandContextApi, RegisterCommandOptions};
use serde::Serialize;
use std::path::Path;

#[derive(Clone)]
pub(super) struct Binding {
    pub handler: CommandHandler,
    pub state: SharedState,
    pub options: Arc<McpExtensionOptions>,
}

/// No command, arguments, headers or OAuth credentials cross this boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerRow {
    pub name: String,
    pub source: String,
    pub state: String,
    pub error: Option<String>,
    pub tools: Vec<String>,
    pub oauth: bool,
    pub paused: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub available: bool,
    pub servers: Vec<ServerRow>,
    pub errors: Vec<String>,
}

pub enum Action {
    Reconnect,
    ProjectApproval {
        review: ApprovalDetails,
        allow: bool,
    },
    RevokeProjectApproval,
    Login {
        sender: tokio::sync::mpsc::Sender<RedirectRequest>,
        cancel: CancellationToken,
    },
    Logout,
    Pause,
    Resume,
}

#[derive(Clone)]
pub struct Panel {
    pub(super) binding: Binding,
    pub(super) local: Rc<LocalOnly>,
}

impl Panel {
    pub fn for_command(handler: &CommandHandler) -> Option<Self> {
        let entries = LOCAL_REGISTRY.with(|r| r.borrow().clone());
        entries.into_iter().rev().find_map(|(_, weak)| {
            let local = weak.upgrade()?;
            let binding = local
                .panel
                .borrow()
                .as_ref()
                .filter(|b| Arc::ptr_eq(&b.handler, handler))?
                .clone();
            local.live_api()?;
            Some(Self { binding, local })
        })
    }

    /// Reconcile project rows when the local terminal opens the resource panel.
    pub fn refresh_project_configuration(
        &self,
        ctx: &dyn ExtensionContextApi,
    ) -> Result<(), String> {
        project_review::refresh(self, ctx)
    }

    pub fn approval_details(&self, name: &str) -> Option<ApprovalDetails> {
        project_review::details(self, name)
    }

    pub fn snapshot(&self) -> Snapshot {
        let guard = lock(&self.binding.state);
        let servers = guard
            .servers
            .iter()
            .map(|server| {
                let name = &server.entry.name;
                let source = match server.entry.scope {
                    Some(McpServerScope::Global) => "user",
                    Some(McpServerScope::Project) => "project",
                    Some(McpServerScope::Local) => "local",
                    _ => "extension",
                };
                let paused = server.paused;
                let mut error = server.governance_status_text();
                let mut tools = vec![];
                let state = if server.blocked_by.is_some()
                    || server.project_approval == Some(ProjectApprovalStatus::PolicyDenied)
                {
                    error = Some(
                        match server.blocked_by.as_deref() {
                            Some("allowedMcpServers (empty)") => {
                                "管理员策略禁止连接。允许列表为空。"
                            }
                            Some("allowedMcpServers (no match)") => {
                                "管理员策略禁止连接。此服务器不在允许列表中。"
                            }
                            Some("deniedMcpServers (unparsable)") => {
                                "管理员策略禁止连接。拒绝规则无法读取。"
                            }
                            Some("governance settings unavailable") => "无法读取 MCP 管理员策略。",
                            _ => "管理员策略禁止连接。此服务器匹配拒绝规则。",
                        }
                        .into(),
                    );
                    "policy-denied"
                } else if server.project_approval == Some(ProjectApprovalStatus::Pending)
                    && server.entry.config.base().enabled != Some(false)
                {
                    error = None;
                    "pending-approval"
                } else if server.project_approval == Some(ProjectApprovalStatus::Rejected) {
                    error = Some("已有本机设置禁止连接。".into());
                    "rejected"
                } else if server.entry.config.base().enabled == Some(false) {
                    error = None;
                    "disabled"
                } else if error.is_some() {
                    "failed"
                } else if paused || !server.is_available() {
                    "disabled"
                } else if let Some(conn) = &server.connection {
                    let status = conn.status(true);
                    error = status.last_error;
                    tools = conn.tools().into_iter().map(|t| t.name).collect();
                    status.state.as_str()
                } else {
                    "connecting"
                };
                ServerRow {
                    name: name.clone(),
                    source: source.into(),
                    state: state.into(),
                    error: error.map(|e| safe_diagnostic(&server.entry, e)),
                    tools,
                    oauth: server_status::uses_oauth(server),
                    paused,
                }
            })
            .collect();
        Snapshot {
            available: true,
            servers,
            errors: guard
                .config_errors
                .iter()
                .map(|e| kiana_core::artifact_store::redact_secrets(e).0)
                .collect(),
        }
    }

    pub async fn act(
        &self,
        ctx: Arc<dyn ExtensionCommandContextApi>,
        name: &str,
        action: Action,
    ) -> Result<(), String> {
        let action = match action {
            Action::ProjectApproval { review, allow } => {
                if name != review.name {
                    return Err("审批目标已变化。".into());
                }
                return project_review::apply(self, ctx.as_ref(), name, Some((review, allow)))
                    .await;
            }
            Action::RevokeProjectApproval => {
                return project_review::apply(self, ctx.as_ref(), name, None).await;
            }
            other => other,
        };
        let local = &self.local;
        let state = &self.binding.state;
        let api = local.live_api().ok_or("会话已结束。")?;
        let entry = state_helpers::find_server(state, name).ok_or("服务器已移除。")?;
        if !(entry.is_available() || entry.paused && matches!(action, Action::Resume)) {
            return Err("服务器已停用或策略禁止连接。".into());
        }
        if !matches!(action, Action::Pause | Action::Logout)
            && let Some(reason) = policy_block_reason(&current_policy(state), &entry.entry)
        {
            return Err(reason);
        }
        match action {
            Action::Pause => {
                let connection = {
                    let mut guard = lock(state);
                    let s = guard
                        .servers
                        .iter_mut()
                        .find(|s| s.entry.name == name)
                        .ok_or("服务器已移除。")?;
                    s.attempt = None;
                    s.ready = None;
                    s.paused = true;
                    s.connection.take()
                };
                tool_registration::register_tools(&api, state);
                state_helpers::emit_change(local);
                if let Some(c) = connection {
                    c.close().await;
                }
            }
            Action::Resume => {
                if !entry.paused {
                    return Err("此服务器没有暂停。".into());
                }
                if let Some(s) = lock(state)
                    .servers
                    .iter_mut()
                    .find(|s| s.entry.name == name)
                {
                    s.paused = false;
                }
                connection::start_connection(
                    local,
                    state,
                    &self.binding.options,
                    name.into(),
                    None,
                )
                .await;
            }
            Action::Reconnect => {
                if let Some(reason) = server_actions::reconnect(local, state, name).await {
                    return Err(safe_diagnostic(&entry.entry, reason));
                }
            }
            Action::Login { sender, cancel } => {
                if !ctx.has_ui() || !server_status::uses_oauth(&entry) {
                    return Err("登录需要交互式授权。".into());
                }
                let prompt = login_ui::redirect_prompt(&self.binding.options, sender);
                if let Some(reason) =
                    server_actions::sign_in(local, state, name, prompt, Some(cancel)).await
                {
                    return Err(safe_diagnostic(&entry.entry, reason));
                }
            }
            Action::Logout => {
                server_actions::sign_out(state, name).await?;
            }
            Action::ProjectApproval { .. } | Action::RevokeProjectApproval => unreachable!(),
        }
        tool_registration::register_tools_if_ready(&api, state);
        tool_registration::ensure_discovery_active(local, state, ctx.as_ref());
        state_helpers::emit_change(local);
        Ok(())
    }

    /// Probe only after an explicit user action. Keep the attempted server
    /// out of the live list and tool catalog until the atomic insert succeeds.
    pub async fn add(
        &self,
        ctx: Arc<dyn ExtensionCommandContextApi>,
        name: &str,
        raw: serde_json::Value,
        project: bool,
        agent_dir: &Path,
    ) -> Result<(), String> {
        if name.is_empty()
            || name.len() > 64
            || name.contains("__")
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return Err("名称限 1 到 64 个字母、数字、点、下划线或短横线，不能含双下划线。".into());
        }
        let config = kiana_core::mcp_servers::validate_mcp_server_config(name, &raw)?;
        let state = &self.binding.state;
        let (path, cwd, signal) = {
            let guard = lock(state);
            if guard.servers.iter().any(|s| {
                kiana_core::mcp_servers::mcp_namespace(&s.entry.name)
                    == kiana_core::mcp_servers::mcp_namespace(name)
            }) {
                return Err("同名服务器已经存在。".into());
            }
            let path = if project {
                PathBuf::from(
                    guard
                        .project_config
                        .clone()
                        .ok_or("项目未信任，无法添加项目服务器。")?,
                )
            } else {
                agent_dir.join("mcp.json")
            };
            (path, guard.session_cwd.clone(), guard.session.clone())
        };
        let entry = McpServerEntry {
            name: name.to_owned(),
            config,
            source: path.display().to_string(),
            scope: Some(if project {
                McpServerScope::Project
            } else {
                McpServerScope::Global
            }),
            override_: None,
        };
        self.check_add(&entry)?;
        let attempt = connection::next_attempt();
        let conn = connection::prepare(
            &self.local,
            state,
            &self.binding.options,
            entry.clone(),
            attempt,
        );
        let result = tokio::select! {
            biased;
            ()=signal.cancelled()=>Err("会话已结束。".to_owned()),
            result=conn.get_client()=>match result {
                Ok(_)=>Ok(()),
                Err(_) if conn.state()==ServerState::NeedsAuth && conn.oauth_url().is_some()=>Ok(()),
                Err(e)=>Err(format!("连接测试失败，未写入配置。{e}"))
            }
        };
        if let Err(reason) = result.and_then(|_| self.save(&entry, &path, &cwd, &signal)) {
            conn.close().await;
            return Err(safe_diagnostic(&entry, reason));
        }
        if project
            && conn
                .protect_project_requests(&kiana_core::config::get_agent_dir(), &cwd)
                .is_err()
        {
            conn.close().await;
            return Err("已写入项目配置，无法为当前会话启用此连接。".into());
        }
        let mut server = McpServer::new(entry.clone());
        if project {
            server.project_approval = Some(ProjectApprovalStatus::Approved);
        }
        server.attempt = Some(attempt);
        server.connection = Some(conn.clone());
        {
            let mut guard = lock(state);
            guard.configured_entries.push(entry);
            guard.servers.push(server);
        }
        connection_auth::apply_connection_change(state, &conn, attempt);
        let api = self.local.live_api().ok_or("会话已结束。")?;
        tool_registration::register_tools(&api, state);
        tool_registration::ensure_discovery_active(&self.local, state, ctx.as_ref());
        state_helpers::emit_change(&self.local);
        Ok(())
    }

    fn check_add(&self, entry: &McpServerEntry) -> Result<(), String> {
        let policy = current_policy(&self.binding.state);
        if let Some(reason) = policy_block_reason(&policy, entry) {
            return Err(reason);
        }
        if entry.scope == Some(McpServerScope::Project)
            && !matches!(
                ProjectApprovalStatus::evaluate(
                    entry,
                    policy.as_ref().ok().and_then(|x| x.as_deref()),
                    &kiana_core::config::get_agent_dir(),
                    &lock(&self.binding.state).session_cwd,
                ),
                ProjectApprovalStatus::Approved | ProjectApprovalStatus::Pending
            )
        {
            return Err("项目权限不允许启动此服务器。".into());
        }
        Ok(())
    }

    fn save(
        &self,
        entry: &McpServerEntry,
        path: &Path,
        cwd: &Path,
        signal: &CancellationToken,
    ) -> Result<(), String> {
        if signal.is_cancelled()
            || self.local.live_api().is_none()
            || state_helpers::find_server(&self.binding.state, &entry.name).is_some()
        {
            return Err("会话或服务器列表已变化，请重新测试。".into());
        }
        self.check_add(entry)?;
        config::insert_server(path, &entry.name, &entry.config).map_err(|e| e.to_string())?;
        if entry.scope == Some(McpServerScope::Project) {
            use super::super::approval_store::{ApprovalStore, StoreChoice};
            ApprovalStore::new(&kiana_core::config::get_agent_dir(), cwd)
                .and_then(|store| {
                    store.record(
                        &entry.name,
                        &approval::fingerprint(entry),
                        StoreChoice::Approve,
                    )
                })
                .map_err(|e| format!("已写入项目配置，未能保存本机审批，服务器未启用。{e}"))?;
        }
        Ok(())
    }
}

pub(super) fn register(
    local: &Rc<LocalOnly>,
    kiana: &Arc<dyn ExtensionApi>,
    state: &SharedState,
    options: &Arc<McpExtensionOptions>,
) {
    #[cfg(feature = "tui")]
    let completion_state = Arc::clone(state);
    #[cfg(feature = "tui")]
    let get_argument_completions: ArgumentCompletionsFn = Arc::new(move |prefix: String| {
        let state = Arc::clone(&completion_state);
        Box::pin(async move { command::command_completions(&prefix, &state) })
    });
    let handler_state = Arc::clone(state);
    let handler_options = Arc::clone(options);
    let handler_token = local.token;
    let handler: CommandHandler = Arc::new(
        move |args: String, ctx: Arc<dyn ExtensionCommandContextApi>| {
            let state = Arc::clone(&handler_state);
            let options = Arc::clone(&handler_options);
            Box::pin(async move {
                let Some(local) = lookup_local(handler_token) else {
                    return;
                };
                command::handle_command(&local, &state, &options, args, ctx).await;
            })
        },
    );
    *local.panel.borrow_mut() = Some(super::panel::Binding {
        handler: handler.clone(),
        state: state.clone(),
        options: options.clone(),
    });
    kiana.register_command(
        "mcp",
        RegisterCommandOptions {
            description: Some(
                "Manage MCP servers: sign in, reconnect, enable or disable, and change exposure"
                    .to_string(),
            ),
            #[cfg(feature = "tui")]
            get_argument_completions: Some(get_argument_completions),
            handler,
        },
    );
    super::lock(state).mcp_recovery_command_registered = true;
}
