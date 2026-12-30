//! 将授权判断转换为工具拒绝或获批的输入，保留审批对参数的修改以供后续检查。

use super::*;

impl Core {
    /// 权限引擎的共用决策（含 PermissionDenied hook 接线）。
    ///
    /// `Allow` 返回 `None`；`Deny` 返回拒绝原因并发出 `permission_denied`；`Ask` 通过
    /// 结构化审批（[`ApprovalDecision`]）询问用户。没有交互式 UI 时 fail-closed。
    ///
    /// 拒绝原因产生后运行 `PermissionDenied` hook：`retry: true` 只追加“可以重试”的
    /// 提示，feedback 追加为模型可见文本；**绝不**把 deny 改成 allow，也不会自动重放
    /// 工具调用。
    pub(in crate::agent_session) async fn refusal_for(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        hook_allowed: bool,
        tool_call: Option<(&str, &ToolArguments)>,
        signal: Option<&CancellationToken>,
    ) -> Option<String> {
        self.refusal_for_target(engine, request, hook_allowed, tool_call, signal, true)
            .await
    }

    pub(super) async fn refusal_for_target(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        hook_allowed: bool,
        tool_call: Option<(&str, &ToolArguments)>,
        signal: Option<&CancellationToken>,
        session_tool: bool,
    ) -> Option<String> {
        let decision = self.tool_permission_decision(engine, request);
        // 用户明确拒绝过的稳定效果：这次只按当前目标、动作和参数重新问一次，
        // 不沿用 --yes、PermissionRequest hook 或会话允许的自动放行。
        let denied_effect = self.denied_effect_match(request);
        let force_once = denied_effect.is_some();
        let decision = decision_after_denial(denied_effect.as_ref(), decision);
        let requires_approval = decision.is_ask();
        let space_once = self.is_high_risk_space_approval(request);
        if requires_approval {
            let private_ask = self.private_content_gate_applies(engine, request);
            if hook_allowed && !space_once && !private_ask && !force_once {
                return None;
            }
            if let Some((tool_use_id, args)) = tool_call {
                let outcome = self
                    .permission_request_hook(engine, request, tool_use_id, args.get())
                    .await;
                if let Some(outcome) = outcome {
                    if let Some(reason) = outcome.blocking_error().or_else(|| {
                        (!outcome.continue_execution)
                            .then(|| outcome.stop_reason.as_deref().unwrap_or("Stopped by hook"))
                    }) {
                        let reason = format!("Permission denied by hook: {reason}");
                        self.report_permission_denial(request, "permission-request-hook", &reason)
                            .await;
                        return Some(self.permission_denied_message(request, reason).await);
                    }
                    if outcome.decision == kiana_policy::hooks::HookDecision::Allow
                        && !space_once
                        && !private_ask
                    {
                        let candidate = outcome.updated_input.as_ref().map(|input| {
                            self.tool_permission_request(&request.tool_name, input.clone())
                        });
                        let candidate = candidate.as_ref().unwrap_or(request);
                        if !force_once || self.denied_effect_match(candidate).is_none() {
                            return self
                                .apply_approved_input(
                                    engine,
                                    request,
                                    args,
                                    outcome.updated_input,
                                    false,
                                )
                                .await;
                        }
                    }
                }
            }
            // 失败属于工具反馈，不记录用户拒绝。扩展自己构造的独立工具不共享会话读记录。
            if session_tool && let Some(reason) = self.edit_block(request, signal).await {
                return Some(reason);
            }
            // 会话内建 `memory` 工具对每条写入意图有独立的门状态机（autoApproveSources、
            // requireApproval、Session 级 AllowAlways、无 UI 拒绝文案），因此通用入口保留
            // 安全地板、显式 `Deny` 与 hook，把 `Ask` 交给 `MemoryToolExecute` 精细审批。
            if self.active_memory().is_some() && request.tool_name == "memory" && !force_once {
                return None;
            }
        }
        let refusal = self
            .permission_refusal_inner(engine, request, decision, force_once, tool_call, signal)
            .await;
        if refusal.is_some() || !requires_approval {
            return refusal;
        }
        // A passport may expire during approval. Check the input that will be executed.
        let final_request =
            tool_call.map(|(_, args)| self.tool_permission_request(&request.tool_name, args.get()));
        let final_request = final_request.as_ref().unwrap_or(request);
        let final_match = self.denied_effect_match(final_request);
        let newly_denied = final_match.as_ref().is_some_and(|matched| {
            denied_effect
                .as_ref()
                .is_none_or(|asked| asked.requested != matched.requested)
        });
        if let Some(veto) = engine.authorization_denial(final_request) {
            return self
                .permission_refusal_inner(
                    engine,
                    final_request,
                    veto,
                    force_once || newly_denied,
                    tool_call,
                    signal,
                )
                .await;
        }
        if let Some(matched) = final_match.filter(|_| newly_denied) {
            if session_tool && let Some(reason) = self.edit_block(final_request, signal).await {
                return Some(reason);
            }
            let text = matched.describe();
            let decision = PermissionDecision::Ask {
                prompt: text.clone(),
                reason: text,
            };
            return self
                .permission_refusal_inner(engine, final_request, decision, true, tool_call, signal)
                .await;
        }
        None
    }

