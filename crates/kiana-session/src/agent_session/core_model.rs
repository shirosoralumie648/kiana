//! 管理 Core 的模型选择、thinking 级别、嵌套工具调用和会话统计。
//! 会话门面和内部运行流程通过这些方法读取或更新相关状态。

use super::*;
use kiana_config::settings::effective_default_thinking_level;

mod codemode_policy;

impl SessionStatsTokens {
    /// Rate over requests that explicitly reported cache reads.
    pub fn cache_hit_rate(&self) -> Option<f64> {
        let evidence = self.cache_read_evidence?;
        (evidence.reported_prompt > 0)
            .then(|| 100.0 * evidence.reported_read as f64 / evidence.reported_prompt as f64)
    }

    /// English explanation of the available cache evidence.
    pub fn cache_hit_summary_en(&self) -> String {
        let Some(evidence) = self.cache_read_evidence else {
            return "No data".to_owned();
        };
        let mut parts = Vec::new();
        if evidence.reported_requests > 0 {
            parts.push(self.cache_hit_rate().map_or_else(
                || "Reported requests have zero prompt tokens; rate unavailable".to_owned(),
                |rate| {
                    format!(
                        "{rate:.0}% across {} reported requests",
                        evidence.reported_requests
                    )
                },
            ));
        }
        if evidence.unreported_requests > 0 {
            parts.push(format!(
                "{} requests unreported",
                evidence.unreported_requests
            ));
        }
        if evidence.legacy_unknown {
            parts.push("Historical or incomplete usage".to_owned());
        }
        if parts.is_empty() {
            "No data".to_owned()
        } else {
            parts.join(" · ")
        }
    }

    /// Show only cache reads supported by a provider receipt.
    pub fn cache_read_summary(&self) -> String {
        match self.cache_read_evidence {
            Some(evidence) if evidence.reported_requests > 0 => {
                format!("已报告 {}", evidence.reported_read)
            }
            Some(evidence) if evidence.unreported_requests > 0 => "未报告".to_owned(),
            Some(_) => "未知".to_owned(),
            None => "暂无数据".to_owned(),
        }
    }

    /// Explain the scope of the reported rate, including missing evidence.
    pub fn cache_hit_summary(&self) -> String {
        let Some(evidence) = self.cache_read_evidence else {
            return "暂无数据".to_owned();
        };
        let mut parts = Vec::new();
        if evidence.reported_requests > 0 {
            let rate = self.cache_hit_rate().map_or_else(
                || "已报告请求的输入总量为 0，无法计算命中率".to_owned(),
                |rate| {
                    format!(
                        "已报告的 {} 次请求命中 {rate:.0}%",
                        evidence.reported_requests
                    )
                },
            );
            parts.push(rate);
        }
        if evidence.unreported_requests > 0 {
            parts.push(format!("{} 次请求未报告", evidence.unreported_requests));
        }
        if evidence.legacy_unknown {
            parts.push("历史记录或请求用量不完整".to_owned());
        }
        if parts.is_empty() {
            "暂无数据".to_owned()
        } else {
            parts.join(" · ")
        }
    }
}

impl Core {
    pub(super) fn install_structured_output_finish_turn(self: &Arc<Self>) {
        if self.structured_output_schema.is_none() {
            return;
        }
        let core = Arc::downgrade(self);
        let previous = self.agent.shared_finish_turn();
        self.agent
            .set_shared_finish_turn(Some(Arc::new(move |turn, signal| {
                let core = core.clone();
                let previous = previous.clone();
                Box::pin(async move {
                    let decision = match previous {
                        Some(previous) => previous(turn, signal).await,
                        None => None,
                    };
                    // 混合工具批次中，单个工具的 terminate 标记不足以结束整轮。
                    if let Some(core) = core.upgrade() {
                        let state = lock(&core.invocation);
                        if state.structured_output.is_some() || state.max_retries_exceeded() {
                            return Some(kiana_agent_core::types::AgentTurnDecision::End);
                        }
                    }
                    decision
                })
            })));
    }

