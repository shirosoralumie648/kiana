//! 在审批等待期间协调外部提示与取消信号，释放等待任务时同步处理未完成的交互。

mod force_once;

use super::read_prompt::{self, PromptOutcome, PromptResolution};
use super::*;
use kiana_policy::{ActionKind, RuleDecision, ShellRuleSuggestion};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};

async fn permission_prompt_cancelled(
    signal: Option<&CancellationToken>,
    session_signal: &CancellationToken,
) {
    match signal {
        Some(signal) => {
            tokio::select! {
                () = signal.cancelled() => {},
                () = session_signal.cancelled() => {},
            }
        }
        None => session_signal.cancelled().await,
    }
}

struct ExternalPromptCancellation<'a> {
    core: &'a Core,
    request: &'a PermissionRequest,
    pending: bool,
}

impl Drop for ExternalPromptCancellation<'_> {
    fn drop(&mut self) {
        if self.pending {
            let reason = read_prompt::CANCELLED_TEXT.to_string();
            self.core.record_permission_denial_event(
                self.request,
                &reason,
                Some(self.request.target_summary()),
            );
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let core = lock(&self.core.self_ref).clone();
                let request = self.request.clone();
                runtime.spawn(async move {
                    if let Some(core) = core.upgrade() {
                        core.record_permission_audit(&request, "external-permission", &reason)
                            .await;
                    }
                });
            }
        }
    }
}

impl Core {
    pub(super) async fn ask_tool_permission(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        prompt: String,
        reason: String,
        force_once: bool,
        tool_call: Option<(&str, &ToolArguments)>,
        signal: Option<&CancellationToken>,
    ) -> Option<String> {
        let target = request.target_summary();
        self.emit(AgentSessionEvent::PermissionRequested {
            tool_name: request.tool_name.clone(),
            action: request.action.as_str().to_string(),
            summary: request.redacted_args_summary(),
            target: target.clone(),
            reason: reason.clone(),
            approval_id: None,
        });
        let handler = lock(&self.external_permission_handler).clone();
        if let Some(handler) = handler {
            return self
                .external_permission_refusal(
                    handler.as_ref(),
                    engine,
                    request,
                    reason,
                    force_once,
                    tool_call,
                    signal,
                )
                .await;
        }
        let ui_context = lock(&self.extension_ui_context).clone();
        let Some(ui_context) = ui_context else {
            // `--yes`：无交互式 UI 且没有外部审批处理器时，把 `Ask` 当作本次允许。
            if !force_once
                && self.auto_approve_ask.load(Ordering::SeqCst)
                && !self.is_high_risk_space_approval(request)
                && !self.private_content_gate_applies(engine, request)
            {
                self.emit(AgentSessionEvent::PermissionDecided {
                    tool_name: request.tool_name.clone(),
                    decision: ApprovalDecision::AllowOnce.as_str().to_string(),
                    scope: None,
                    reason: Some(AUTO_APPROVE_REASON.to_string()),
                    target,
                    approval_id: None,
                });
                return None;
            }
            if force_once {
                return force_once::no_ui_denial(self, request, &prompt).await;
            }
            let message = if self.is_unattended() {
                unattended_permission_denial_message(engine, request, &reason)
            } else {
                format!("{prompt}\n\nNo interactive UI is available to approve this action.")
            };
            // 工具收到完整提示；结果对象记录决策原因，目标留空。
            self.report_permission_denial_with_target(
                request,
                "no-interactive-ui",
                &format!("{reason} No interactive UI is available to approve this action."),
                None,
            )
            .await;
            return Some(self.permission_denied_message(request, message).await);
        };
        // 第 12 周：per-tool 审批卡。默认 trait 实现退化为 select；TUI 覆盖后
        // 可以拿到完整 args 渲染 diff/命令/域名。`args` 只存在于这个请求里，
        // 不进入 `PermissionRequested` 事件。
        let (card_request, network_card) = approval_card_request(self, engine, request, reason);
        self.permission_prompt_notification(&request.tool_name)
            .await;
        let signal = signal.cloned();
        let session_signal = self
            .agent
            .signal()
            .unwrap_or_else(|| self.config_watch_cancel.clone());
        let session_flag = session_signal.clone();
        let signal_flag = signal.clone();
        let outcome = dispatch_local_abortable(async move {
            tokio::select! {
                biased;
                () = permission_prompt_cancelled(signal.as_ref(), &session_signal) => PromptOutcome::Cancelled,
                choice = ui_context.permission_card(card_request) => PromptOutcome::Choice(choice),
            }
        })
        .await
        .unwrap_or(PromptOutcome::Cancelled);
        let signal_cancelled = signal_flag.as_ref().is_some_and(|s| s.is_cancelled());
        let resolution =
            read_prompt::classify_outcome(outcome, signal_cancelled || session_flag.is_cancelled());
        let resolution = force_once::downgrade_resolution(resolution, force_once);
        self.apply_prompt_resolution(engine, request, target, resolution, tool_call, network_card)
            .await
    }
    /// 用户拒绝的统一收尾：记事件与审计、记录本批拒绝、构造给模型的说明。
    /// 无理由且未开启「拒绝后继续」时在最终文本前加内部停本轮标记。
    pub(in crate::agent_session) async fn finish_user_rejection(
        &self,
        request: &PermissionRequest,
        reason: Option<&str>,
        tool_call_id: Option<&str>,
    ) -> String {
        let reason = reason.map(str::trim).filter(|reason| !reason.is_empty());
        let base = match reason {
            Some(reason) => format!("Permission denied by the user: {reason}"),
            None => "Permission denied by the user.".to_string(),
        };
        self.report_permission_denial(request, "user-reject", &base)
            .await;
        self.record_denied_effect(request);
        let step = self.record_user_rejection(tool_call_id, &request.tool_name);
        let continue_after_reject = self.continue_after_reject.load(Ordering::SeqCst);
        let stop_turn = reason.is_none() && !continue_after_reject;
        let mut message =
            read_prompt::user_denial_text(request, reason, stop_turn, continue_after_reject, step);
        let with_hook = self.permission_denied_message(request, base.clone()).await;
        if let Some(suffix) = with_hook.strip_prefix(&base) {
            message.push_str(suffix);
        }
        message =
            read_prompt::mark_user_denial(message, step, reason, stop_turn, tool_call_id.is_some());
        if stop_turn {
            read_prompt::mark_stop_turn(message)
        } else {
            message
        }
    }