    async fn edit_block(
        &self,
        request: &PermissionRequest,
        signal: Option<&CancellationToken>,
    ) -> Option<String> {
        if !request.builtin || request.remote || request.tool_name != "edit" {
            return None;
        }
        kiana_tools::edit::preflight::check(
            self.execution_policy(),
            &self.read_state,
            &self.session_id(),
            &request.args,
            self.read_path_filter(false),
            signal,
        )
        .await
        .err()
        .map(|reason| reason.to_string())
    }

    pub(super) async fn apply_approved_input(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        args: &ToolArguments,
        updated_input: Option<JsonValue>,
        approve_rewritten_ask: bool,
    ) -> Option<String> {
        let rewritten = updated_input.as_ref().map(|input| {
            let request = self.tool_permission_request(&request.tool_name, input.clone());
            self.record_touched_paths(&request);
            request
        });
        let candidate = rewritten.as_ref().unwrap_or(request);
        if let Some(reason) = self.outer_tool_confinement_refusal(candidate) {
            return Some(reason);
        }
        if let Some(reason) = self.safety_floor_refusal(candidate).await {
            return Some(reason);
        }
        // hook 改写后的输入命中了用户明确拒绝过的效果：hook 的允许不能顶替用户的
        // 重新批准。外部审批处理器自己改写并批准的输入（approve_rewritten_ask）算一次
        // 明确批准。
        if !approve_rewritten_ask && let Some(matched) = self.denied_effect_match(candidate) {
            let reason = matched.describe();
            self.report_permission_denial(candidate, "denied-effect", &reason)
                .await;
            return Some(self.permission_denied_message(candidate, reason).await);
        }
        let refusal = match self.tool_permission_decision(engine, candidate) {
            PermissionDecision::Deny { reason } => Some(("policy", reason)),
            PermissionDecision::Ask { reason, .. }
                if rewritten.is_some() && !approve_rewritten_ask =>
            {
                Some((
                    "permission-request-hook",
                    format!(
                        "Permission denied: the input rewritten by the PermissionRequest hook requires a separate approval. {reason}"
                    ),
                ))
            }
            _ => None,
        };
        if let Some((source, reason)) = refusal {
            self.report_permission_denial(candidate, source, &reason)
                .await;
            return Some(self.permission_denied_message(candidate, reason).await);
        }
        if let Some(input) = updated_input {
            args.set(input);
        }
        None
    }
}

fn decision_after_denial(
    denied_effect: Option<&crate::denied_effects::DeniedEffectMatch>,
    decision: PermissionDecision,
) -> PermissionDecision {
    match (denied_effect, decision) {
        (Some(matched), PermissionDecision::Allow { .. }) => {
            let text = matched.describe();
            PermissionDecision::Ask {
                prompt: text.clone(),
                reason: text,
            }
        }
        (Some(matched), PermissionDecision::Ask { prompt, reason }) => {
            let text = matched.describe();
            PermissionDecision::Ask {
                prompt: format!("{prompt}\n{text}"),
                reason: format!("{reason}\n{text}"),
            }
        }
        (_, decision) => decision,
    }
}

#[cfg(test)]
mod tests;
