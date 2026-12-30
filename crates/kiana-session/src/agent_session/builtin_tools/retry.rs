//! An OS denial is a separate decision from permission to invoke a shell.
//! Re-run the same call at most once, with a scoped manager. Never infer
//! approval from output supplied by a child process.

use super::*;
use kiana_agent_core::ConcurrencySafety;
use kiana_sandbox::{
    DenialInput, ExecutionStatus, NetworkPolicy, RetryPermission, SandboxViolationKind,
    classify_denial,
};

impl Core {
    pub(super) fn configure_session_bash(&self, bash: &mut ToolDefinition) {
        bash.parameters["properties"]["purpose"] = serde_json::json!({
            "type": "string",
            "description": "Optional. When a command may need approval, explain in one short sentence why it is needed for the user's task. Omit secrets. This note cannot request or grant permissions."
        });
        bash.execute = Arc::new(SessionBashExecute {
            core: lock(&self.self_ref).clone(),
            policy: self.execution_policy(),
            inner: Arc::clone(&bash.execute),
        });
    }
}

impl ToolDefinitionExecute for SessionBashExecute {
    fn concurrency_safety(&self, params: &JsonValue) -> Option<ConcurrencySafety> {
        let Some(core) = self.core.upgrade() else {
            return Some(ConcurrencySafety::Exclusive);
        };
        Some(classify_shell_concurrency(&core, params))
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        let core = self.core.upgrade();
        let space_execute = core
            .as_ref()
            .and_then(|core| core.space_command_bash_execute(&params));
        let snapshot = core.as_ref().and_then(|c| Snapshot::capture(c, &params));
        let replacement = core.as_ref().and_then(|core| {
            if let Some(manager) = crate::agent_session::network_approval::network_grant_manager(
                core,
                tool_call_id,
                &params,
                signal,
            ) {
                return Some(scoped_tool(core, manager));
            }
            if let Some(s) = &snapshot
                && s.request.simple_shell_network()
                && s.engine.shell_network_allowed(&s.request.cwd)
                && s.valid(core, signal, true)
                && let Ok(manager) = s.manager.approved_network_retry()
            {
                return Some(scoped_tool(core, manager));
            }
            // A single batch may switch to plan mode before reaching bash.
            (!Arc::ptr_eq(&self.policy, &core.execution_policy())).then(|| {
                create_bash_tool_definition(
                    core.workspace_execution_cwd(),
                    core.builtin_tool_options(None).bash,
                )
                .execute
            })
        });
        Box::pin(async move {
            if let Some(execute) = space_execute {
                // Space 未知范围命令固定用项目根沙箱跑，不进入放宽目录/联网的 retry。
                return execute
                    .execute(tool_call_id, params, signal, on_update, ctx)
                    .await;
            }
            let execute = replacement.as_ref().unwrap_or(&self.inner);
            let mut result = execute
                .execute(
                    tool_call_id,
                    params.clone(),
                    signal,
                    on_update.clone(),
                    ctx.clone(),
                )
                .await?;
            if result.is_error != Some(true) {
                return Ok(result);
            }
            let (Some(s), Some(core)) = (snapshot, core) else {
                return Ok(result);
            };
            let Some(retry) = s.classify(&result) else {
                return Ok(result);
            };
            let reason = retry.message();
            if let Some(kiana_ai::types::UserContentBlock::Text(text)) = result.content.first_mut()
            {
                text.text = format!("{}\n{reason}", text.text);
            }
            if !s.valid(&core, signal, retry.network())
                || !s.can_retry(&retry)
                || !s
                    .approve(&core, signal, reason, retry.network(), &mut result.content)
                    .await
            {
                return Ok(result);
            }
            // Recheck the directory (including symlinks) after the user answers.
            let manager = match retry {
                Retry::Network => crate::agent_session::network_approval::network_retry_manager(
                    &s.manager, &s.engine, &s.request,
                ),
                Retry::Write(Some(dir)) => s.manager.approved_directory_retry(&dir),
                Retry::Write(None) => return Ok(result),
            };
            let Ok(manager) = manager else {
                return Ok(result);
            };
            scoped_tool(&core, manager)
                .execute(tool_call_id, params, signal, on_update, ctx)
                .await
        })
    }
}