    async fn apply_prompt_resolution(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        target: String,
        resolution: PromptResolution,
        // 发起本次审批的工具调用；联网卡与普通卡都带。
        tool_call: Option<(&str, &ToolArguments)>,
        network_card: bool,
    ) -> Option<String> {
        let (decision, prefix) = match resolution {
            PromptResolution::AllowOnce => (ApprovalDecision::AllowOnce, None),
            PromptResolution::AllowSessionDirectory => {
                let allowed = engine.record_session_read_directory(request);
                let decision = if allowed {
                    ApprovalDecision::AllowAlways {
                        scope: ApprovalScope::Session,
                    }
                } else {
                    ApprovalDecision::Reject {
                        reason: Some(read_prompt::UNAVAILABLE_TEXT.to_string()),
                    }
                };
                self.emit(AgentSessionEvent::PermissionDecided {
                    tool_name: request.tool_name.clone(),
                    decision: decision.as_str().to_string(),
                    scope: decision.scope().map(|scope| scope.as_str().to_string()),
                    reason: decision.reject_reason().map(str::to_string),
                    target,
                    approval_id: None,
                });
                if allowed {
                    return None;
                }
                let message =
                    "Directory approval could not be recorded for this session.".to_string();
                self.report_permission_denial(request, "approval-ui-unavailable", &message)
                    .await;
                return Some(self.permission_denied_message(request, message).await);
            }
            PromptResolution::Persist(d, p) => (d, p),
            PromptResolution::Deny {
                source,
                message,
                decision,
            } => {
                self.emit(AgentSessionEvent::PermissionDecided {
                    tool_name: request.tool_name.clone(),
                    decision: decision.as_str().to_string(),
                    scope: None,
                    reason: decision.reject_reason().map(str::to_string),
                    target,
                    approval_id: None,
                });
                if source == "user-reject" {
                    let reason = decision.reject_reason().map(str::to_owned);
                    return Some(
                        self.finish_user_rejection(
                            request,
                            reason.as_deref(),
                            tool_call.map(|(id, _)| id),
                        )
                        .await,
                    );
                }
                self.report_permission_denial(request, source, &message)
                    .await;
                return Some(self.permission_denied_message(request, message).await);
            }
        };
        self.emit(AgentSessionEvent::PermissionDecided {
            tool_name: request.tool_name.clone(),
            decision: decision.as_str().to_string(),
            scope: decision.scope().map(|scope| scope.as_str().to_string()),
            reason: decision.reject_reason().map(str::to_string),
            target,
            approval_id: None,
        });
        if network_card {
            let id = tool_call.map(|(id, _)| id);
            return self
                .finish_network_domain_card(engine, request, decision, id)
                .await;
        }
        let refusal = match decision {
            ApprovalDecision::AllowOnce => return None,
            ApprovalDecision::AllowAlways { scope } => {
                match self.persist_approval(engine, request, scope, prefix.as_deref()) {
                    Ok(()) => return None,
                    Err(error) => {
                        self.report_permission_denial(request, "persist-approval", &error)
                            .await;
                        error
                    }
                }
            }
            ApprovalDecision::Reject { reason } => reason.unwrap_or_default(),
        };
        Some(self.permission_denied_message(request, refusal).await)
    }

