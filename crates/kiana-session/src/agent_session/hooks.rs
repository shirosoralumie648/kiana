//! 管理会话的 hook 运行器、事件输入、附加上下文与审计记录。
//! 会话生命周期、工具策略和压缩流程在各自的边界调用这些方法。

use kiana_config::settings::{FingerprintExpectation, SettingsScope, SettingsValueError};
use kiana_policy::hooks::trust::is_valid_hash;

#[path = "hook_listing.rs"]
mod hook_listing;

use hook_listing::HookListingSnapshot;

use super::*;

#[derive(Debug, thiserror::Error)]
pub(super) enum HookPromptFailure {
    #[error("No interactive approval UI is available.")]
    Unavailable,
    #[error("Approval was cancelled or the interface returned no selection.")]
    NoSelection,
    #[error("Unknown permission choice.")]
    InvalidChoice,
    #[error("Unknown permission scope.")]
    InvalidScope,
}

impl AgentSession {
    /// Snapshot the configured hooks and their current eligibility for the TUI.
    pub fn hook_listing_snapshot(&self) -> HookListingSnapshot {
        self.core.hook_listing_snapshot()
    }

    pub(crate) fn workflow_has_hooks(&self) -> bool {
        self.core.hook_runtime.has_configured_hooks()
    }

    /// Atomically approve a currently pending hook in user settings.
    pub fn approve_hook_hash(&self, hash: &str) -> Result<(), SettingsValueError> {
        let mut runner = lock(&self.core.hook_runner);
        if !self
            .hook_listing_snapshot()
            .events
            .iter()
            .any(|(_, entries)| {
                entries
                    .iter()
                    .any(|entry| entry.pending_approval_hash() == Some(hash))
            })
        {
            return Err(SettingsValueError::new(
                "This hook is no longer pending approval.",
            ));
        }

        let settings = &self.core.settings_manager;
        // Read the current approvals from disk and compare the file fingerprint at commit.
        let expected = settings.fingerprint_of_file(SettingsScope::Global)?.map_or(
            FingerprintExpectation::Absent,
            FingerprintExpectation::Sha256,
        );
        let current = settings
            .get_key_info("hookTrust", Some(SettingsScope::Global))
            .value;
        let mut hashes = match current {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(JsonValue::Array(hashes)) => hashes
                .into_iter()
                .filter(|item| item.as_str().is_some_and(is_valid_hash))
                .collect(),
            Some(_) => return Err(SettingsValueError::new("User hookTrust must be an array.")),
        };
        let hash = JsonValue::String(hash.to_owned());
        if !hashes.contains(&hash) {
            hashes.push(hash);
        }
        settings.set_value(
            SettingsScope::Global,
            "hookTrust",
            JsonValue::Array(hashes),
            &expected,
        )?;
        *runner = self.core.rebuild_hooks_from_settings();
        Ok(())
    }

    /// Save the user switch and refresh the running hook registry after a successful write.
    pub fn set_disable_all_hooks(&self, disabled: bool) -> Result<(), SettingsValueError> {
        let mut runner = lock(&self.core.hook_runner);
        let settings = &self.core.settings_manager;
        let effective = settings.resolved();
        if effective.value()["disableAllHooks"] == true
            && effective
                .origin("disableAllHooks")
                .is_some_and(ConfigLayerSource::is_policy_source)
        {
            return Err(SettingsValueError::new(
                "Disable all hooks is read-only (policy).",
            ));
        }
        settings.set_value(
            SettingsScope::Global,
            "disableAllHooks",
            JsonValue::Bool(disabled),
            &FingerprintExpectation::Any,
        )?;
        *runner = self.core.rebuild_hooks_from_settings();
        Ok(())
    }
}

impl Core {
    fn hook_listing_snapshot(&self) -> HookListingSnapshot {
        let settings = &self.settings_manager;
        let (mut layers, effective, _) = settings.resolved_with_layers();
        let trusted = settings.is_project_trusted();
        if !trusted
            && !effective.policy().allow_managed_hooks_only
            && !settings.load_policy().skip_user_project_local
        {
            // Untrusted project settings are absent from the effective stack. Read only
            // their hooks for inspection without applying the settings to the session.
            for (scope, source) in [
                (SettingsScope::Project, ConfigLayerSource::Project),
                (SettingsScope::Local, ConfigLayerSource::Local),
            ] {
                if !layers.layers().iter().any(|layer| layer.source == source)
                    && let Some(hooks) = settings.get_key_info("hooks", Some(scope)).value
                {
                    layers = layers.with_layer(ConfigLayer::new(
                        source,
                        serde_json::json!({ "hooks": hooks }),
                    ));
                }
            }
        }
        HookListingSnapshot::from_settings(&layers, &effective, trusted, &self.active_skill_hooks())
    }