    /// `_executeNestedToolCall`。
    pub(super) async fn execute_nested_tool_call(
        &self,
        parent_tool_call_id: String,
        name: String,
        args: serde_json::Value,
        options: ExecuteToolOptions,
    ) -> AgentToolCallOutcome {
        // SEC-01-06：子代理作用域存在时，嵌套调用直接交给发起者的 dispatcher。
        // 不能先构造父会话的 nested host（它依赖父 Core 的 self-ref 与 assistant
        // 消息，子代理运行时可能没有这些），否则会以“No assistant message”失败，
        // 或者落回父工具表。
        if let Some(scope) = kiana_extensions::runner::current_nested_tool_scope() {
            let signal = options.signal.as_ref();
            let outcome = scope
                .dispatcher
                .execute(
                    &parent_tool_call_id,
                    &name,
                    args.clone(),
                    signal,
                    options.on_update,
                )
                .await;
            let (result, is_error) = match outcome {
                Ok(result) => {
                    let is_error = result.is_error.unwrap_or(false);
                    (result, is_error)
                }
                Err(error) => (
                    kiana_agent_core::AgentToolResult {
                        content: vec![text_content(&error.message)],
                        details: serde_json::Value::Null,
                        structured_content: None,
                        usage: None,
                        is_error: Some(true),
                        terminate: None,
                    },
                    true,
                ),
            };
            return AgentToolCallOutcome {
                tool_call: kiana_ai::types::ToolCall {
                    kind_tool_call: kiana_ai::types::ToolCallKind::ToolCall,
                    id: parent_tool_call_id,
                    name,
                    arguments: serde_json::from_value(args).unwrap_or_default(),
                    thought_signature: None,
                    namespace: None,
                    arguments_error: None,
                },
                result,
                is_error,
                duration_ms: None,
            };
        }
        let runner = {
            let mut slot = lock(&self.nested_tool_calls);
            match slot.as_ref() {
                Some(runner) => Arc::clone(runner),
                None => {
                    let host = SessionNestedHost {
                        core: lock(&self.self_ref).clone(),
                    };
                    let runner = Arc::new(NestedToolCallRunner::new(host));
                    *slot = Some(Arc::clone(&runner));
                    runner
                }
            }
        };
        let options = kiana_session_core::nested_tool_calls::NestedToolCallOptions {
            signal: options.signal.as_ref().map(abort_scope_from_token),
            on_update: options.on_update,
        };
        runner
            .execute(&parent_tool_call_id, &name, args, options)
            .await
    }

    pub(super) fn selected_model(&self) -> Option<Model> {
        // AgentState initializes absent models with this sentinel.
        self.current_model().filter(|model| {
            !(model.provider == "unknown" && model.id == "unknown" && model.api == "unknown")
        })
    }