    // destructive/open-world MCP 工具只能“本次批准”，与 `persist_approval` 的规则一致。
    // `.git`/`.kiana` 安全确认每次都由引擎重新询问，因此也不提供「总是允许」。
    pub(in crate::agent_session) fn approval_scopes(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
    ) -> Vec<PermissionScopeKind> {
        if self.private_content_gate_applies(engine, request) {
            return Vec::new();
        }
        let annotations = self.tool_annotations(&request.tool_name);
        if !allows_persistent_approval(annotations.as_ref()) {
            return Vec::new();
        }
        if request.session_control_flow() && engine.can_remember_control_flow(request) {
            return vec![PermissionScopeKind::Session];
        }
        if engine.approval_can_persist(request) {
            vec![
                PermissionScopeKind::Session,
                PermissionScopeKind::Project,
                PermissionScopeKind::Local,
            ]
        } else {
            Vec::new()
        }
    }

    async fn external_permission_refusal(
        &self,
        handler: &dyn ExternalPermissionHandler,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        reason: String,
        force_once: bool,
        tool_call: Option<(&str, &ToolArguments)>,
        signal: Option<&CancellationToken>,
    ) -> Option<String> {
        let decision_reason = if force_once {
            format!("{reason}\nThis approval applies to this call only and is not remembered.")
        } else {
            reason
        };
        let prompt_request = PermissionPromptRequest {
            tool_name: request.tool_name.clone(),
            input: tool_call.map_or_else(|| request.args.clone(), |(_, args)| args.get()),
            tool_use_id: tool_call.map(|(id, _)| id.to_string()),
            permission_suggestions: Vec::new(),
            blocked_path: request.paths.first().map(|path| path.display().to_string()),
            decision_reason: Some(decision_reason),
            title: None,
            display_name: None,
            description: None,
        };
        let agent_signal = self.agent.signal();
        let session_signal = agent_signal.as_ref().unwrap_or(&self.config_watch_cancel);
        let child_cancel = signal.unwrap_or(session_signal).child_token();
        let mut cancellation = ExternalPromptCancellation {
            core: self,
            request,
            pending: true,
        };
        let _cancel_on_drop = child_cancel.clone().drop_guard();
        let outcome = tokio::select! {
            biased;
            () = permission_prompt_cancelled(signal, session_signal) => Err(ExternalPermissionError::Aborted),
            outcome = handler.decide(prompt_request, child_cancel.clone()) => outcome,
        };
        cancellation.pending = false;
        let cancelled = matches!(outcome, Err(ExternalPermissionError::Aborted));
        let (reason, interrupt) = match outcome {
            Ok(PermissionPromptOutcome::Allow { updated_input, .. }) => {
                let updated_input = updated_input?;
                if let Some((_, args)) = tool_call {
                    let candidate =
                        self.tool_permission_request(&request.tool_name, updated_input.clone());
                    if candidate != *request
                        && let Some(matched) = self.denied_effect_match(&candidate)
                    {
                        let reason = matched.describe();
                        self.report_permission_denial(&candidate, "denied-effect", &reason)
                            .await;
                        return Some(self.permission_denied_message(&candidate, reason).await);
                    }
                    // The external approver explicitly approves the input in its response.
                    return self
                        .apply_approved_input(engine, request, args, Some(updated_input), true)
                        .await;
                }
                (
                    "Tool permission request failed: updated input cannot be applied to this tool call."
                        .to_string(),
                    false,
                )
            }
            Ok(PermissionPromptOutcome::Deny {
                message, interrupt, ..
            }) => (message, interrupt),
            Err(error) => (error.to_string(), false),
        };
        let source = if cancelled {
            "prompt-cancelled"
        } else {
            "external-permission"
        };
        let reason = if cancelled {
            read_prompt::CANCELLED_TEXT.to_string()
        } else {
            reason
        };
        self.report_permission_denial(request, source, &reason)
            .await;
        if interrupt {
            lock(&self.invocation).permission_interrupted = true;
            self.request_abort();
        }
        Some(self.permission_denied_message(request, reason).await)
    }
}