fn classify_shell_concurrency(core: &Core, params: &JsonValue) -> ConcurrencySafety {
    if params.get("background").and_then(JsonValue::as_bool) == Some(true) {
        return ConcurrencySafety::Exclusive;
    }
    let Some(command) = params.get("command").and_then(JsonValue::as_str) else {
        return ConcurrencySafety::Exclusive;
    };
    if core
        .settings_manager
        .get_shell_command_prefix()
        .is_some_and(|prefix| !prefix.is_empty())
    {
        return ConcurrencySafety::Exclusive;
    }
    // Space 未知范围命令由项目根沙箱单独执行，无法证明只读时保持独占。
    let request = PermissionRequest::from_tool_call("bash", params, core.bash_cwd_for_spawn());
    if core.is_space_unverified_command(&request) {
        return ConcurrencySafety::Exclusive;
    }
    if kiana_policy::classify_read_only_shell(command, &ReadOnlyShellConfig::default())
        == kiana_policy::ReadOnlyShellDecision::Allow
    {
        ConcurrencySafety::Shared
    } else {
        ConcurrencySafety::Exclusive
    }
}

fn scoped_tool(core: &Core, manager: SandboxManager) -> Arc<dyn ToolDefinitionExecute> {
    let options = core.builtin_shell_options(Some(Arc::new(manager))).0;
    create_bash_tool_definition(core.workspace_execution_cwd(), Some(options)).execute
}

enum Retry {
    Network,
    Write(Option<std::path::PathBuf>),
}
impl Retry {
    fn network(&self) -> bool {
        matches!(self, Self::Network)
    }
    fn message(&self) -> String {
        match self {
            Self::Network => "沙箱拦下了这条命令：不允许联网。".to_owned(),
            Self::Write(Some(path)) => {
                format!("沙箱拦下了这条命令：不允许写入目录 {}。", path.display())
            }
            Self::Write(None) => {
                "命令报告写入失败，当前策略没有可用的重跑许可。展开可查看完整输出。".to_owned()
            }
        }
    }
}

struct Snapshot {
    manager: Arc<SandboxManager>,
    engine: Arc<PermissionEngine>,
    mode: PermissionMode,
    shell_dir: std::path::PathBuf,
    request: PermissionRequest,
}
impl Snapshot {
    fn capture(core: &Core, params: &JsonValue) -> Option<Self> {
        if core.remote_tools.is_some() {
            return None;
        }
        let manager = core.sandbox_manager()?;
        if !manager.sandbox_type().is_sandboxed() {
            return None;
        }
        let engine = lock(&core.permissions).clone()?;
        Some(Self {
            manager,
            shell_dir: core.shell_cwd.current(),
            mode: engine.mode(),
            engine,
            request: PermissionRequest::from_tool_call(
                "bash",
                params,
                core.permission_request_cwd("bash", true, params),
            ),
        })
    }

