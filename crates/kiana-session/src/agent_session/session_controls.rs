//! 提供会话生命周期、模型、thinking、队列模式和压缩控制。
//! 交互、RPC 和扩展调用这些方法调整会话运行状态。

use super::*;
use helpers::steering_mode_from_queue;
use kiana_agent_core::context_report::{
    ContextReport, ContextReportOptions, build_context_report_with,
};

impl AgentSession {
    // -- 生命周期 -----------------------------------------------------------

    /// `abort()` 的同步前缀（设置取消标志、中止 agent，不等 idle）。
    pub fn request_abort(&self) {
        self.core.request_abort();
    }

    /// `abort()`。
    pub async fn abort(&self) {
        self.core.abort().await;
    }

    /// `waitForIdle()`。
    pub async fn wait_for_idle(&self) {
        self.core.wait_for_idle().await;
    }

    // -- 模型管理 -----------------------------------------------------------

    /// `setModel(model, options?)`。
    pub async fn set_model(
        &self,
        model: Model,
        options: ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        self.core.set_model_impl(model, None, options).await
    }

    /// Switch the session's model and thinking effort together. With `persist`, save the model and
    /// its effective effort as defaults in the same settings update.
    pub async fn set_model_with_thinking(
        &self,
        model: Model,
        thinking: ModelThinkingLevel,
        options: ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        self.core
            .set_model_impl(model, Some(thinking), options)
            .await
    }

    /// The session model, excluding the sentinel for an unconfigured session.
    pub fn selected_model(&self) -> Option<Model> {
        self.core.selected_model()
    }

    /// Apply a default to a session that still has no configured model.
    /// Returns false if the session acquired a model before this update could apply.
    pub async fn initialize_model(
        &self,
        model: Model,
        thinking: Option<ModelThinkingLevel>,
    ) -> Result<bool, AgentSessionError> {
        self.core
            .update_model(model, thinking, ModelMutationOptions::default(), true)
            .await
    }

    /// `cycleModel(direction?, options?)`：在 scoped 模型（`--models`，需过滤出当前可用
    /// 的）或全部可用模型中循环切换。切换动作与 `set_model_impl` 一致（写 `model_change`
    /// 条目、可选持久化默认值、按目标模型解析 thinking level、发 `model_select` 事件）；
    /// 候选不足两个时返回 `None` 表示没有切换。
    pub async fn cycle_model(
        &self,
        direction: &str,
        options: ModelMutationOptions,
    ) -> Result<Option<ModelCycleResult>, AgentSessionError> {
        let _activity = self.core.follower_activity();
        if self.is_read_only() {
            return Err(AgentSessionError::other(
                "只读跟随时不能更改模型，请先接手。",
            ));
        }
        self.core.prepare_takeover_tools().await?;
        if self.is_read_only() {
            return Err(AgentSessionError::other(
                "只读跟随时不能更改模型，请先接手。",
            ));
        }
        let scoped = lock(&self.core.scoped_models).clone();
        if !scoped.is_empty() {
            let available: HashSet<(String, String)> = self
                .core
                .model_runtime
                .get_available_snapshot()
                .into_iter()
                .map(|model| (model.provider.clone(), model.id.clone()))
                .collect();
            let scoped: Vec<ScopedModel> = scoped
                .into_iter()
                .filter(|entry| {
                    available.contains(&(entry.model.provider.clone(), entry.model.id.clone()))
                })
                .collect();
            if scoped.len() <= 1 {
                return Ok(None);
            }
            let current = self.core.current_model();
            let mut index = scoped
                .iter()
                .position(|entry| models_equal(Some(&entry.model), current.as_ref()))
                .unwrap_or(0);
            let len = scoped.len();
            index = if direction == "forward" {
                (index + 1) % len
            } else {
                (index + len - 1) % len
            };
            let next = scoped[index].clone();
            let thinking = self
                .core
                .thinking_level_for_model_switch(Some(&next.model), next.thinking_level);
            self.core.mark_model_override();
            if next.thinking_level.is_some() {
                self.core.mark_thinking_override();
            }
            self.core.agent.set_model(next.model.clone());
            // 模型路由的编辑工具随模型切换（见 set_model_impl）。
            self.core.rebuild_builtin_tool_definitions();
            self.core
                .with_session_mut(|manager| {
                    manager.append_model_change(&next.model.provider, &next.model.id)
                })
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            if options.persist.unwrap_or(false) {
                self.core.settings_manager.set_default_model_and_provider(
                    next.model.provider.clone(),
                    next.model.id.clone(),
                );
                self.core
                    .add_persisted_default_to_non_empty_scope(&next.model);
            }
            self.core
                .set_thinking_level_impl(thinking, ModelMutationOptions::default())?;
            self.core
                .emit_model_select(next.model.clone(), current, ModelSelectSource::Cycle)
                .await;
            return Ok(Some(ModelCycleResult {
                model: next.model,
                thinking_level: self.core.agent.thinking_level(),
                is_scoped: true,
            }));
        }
        let available = self.core.model_runtime.get_available_snapshot();
        if available.len() <= 1 {
            return Ok(None);
        }
        let current = self.core.current_model();
        let mut index = available
            .iter()
            .position(|model| models_equal(Some(model), current.as_ref()))
            .unwrap_or(0);
        let len = available.len();
        index = if direction == "forward" {
            (index + 1) % len
        } else {
            (index + len - 1) % len
        };
        let next = available[index].clone();
        let thinking = self.core.thinking_level_for_model_switch(Some(&next), None);
        self.core.mark_model_override();
        self.core.agent.set_model(next.clone());
        self.core
            .with_session_mut(|manager| manager.append_model_change(&next.provider, &next.id))
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        if options.persist.unwrap_or(false) {
            self.core
                .settings_manager
                .set_default_model_and_provider(next.provider.clone(), next.id.clone());
            self.core.add_persisted_default_to_non_empty_scope(&next);
        }
        self.core
            .set_thinking_level_impl(thinking, ModelMutationOptions::default())?;
        self.core
            .emit_model_select(next.clone(), current, ModelSelectSource::Cycle)
            .await;
        Ok(Some(ModelCycleResult {
            model: next,
            thinking_level: self.core.agent.thinking_level(),
            is_scoped: false,
        }))
    }