/// 审批卡的内容，以及它是不是按网站放行的联网卡。
fn approval_card_request(
    core: &Core,
    engine: &PermissionEngine,
    request: &PermissionRequest,
    reason: String,
) -> (kiana_ext_api::ui::PermissionCardRequest, bool) {
    // Space 里无法确认范围的命令只能放行这一次，不提供按网站或按会话的长期许可。
    if core.is_space_unverified_command(request) {
        let mut card_request = build_permission_card_request(request, reason, Vec::new());
        card_request.dangerous = true;
        return (card_request, false);
    }
    let scopes = core.approval_scopes(engine, request);
    let (reason, always_scopes, network_card) =
        core.network_card_adjustment(engine, request, reason, scopes);
    let mut card_request = build_permission_card_request(request, reason, always_scopes);
    card_request.read_directory = read_prompt::directory_offer(request, engine);
    card_request.read_mentioned = read_prompt::mentioned_in_user_input(core, request);
    (card_request, network_card)
}

/// 无人值守时给模型的权限拒绝说明：不展示给人看的审批卡尾注，改说明没人能批准、
/// 不要重试，并给出可照抄的 `--allow` 建议（规则自定义 reason 仍保留在 `Reason:` 里）。
fn unattended_permission_denial_message(
    engine: &PermissionEngine,
    request: &PermissionRequest,
    reason: &str,
) -> String {
    let mut message = format!(
        "Permission required for this action:\n{}\n\nReason: {reason}\n\nThis run is non-interactive: no one can approve this action.\nDo not retry the same command or tool call. Use an approach that does not require approval, or skip this step and list in your final reply what was not done and why.",
        request.approval_summary(),
    );
    let suggestion = allow_suggestion(request);
    if suggestion.rules.is_empty() {
        message.push_str(
            "\nNo `--allow` rule can be suggested for this action; the user can re-run with `--yes` or approve it interactively.",
        );
        return message;
    }
    let flags = suggestion
        .rules
        .iter()
        .map(|rule| format!("--allow {}", quote_allow_spec(&rule.display_text())))
        .collect::<Vec<_>>()
        .join(" ");
    let allows = engine
        .evaluate_with_extra_allow_rules(request, &[("", suggestion.rules.as_slice())])
        .is_allow();
    if allows {
        message.push_str(&format!("\nTo allow it, the user can re-run with: {flags}"));
    } else {
        // 规则本身放行不了（网络命令、危险命令、非简单命令或显式 ask 规则）：仍然给出
        // 最接近的规则，同时说明真正能照抄的是 `--yes`。
        message.push_str(&format!("\nSuggested --allow rule: {flags}\nThat rule does not allow this action on its own (for example because of network access, dangerous commands, or an explicit ask rule). To allow it, the user can re-run with: `--yes`, or approve it interactively."));
    }
    if let Some(note) = suggestion.note {
        message.push('\n');
        message.push_str(note);
    }
    message
}