    pub(super) async fn update_model(
        &self,
        model: Model,
        explicit_thinking: Option<ModelThinkingLevel>,
        options: ModelMutationOptions,
        unconfigured_only: bool,
    ) -> Result<bool, AgentSessionError> {
        let _activity = self.follower_activity();
        self.prepare_takeover_tools().await?;
        let check = self
            .model_runtime
            .check_auth(&model.provider, Default::default())
            .await;
        // Authentication can yield to an explicit session model switch on the host's LocalSet.
        if unconfigured_only && self.selected_model().is_some() {
            return Ok(false);
        }
        // Preserve provider errors, including credential refresh failures.
        if check
            .map_err(|error| AgentSessionError::other(error.message))?
            .is_none()
        {
            return Err(AgentSessionError::other(format!(
                "No API key for {}/{}",
                model.provider, model.id
            )));
        }
        if self.with_session(SessionManager::is_read_only) {
            return Err(AgentSessionError::other(
                "只读跟随时不能更改模型，请先接手。",
            ));
        }
        let previous_model = self.current_model();
        let thinking_level = self.thinking_level_for_model_switch(Some(&model), explicit_thinking);
        let persist = options.persist.unwrap_or(false);
        self.agent.set_model(model.clone());
        // `tools.applyPatch.models` 按模型路由编辑工具：切换模型后必须重建定义，
        // 否则新模型仍看到上一个模型的 edit/apply_patch 选择。
        self.rebuild_builtin_tool_definitions();
        // TS 的 `sessionManager.appendModelChange` 直接写文件，失败会 reject setModel。
        self.with_session_mut(|manager| manager.append_model_change(&model.provider, &model.id))
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        if persist && explicit_thinking.is_none() {
            self.settings_manager
                .set_default_model_and_provider(model.provider.clone(), model.id.clone());
            self.add_persisted_default_to_non_empty_scope(&model);
        }
        self.set_thinking_level_impl(thinking_level, ModelMutationOptions::default())?;
        let default_result = if persist && explicit_thinking.is_some() {
            let result = self.settings_manager.set_default_model_with_thinking(
                model.provider.clone(),
                model.id.clone(),
                self.agent.thinking_level(),
            );
            if result.is_ok() {
                self.add_persisted_default_to_non_empty_scope(&model);
            }
            result.map_err(|error| {
                AgentSessionError::other(format!(
                    "Model switched for this session, but the default could not be saved: {error}"
                ))
            })
        } else {
            Ok(())
        };
        self.emit_model_select(model, previous_model, ModelSelectSource::Set)
            .await;
        default_result.map(|()| true)
    }

    pub(super) fn add_persisted_default_to_non_empty_scope(&self, model: &Model) {
        {
            let mut scoped = lock(&self.scoped_models);
            if scoped.is_empty() {
                return;
            }
            if scoped
                .iter()
                .any(|entry| models_equal(Some(&entry.model), Some(model)))
            {
                return;
            }
            scoped.push(ScopedModel {
                model: model.clone(),
                thinking_level: None,
            });
        }
        let Some(enabled_models) = self.settings_manager.get_enabled_models() else {
            return;
        };
        if enabled_models.is_empty() {
            return;
        }
        let reference = format!("{}/{}", model.provider, model.id);
        if enabled_models
            .iter()
            .any(|pattern| pattern.to_lowercase() == reference.to_lowercase())
        {
            return;
        }
        let mut next = enabled_models;
        next.push(reference);
        self.settings_manager.set_enabled_models(Some(next));
    }

    pub(super) fn thinking_level_for_model_switch(
        &self,
        target: Option<&Model>,
        explicit: Option<ModelThinkingLevel>,
    ) -> ModelThinkingLevel {
        if let Some(explicit) = explicit {
            return explicit;
        }
        if let Some(target) = target
            && let Some(level) = self
                .settings_manager
                .get_model_thinking_level(&target.provider, &target.id)
        {
            return level;
        }
        let settings = self.settings_manager.get_settings();
        let has_explicit_always_thinking = self
            .settings_manager
            .resolved()
            .origin("alwaysThinkingEnabled")
            .is_some_and(|source| {
                source != kiana_config::settings::layers::ConfigLayerSource::Builtin
            });
        if settings.default_thinking_level.is_none() && !has_explicit_always_thinking {
            return self.agent.thinking_level();
        }
        let (level, warning) = effective_default_thinking_level(&settings, target);
        if let Some(warning) = warning {
            let mut snapshot = lock(&self.config_snapshot);
            if !snapshot.diagnostics.contains(&warning) {
                snapshot.diagnostics.push(warning);
            }
        }
        level
    }

    pub(super) fn available_thinking_levels(&self) -> Vec<ModelThinkingLevel> {
        match self.current_model() {
            None => THINKING_LEVEL_OPTIONS.to_vec(),
            Some(model) => kiana_ai::models::thinking::get_supported_thinking_levels(&model),
        }
    }