    fn classify(&self, result: &AgentToolResult<JsonValue>) -> Option<Retry> {
        let data = result.structured_content.as_ref()?;
        let code = i32::try_from(data["exit_code"].as_i64()?).ok()?;
        if !(1..=125).contains(&code) && code != 128 {
            return None;
        }
        let text = data["output"].as_str()?;
        let status = ExecutionStatus::ConfirmedExit { code, signal: None };
        let violation = classify_denial(
            self.manager.sandbox_type(),
            &self.manager.execution_policy(),
            DenialInput::new(&status, text),
        );
        if let Some(v) = &violation
            && let SandboxViolationKind::WriteDenied { path } = &v.kind
        {
            // A child can print any path. Never widen a directory unless the
            // shell analysis independently resolved that same write target.
            let dir =
                v.suggested_retry
                    .as_ref()
                    .and_then(|suggestion| match &suggestion.permission {
                        RetryPermission::WriteDirectory(dir)
                            if self.request.paths.contains(path)
                                && path.parent() == Some(dir.as_path()) =>
                        {
                            Some(dir.clone())
                        }
                        _ => None,
                    });
            // Git uses 128 for ordinary errors too. Never offer a wider retry
            // solely because a child printed a matching diagnostic.
            return Some(Retry::Write(if code == 128 { None } else { dir }));
        }
        if code == 128 {
            return None;
        }
        if self.engine.shell_network_allowed(&self.request.cwd) {
            return None;
        }
        let network_request = self.request.network
            || !self.request.hosts.is_empty()
            || kiana_policy::suggest_network_domains(&self.request).is_some();
        if !network_request {
            return None;
        }
        let disabled = matches!(
            self.manager.policy().network_policy(),
            NetworkPolicy::Disabled
        );
        // curl -s omits the diagnostic. Exit 6/7 is useful only in an
        // isolated network namespace and with a single known curl command.
        let curl = self.request.simple_command
            && matches!(code, 6 | 7)
            && self
                .request
                .command_tokens
                .first()
                .and_then(|s| std::path::Path::new(s).file_name())
                .is_some_and(|n| n == "curl");
        let network_denied = curl
            || violation
                .is_some_and(|v| matches!(v.kind, SandboxViolationKind::NetworkDisabled { .. }));
        if crate::agent_session::network_approval::network_retry_is_per_domain(
            &self.manager,
            &self.request,
        ) {
            let active = self.engine.all_network_domain_patterns();
            let adds_new =
                kiana_policy::suggest_network_domains(&self.request).is_some_and(|suggestion| {
                    suggestion
                        .patterns
                        .iter()
                        .any(|pattern| !active.iter().any(|a| a.eq_ignore_ascii_case(pattern)))
                });
            let failure =
                (disabled && network_denied) || kiana_policy::looks_like_network_failure(text);
            return (adds_new && failure).then_some(Retry::Network);
        }
        if !disabled {
            return None;
        }
        network_denied.then_some(Retry::Network)
    }

    fn can_retry(&self, retry: &Retry) -> bool {
        match retry {
            Retry::Network => crate::agent_session::network_approval::can_retry_network(
                &self.manager,
                &self.request,
            ),
            Retry::Write(Some(dir)) => self.manager.approved_directory_retry(dir).is_ok(),
            Retry::Write(None) => false,
        }
    }

    fn valid(&self, core: &Core, signal: Option<&CancellationToken>, network: bool) -> bool {
        !signal.is_some_and(CancellationToken::is_cancelled)
            && !core.config_watch_cancel.is_cancelled()
            && !core.agent.signal().is_some_and(|s| s.is_cancelled())
            && !core.auto_approve_ask.load(Ordering::SeqCst)
            && core.settings_manager.get_shell_command_prefix().is_none()
            && core.shell_cwd.current() == self.shell_dir
            && (!core.settings_manager.get_shell_settings().persist_cwd
                || self.shell_dir == self.request.cwd)
            && lock(&core.external_permission_handler).is_none()
            && !self.request.analysis_incomplete
            && (self.request.simple_command
                || (network
                    && crate::agent_session::network_approval::network_retry_is_per_domain(
                        &self.manager,
                        &self.request,
                    )))
            && !self.request.is_dangerous()
            && !matches!(
                self.mode,
                PermissionMode::ReadOnly | PermissionMode::BypassPermissions
            )
            && lock(&core.sandbox_resolution).permits_local_retry(network)
            && core
                .sandbox_manager()
                .is_some_and(|s| Arc::ptr_eq(&s, &self.manager))
            && lock(&core.permissions)
                .as_ref()
                .is_some_and(|e| Arc::ptr_eq(e, &self.engine))
            && self.engine.mode() == self.mode
            && !matches!(
                self.engine.evaluate(&self.request),
                PermissionDecision::Deny { .. }
            )
    }

