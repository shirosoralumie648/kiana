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
    pub(super) async fn refusal_for(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        hook_allowed: bool,
        tool_call: Option<(&str, &ToolArguments)>,
    ) -> Option<String> {
        let decision = self.tool_permission_decision(engine, request);
        let requires_approval = decision.is_ask();
        if requires_approval {
            if hook_allowed {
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
                        self.report_permission_denial(request, "permission-request-hook", &reason);
                        return Some(self.permission_denied_message(request, reason).await);
                    }
                    if outcome.decision == kiana_policy::hooks::HookDecision::Allow {
                        return self
                            .apply_permission_hook_allow(
                                engine,
                                request,
                                args,
                                outcome.updated_input,
                            )
                            .await;
                    }
                }
            }
            // 会话内建 `memory` 工具对每条写入意图有独立的门状态机（autoApproveSources、
            // requireApproval、Session 级 AllowAlways、无 UI 拒绝文案），因此通用入口保留
            // 安全地板、显式 `Deny` 与 hook，把 `Ask` 交给 `MemoryToolExecute` 精细审批。
            if self.memory.is_some() && request.tool_name == "memory" {
                return None;
            }
        }
        let refusal = self
            .permission_refusal_inner(engine, request, decision, tool_call)
            .await;
        if refusal.is_some() || !requires_approval {
            return refusal;
        }
        // A passport may expire while a permission card is open.
        let veto = engine.authorization_denial(request)?;
        self.permission_refusal_inner(engine, request, veto, tool_call)
            .await
    }

    pub(super) async fn apply_permission_hook_allow(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        args: &ToolArguments,
        updated_input: Option<JsonValue>,
    ) -> Option<String> {
        let rewritten = updated_input.as_ref().map(|input| {
            let request = self.tool_permission_request(&request.tool_name, input.clone());
            self.record_touched_paths(&request);
            request
        });
        let candidate = rewritten.as_ref().unwrap_or(request);
        if let Some(reason) = self.safety_floor_refusal(candidate).await {
            return Some(reason);
        }
        if let PermissionDecision::Deny { reason } =
            self.tool_permission_decision(engine, candidate)
        {
            self.report_permission_denial(candidate, "policy", &reason);
            return Some(self.permission_denied_message(candidate, reason).await);
        }
        if let Some(input) = updated_input {
            args.set(input);
        }
        None
    }
}