struct AllowSuggestion {
    rules: Vec<PermissionRule>,
    note: Option<&'static str>,
}

fn allow_suggestion(request: &PermissionRequest) -> AllowSuggestion {
    match request.action {
        ActionKind::Execute => execute_allow_suggestion(request),
        ActionKind::Network => {
            if request.hosts.is_empty() {
                tool_allow_suggestion(request, None)
            } else {
                AllowSuggestion {
                    rules: request
                        .hosts
                        .iter()
                        .map(|host| PermissionRule::domain(host, RuleDecision::Allow))
                        .collect(),
                    note: None,
                }
            }
        }
        ActionKind::Read | ActionKind::Write => match path_allow_prefix(request) {
            Some(prefix) => AllowSuggestion {
                rules: vec![PermissionRule::path(prefix, RuleDecision::Allow)],
                note: None,
            },
            None => tool_allow_suggestion(request, None),
        },
        ActionKind::Mcp | ActionKind::Other => tool_allow_suggestion(request, None),
    }
}

fn execute_allow_suggestion(request: &PermissionRequest) -> AllowSuggestion {
    if !request.simple_command {
        return tool_allow_suggestion(
            request,
            Some(
                "This is not a single simple command, so a `command:` prefix rule cannot allow it; the fallback above is a broad tool rule.",
            ),
        );
    }
    let tokens = shell_allow_tokens(request);
    if tokens.is_empty() {
        return tool_allow_suggestion(request, None);
    }
    AllowSuggestion {
        rules: vec![PermissionRule::command(tokens, RuleDecision::Allow)],
        note: None,
    }
}

/// 简单 shell 命令的 `--allow` 词：已知子命令用前两词（如 `git status`），其它命令
/// 用程序名（如 `curl`），不把完整参数（可能带 secret）放进规则。
fn shell_allow_tokens(request: &PermissionRequest) -> Vec<String> {
    if let Some(shell) = request.shell.as_ref()
        && let Some(ShellRuleSuggestion::Prefix { tokens }) =
            shell.rule_suggestions().into_iter().next()
    {
        return tokens;
    }
    request
        .command_tokens
        .iter()
        .find(|word| !looks_like_env_assignment(word))
        .cloned()
        .into_iter()
        .collect()
}

fn looks_like_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && !name.starts_with(|ch: char| ch.is_ascii_digit())
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn tool_allow_suggestion(
    request: &PermissionRequest,
    note: Option<&'static str>,
) -> AllowSuggestion {
    if request.tool_name.is_empty() {
        return AllowSuggestion {
            rules: Vec::new(),
            note,
        };
    }
    AllowSuggestion {
        rules: vec![PermissionRule::tool(
            request.tool_name.clone(),
            RuleDecision::Allow,
        )],
        note,
    }
}

/// 路径规则的前缀：单路径用该路径本身，多路径取共同祖先；根目录太宽，退回工具规则。
fn path_allow_prefix(request: &PermissionRequest) -> Option<PathBuf> {
    let mut paths = request.paths.iter();
    let mut prefix = paths.next()?.clone();
    for path in paths {
        while !path.starts_with(&prefix) {
            if !prefix.pop() {
                return None;
            }
        }
    }
    if prefix.parent().is_none() {
        return None;
    }
    Some(prefix)
}

/// 包进 shell 双引号，转义 `\`、`"`、`$` 和反引号，避免照抄时被展开。
fn quote_allow_spec(spec: &str) -> String {
    let mut quoted = String::with_capacity(spec.len() + 2);
    quoted.push('"');
    for ch in spec.chars() {
        if matches!(ch, '\\' | '"' | '$' | '`') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}