    async fn approve(
        &self,
        core: &Core,
        signal: Option<&CancellationToken>,
        reason: String,
        network: bool,
        content: &mut Vec<kiana_ai::types::UserContentBlock>,
    ) -> bool {
        let Some(ui) = lock(&core.extension_ui_context)
            .clone()
            .filter(|ui| ui.supports_shell_retry())
        else {
            return false;
        };
        let per_domain = network
            && crate::agent_session::network_approval::network_retry_is_per_domain(
                &self.manager,
                &self.request,
            );
        let session = (network && self.request.simple_shell_network())
            || (per_domain && kiana_policy::suggest_network_domains(&self.request).is_some());
        let scopes = if session {
            vec![PermissionScopeKind::Session]
        } else {
            vec![]
        };
        let reason = if network {
            let note = crate::agent_session::network_approval::network_retry_scope_note(
                &self.manager,
                &self.request,
            );
            format!("{reason} {note}重跑可能重复之前的操作。")
        } else {
            format!("{reason} 重跑可能重复之前的操作。")
        };
        let card = build_permission_card_request(&self.request, reason.clone(), scopes);
        let target = self.request.target_summary();
        core.emit(AgentSessionEvent::PermissionRequested {
            tool_name: self.request.tool_name.clone(),
            action: self.request.action.as_str().to_owned(),
            summary: self.request.redacted_args_summary(),
            target: target.clone(),
            reason: reason.clone(),
            approval_id: None,
        });
        let abort = signal.cloned().unwrap_or_default();
        let session_abort = core
            .agent
            .signal()
            .unwrap_or_else(|| core.config_watch_cancel.clone());
        let choice = dispatch_local_abortable(async move {
            tokio::select! {
                biased;
                ()=abort.cancelled()=>None,
                ()=session_abort.cancelled()=>None,
                choice=ui.permission_card(card)=>choice,
            }
        })
        .await
        .ok()
        .flatten();
        let decision = match choice {
            Some(PermissionCardChoice::AllowOnce) if self.valid(core, signal, network) => {
                ApprovalDecision::AllowOnce
            }
            Some(PermissionCardChoice::AllowAlways(PermissionScopeKind::Session))
                if session && self.valid(core, signal, network) =>
            {
                if per_domain
                    && let Some(suggestion) = kiana_policy::suggest_network_domains(&self.request)
                {
                    self.engine.record_session_network_domains(
                        suggestion.patterns,
                        suggestion.summary,
                        crate::agent_session::network_approval::current_ms(),
                    );
                } else {
                    self.engine.record_shell_network(&self.request.cwd);
                }
                ApprovalDecision::AllowAlways {
                    scope: ApprovalScope::Session,
                }
            }
            Some(PermissionCardChoice::Reject { reason }) => {
                if let Some(feedback) = retry_feedback(reason.as_deref()) {
                    content.push(feedback);
                }
                ApprovalDecision::Reject { reason }
            }
            _ => ApprovalDecision::Reject {
                reason: Some("重跑审批已取消或权限已变化".into()),
            },
        };
        core.emit(AgentSessionEvent::PermissionDecided {
            tool_name: self.request.tool_name.clone(),
            decision: decision.as_str().to_owned(),
            scope: decision.scope().map(|s| s.as_str().to_string()),
            reason: Some(decision.reject_reason().unwrap_or(&reason).to_owned()),
            target,
            approval_id: None,
        });
        !matches!(decision, ApprovalDecision::Reject { .. })
    }
}

/// Keep the original failure and append only feedback supplied by the user.
fn retry_feedback(reason: Option<&str>) -> Option<kiana_ai::types::UserContentBlock> {
    use kiana_ai::types::{TextContent, UserContentBlock};
    use kiana_ext_api::ui::{APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON};

    let reason = reason?;
    if reason.trim().is_empty()
        || matches!(
            reason,
            APPROVAL_PROMPT_CANCELLED_REASON | APPROVAL_UI_UNAVAILABLE_REASON
        )
    {
        return None;
    }
    Some(UserContentBlock::Text(TextContent {
        text: format!(
            "The user declined the retry. Do not retry this action. User feedback: {reason}"
        ),
        ..Default::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::retry_feedback;
    use kiana_ext_api::ui::{APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON};

    #[test]
    fn retry_feedback_keeps_user_spacing_and_excludes_system_markers() {
        for reason in [
            None,
            Some("  "),
            Some(APPROVAL_PROMPT_CANCELLED_REASON),
            Some(APPROVAL_UI_UNAVAILABLE_REASON),
        ] {
            assert!(retry_feedback(reason).is_none());
        }
        let Some(kiana_ai::types::UserContentBlock::Text(block)) =
            retry_feedback(Some("  先说明原因\n  "))
        else {
            panic!("missing rejection feedback");
        };
        assert!(block.text.ends_with("User feedback:   先说明原因\n  "));
    }
}