    pub(super) fn supports_thinking(&self) -> bool {
        self.current_model()
            .and_then(|model| model.reasoning)
            .unwrap_or(false)
    }

    pub(super) fn set_thinking_level_impl(
        &self,
        level: ModelThinkingLevel,
        options: ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        let _activity = self.follower_activity();
        if self.with_session(SessionManager::is_read_only) {
            return Err(AgentSessionError::other(
                "只读跟随时不能更改思考强度，请先接手。",
            ));
        }
        let available = self.available_thinking_levels();
        let effective = if available.contains(&level) {
            level
        } else if let Some(model) = self.current_model() {
            kiana_ai::models::thinking::clamp_thinking_level(&model, level)
        } else {
            ModelThinkingLevel::Off
        };
        let previous = self.agent.thinking_level();
        let is_changing = previous != effective;
        self.agent.set_thinking_level(effective);
        // TS 先写 settings，再 append（append 抛出时 settings 已经落盘）。
        if options.persist.unwrap_or(false) {
            self.settings_manager.set_default_thinking_level(level);
        }
        if is_changing {
            // TS `appendThinkingLevelChange` 直接写文件，失败会同步抛出。
            self.with_session_mut(|manager| {
                manager.append_thinking_level_change(&thinking_level_text(effective))
            })
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
            self.emit(AgentSessionEvent::ThinkingLevelChanged { level: effective });
            if let Some(runner) = self.runner() {
                spawn_local_event(
                    runner,
                    ExtensionEvent::ThinkingLevelSelect(ThinkingLevelSelectEvent {
                        event_type: ThinkingLevelSelectEventType::ThinkingLevelSelect,
                        level: effective,
                        previous_level: previous,
                    }),
                );
            }
        }
        Ok(())
    }

    pub(super) async fn emit_model_select(
        &self,
        next: Model,
        previous: Option<Model>,
        source: ModelSelectSource,
    ) {
        if models_equal(previous.as_ref(), Some(&next)) {
            return;
        }
        if let Some(runner) = self.runner() {
            let _ = runner
                .emit(ExtensionEvent::ModelSelect(ModelSelectEvent {
                    event_type: ModelSelectEventType::ModelSelect,
                    model: next,
                    previous_model: previous,
                    source,
                }))
                .await;
        }
    }

    pub(super) fn sync_queue_modes_from_settings(&self) {
        self.agent.set_steering_mode(queue_mode_from_settings(
            self.settings_manager.get_steering_mode(),
        ));
        self.agent.set_follow_up_mode(queue_mode_from_settings(
            self.settings_manager.get_follow_up_mode(),
        ));
    }

    /// `getContextUsage` 的实现。压缩边界之后没有任何带 usage 的 assistant 消息时，
    /// 无法可靠估算（投影被压缩截断），返回 `tokens`/`percent` 为 `None` 的占位值
    /// （只带 context_window）；其余情况用 `estimate_projected_context_tokens` 估算。
    pub(super) fn get_context_usage_inner(&self) -> Option<kiana_ext_api::types::ContextUsage> {
        let model = self.limits_model()?;
        let context_window = model.context_window.unwrap_or(0);
        if context_window == 0 {
            return None;
        }
        let projection = self.projection();
        let branch = self.with_session(SessionManager::current_request_branch);
        // A local estimate remains available to preflight. Until a fresh
        // usage sample arrives, the public stats must not present an old
        // provider reading (or its replacement estimate) as measured.
        let tokens = match self.resolve_scope_sync(&projection) {
            Ok(mut scoped) if scoped.status.is_filtered() => {
                self.select_desk_history(&projection, &mut scoped);
                self.scoped_token_count(&scoped, &branch)
            }
            Err(_) => return None,
            _ => {
                let estimate = estimate_projected_context_tokens(&projection, &branch);
                if estimate.last_usage_index.is_none()
                    && branch.iter().any(|e| e.kind() == "compaction")
                {
                    return Some(kiana_ext_api::types::ContextUsage {
                        tokens: None,
                        context_window,
                        percent: None,
                    });
                }
                estimate.tokens
            }
        };
        Some(context_usage(tokens, context_window))
    }

