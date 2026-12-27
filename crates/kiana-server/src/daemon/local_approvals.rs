//! Adapts tool permission prompts and decisions to the local control broker.

use std::sync::{Arc, Weak};

use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_session::agent_session::{
    AgentSession, ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
    SPACE_HIGH_RISK_PROMPT_TAG, run_on_session_thread,
};
use kiana_session::approval_broker::{
    ApprovalBinding, ApprovalOutcome, ApprovalRecord, ApprovalRequestInput, ApprovalView,
    fold_approvals, now_ms, resource_scope,
};
use kiana_session_core::work_protocol::sanitize::{sanitize_display, sanitize_text};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const RUN_PREFIX: &str = "foreground-";

pub(super) fn bind(session: &Arc<AgentSession>, shutdown: CancellationToken) {
    session.bind_worker_desktop(shutdown.clone());
    session.set_external_permission_handler(Some(Arc::new(BrokerPermissionHandler {
        session: Arc::downgrade(session),
        shutdown,
    })));
}

struct BrokerPermissionHandler {
    session: Weak<AgentSession>,
    shutdown: CancellationToken,
}

impl ExternalPermissionHandler for BrokerPermissionHandler {
    fn decide(
        &self,
        prompt: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        let session = self.session.upgrade();
        let shutdown = self.shutdown.clone();
        let result = run_on_session_thread(async move {
            let session = session.ok_or(ExternalPermissionError::Aborted)?;
            broker_prompt(&session, prompt, cancel, shutdown).await
        });
        Box::pin(async move { result.await.ok_or(ExternalPermissionError::Aborted)? })
    }
}

async fn broker_prompt(
    session: &AgentSession,
    prompt: PermissionPromptRequest,
    cancel: CancellationToken,
    shutdown: CancellationToken,
) -> Result<PermissionPromptOutcome, ExternalPermissionError> {
    if cancel.is_cancelled() || shutdown.is_cancelled() {
        return Err(ExternalPermissionError::Aborted);
    }
    let run_id = format!("{RUN_PREFIX}{}", uuid::Uuid::new_v4());
    let input =
        approval_input(session, &prompt, &run_id).ok_or(ExternalPermissionError::Aborted)?;
    let broker = session.approval_broker();
    let outcome = tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        () = shutdown.cancelled() => None,
        outcome = broker.request(input, None) => Some(outcome),
    };
    let find_run = || find(session, |record| record.run_id == run_id);
    let message = match outcome {
        Some(ApprovalOutcome::Approved { .. }) => {
            return Ok(PermissionPromptOutcome::Allow {
                updated_input: None,
                updated_permissions: Vec::new(),
                tool_use_id: prompt.tool_use_id,
            });
        }
        Some(ApprovalOutcome::Denied { reason, .. }) => {
            let reason = find_run()
                .and_then(|view| view.decision)
                .and_then(|decision| decision.reason)
                .filter(|reason| !reason.trim().is_empty())
                .unwrap_or(reason);
            format!("Permission denied by the user: {reason}")
        }
        Some(ApprovalOutcome::Expired) => "Permission approval expired.".to_owned(),
        Some(ApprovalOutcome::Unavailable { reason }) => {
            format!("Permission approval unavailable: {reason}")
        }
        None => {
            if let Some(view) = find_run().filter(|view| view.decision.is_none()) {
                session
                    .deny_work(
                        &view.record.approval_id,
                        Some("Permission approval was cancelled.".into()),
                    )
                    .await
                    .map_err(ExternalPermissionError::RequestFailed)?;
            }
            return Err(ExternalPermissionError::Aborted);
        }
    };
    Ok(PermissionPromptOutcome::Deny {
        message,
        interrupt: false,
        tool_use_id: prompt.tool_use_id,
    })
}

