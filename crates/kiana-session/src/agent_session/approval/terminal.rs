//! Approval cards used by the owning session and its authorized workers.

use super::*;
use crate::agent_session::hooks::HookPromptFailure;

/// PreToolUse 的独立选择框。只有明确选择 Reject 才返回用户拒绝，
/// 关闭选择框或收到无效选项都阻止执行，但不能归因为用户拒绝。
pub(in crate::agent_session) async fn ask_for_approval(
    ui_context: &dyn ExtensionUiContext,
    prompt: &str,
) -> Result<ApprovalDecision, HookPromptFailure> {
    let title = format!("Permission required\n{prompt}");
    let options = vec![
        APPROVAL_ALLOW_ONCE.to_string(),
        APPROVAL_ALWAYS.to_string(),
        APPROVAL_REJECT.to_string(),
    ];
    let choice = ui_context
        .select(&title, &options, None)
        .await
        .ok_or(HookPromptFailure::NoSelection)?;
    match choice.as_str() {
        APPROVAL_ALLOW_ONCE => Ok(ApprovalDecision::AllowOnce),
        APPROVAL_ALWAYS => {
            let scopes = vec![
                APPROVAL_SCOPE_SESSION.to_string(),
                APPROVAL_SCOPE_PROJECT.to_string(),
                APPROVAL_SCOPE_LOCAL.to_string(),
            ];
            let scope = ui_context
                .select("Remember this permission?", &scopes, None)
                .await
                .ok_or(HookPromptFailure::NoSelection)?;
            let scope = match scope.as_str() {
                APPROVAL_SCOPE_SESSION => ApprovalScope::Session,
                APPROVAL_SCOPE_PROJECT => ApprovalScope::Project,
                APPROVAL_SCOPE_LOCAL => ApprovalScope::Local,
                _ => return Err(HookPromptFailure::InvalidScope),
            };
            Ok(ApprovalDecision::AllowAlways { scope })
        }
        APPROVAL_REJECT => {
            let reason = ui_context
                .input("Reason for rejecting (optional)", None, None)
                .await
                .filter(|reason| !reason.trim().is_empty());
            Ok(ApprovalDecision::Reject { reason })
        }
        _ => Err(HookPromptFailure::InvalidChoice),
    }
}

/// 审批卡选择 → 权限层决策。
pub(in crate::agent_session) fn permission_card_choice_to_decision(
    choice: PermissionCardChoice,
) -> ApprovalDecision {
    match choice {
        PermissionCardChoice::AllowOnce | PermissionCardChoice::AllowReadDirectory => {
            ApprovalDecision::AllowOnce
        }
        PermissionCardChoice::AllowSessionPrefix(_) => ApprovalDecision::AllowAlways {
            scope: ApprovalScope::Session,
        },
        PermissionCardChoice::AllowAlways(scope) => ApprovalDecision::AllowAlways {
            scope: match scope {
                PermissionScopeKind::Session => ApprovalScope::Session,
                PermissionScopeKind::Project => ApprovalScope::Project,
                PermissionScopeKind::Local => ApprovalScope::Local,
            },
        },
        PermissionCardChoice::Reject { reason } => ApprovalDecision::Reject { reason },
    }
}

/// 构造 per-tool 审批卡请求。
///
/// `dangerous` 必须来自权限层的命令分析（[`PermissionRequest::is_dangerous`]），不能用
/// 调用方的猜测。默认终端据此标记高风险，隐藏会话授权，并预选拒绝。
pub(in crate::agent_session) fn build_permission_card_request(
    request: &PermissionRequest,
    reason: String,
    always_scopes: Vec<PermissionScopeKind>,
) -> PermissionCardRequest {
    PermissionCardRequest {
        tool_name: request.tool_name.clone(),
        builtin: request.builtin,
        args: request.args.clone(),
        cwd: request.cwd.display().to_string(),
        decision_reason: reason,
        always_scopes,
        dangerous: request.is_dangerous(),
        read_directory: None,
        read_mentioned: false,
    }
}

impl Core {
    /// 仅允许预览当前会话中能对应到启动事件的本机内建编辑。
    pub(in crate::agent_session) fn local_edit_preview_id(
        request: &PermissionRequest,
        call_id: Option<&str>,
    ) -> Option<String> {
        call_id
            .filter(|id| {
                !id.is_empty() && request.builtin && !request.remote && request.tool_name == "edit"
            })
            .map(str::to_owned)
    }

    /// A worker decision uses the broker's existing compare-and-set path.
    /// Dropping this future cancels the terminal dialog on expiry or when
    /// another authorized client wins the decision race.
    pub(crate) async fn worker_permission_choice(
        &self,
        input: &crate::approval_broker::ApprovalRecord,
        args: JsonValue,
        dangerous: bool,
    ) -> (crate::approval_broker::ApprovalDecisionKind, Option<String>) {
        use crate::approval_broker::ApprovalDecisionKind;
        let transport = lock(&self.worker_approval_transport).clone();
        let ui = match transport {
            Some(WorkerApprovalTransport::Terminal(ui)) => ui,
            Some(WorkerApprovalTransport::Desktop(shutdown)) => {
                shutdown.cancelled().await;
                return (
                    ApprovalDecisionKind::Denied,
                    Some("Desktop disconnected".into()),
                );
            }
            None => return std::future::pending().await,
        };
        let card = PermissionCardRequest {
            tool_name: input.tool.clone(),
            builtin: input.resource_scope["builtin"].as_bool().unwrap_or(false),
            args,
            cwd: input.resource_scope["cwd"]
                .as_str()
                .unwrap_or(&self.cwd)
                .to_owned(),
            decision_reason: format!(
                "Work #{} · {} · {}",
                input.work_id, input.run_id, input.reason
            ),
            dangerous,
            always_scopes: Vec::new(),
            read_directory: None,
            read_mentioned: false,
        };
        let choice = dispatch_local_abortable(async move { ui.permission_card(card).await })
            .await
            .ok()
            .flatten();
        match choice {
            Some(PermissionCardChoice::AllowOnce) => (ApprovalDecisionKind::Approved, None),
            Some(PermissionCardChoice::Reject { reason }) => (ApprovalDecisionKind::Denied, reason),
            _ => (
                ApprovalDecisionKind::Denied,
                Some("Worker approval cancelled".into()),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_origin_comes_from_the_session_request_only() {
        let args =
            serde_json::json!({"path":"notes.md","localEditPreviewId":"forged","remote":false});
        let request = PermissionRequest::from_tool_call("edit", &args, "/repo");
        assert_eq!(
            Core::local_edit_preview_id(&request, Some("live")).as_deref(),
            Some("live")
        );
        assert_eq!(Core::local_edit_preview_id(&request, None), None);
        assert_eq!(Core::local_edit_preview_id(&request, Some("")), None);
        assert_eq!(
            Core::local_edit_preview_id(&request.with_remote(), Some("live")),
            None
        );
        let custom = PermissionRequest::from_tool_call_with("edit", &args, "/repo", false);
        assert_eq!(Core::local_edit_preview_id(&custom, Some("live")), None);
    }
}
