//! 管理会话的 hook 运行器、事件输入、附加上下文与审计记录。
//! 会话生命周期、工具策略和压缩流程在各自的边界调用这些方法。

use super::*;

impl Core {
    // -- Hooks --------------------------------------------------------------

    fn hook_runner(&self) -> Option<Arc<HookRunner>> {
        lock(&self.hook_runner).clone()
    }

    /// 构造一个带会话元数据的 hook 输入。
    pub(super) fn hook_input(&self, event: HookEvent) -> HookInput {
        let mut input = HookInput::new(event, self.session_id(), self.cwd.as_str());
        if let Some(path) = self.session_file() {
            input = input.with_transcript_path(path);
        }
        let mode = lock(&self.permissions).as_ref().map(|engine| engine.mode());
        if let Some(mode) = mode {
            input = input.with_permission_mode(mode.as_str());
        }
        input
    }

    /// 执行一个 hook 事件。
    ///
    /// `HookTurnState` 按回合共享：先短锁拷贝，执行期间不持锁，结束后写回。这样
    /// deny 上限与递归深度在 PreToolUse / Stop / PreCompact 等事件之间连续。
    ///
    /// 成功返回的 `HookOutcome` 在这里统一转成用户可见事件（`systemMessage` 与非阻塞
    /// 警告），因此所有事件类型（包括 SessionStart/SessionEnd/PostCompact）都有同一条
    /// 展示通道，不会因某个事件没有专门消费点而静默丢弃。
    pub(super) async fn run_hook_event(
        &self,
        input: &HookInput,
    ) -> Result<Option<HookOutcome>, kiana_hooks::HookError> {
        let Some(runner) = self.hook_runner() else {
            return Ok(None);
        };
        // 状态在整个事件期间独占（跨 await 持有 tokio 锁），否则并行批次的
        // `deny_count` 增量会丢失。
        let _turn_guard = self.hook_turn_lock.lock().await;
        let mut turn = *lock(&self.hook_turn);
        let outcome = runner.run_event_with_state(input, &mut turn).await;
        *lock(&self.hook_turn) = turn;
        let outcome = outcome?;
        self.emit_hook_notifications(&outcome);
        Ok(Some(outcome))
    }

    /// 把 hook 的用户可见输出转成 [`AgentSessionEvent::HookNotification`]。
    ///
    /// - `systemMessage`：`suppressOutput: true` 时隐藏（与参考实现一致）；
    /// - `warnings`：始终展示。它们代表 hook 自身失败（exit 1、超时、非法 JSON、
    ///   HTTP 非 2xx、白名单/SSRF 拒绝），隐藏会让用户误以为 hook 生效了；
    /// - `continue: false`：`stopReason` 作为 info 消息展示，调用方仍负责终止 run。
    fn emit_hook_notifications(&self, outcome: &HookOutcome) {
        let event = outcome.event.as_str().to_string();
        if !outcome.suppress_output {
            for message in &outcome.system_messages {
                self.emit(AgentSessionEvent::HookNotification {
                    message: message.clone(),
                    level: "info".to_string(),
                    hook_event: event.clone(),
                });
            }
        }
        for warning in &outcome.warnings {
            self.emit(AgentSessionEvent::HookNotification {
                message: warning.clone(),
                level: "warning".to_string(),
                hook_event: event.clone(),
            });
        }
        if !outcome.continue_execution
            && let Some(reason) = &outcome.stop_reason
        {
            self.emit(AgentSessionEvent::HookNotification {
                message: format!("Hook stopped execution: {reason}"),
                level: "info".to_string(),
                hook_event: event,
            });
        }
    }

    /// 暂存 hook 的 `additionalContext`，等下一次 provider 请求时注入。
    fn queue_hook_context(&self, outcome: &HookOutcome) {
        if let Some(context) = outcome.additional_context_xml() {
            lock(&self.pending_hook_contexts).push(format!(
                "<hook-context source=\"extension\" trust=\"untrusted\">{context}</hook-context>"
            ));
        }
    }

