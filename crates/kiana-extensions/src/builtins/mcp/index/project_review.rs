//! Review and apply approval to the exact project configuration shown by the local UI.
use super::*;
use crate::builtins::mcp::approval::{Fingerprint, fingerprint};
use crate::builtins::mcp::approval_store::{ApprovalStore, StoreChoice};
use crate::builtins::mcp::diagnostic::review_transport;
use kiana_core::config::get_agent_dir;
use panel::Panel;

/// Local display data and an opaque approval target. It is never serialized.
#[derive(Clone)]
pub struct ApprovalDetails {
    pub name: String,
    pub review_id: String,
    pub source: String,
    pub launch: String,
    pub changed_fields: Vec<String>,
    pub auto_prompt: bool,
    pub approved: bool,
    project: PathBuf,
    target_name: String,
    fingerprint: Fingerprint,
}

pub(super) fn details(panel: &Panel, name: &str) -> Option<ApprovalDetails> {
    let state = &panel.binding.state;
    let server = state_helpers::find_server(state, name)?;
    if server.entry.scope != Some(McpServerScope::Project)
        || server.entry.config.base().enabled == Some(false)
    {
        return None;
    }
    let project = lock(state).session_cwd.clone();
    let policy = current_policy(state);
    let governance = policy.as_ref().ok()?.as_deref()?;
    if !matches!(
        ProjectApprovalStatus::evaluate(
            &server.entry,
            Some(governance),
            &get_agent_dir(),
            &project
        ),
        ProjectApprovalStatus::Pending | ProjectApprovalStatus::Approved
    ) {
        return None;
    }
    let store = ApprovalStore::new(&get_agent_dir(), &project).ok()?;
    let project = store.project().to_path_buf();
    let fingerprint = fingerprint(&server.entry);
    let decision = store.decision(name, &fingerprint).ok()?;
    let review_id = kiana_ai::model_catalog::sha256_hex(&kiana_json::stringify_canonical_lexical(
        &serde_json::json!([project, name, fingerprint]),
    ));
    Some(ApprovalDetails {
        name: server.entry.name.clone(),
        review_id,
        source: server.entry.source.clone(),
        launch: review_transport(&server.entry),
        changed_fields: decision.changed_fields,
        auto_prompt: !decision.approved && !decision.suppressed,
        approved: decision.approved,
        project,
        target_name: name.to_owned(),
        fingerprint,
    })
}

fn load(panel: &Panel, ctx: &dyn ExtensionContextApi) -> LoadedMcpConfig {
    match &panel.binding.options.load_config {
        Some(load) => load(ctx),
        None => lifecycle::default_load_config(ctx),
    }
}

fn refreshed_candidates(
    state: &SharedState,
    entries: &[McpServerEntry],
    cwd: &std::path::Path,
) -> Result<Vec<McpServer>, &'static str> {
    let policy = current_policy(state);
    let disk_policy =
        Arc::new(McpGovernance::load_standard(cwd).map_err(|_| "无法读取 MCP 管理员策略。")?);
    let disk_snapshot = Ok(Some(Arc::clone(&disk_policy)));
    let existing_projects: std::collections::HashSet<_> = lock(state)
        .servers
        .iter()
        .filter(|server| server.entry.scope == Some(McpServerScope::Project))
        .map(|server| kiana_core::mcp_servers::mcp_namespace(&server.entry.name))
        .collect();
    Ok(entries
        .iter()
        .filter(|entry| {
            entry.scope == Some(McpServerScope::Project)
                || existing_projects.contains(&kiana_core::mcp_servers::mcp_namespace(&entry.name))
        })
        .map(|entry| {
            let mut server = McpServer::new(entry.clone());
            server.blocked_by = policy_block_reason(&policy, entry)
                .or_else(|| policy_block_reason(&disk_snapshot, entry));
            if entry.scope != Some(McpServerScope::Project) {
                return server;
            }
            let status = ProjectApprovalStatus::evaluate(
                entry,
                policy.as_ref().ok().and_then(|p| p.as_deref()),
                &get_agent_dir(),
                cwd,
            );
            let disk_status =
                ProjectApprovalStatus::evaluate(entry, Some(&disk_policy), &get_agent_dir(), cwd);
            server.project_approval = Some(match disk_status {
                ProjectApprovalStatus::Approved | ProjectApprovalStatus::Pending => status,
                blocked => blocked,
            });
            server
        })
        .collect())
}