    // -- thinking 管理 ------------------------------------------------------

    /// `setThinkingLevel(level, options?)`。
    pub fn set_thinking_level(&self, level: ModelThinkingLevel, options: ModelMutationOptions) {
        // TS 的同步方法在写会话文件失败时抛异常；Rust 这个公开签名返回 ()（跨 crate 调用方
        // 依赖它），因此持久化错误在这里不可见（见交付报告 deviations）。
        let _ = self.core.set_thinking_level_explicit(level, options);
    }

    /// `cycleThinkingLevel(options?)`。
    pub fn cycle_thinking_level(
        &self,
        options: ModelMutationOptions,
    ) -> Option<ModelThinkingLevel> {
        if !self.core.supports_thinking() {
            return None;
        }
        let levels = self.core.available_thinking_levels();
        if levels.is_empty() {
            return None;
        }
        let current = self.core.agent.thinking_level();
        let index = levels
            .iter()
            .position(|level| *level == current)
            .map(|index| (index + 1) % levels.len())
            .unwrap_or(0);
        let next = levels[index];
        let _ = self.core.set_thinking_level_explicit(next, options);
        Some(next)
    }

    /// `getAvailableThinkingLevels()`。
    pub fn get_available_thinking_levels(&self) -> Vec<ModelThinkingLevel> {
        self.core.available_thinking_levels()
    }

    /// `supportsThinking()`。
    pub fn supports_thinking(&self) -> bool {
        self.core.supports_thinking()
    }

    // -- 队列模式 -----------------------------------------------------------

    /// `setSteeringMode(mode)`。
    pub fn set_steering_mode(&self, mode: QueueMode) {
        self.core.agent.set_steering_mode(mode);
        self.core
            .settings_manager
            .set_steering_mode(steering_mode_from_queue(mode));
    }

    /// `setFollowUpMode(mode)`。
    pub fn set_follow_up_mode(&self, mode: QueueMode) {
        self.core.agent.set_follow_up_mode(mode);
        self.core
            .settings_manager
            .set_follow_up_mode(steering_mode_from_queue(mode));
    }

    // -- 压缩 ---------------------------------------------------------------

    /// 测试接缝：跑一次压缩检查（TS 测试直接访问私有 `_checkCompaction`）。
    #[doc(hidden)]
    pub async fn check_compaction_for_test(&self, assistant: &AssistantMessage) -> bool {
        self.core
            .check_compaction(assistant, true)
            .await
            .unwrap_or(false)
    }