fn approval_input(
    session: &AgentSession,
    prompt: &PermissionPromptRequest,
    run_id: &str,
) -> Option<ApprovalRequestInput> {
    let request = (session.permission_request_resolver())(
        &prompt.tool_name,
        prompt.input.clone(),
        prompt.tool_use_id.is_none(),
    )?;
    let mut scope = resource_scope(&request);
    // Exact arguments are held by the live waiter; persist a sanitized preview.
    scope
        .as_object_mut()
        .expect("approval resource scope")
        .remove("command");
    let mut args = request.args.clone();
    sanitize_display(&mut args, &[]);
    let contains_secret = request.contains_sensitive_arguments();
    let escaped = !contains_secret
        && args != request.args
        && crate::v3_control::edit_preview::encode(
            &request.tool_name,
            request.builtin,
            &request.args,
        )
        .is_some();
    if escaped {
        scope["edit_preview_json"] = json!(true);
    }
    let space_high_risk = prompt
        .decision_reason
        .as_deref()
        .is_some_and(|reason| reason.contains(SPACE_HIGH_RISK_PROMPT_TAG));
    // 未知范围命令只允许单次批准；它的完整命令已在审批等待器里，长度 <= 64 KiB 时原样可审。
    let full_command_fits = space_high_risk
        && !contains_secret
        && args == request.args
        && kiana_json::js_object::stringify(&args).len() <= 65536
        && request.command.is_some();
    let safe_review = full_command_fits
        || (escaped && !space_high_risk)
        || (!contains_secret
            && args == request.args
            && kiana_json::js_object::stringify(&args).len() <= 65536
            && !space_high_risk);
    if (safe_review || space_high_risk)
        && let Some(command) = request.command.as_deref()
    {
        scope["command_preview"] = json!(command_preview(command));
    }
    if contains_secret {
        scope["paths"] = json!([]);
        scope["readPaths"] = json!([]);
    }
    scope["safe_review"] = json!(safe_review);
    scope["risk"] = json!(if space_high_risk || request.is_dangerous() {
        "high"
    } else if request.action.as_str() == "read" {
        "low"
    } else {
        "medium"
    });
    sanitize_display(&mut scope, &[]);
    Some(ApprovalRequestInput {
        binding: ApprovalBinding {
            work_uid: None,
            work_id: 0,
            run_id: run_id.to_owned(),
            profile_hash: None,
        },
        tool_call_id: prompt
            .tool_use_id
            .clone()
            .unwrap_or_else(|| run_id.to_owned()),
        tool: request.tool_name.clone(),
        prompt: format!("Permission required for {}", request.tool_name),
        reason: sanitize_text(prompt.decision_reason.as_deref().unwrap_or_default(), &[]),
        resource_scope: scope,
        permission_mode: session
            .permission_mode()
            .map_or("default", |mode| mode.as_str())
            .to_owned(),
        args: request.args,
    })
}

fn command_preview(command: &str) -> String {
    let limit = command.floor_char_boundary(240);
    if limit < command.len() {
        format!("{}…", &command[..limit])
    } else {
        command.to_owned()
    }
}

pub(super) fn record(session: &AgentSession, id: &str) -> Option<ApprovalRecord> {
    find(session, |record| record.approval_id == id).map(|view| view.record)
}

fn find(session: &AgentSession, matches: impl Fn(&ApprovalRecord) -> bool) -> Option<ApprovalView> {
    let entries = session.session_manager().get_branch(None);
    fold_approvals(&entries, now_ms())
        .into_iter()
        .find(|view| view.record.run_id.starts_with(RUN_PREFIX) && matches(&view.record))
}

pub(super) fn extend_details(details: &mut Value, record: &ApprovalRecord) {
    let details = details.as_object_mut().expect("approval detail object");
    details.insert("risk".into(), record.resource_scope["risk"].clone());
    if !record.reason.is_empty() {
        details.insert("reason".into(), json!(sanitize_text(&record.reason, &[])));
    }
    if record.reason.contains(SPACE_HIGH_RISK_PROMPT_TAG)
        && let Some(actions) = details.get_mut("actions").and_then(Value::as_array_mut)
    {
        // Space 未知范围命令永远不提供“以后都允许”。
        actions.retain(|action| action == "allow_once" || action == "deny");
    }
    if record.resource_scope["safe_review"] != true {
        details.remove("args");
        details.remove("decision_scope");
        details.get_mut("payload").expect("approval payload")["truncated"] = json!(true);
        if let Some(actions) = details.get_mut("actions").and_then(Value::as_array_mut) {
            actions.retain(|action| action != "allow_once");
        }
    }
}