pub(super) fn refresh(panel: &Panel, ctx: &dyn ExtensionContextApi) -> Result<(), String> {
    let state = &panel.binding.state;
    let local = &panel.local;
    let api = local.live_api().ok_or("会话已结束。")?;
    if !ctx.is_project_trusted() || lock(state).project_config.is_none() {
        return Ok(());
    }
    let loaded = load(panel, ctx);
    let evaluations = refreshed_candidates(state, &loaded.servers, ctx.cwd())?;
    let mut detached = Vec::new();
    let mut start = Vec::new();
    let mut changed = false;
    {
        let mut guard = lock(state);
        if guard.session.is_cancelled() || guard.session_cwd != ctx.cwd() {
            return Err("会话已变化。".into());
        }
        let incoming_names: std::collections::HashSet<_> = evaluations
            .iter()
            .map(|server| kiana_core::mcp_servers::mcp_namespace(&server.entry.name))
            .collect();
        guard.servers.retain_mut(|server| {
            let removed = server.entry.scope == Some(McpServerScope::Project)
                && !incoming_names
                    .contains(&kiana_core::mcp_servers::mcp_namespace(&server.entry.name));
            if removed {
                changed = true;
                detached.extend(server.connection.take());
            }
            !removed
        });
        for mut candidate in evaluations {
            let row = guard.servers.iter_mut().find(|server| {
                kiana_core::mcp_servers::mcp_namespace(&server.entry.name)
                    == kiana_core::mcp_servers::mcp_namespace(&candidate.entry.name)
            });
            if let Some(server) = row {
                if server.entry == candidate.entry
                    && server.project_approval == candidate.project_approval
                    && server.blocked_by == candidate.blocked_by
                {
                    continue;
                }
                candidate.paused = server.paused;
                if candidate.is_available() {
                    start.push(candidate.entry.name.clone());
                }
                detached.extend(std::mem::replace(server, candidate).connection);
            } else {
                if candidate.is_available() {
                    start.push(candidate.entry.name.clone());
                }
                guard.servers.push(candidate);
            }
            changed = true;
        }
        if guard.manifest_errors != loaded.errors {
            let previous = std::mem::replace(&mut guard.manifest_errors, loaded.errors.clone());
            guard.config_errors.retain(|line| !previous.contains(line));
            guard.config_errors.extend(loaded.errors);
            changed = true;
        }
        if changed {
            guard.configured_entries = loaded.servers;
        }
    }
    if changed {
        tool_registration::register_tools(&api, state);
        tool_registration::ensure_discovery_active(local, state, ctx);
        state_helpers::emit_change(local);
        let starts: Vec<_> = start
            .into_iter()
            .map(|name| {
                connection::start_connection(local, state, &panel.binding.options, name, None)
            })
            .collect();
        drop(state_helpers::track(
            local,
            Box::pin(async move {
                for connection in detached {
                    connection.close().await;
                }
                futures::future::join_all(starts).await;
            }),
        ));
    }
    Ok(())
}

pub(super) async fn apply(
    panel: &Panel,
    ctx: &dyn ExtensionContextApi,
    name: &str,
    decision: Option<(ApprovalDetails, bool)>,
) -> Result<(), String> {
    let local = &panel.local;
    let state = &panel.binding.state;
    let api = local.live_api().ok_or("会话已结束。")?;
    let (cwd, signal) = {
        let guard = lock(state);
        (guard.session_cwd.clone(), guard.session.clone())
    };
    if signal.is_cancelled() || !ctx.is_project_trusted() || ctx.cwd() != cwd {
        return Err("当前项目没有可用的审批会话。".into());
    }
    let server = state_helpers::find_server(state, name).ok_or("服务器已移除。")?;
    if server.entry.scope != Some(McpServerScope::Project) {
        return Err("此服务器不属于当前项目。".into());
    }
    let agent_dir = get_agent_dir();
    let store = ApprovalStore::new(&agent_dir, &cwd).map_err(|_| "无法读取本机 MCP 审批记录。")?;
    let reviewed = fingerprint(&server.entry);
    if let Some((review, allow)) = decision {
        if review.project != store.project()
            || review.target_name != name
            || review.fingerprint != reviewed
        {
            return Err("配置已变化，请重新核对。".into());
        }
        let latest = load(panel, ctx);
        let fresh = latest
            .servers
            .into_iter()
            .find(|entry| entry.name == name && entry.scope == Some(McpServerScope::Project));
        if fresh
            .as_ref()
            .is_none_or(|entry| fingerprint(entry) != reviewed)
        {
            refresh(panel, ctx)?;
            return Err("配置已变化，请重新核对。".into());
        }
        let live_policy = current_policy(state);
        let disk_policy =
            McpGovernance::load_standard(&cwd).map_err(|_| "无法读取 MCP 管理员策略。")?;
        for policy in [
            live_policy.as_ref().ok().and_then(|p| p.as_deref()),
            Some(&disk_policy),
        ] {
            if ProjectApprovalStatus::evaluate(&server.entry, policy, &agent_dir, &cwd)
                != ProjectApprovalStatus::Pending
                || server.entry.config.base().enabled == Some(false)
            {
                return Err("服务器当前无法批准。".into());
            }
        }
        store
            .record(
                name,
                &reviewed,
                if allow {
                    StoreChoice::Approve
                } else {
                    StoreChoice::Suppress
                },
            )
            .map_err(|_| "无法保存本机 MCP 审批记录。")?;
        if allow {
            if let Some(row) = lock(state)
                .servers
                .iter_mut()
                .find(|s| s.entry.name == name)
            {
                row.project_approval = Some(ProjectApprovalStatus::Approved);
            }
            state_helpers::emit_change(local);
            connection::start_connection(
                local,
                state,
                &panel.binding.options,
                name.to_owned(),
                None,
            )
            .await;
        }
    } else {
        let revoked = store.record(name, &reviewed, StoreChoice::Revoke);
        let connection = {
            let mut guard = lock(state);
            let row = guard
                .servers
                .iter_mut()
                .find(|s| s.entry.name == name)
                .ok_or("服务器已移除。")?;
            row.project_approval = Some(ProjectApprovalStatus::Pending);
            row.attempt = None;
            row.ready = None;
            row.connection.take()
        };
        tool_registration::register_tools(&api, state);
        state_helpers::emit_change(local);
        if let Some(connection) = connection {
            connection.close().await;
        }
        revoked.map_err(|_| "本会话已停用该连接，无法确认本机审批记录是否已撤销。")?;
    }
    tool_registration::ensure_discovery_active(local, state, ctx);
    state_helpers::emit_change(local);
    Ok(())
}