    pub(super) fn get_session_stats_inner(&self) -> SessionStats {
        let mut user_messages = 0u64;
        let mut assistant_messages = 0u64;
        let mut tool_results = 0u64;
        let mut total_messages = 0u64;
        let mut tool_calls = 0u64;
        let mut usage_totals = create_usage_totals();
        let mut cache_read_evidence: Option<kiana_ai::types::CacheReadEvidence> = None;
        let mut add_usage = |usage: &kiana_ai::types::Usage| {
            add_usage_to_totals(&mut usage_totals, usage);
            let evidence = cache_read_evidence.get_or_insert_with(Default::default);
            if let Some(incoming) = &usage.cache_read_evidence {
                *evidence = evidence.combine(incoming);
            } else {
                evidence.legacy_unknown = true;
            }
        };
        for entry in self.with_session(SessionManager::get_entries) {
            match &entry {
                SessionEntry::Usage(usage) => add_usage(&usage.usage),
                SessionEntry::BranchSummary(summary) => {
                    if let Some(usage) = &summary.usage {
                        add_usage(usage);
                    }
                }
                SessionEntry::Compaction(compaction) => {
                    if let Some(usage) = &compaction.usage {
                        add_usage(usage);
                    }
                }
                _ => {}
            }
            let SessionEntry::Message(message_entry) = &entry else {
                continue;
            };
            total_messages += 1;
            match &message_entry.message {
                AgentMessage::Standard(Message::User(_)) => user_messages += 1,
                AgentMessage::Standard(Message::ToolResult(result)) => {
                    tool_results += 1;
                    if let Some(usage) = &result.usage {
                        add_usage(usage);
                    }
                }
                AgentMessage::Standard(Message::Assistant(assistant)) => {
                    assistant_messages += 1;
                    tool_calls += assistant
                        .content
                        .iter()
                        .filter(|block| matches!(block, AssistantContentBlock::ToolCall(_)))
                        .count() as u64;
                    add_usage(&assistant.usage);
                }
                _ => {}
            }
        }
        SessionStats {
            session_file: self.session_file(),
            session_id: self.session_id(),
            user_messages,
            assistant_messages,
            tool_calls,
            tool_results,
            total_messages,
            tokens: SessionStatsTokens {
                input: usage_totals.input as f64,
                output: usage_totals.output as f64,
                cache_read: usage_totals.cache_read as f64,
                cache_write: usage_totals.cache_write as f64,
                total: (usage_totals.input
                    + usage_totals.output
                    + usage_totals.cache_read
                    + usage_totals.cache_write) as f64,
                cache_read_evidence,
            },
            cost: usage_totals.cost,
            context_usage: self.get_context_usage_inner(),
        }
    }

    pub(super) fn get_last_assistant_text_inner(&self) -> Option<String> {
        let last = self.agent.messages().into_iter().rev().find(|message| {
            as_assistant(message).is_some_and(|assistant| {
                !(assistant.stop_reason == StopReason::Aborted && assistant.content.is_empty())
            })
        })?;
        let assistant = as_assistant(&last)?;
        let text: String = assistant
            .content
            .iter()
            .filter_map(|block| match block {
                AssistantContentBlock::Text(text) => Some(text.text.clone()),
                _ => None,
            })
            .collect();
        let trimmed = js_trim(&text);
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
}

fn context_usage(tokens: u64, context_window: u64) -> kiana_ext_api::types::ContextUsage {
    kiana_ext_api::types::ContextUsage {
        tokens: Some(tokens),
        context_window,
        percent: Some(tokens as f64 / context_window as f64 * 100.0),
    }
}