/// A worker's true arguments stay in the existing live waiter. Return only a
/// bounded display projection and never mark a hidden command as approvable.
pub(in crate::daemon) fn worker_preview(
    session: &AgentSession,
    view: &ApprovalView,
) -> Option<(String, bool, bool)> {
    let record = &view.record;
    let args = session
        .approval_broker()
        .review_arguments(&record.approval_id)?;
    if kiana_session::approval_broker::args_digest(&args) != record.args_digest {
        return None;
    }
    let request = (session.permission_request_resolver())(&record.tool, args.clone(), false)?;
    let contains_secret = request.contains_sensitive_arguments();

    let mut display = args.clone();
    sanitize_display(&mut display, &[]);
    let safe =
        !contains_secret && display == args && sanitize_text(&record.tool, &[]) == record.tool;
    let encoded = kiana_json::js_object::stringify(&display);
    let summary = if safe && encoded.len() <= 1024 {
        encoded
    } else {
        let bytes = view
            .argument_summary
            .as_ref()
            .map_or(0, |summary| summary.size);
        return Some((
            format!("参数已隐藏或过长（{bytes} 字节），请拒绝后重新派工。"),
            false,
            false,
        ));
    };
    Some((summary, true, !request.is_dangerous() && request.builtin))
}

#[cfg(test)]
mod tests {
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;

    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn space_high_risk_approval_exposes_full_command_reason_and_once_only_actions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(root.to_string_lossy().into_owned()),
                    agent_dir: Some(root.to_string_lossy().into_owned()),
                    settings_manager: Some(SettingsManager::in_memory(Default::default())),
                    session_manager: Some(
                        SessionManager::in_memory(&root.to_string_lossy(), None, None).unwrap(),
                    ),
                    tools: Some(vec!["bash".into()]),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                let command = format!(
                    "source .venv/bin/activate && python3 -c \"{}\"",
                    "x".repeat(400)
                );
                let prompt = PermissionPromptRequest {
                    tool_name: "bash".into(),
                    input: json!({"command": command}),
                    tool_use_id: Some("tc-1".into()),
                    permission_suggestions: Vec::new(),
                    blocked_path: None,
                    decision_reason: Some(format!(
                        "{SPACE_HIGH_RISK_PROMPT_TAG}: 无法确认会影响哪些文件"
                    )),
                    title: None,
                    display_name: None,
                    description: None,
                };
                let input = approval_input(&session, &prompt, "run-1").expect("approval input");
                assert_eq!(input.resource_scope["risk"], "high");
                assert_eq!(input.resource_scope["safe_review"], true);
                assert_eq!(input.reason, prompt.decision_reason.clone().unwrap());

                let mut details = json!({
                    "actions": ["allow_once", "allow_always", "deny"],
                    "args": {"command": "truncated"},
                    "payload": {"truncated": false},
                    "resource_scope": input.resource_scope.clone(),
                });
                // extend_details 读 record.reason 和 resource_scope。
                let record = ApprovalRecord {
                    approval_id: "a-1".into(),
                    work_uid: None,
                    work_id: 0,
                    run_id: "run-1".into(),
                    tool_call_id: "tc-1".into(),
                    tool: "bash".into(),
                    prompt: "Permission required for bash".into(),
                    reason: input.reason.clone(),
                    args_digest: "digest".into(),
                    resource_scope: input.resource_scope.clone(),
                    policy_version: 1,
                    profile_hash: None,
                    permission_mode: "default".into(),
                    created_at_ms: 0,
                    expires_at_ms: 1,
                };
                details["args"] = input.args.clone();
                extend_details(&mut details, &record);
                assert_eq!(details["risk"], "high");
                assert!(
                    details["reason"]
                        .as_str()
                        .unwrap()
                        .contains(SPACE_HIGH_RISK_PROMPT_TAG)
                );
                assert_eq!(details["args"]["command"], json!(command));
                let actions = details["actions"].as_array().unwrap();
                assert!(actions.iter().any(|a| a == "allow_once"));
                assert!(actions.iter().any(|a| a == "deny"));
                assert!(!actions.iter().any(|a| a == "allow_always"));

                // 普通审批不受影响，仍保留 allow_always。
                let mut normal_details = json!({
                    "actions": ["allow_once", "allow_always", "deny"],
                    "args": {"command": "ls"},
                    "payload": {"truncated": false},
                });
                let mut normal_record = record.clone();
                normal_record.reason = "ordinary".into();
                normal_record.resource_scope["safe_review"] = json!(true);
                extend_details(&mut normal_details, &normal_record);
                assert!(
                    normal_details["actions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a == "allow_always")
                );
                session.dispose();
            })
            .await;
    }
}