    pub(super) fn take_hook_contexts(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.pending_hook_contexts))
    }

    /// PreToolUse：hook 改写先于扩展与权限判断。
    ///
    /// 顺序契约（PORTING_PLAN 第 4 周）：hook 改写 → 扩展 `tool_call` → 权限判断 →
    /// 执行。`updatedInput` 只改写 `context.args`，不能绕过权限层的 deny。
    ///
    /// `permissionDecision: allow` 只跳过权限层的 `Ask`（hook 已显式放行），deny 规则
    /// 仍然优先；`continue: false` 阻断本次调用并终止 run；`additionalContext`
    /// 进入下一次请求的 hidden context。
    pub(super) async fn pre_tool_use_hook(
        &self,
        context: &BeforeToolCallContext,
    ) -> PreToolUseHookEffect {
        let input = self
            .hook_input(HookEvent::PreToolUse)
            .with_tool_call(context.tool_call.name.clone(), context.args.get());
        let outcome = match self.run_hook_event(&input).await {
            Ok(Some(outcome)) => outcome,
            Ok(None) => {
                return PreToolUseHookEffect::Continue {
                    allow: false,
                    additional_context: None,
                };
            }
            // 递归深度超限/输入非法属于安全边界失败：工具调用 fail-closed。
            Err(error) => {
                return PreToolUseHookEffect::Block(BeforeToolCallResult {
                    block: Some(true),
                    reason: Some(format!("Hook evaluation failed: {error}")),
                    terminate: Some(false),
                });
            }
        };
        // deny 优先，且 `blocking_error()` 只在这里消费一次。
        if let Some(reason) = outcome.blocking_error() {
            return PreToolUseHookEffect::Block(BeforeToolCallResult {
                block: Some(true),
                reason: Some(reason.to_string()),
                terminate: Some(false),
            });
        }
        // `continue: false`：阻断并请求终止 run；stopReason 同时作为模型可见错误。
        if !outcome.continue_execution {
            let reason = outcome
                .stop_reason
                .clone()
                .or_else(|| outcome.reason.clone())
                .unwrap_or_else(|| "Tool execution was stopped by a hook".to_string());
            self.agent_run_abort_requested.store(true, Ordering::SeqCst);
            return PreToolUseHookEffect::Block(BeforeToolCallResult {
                block: Some(true),
                reason: Some(reason),
                terminate: Some(true),
            });
        }
        if outcome.is_asking() && !self.approve_hook_ask(&outcome).await {
            let reason = outcome
                .reason
                .clone()
                .unwrap_or_else(|| "Blocked by hook: approval is required".to_string());
            return PreToolUseHookEffect::Block(BeforeToolCallResult {
                block: Some(true),
                reason: Some(reason),
                terminate: Some(false),
            });
        }
        let additional_context = outcome.additional_context_xml();
        if let Some(updated) = outcome.updated_input {
            // 整体替换，不 merge；权限层随后读取的是改写后的参数。
            context.args.set(updated);
        }
        PreToolUseHookEffect::Continue {
            allow: outcome.decision == kiana_hooks::HookDecision::Allow,
            additional_context,
        }
    }

    /// hook 的 `Ask` 决策复用权限审批 UI；没有 UI 时 fail-closed。
    async fn approve_hook_ask(&self, outcome: &HookOutcome) -> bool {
        let Some(ui_context) = lock(&self.extension_ui_context).clone() else {
            return false;
        };
        let prompt = outcome.reason.clone().unwrap_or_else(|| {
            "A hook requires approval before this tool call can run.".to_string()
        });
        let decision = dispatch_local(async move { ask_for_approval(&*ui_context, &prompt).await })
            .await
            .unwrap_or(ApprovalDecision::Reject {
                reason: Some("Approval was cancelled.".to_string()),
            });
        !matches!(decision, ApprovalDecision::Reject { .. })
    }

    /// PostToolUse / PostToolUseFailure：只做反馈合并，不改变已执行的副作用。
    pub(super) async fn post_tool_use_hook(
        &self,
        context: &AfterToolCallContext,
    ) -> Option<HookOutcome> {
        let event = if context.is_error {
            HookEvent::PostToolUseFailure
        } else {
            HookEvent::PostToolUse
        };
        let mut input = self
            .hook_input(event)
            .with_tool_call(context.tool_call.name.clone(), context.args.clone());
        if context.is_error {
            let error_text = context
                .result
                .content
                .iter()
                .filter_map(|block| match block {
                    UserContentBlock::Text(text) => Some(text.text.as_str()),
                    UserContentBlock::Image(_) => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            input = input.with_error(error_text);
        } else {
            input = input.with_tool_response(serde_json::json!({
                "content": context.result.content,
                "details": context.result.details,
                "isError": false,
            }));
        }
        self.run_hook_event(&input).await.ok().flatten()
    }

    /// PermissionDenied：`retry` 与 feedback 只作为模型提示，绝不改变 deny 结论。
    pub(super) async fn permission_denied_hook(
        &self,
        tool_name: &str,
        args: &JsonValue,
        reason: &str,
    ) -> Option<HookOutcome> {
        let input = self
            .hook_input(HookEvent::PermissionDenied)
            .with_tool_call(tool_name, args.clone())
            .with_reason(reason);
        self.run_hook_event(&input).await.ok().flatten()
    }

    /// UserPromptSubmit：deny 阻止提交，`additionalContext` 追加到用户消息。
    pub(super) async fn user_prompt_submit_hook(
        &self,
        prompt: &str,
    ) -> Result<Option<HookOutcome>, AgentSessionError> {
        let input = self
            .hook_input(HookEvent::UserPromptSubmit)
            .with_prompt(prompt);
        self.run_hook_event(&input)
            .await
            .map_err(|error| AgentSessionError::other(format!("Hook evaluation failed: {error}")))
    }

    /// Stop：deny 表示“不要结束回合”。
    pub(super) async fn stop_hook(&self) -> Option<HookOutcome> {
        let input = self.hook_input(HookEvent::Stop);
        self.run_hook_event(&input).await.ok().flatten()
    }

    /// PreCompact：deny 阻止（手动）或跳过（自动）本次压缩。
    pub(super) async fn pre_compact_hook(
        &self,
        trigger: &str,
        custom_instructions: Option<&str>,
    ) -> Option<HookOutcome> {
        let mut input = self.hook_input(HookEvent::PreCompact).with_trigger(trigger);
        if let Some(instructions) = custom_instructions {
            input = input.with_custom_instructions(instructions);
        }
        self.run_hook_event(&input).await.ok().flatten()
    }

    /// PostCompact：不阻塞压缩；`additionalContext` 注入下一次请求，
    /// `continue: false` 终止当前 run（压缩已经提交，副作用不可撤销）。
    pub(super) async fn post_compact_hook(&self, trigger: &str, custom_instructions: Option<&str>) {
        let mut input = self
            .hook_input(HookEvent::PostCompact)
            .with_trigger(trigger);
        if let Some(instructions) = custom_instructions {
            input = input.with_custom_instructions(instructions);
        }
        if let Ok(Some(outcome)) = self.run_hook_event(&input).await {
            self.queue_hook_context(&outcome);
            if !outcome.continue_execution {
                self.agent_run_abort_requested.store(true, Ordering::SeqCst);
            }
        }
    }

    /// SessionStart（best-effort）。会话创建是同步路径，这里通常由
    /// `AgentSession::bind_extensions` 在异步上下文里调用；`additionalContext` 暂存到
    /// 下一次请求的 hidden context（会话创建时尚无稳定注入点）。
    pub(crate) async fn run_session_start_hook(&self, source: &str) {
        let input = self.hook_input(HookEvent::SessionStart).with_source(source);
        if let Ok(Some(outcome)) = self.run_hook_event(&input).await {
            self.queue_hook_context(&outcome);
        }
    }

    /// SessionEnd（best-effort）；决策与附加上下文都忽略，只保留审计。
    pub(crate) async fn run_session_end_hook(&self, reason: &str) {
        let input = self.hook_input(HookEvent::SessionEnd).with_reason(reason);
        let _ = self.run_hook_event(&input).await;
    }

    pub(super) fn hook_audit_records(&self) -> Vec<HookAuditRecord> {
        self.hook_audit.records()
    }
}