    /// 测试接缝：触发一次自动压缩（TS 测试直接访问私有 `_runAutoCompaction`）。
    #[doc(hidden)]
    pub async fn run_auto_compaction(&self, reason: CompactionReason, will_retry: bool) -> bool {
        self.core.run_auto_compaction(reason, will_retry).await
    }

    /// `compact(customInstructions?)`。
    ///
    /// 成功后按默认收敛配置（2.5s settle、90s timeout）等待 token 下降并稳定，发出
    /// [`AgentSessionEvent::Condensation`]；失败/取消也发出 `phase: failed` 的观测事件。
    pub async fn compact(
        &self,
        custom_instructions: Option<String>,
    ) -> Result<CompactionResult, AgentSessionError> {
        // Keep the model router and summary futures off the caller's
        // stack. Callers often await multiple turns and compact in one task.
        Box::pin(self.core.compact(custom_instructions, None)).await
    }

    /// 与 [`Self::compact`] 相同，但允许调用方覆盖收敛观测参数。
    ///
    /// 测试和交互式命令可以传更短的 settle/timeout；传 `None` 等价于默认配置。
    pub async fn compact_with_condensation_options(
        &self,
        custom_instructions: Option<String>,
        condensation: Option<CondensationConfig>,
    ) -> Result<CompactionResult, AgentSessionError> {
        Box::pin(self.core.compact(custom_instructions, condensation)).await
    }

    /// 当前会话（压缩后的 projection）的 token 估算。
    ///
    /// 与手动压缩基线使用同一个估算器；`CondensationEvent.before_tokens/after_tokens`
    /// 就是压缩前后两次调用本方法的值。
    pub fn context_tokens(&self) -> u64 {
        self.core.estimate_messages_tokens()
    }

    /// 最近一次手动压缩的收敛观测（没有手动压缩时为 `None`）。
    pub fn last_condensation(&self) -> Option<CondensationEvent> {
        lock(&self.core.last_condensation).clone()
    }

    /// 用当前上下文与模型构建下一次请求的上下文报告。
    ///
    /// stand-in prompt 模拟用户的下一条输入；报告按 tool/prompt/turn-context/segment
    /// 分类统计 token 与预览。没有选中模型时返回
    /// [`AgentSessionError::NoModelSelected`]。
    pub fn context_report(
        &self,
        options: ContextReportOptions,
    ) -> Result<ContextReport, AgentSessionError> {
        let model = self
            .core
            .current_model()
            .ok_or(AgentSessionError::NoModelSelected)?;
        let (_, scoped) = self.core.scoped_request_projection();
        let context = self.core.scoped_request_copy(&scoped);
        // 用 agent 的真实 `convert_to_llm`：会话会把 compactionSummary /
        // bashExecution 等自定义消息投影成 user 文本，缺省投影会漏算它们。
        let convert = self.core.agent.convert_to_llm();
        let mut report = build_context_report_with(&context, &model, &options, |message| {
            convert(vec![message.clone()]).into_iter().next()
        });
        if let Some(archive) = self.core.output_archive() {
            report.archived = archive
                .inventory()
                .into_iter()
                .map(
                    |(uri, source, tokens)| kiana_agent_core::context_report::ArchivedItem {
                        uri,
                        source,
                        tokens,
                    },
                )
                .collect();
        }
        Ok(report)
    }

    /// 捕获一次只读 Context Shadow（Phase 4）。
    ///
    /// 复用 [`Self::context_report`]，并附当前 Work 最近一次校验的编辑差异。
    /// 捕获操作不会执行额外推理、修改会话或消费授权。
    pub fn context_shadow(
        &self,
        options: ContextReportOptions,
    ) -> Result<crate::context_shadow::ContextShadow, AgentSessionError> {
        self.context_report(options).map(|report| {
            crate::context_shadow::ContextShadow::capture(report)
                .with_edit(self.context_edit_status())
        })
    }

    /// `abortCompaction()`。
    pub fn abort_compaction(&self) {
        self.core.abort_compaction();
    }

    /// `abortBranchSummary()`。
    pub fn abort_branch_summary(&self) {
        self.core.abort_branch_summary();
    }

    /// `setAutoCompactionEnabled(enabled)`。
    pub fn set_auto_compaction_enabled(&self, enabled: bool) {
        let _ = self.core.settings_manager.set_compaction_enabled(enabled);
    }

    /// `get autoCompactionEnabled()`。
    pub fn auto_compaction_enabled(&self) -> bool {
        self.core.settings_manager.get_compaction_enabled()
    }
}