    pub(super) fn rebuild_hooks_from_settings(
        &self,
    ) -> Option<Arc<hook_runtime::ConfiguredHookRunner>> {
        let (layers, effective, _) = self.settings_manager.resolved_with_layers();
        let (runner, hook_diagnostics) = build_hook_runner(
            &layers,
            &effective,
            &self.settings_manager,
            &self.cwd,
            Arc::clone(&self.hook_audit),
            &self.active_skill_hooks(),
        );
        let mut diagnostics: Vec<_> = self
            .settings_manager
            .layer_load_diagnostics()
            .into_iter()
            .chain(effective.diagnostics().iter().map(ToString::to_string))
            .chain(self.config_diagnostics_tail.iter().cloned())
            .collect();
        if let Some(engine) = lock(&self.permissions).as_deref() {
            setup::append_permission_rule_diagnostics(
                &mut diagnostics,
                engine,
                effective.diagnostics(),
            );
        }
        diagnostics.extend(hook_diagnostics);
        *lock(&self.config_snapshot) = ConfigSnapshot {
            fingerprint: effective.fingerprint().to_owned(),
            origins: effective.origins().clone(),
            diagnostics,
        };
        runner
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

    pub(super) async fn run_hook_event(
        &self,
        input: &HookInput,
    ) -> Result<Option<HookOutcome>, kiana_policy::hooks::HookError> {
        self.sync_skill_runtime();
        let outcome = self.hook_runtime.run_event(input).await?;
        if let Some(outcome) = &outcome {
            for run in &outcome.runs {
                let record = kiana_agent_core::HookRunRecord {
                    hook_event: run.event.as_str().to_string(),
                    hook_name: Some(run.handler.to_string()),
                    duration_ms: run.duration.as_secs_f64() * 1_000.0,
                    outcome: run.outcome.as_str().to_string(),
                };
                let _ = self.telemetry.record_hook_run(&record).await;
            }
        }
        Ok(outcome)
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
        tool_name: &str,
        tool_call_id: &str,
        args: &kiana_agent_core::types::ToolArguments,
    ) -> PreToolUseHookEffect {
        let input = self
            .hook_input(HookEvent::PreToolUse)
            .with_tool_call(tool_name, args.get())
            .with_tool_use_id(tool_call_id);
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
        if outcome.is_asking()
            && let Some(feedback) = self.hook_ask_refusal(&outcome).await
        {
            let reason = outcome
                .reason
                .as_deref()
                .unwrap_or("Blocked by hook: approval is required");
            return PreToolUseHookEffect::Block(blocked_tool_result(format!(
                "{reason}\n{feedback}"
            )));
        }
        let additional_context = outcome.additional_context_xml();
        if let Some(updated) = outcome.updated_input {
            // 整体替换，不 merge；权限层随后读取的是改写后的参数。
            args.set(updated);
        }
        PreToolUseHookEffect::Continue {
            allow: outcome.decision == kiana_policy::hooks::HookDecision::Allow,
            additional_context,
        }
    }

    /// 通过这次询问只允许继续走原来的权限检查，不授予工具权限。
    async fn hook_ask_refusal(&self, outcome: &HookOutcome) -> Option<String> {
        let ui_context = lock(&self.extension_ui_context).clone();
        let decision = if let Some(ui_context) = ui_context {
            let prompt = outcome.reason.clone().unwrap_or_else(|| {
                "A hook requires approval before this tool call can run.".to_string()
            });
            dispatch_local(async move { ask_for_approval(&*ui_context, &prompt).await })
                .await
                .unwrap_or(Err(HookPromptFailure::Unavailable))
        } else {
            Err(HookPromptFailure::Unavailable)
        };
        match decision {
            Ok(ApprovalDecision::AllowOnce | ApprovalDecision::AllowAlways { .. }) => None,
            Ok(ApprovalDecision::Reject {
                reason: Some(reason),
            }) => Some(format!("Permission denied by the user: {reason}")),
            Ok(ApprovalDecision::Reject { reason: None }) => {
                Some("Permission denied by the user.".into())
            }
            Err(error) => Some(error.to_string()),
        }
    }

    /// PostToolUse / PostToolUseFailure：只做反馈合并，不改变已执行的副作用。
    pub(super) async fn post_tool_use_hook(
        &self,
        tool_name: &str,
        tool_call_id: &str,
        args: &JsonValue,
        result: &kiana_agent_core::AgentToolResult<JsonValue>,
        is_error: bool,
    ) -> Option<HookOutcome> {
        let event = if is_error {
            HookEvent::PostToolUseFailure
        } else {
            HookEvent::PostToolUse
        };
        let mut input = self
            .hook_input(event)
            .with_tool_call(tool_name, args.clone())
            .with_tool_use_id(tool_call_id);
        if is_error {
            let error_text = result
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
                "content": result.content,
                "details": result.details,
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

/// 把当前激活技能附带的 hooks 按用户信任（`hookTrust`）加载后追加进 hook 配置表。
pub(super) fn append_skill_hook_configs(
    effective: &MergedConfig,
    skill_hooks: &[(String, JsonValue)],
    configs: &mut Vec<(u8, HooksConfig)>,
) {
    if effective.policy().allow_managed_hooks_only || effective.value()["disableAllHooks"] == true {
        return;
    }
    let approved: Vec<&str> = effective.value()["hookTrust"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(JsonValue::as_str)
        .collect();
    let trust = kiana_policy::hooks::HookTrust::new(true, approved);
    for (_, hooks) in skill_hooks {
        let load = trust.load(HookSource::User, hooks);
        if !load.config.is_empty() {
            configs.push((HookSource::User.priority(), load.config));
        }
    }
}
