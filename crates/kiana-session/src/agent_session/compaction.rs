//! 处理上下文压缩、摘要请求认证与自动重试。
//! 请求准备和运行后处理使用这些方法管理上下文及重试状态。

use super::*;

impl Core {
    // -- 压缩 ---------------------------------------------------------------

    pub(super) fn estimate_messages_tokens(&self) -> u64 {
        estimate_messages_tokens(&self.scoped_request_projection().1.messages)
    }

    pub(super) async fn summarization_request_auth(
        &self,
        selected_model: Model,
        signal: Option<CancellationToken>,
    ) -> Result<SummarizationAuth, AgentSessionError> {
        // 虚拟模型先路由：摘要的输入/输出按实际模型计算。
        let (model, thinking_level) = if is_virtual_model(&selected_model) {
            let route = self
                .model_runtime
                .resolve_model(
                    &selected_model,
                    &convert_to_llm(&self.agent.messages()),
                    ResolveModelOptions {
                        reason: ModelRouteReason::Direct,
                        thinking_level: self.agent.thinking_level(),
                        signal: signal.as_ref().map(abort_scope_from_token),
                        failed: None,
                        state: None,
                    },
                )
                .await
                .map_err(|error| AgentSessionError::other(error.message()))?;
            (route.model, route.thinking_level)
        } else {
            (selected_model, self.agent.thinking_level())
        };
        // TS：只有 agent 的 streamFunction 是内建 `streamSimple` 时才强制认证；自定义
        // 流函数自行处理认证，`getAuth` 缺失或失败（且未 abort）时用裸模型继续。
        let current_stream = self.agent.stream_function();
        let replacement_builtin = *lock(&self.stream_replacement_builtin);
        let builtin_stream = if Arc::ptr_eq(&current_stream, &self.standard_stream_function) {
            // 宿主没有替换流函数：按构造时的原始函数判断。
            self.builtin_stream_function
        } else if let Some(builtin) = replacement_builtin {
            // 守卫记录了宿主替换进来的原始函数是否为规范 `streamSimple`。
            builtin
        } else {
            // 没有守卫记录（例如旧路径）：TS 的 `streamFunction === streamSimple`
            // 此时看的是新函数本身。
            Arc::ptr_eq(&current_stream, &stream_simple_stream_fn())
        };
        let auth = if builtin_stream {
            self.required_request_auth(&model, signal.clone()).await?
        } else {
            match self
                .model_runtime
                .get_auth_for_model(
                    &model,
                    ModelRuntimeAuthOverrides {
                        signal: signal.as_ref().map(abort_scope_from_token),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(Some(result)) => {
                    let request_model = match &result.auth.base_url {
                        Some(base_url) => {
                            let mut request_model = model.clone();
                            request_model.base_url = base_url.clone();
                            request_model
                        }
                        None => model.clone(),
                    };
                    Some(RequestAuth {
                        model: request_model,
                        api_key: result.auth.api_key,
                        headers: without_deleted_headers(result.auth.headers),
                        env: result.env,
                    })
                }
                Ok(None) => None,
                Err(error) => {
                    if signal.as_ref().is_some_and(|token| token.is_cancelled()) {
                        return Err(AgentSessionError::other(error.message.clone()));
                    }
                    None
                }
            }
        };
        match auth {
            Some(auth) => Ok(SummarizationAuth {
                model: auth.model,
                api_key: auth.api_key,
                headers: auth.headers,
                env: auth.env,
                thinking_level,
            }),
            None => Ok(SummarizationAuth {
                model,
                api_key: None,
                headers: None,
                env: None,
                thinking_level,
            }),
        }
    }

    async fn required_request_auth(
        &self,
        model: &Model,
        signal: Option<CancellationToken>,
    ) -> Result<Option<RequestAuth>, AgentSessionError> {
        let result = match self
            .model_runtime
            .get_auth_for_model(
                model,
                ModelRuntimeAuthOverrides {
                    signal: signal.as_ref().map(abort_scope_from_token),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(result) => result,
            Err(error) => {
                // TS `_getRequiredRequestAuth` 的 catch：`error.cause.message` 是
                // `authHeader requires a resolved API key` 时改抛
                // `formatNoApiKeyFoundMessage(provider)`（含登录帮助）。
                if let Some(details) = &error.details
                    && let Some(cause) = &details.cause
                    && cause.message == "authHeader requires a resolved API key"
                {
                    return Err(AgentSessionError::NoApiKey {
                        provider: model.provider.clone(),
                    });
                }
                return Err(AgentSessionError::other(error.message.clone()));
            }
        };
        if let Some(result) = result
            && (result.auth.api_key.is_some() || result.auth.headers.is_some())
        {
            let request_model = match &result.auth.base_url {
                Some(base_url) => {
                    let mut request_model = model.clone();
                    request_model.base_url = base_url.clone();
                    request_model
                }
                None => model.clone(),
            };
            return Ok(Some(RequestAuth {
                model: request_model,
                api_key: result.auth.api_key,
                headers: without_deleted_headers(result.auth.headers),
                env: result.env,
            }));
        }
        if self.model_runtime.is_using_oauth(&model.provider) {
            return Err(AgentSessionError::AuthenticationFailed {
                provider: model.provider.clone(),
            });
        }
        Err(AgentSessionError::NoApiKey {
            provider: model.provider.clone(),
        })
    }

    pub(super) fn summarization_retry_callbacks(
        &self,
        source: SummarizationRetrySource,
        reason: Option<CompactionReason>,
    ) -> RetryCallbacks {
        let weak_self = lock(&self.self_ref).clone();
        let scheduled_core = weak_self.clone();
        let start_core = weak_self.clone();
        let finish_core = weak_self;
        RetryCallbacks {
            on_retry_scheduled: Some(Arc::new(
                move |attempt, max_attempts, delay_ms, error_message| {
                    if let Some(core) = scheduled_core.upgrade() {
                        core.emit(AgentSessionEvent::SummarizationRetryScheduled {
                            attempt,
                            max_attempts,
                            delay_ms,
                            error_message,
                        });
                    }
                    Box::pin(async {})
                },
            )),
            on_retry_attempt_start: Some(Arc::new(move || {
                if let Some(core) = start_core.upgrade() {
                    core.emit(AgentSessionEvent::SummarizationRetryAttemptStart { source, reason });
                }
                Box::pin(async {})
            })),
            on_retry_finished: Some(Arc::new(move |_success, _attempts, _error| {
                if let Some(core) = finish_core.upgrade() {
                    core.emit(AgentSessionEvent::SummarizationRetryFinished);
                }
                Box::pin(async {})
            })),
        }
    }

    pub(super) async fn run_default_compaction(
        &self,
        preparation: &CompactionPreparation,
        model: &Model,
        custom_instructions: Option<String>,
        signal: CancellationToken,
        reason: CompactionReason,
    ) -> Result<CompactionResult, AgentSessionError> {
        let request = self
            .summarization_request_auth(model.clone(), Some(signal.clone()))
            .await?;
        let callback_source = match reason {
            CompactionReason::Manual => SummarizationRetrySource::Compaction,
            _ => SummarizationRetrySource::Compaction,
        };
        // 第 6 周：默认摘要路径改用结构化模板（Objective/Details/Completed/Active/
        // Blocked/Next/Files）与 prior-summary 合并规则；旧 `compact` 仍保留给 SDK 导出。
        let options = CompactModelOptions {
            model: request.model.clone(),
            api_key: request.api_key.clone(),
            headers: request.headers.clone(),
            custom_instructions,
            output_language: Some(self.output_language()),
            signal: Some(abort_scope_from_token(&signal)),
            thinking_level: Some(request.thinking_level),
            stream_fn: Some(
                self.attested_stream_fn(crate::work_context::RequestPurpose::Compaction),
            ),
            env: request.env.clone(),
            retry: Some(self.retry_policy()),
            callbacks: Some(self.summarization_retry_callbacks(callback_source, Some(reason))),
            session_id: Some(self.session_id()),
        };
        Box::pin(compact_with_prefix(
            preparation,
            &options,
            self.summary_prefix(preparation, &options.model),
        ))
        .await
        .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    pub(super) fn retry_policy(&self) -> RetryPolicy {
        let settings = self.settings_manager.get_retry_settings();
        RetryPolicy {
            enabled: settings.enabled,
            max_retries: settings.max_retries.max(0.0) as u64,
            base_delay_ms: settings.base_delay_ms.max(0.0) as u64,
            max_agent_delay_ms: Some(settings.max_agent_delay_ms.max(0.0) as u64),
        }
    }

    pub(super) fn clear_manual_compaction_state(&self) {
        *lock(&self.compaction_abort) = None;
        self.resolve_idle_wait_if_idle();
    }

    pub(super) async fn emit_session_compact_failed(&self, event: SessionCompactFailedEvent) {
        if let Some(runner) = self.runner()
            && runner.has_handlers("session_compact_failed")
        {
            let _ = runner
                .emit(ExtensionEvent::Session(SessionEvent::CompactFailed(event)))
                .await;
        }
    }

    /// `_checkCompaction(assistantMessage, skipAbortedCheck)`：对一条 assistant 消息做
    /// 压缩判定。返回是否触发了自动压缩（含压缩后要求重试的情形）。
    ///
    /// 判定顺序（与 TS 的 case 结构一致）：
    /// 1. 设置关闭 / abort 消息（且 `skip_aborted_check`）→ 不压缩；
    /// 2. 消息早于最近一次压缩边界 → 不压缩（旧消息不反复触发）；
    /// 3. 上下文溢出（显式 `StopReason::Error` + overflow，或 usage 匹配投影的隐式溢出）
    ///    与可恢复截断（`Length`）：compact-and-retry 只尝试一次
    ///    （`overflow_recovery_attempted`），重试前用 `omit_recovery_attempt` 把失败消息
    ///    从上下文中省略；
    /// 4. 否则走阈值判定：有 context_edit 时用投影估算，usage 缺失/错误时回退到消息
    ///    估算（且晚于压缩时间才估算），否则用 usage 里的直接 token 数。
    pub(super) async fn check_compaction(
        &self,
        assistant_message: &AssistantMessage,
        skip_aborted_check: bool,
    ) -> Result<bool, AgentSessionError> {
        let message_model = self.model_for_message(assistant_message);
        let fallback_model = self.current_model();
        let settings = self.compaction_settings(message_model.as_ref().or(fallback_model.as_ref()));
        if !settings.enabled || assistant_message.stop_reason == StopReason::ToolUse {
            return Ok(false);
        }
        if skip_aborted_check && assistant_message.stop_reason == StopReason::Aborted {
            return Ok(false);
        }
        let same_model = message_model.is_some();
        let context_window = message_model
            .as_ref()
            .or(fallback_model.as_ref())
            .and_then(|model| model.context_window)
            .unwrap_or(0);

        // 早于最近压缩边界的 assistant 消息不再触发压缩。
        let early_branch = self.branch();
        let compaction_entry =
            kiana_session_core::session_manager::get_latest_compaction_entry(&early_branch);
        let mut boundary_timestamp: Option<i64> = compaction_entry.as_ref().map(|entry| {
            kiana_ai::model_catalog::js_date_parse(&entry.timestamp).unwrap_or(f64::NAN) as i64
        });
        self.refresh_work_scope().await;
        let current_projection = self.projection();
        let applied_scope = self
            .resolve_scope_sync(&current_projection)
            .ok()
            .filter(|scope| scope.status.is_filtered());
        if boundary_timestamp.is_none()
            && let Some(scope) = &applied_scope
        {
            // P2-A：Applied 作用域的压缩边界是 checkpoint（custom entry），不是 Compaction。
            boundary_timestamp = scope
                .latest_checkpoint(&early_branch, &self.session_id())
                .map(|(_, checkpoint)| checkpoint.created_at_ms as i64);
        }
        let assistant_is_from_before_compaction =
            boundary_timestamp.is_some_and(|boundary| assistant_message.timestamp <= boundary);
        if assistant_is_from_before_compaction {
            return Ok(false);
        }

        let assistant_agent_message =
            AgentMessage::Standard(Message::Assistant(assistant_message.clone()));
        let assistant_entry_id = self.find_persisted_message_entry_id(&assistant_agent_message);
        if let Some(scope) = &applied_scope
            && let Some(entry_id) = &assistant_entry_id
            && !scope.included_entry_ids.iter().any(|id| id == entry_id)
        {
            // 属于其他 Work 或已被当前 Work checkpoint 覆盖的历史回复，不得触发当前 Work 压缩。
            return Ok(false);
        }
        let assistant_is_projected = assistant_entry_id.as_ref().is_none_or(|entry_id| {
            current_projection.entries.iter().any(|entry| {
                entry.source_entry.id() == entry_id
                    && entry
                        .messages
                        .iter()
                        .any(|message| message.role() == "assistant")
            })
        });
        let branch = self.branch();
        let assistant_index = assistant_entry_id
            .as_ref()
            .and_then(|entry_id| branch.iter().position(|entry| entry.id() == entry_id));
        let entries_after_assistant: &[SessionEntry] = match assistant_index {
            Some(index) => &branch[index + 1..],
            None => &[],
        };
        let has_post_assistant_context_edit = entries_after_assistant
            .iter()
            .any(|entry| entry.kind() == "context_edit");
        let latest_assistant_edit = entries_after_assistant
            .iter()
            .filter_map(|entry| match entry {
                SessionEntry::ContextEdit(edit)
                    if Some(&edit.target_id) == assistant_entry_id.as_ref() =>
                {
                    Some(edit)
                }
                _ => None,
            })
            .next_back();
        let assistant_retained_for_explicit_recovery = assistant_entry_id.is_none()
            || (!entries_after_assistant
                .iter()
                .any(|entry| entry.kind() == "compaction")
                && latest_assistant_edit.is_none_or(|edit| edit.replacement.is_some()));
        let assistant_usage_matches_projection =
            assistant_is_projected && !has_post_assistant_context_edit;
        let explicit_overflow = assistant_message.stop_reason == StopReason::Error
            && is_context_overflow(assistant_message, Some(context_window));
        let context_overflow = same_model
            && ((explicit_overflow && assistant_retained_for_explicit_recovery)
                || (assistant_usage_matches_projection
                    && is_context_overflow(assistant_message, Some(context_window))));
        let recoverable_length = same_model
            && assistant_is_projected
            && message_model.as_ref().is_some_and(|model| {
                is_recoverable_length(assistant_message, model.max_tokens.unwrap_or(0) as i64)
            });
        if context_overflow || recoverable_length {
            let will_retry = assistant_message.stop_reason != StopReason::Stop;
            if !will_retry {
                return Ok(self
                    .run_auto_compaction(CompactionReason::Overflow, false)
                    .await);
            }
            if self.overflow_recovery_attempted.load(Ordering::SeqCst) {
                let error_message = if context_overflow {
                    "Context overflow recovery failed after one compact-and-retry attempt. Try reducing context or switching to a larger-context model.".to_string()
                } else {
                    "Truncated response recovery failed after one compact-and-retry attempt."
                        .to_string()
                };
                self.emit(AgentSessionEvent::CompactionEnd {
                    reason: CompactionReason::Overflow,
                    result: None,
                    aborted: false,
                    will_retry: false,
                    error_message: Some(error_message.clone()),
                });
                self.emit_session_compact_failed(SessionCompactFailedEvent {
                    event_type: SessionCompactFailedEventType::SessionCompactFailed,
                    reason: CompactionReason::Overflow,
                    error_message: Some(error_message),
                    aborted: false,
                    will_retry: false,
                    from_extension: false,
                })
                .await;
                return Ok(false);
            }
            self.overflow_recovery_attempted
                .store(true, Ordering::SeqCst);
            self.omit_recovery_attempt(assistant_message)?;
            let retry = self
                .run_auto_compaction(CompactionReason::Overflow, will_retry)
                .await;
            if retry {
                *lock(&self.failed_response) = Some(assistant_message.clone());
            }
            return Ok(retry);
        }

        // Case 3：阈值压缩，不重试。
        // Applied 作用域下必须按当前 Work 的投影估算，禁止用全分支 projection 让其他
        // Work 的消息或 context_edit 推高当前 Work 的阈值。
        let projection = current_projection;
        let has_context_edits = projection
            .entries
            .iter()
            .any(|entry| entry.source_entry.kind() == "context_edit");
        let direct_context_tokens = calculate_context_tokens(&assistant_message.usage);
        let context_tokens = if let Some(scope) = &applied_scope {
            if has_context_edits
                || !assistant_is_projected
                || assistant_message.stop_reason == StopReason::Error
                || direct_context_tokens == 0
            {
                self.scoped_token_count(scope, &branch)
            } else {
                direct_context_tokens
            }
        } else if has_context_edits || !assistant_is_projected {
            estimate_projected_context_tokens(&projection, &branch).tokens
        } else if assistant_message.stop_reason == StopReason::Error || direct_context_tokens == 0 {
            let messages = self.agent.messages();
            let estimate = estimate_context_tokens(&messages);
            if let Some(last_usage_index) = estimate.last_usage_index
                && let Some(compaction_entry) = &compaction_entry
                && let Some(AgentMessage::Standard(Message::Assistant(usage_message))) =
                    messages.get(last_usage_index)
            {
                let compaction_time =
                    kiana_ai::model_catalog::js_date_parse(&compaction_entry.timestamp)
                        .unwrap_or(f64::NAN);
                if usage_message.timestamp as f64 <= compaction_time {
                    return Ok(false);
                }
            }
            estimate.tokens
        } else {
            direct_context_tokens
        };
        if should_compact(context_tokens, context_window, &settings) {
            return Ok(self
                .run_auto_compaction(CompactionReason::Threshold, false)
                .await);
        }
        Ok(false)
    }

    /// 自动压缩（阈值/溢出触发）的完整编排：prepare → `session_before_compact` 扩展事件
    /// （可取消或自带结果）→ 默认压缩或扩展压缩 → 落盘 → `session_compact` / `CompactionEnd`
    /// → 失败时 `session_compact_failed`。`auto_compaction_abort` 只登记本次的令牌，
    /// finally 按指针比较清除，避免误清并发的另一次压缩。返回“是否要求重试/继续”。
    pub(super) async fn run_auto_compaction(
        &self,
        reason: CompactionReason,
        will_retry: bool,
    ) -> bool {
        self.run_auto_compaction_for(reason, will_retry, self.limits_model().as_ref())
            .await
    }

    // The router may have selected a different window for the next turn.
    // Its retention budget applies to preparation, even if the summary
    // itself will be routed separately by summarization_request_auth.
    pub(super) async fn run_auto_compaction_for(
        &self,
        reason: CompactionReason,
        will_retry: bool,
        target: Option<&Model>,
    ) -> bool {
        let model = self.current_model();
        let settings = self.compaction_settings(target.or(model.as_ref()));
        let window = target.and_then(|m| m.context_window).unwrap_or_default();
        let mut abort_token: Option<Arc<CancellationToken>> = None;
        let mut started = false;
        let mut from_extension = false;
        let mut cancelled_by_extension = false;
        let compaction_started = std::time::Instant::now();
        let result: Result<bool, AgentSessionError> = async {
            let Some(model) = model else {
                return Ok(false);
            };
            let path_entries = self.branch();
            // P2-A：先解析作用域。Applied 下摘要只覆盖当前 Work 的视图，写 checkpoint；
            // 解析失败说明会话已不应继续压缩（fail-closed，不写全局条目）。
            self.refresh_work_scope().await;
            let applied_scope = match self.resolve_scope_sync(&self.projection()) {
                Ok(scope) if scope.status.is_filtered() => Some(scope),
                Ok(_) => None,
                Err(error) => return Err(AgentSessionError::ContextScope(error)),
            };
            // 第 6 周门控：同一历史刚 no-op / 冷却中时不再付摘要成本。
            let history_snapshot = CompactionHistorySnapshot::capture(&path_entries)
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            let history_hash = history_snapshot.hash();
            let gate_decision = self
                .compaction_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .check(history_hash, std::time::Instant::now());
            if !gate_decision.should_attempt() {
                return Ok(false);
            }
            // 第 6 周：压缩前先做 tool-result pruning（纯函数，未提交前不改变历史）。
            // P2-A：Applied 作用域跳过全局 prune（context_edit 会影响其它 Work 的视图），
            // 摘要输入只含 baseline + 当前 Work。
            let prune_config = self.plan_prune_config();
            let work_input = applied_scope
                .as_ref()
                .map(|scope| self.work_compaction_input(&path_entries, scope));
            let (pruned, preparation) = compaction_budget::prepare_history(
                &path_entries,work_input.as_ref(),&settings,&prune_config);
            let prior_covered = work_input
                .as_ref()
                .map(|(_, covered, _)| covered.clone())
                .unwrap_or_default();
            let Some(preparation) = preparation else {
                self.compaction_gate
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .record(
                        history_hash,
                        AttemptOutcome::NoOp,
                        std::time::Instant::now(),
                    );
                self.emit(AgentSessionEvent::CompactionEnd {
                    reason,result:None,aborted:false,will_retry:false,
                    error_message:Some("上下文快满了，建议 /compact 或换更大窗口的模型。".into()),
                });
                return Ok(false);
            };
            if matches!(reason, CompactionReason::Threshold)
                && compaction_budget::negligible_followup(&preparation, window)
            {
                return Ok(false);
            }
            // 压缩前快照文件读取状态；成功后用同一份快照恢复 read gate。
            let read_state = Arc::clone(&self.read_state);
            let raw_snapshots = tokio::task::spawn_blocking(move || read_state.snapshots(5))
                .await
                .unwrap_or_default();
            // CTX-02：Work 作用域压缩只能恢复本作用域工具调用触碰过的文件。
            let include_ids = work_input.as_ref().map(|(_, _, include)| include);
            let read_snapshots = match include_ids {
                Some(include) => filter_snapshots_to_entries(
                    raw_snapshots,
                    &path_entries,
                    include,
                    &self.cwd,
                ),
                None => raw_snapshots,
            };
            let recovery_entries = scoped_recovery_entries(&path_entries, include_ids);
            // plan 是会话级状态，无法证明属于当前 Work；Work 作用域下只保留元数据，
            // 不把正文跨 Work 注入。
            let recovery_plan = self.recovery_plan_for(applied_scope.as_ref(), &path_entries);
            let summary_start = self.with_session(HistorySnapshot::capture);
            // PreCompact：自动压缩被 deny 时跳过本次（不报错、不改变历史）。
            let mut hook_instructions: Option<String> = None;
            if let Some(outcome) = self.pre_compact_hook("auto", None).await {
                if outcome.is_denied() {
                    return Ok(false);
                }
                // `continue: false`：取消本次自动压缩，并终止当前 run（压缩属于 run 的
                // 一部分时不能只静默跳过）。
                if !outcome.continue_execution {
                    self.agent_run_abort_requested.store(true, Ordering::SeqCst);
                    return Ok(false);
                }
                hook_instructions = outcome.additional_context_xml().map(|context| {
                    format!("<hook-context>{context}</hook-context>")
                });
            }
            let token = Arc::new(CancellationToken::new());
            abort_token = Some(Arc::clone(&token));
            *lock(&self.auto_compaction_abort) = Some(Arc::clone(&token));
            started = true;
            self.emit(AgentSessionEvent::CompactionStart { reason });
            if token.is_cancelled() {
                return Err(AgentSessionError::CompactionCancelled);
            }

            let mut extension_compaction: Option<CompactionResult> = None;
            if let Some(runner) = self.runner()
                && runner.has_handlers("session_before_compact") {
                    let emit_result = runner
                        .emit(ExtensionEvent::Session(SessionEvent::BeforeCompact(
                            kiana_ext_api::events::SessionBeforeCompactEvent {
                                event_type: kiana_ext_api::events::SessionBeforeCompactEventType::SessionBeforeCompact,
                                preparation: preparation.clone(),
                                branch_entries: path_entries.clone(),
                                custom_instructions: hook_instructions.clone(),
                                reason,
                                will_retry,
                                signal: (*token).clone(),
                            },
                        )))
                        .await;
                    if let Ok(Some(ExtensionEventResult::SessionBeforeCompact(result))) = emit_result {
                        if result.cancel == Some(true) {
                            cancelled_by_extension = true;
                            return Err(AgentSessionError::CompactionCancelled);
                        }
                        if let Some(compaction) = result.compaction {
                            extension_compaction = Some(compaction);
                            from_extension = true;
                        }
                    }
                }
            if token.is_cancelled() {
                return Err(AgentSessionError::CompactionCancelled);
            }
            let mut compaction = match extension_compaction {
                Some(compaction) => compaction,
                None => {
                    // 自动压缩（阈值/溢出）失败时保留既有语义：不提交、不重试，由
                    // `compaction_end` / `session_compact_failed` 通知调用方；确定性
                    // fallback 只用于用户显式发起的紧凑压缩（见 `Core::compact`）。
                    let result = self
                        .run_default_compaction(
                            &preparation,
                            &model,
                            hook_instructions.clone(),
                            (*token).clone(),
                            reason,
                        )
                        .await;
                    if result.is_err() {
                        self.compaction_gate
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .record(
                                history_hash,
                                AttemptOutcome::Failed,
                                std::time::Instant::now(),
                            );
                    }
                    result?
                }
            };
            if token.is_cancelled() {
                return Err(AgentSessionError::CompactionCancelled);
            }
            let retained = compaction_budget::retain_and_archive(
                &self.projection(), work_input.as_ref(), &mut compaction, from_extension,
                settings.keep_recent_tokens, &prune_config,
            )?;
            // all-or-nothing：摘要成功后校验“摘要期间”历史未被并发修改，再把 prune 的
            // context_edit 与 compaction 条目作为一个事务提交；任一步失败回滚内存。
            let commit_result =
                self.with_session_mut(|manager| -> Result<Option<String>, AgentSessionError> {
                    if !summary_start.matches(manager) {
                        return Err(AgentSessionError::other(
                            "session history changed while compaction was in progress; refusing to commit",
                        ));
                    }
                    let mut transaction = CommitTransaction::begin(manager);
                    if pruned.applied {
                        for record in &pruned.pruned {
                            match manager.append_context_edit(
                                &record.entry_id,
                                Some(ContextEditReplacement {
                                    content: JsonValue::String(record.notice.clone()),
                                }),
                            ) {
                                Ok(edit_id) => transaction.record(&edit_id),
                                Err(error) => {
                                    transaction.rollback(manager);
                                    return Err(AgentSessionError::other(error.to_string()));
                                }
                            }
                        }
                    }
                    // 快照必须在 context_edit 之后重新捕获，才能通过提交时的并发校验。
                    let after_edits = HistorySnapshot::capture(manager);
                    if let Some(scope) = applied_scope.as_ref() {
                        let (work_id, work_uid) = scope.checkpoint_identity(manager.get_session_id());
                        let checkpoint = crate::work_context::WorkContextCheckpoint {
                            work_uid,
                            work_id: work_id
                                .map(|work_id| work_id.0.to_string())
                                .unwrap_or_default(),
                            summary: compaction.summary.clone(),
                            covered_entry_ids: checkpoint_covered_ids(
                                &scope.included_entry_ids,
                                &compaction.first_kept_entry_id,
                                &prior_covered, &retained,
                            ),
                            created_at_ms: now_ms().max(0) as u64,
                            policy_version: crate::work_context::WORK_CONTEXT_POLICY_VERSION,
                        };
                        let data = match self.bind_work_checkpoint(manager, &checkpoint) {
                            Ok(data) => data,
                            Err(error) => {
                                transaction.rollback(manager);
                                return Err(error);
                            }
                        };
                        match append_work_checkpoint_transactional(
                            manager,
                            &after_edits,
                            crate::work_context::WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE,
                            data,
                        ) {
                            Ok(id) => {
                                transaction.record(&id);
                                Ok(Some(id))
                            }
                            Err(error) => {
                                transaction.rollback(manager);
                                Err(AgentSessionError::other(error.to_string()))
                            }
                        }
                    } else {
                        match append_compaction_transactional(
                            manager,
                            &after_edits,
                            &compaction.summary,
                            Some(&compaction.first_kept_entry_id),
                            compaction.tokens_before as f64,
                            compaction.details.clone(),
                            Some(from_extension),
                            compaction.usage.clone(),
                        ) {
                            Ok(id) => {
                                transaction.record(&id);
                                Ok(None)
                            }
                            Err(error) => {
                                transaction.rollback(manager);
                                Err(AgentSessionError::other(error.to_string()))
                            }
                        }
                    }
                });
            let checkpoint_entry_id = commit_result?;
            self.refresh_finalized_context();
            self.refresh_after_compaction();
            // 压缩把部分 read 结果移出 live history：先整表失效，再用压缩前快照恢复
            // （指纹不一致/文件缺失只跳过该文件，不阻塞压缩）。
            self.read_state.clear();
            // 快照恢复可能要对大文件做流式指纹校验，放到 blocking 线程，避免阻塞会话。
            let read_state = Arc::clone(&self.read_state);
            let snapshots = read_snapshots.clone();
            let _ = tokio::task::spawn_blocking(move || {
                for snapshot in &snapshots {
                    let _ = read_state.restore_snapshot(snapshot);
                }
            })
            .await;
            // 恢复文件/技能/plan/增量作为 hidden context 注入下一次请求；不是 tool result。
            let attachment = build_recovery_attachment(
                &RecoveryInput {
                    files: read_snapshots.clone(),
                    skills: collect_called_skills(&recovery_entries, 20),
                    plan: recovery_plan,
                    deltas: collect_context_deltas(&recovery_entries),
                },
                &RecoveryBudget::default(),
            );
            *lock(&self.pending_recovery_attachment) =
                (!attachment.text.trim().is_empty()).then_some(PendingRecoveryAttachment {
                    text: attachment.text,
                    work_id: applied_scope.as_ref().and_then(|scope| scope.work_id),
                    work_uid: applied_scope
                        .as_ref()
                        .and_then(|scope| scope.work_uid.clone()),
                });
            self.compaction_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .record(
                    history_hash,
                    AttemptOutcome::Succeeded,
                    std::time::Instant::now(),
                );
            self.post_compact_hook("auto", hook_instructions.as_deref())
                .await;
            let estimated_tokens_after = self.estimate_messages_tokens();
            let _ = self
                .telemetry
                .record_compaction(&CompactionRecord {
                    trigger: match reason {
                        CompactionReason::Manual => "manual",
                        CompactionReason::Overflow => "overflow",
                        CompactionReason::Threshold => "auto",
                    }
                    .to_string(),
                    duration_ms: compaction_started.elapsed().as_secs_f64() * 1_000.0,
                    input_tokens: compaction.tokens_before,
                    output_tokens: estimated_tokens_after,
                    outcome: "ok".to_string(),
                })
                .await;
            // TS 重新扫描全部条目，取第一条摘要相同的压缩条目（可能不是刚追加的这条）。
            // P2-A：Applied 作用域持久化的是 checkpoint；事件携带同 id 的快照条目。
            let saved = match checkpoint_entry_id.as_deref() {
                Some(id) => Some(checkpoint_event_entry(id, &compaction, from_extension)),
                None => self.first_compaction_entry_by_summary(&compaction.summary),
            };
            if let Some(entry) = saved
                && let Some(runner) = self.runner() {
                    let _ = runner
                        .emit(ExtensionEvent::Session(SessionEvent::Compact(SessionCompactEvent {
                            event_type: SessionCompactEventType::SessionCompact,
                            compaction_entry: entry,
                            from_extension,
                            reason,
                            will_retry,
                            work_checkpoint_entry_id: checkpoint_entry_id.clone(),
                        })))
                        .await;
                }
            let result = CompactionResult {
                estimated_tokens_after: Some(estimated_tokens_after),
                ..compaction
            };
            self.emit(AgentSessionEvent::CompactionEnd {
                reason,
                result: Some(result),
                aborted: false,
                will_retry,
                error_message: None,
            });
            if will_retry {
                return Ok(true);
            }
            Ok(self.agent.has_queued_messages())
        }
        .await;
        let result_value = match result {
            Ok(value) => value,
            Err(error) => {
                let aborted = abort_token
                    .as_ref()
                    .is_some_and(|token| token.is_cancelled())
                    || cancelled_by_extension;
                if started {
                    let message = if matches!(error, AgentSessionError::CompactionCancelled) {
                        "Compaction cancelled".to_string()
                    } else {
                        error.to_string()
                    };
                    let error_message = if aborted {
                        None
                    } else if reason == CompactionReason::Overflow {
                        Some(format!("Context overflow recovery failed: {message}"))
                    } else {
                        Some(format!("Auto-compaction failed: {message}"))
                    };
                    self.emit(AgentSessionEvent::CompactionEnd {
                        reason,
                        result: None,
                        aborted,
                        will_retry: false,
                        error_message: error_message.clone(),
                    });
                    self.emit_session_compact_failed(SessionCompactFailedEvent {
                        event_type: SessionCompactFailedEventType::SessionCompactFailed,
                        reason,
                        error_message,
                        aborted,
                        will_retry: false,
                        from_extension,
                    })
                    .await;
                }
                false
            }
        };
        // TS 的 `finally`：只清除本次压缩的 controller，并唤醒 idle 等待者。
        {
            let mut slot = lock(&self.auto_compaction_abort);
            let should_clear = match (&*slot, &abort_token) {
                (Some(current), Some(token)) => Arc::ptr_eq(current, token),
                _ => false,
            };
            if should_clear {
                *slot = None;
            }
        }
        self.resolve_idle_wait_if_idle();
        result_value
    }

    /// `_omitRecoveryAttempt`：把溢出/截断的 assistant 消息及其同轮 toolResult 从上下文
    /// 中省略（追加 `target_id → null` 的 context_edit 条目）。消息仍在 agent state 里
    /// 但找不到来源条目时返回 [`AgentSessionError::RecoveryOmissionUnresolved`]
    /// （TS 同名异常）。
    fn omit_recovery_attempt(&self, message: &AssistantMessage) -> Result<(), AgentSessionError> {
        let tool_call_ids: HashSet<String> = message
            .content
            .iter()
            .filter_map(|block| match block {
                AssistantContentBlock::ToolCall(call) => Some(call.id.clone()),
                _ => None,
            })
            .collect();
        let message = AgentMessage::Standard(Message::Assistant(message.clone()));
        let entry_id = self.find_persisted_message_entry_id(&message);
        let messages = self.agent.messages();
        let index = messages.iter().position(|candidate| {
            message_key(candidate) == message_key(&message)
                || entry_id.as_ref().is_some_and(|entry_id| {
                    lock(&self.entry_ids_by_message)
                        .get(&message_key(candidate))
                        .is_some_and(|candidate_id| candidate_id == entry_id)
                })
        });
        let mut tool_results: Vec<AgentMessage> = Vec::new();
        if let Some(index) = index {
            for candidate in messages.iter().skip(index + 1) {
                if candidate.role() == "assistant" {
                    break;
                }
                if let AgentMessage::Standard(Message::ToolResult(result)) = candidate
                    && tool_call_ids.contains(&result.tool_call_id)
                {
                    tool_results.push(candidate.clone());
                }
            }
        }
        let mut targets = vec![message];
        targets.extend(tool_results);
        let target_ids: Vec<Option<String>> = targets
            .iter()
            .map(|target| self.find_persisted_message_entry_id(target))
            .collect();
        let unresolved = targets.iter().zip(target_ids.iter()).any(|(target, id)| {
            id.is_none()
                && messages
                    .iter()
                    .any(|candidate| message_key(candidate) == message_key(target))
        });
        if unresolved {
            return Err(AgentSessionError::RecoveryOmissionUnresolved);
        }
        self.omit_context_entries(target_ids.into_iter().flatten())
    }

    pub(super) fn omit_context_entries(
        &self,
        target_ids: impl IntoIterator<Item = String>,
    ) -> Result<(), AgentSessionError> {
        for target_id in target_ids {
            // TS 让 `appendContextEdit` 的异常直接冒出；持久化失败后继续用超限上下文
            // 重试只会无限重复同一个溢出。
            let edit_id = self
                .with_session_mut(|manager| manager.append_context_edit(&target_id, None))
                .map_err(|error| AgentSessionError::Other(error.to_string()))?;
            if let Some(entry) = self.with_session(|manager| manager.get_entry(&edit_id).cloned()) {
                self.emit(AgentSessionEvent::EntryAppended { entry });
            }
        }
        self.refresh_finalized_context();
        Ok(())
    }

    // -- 自动重试 -----------------------------------------------------------
    pub(super) fn finish_cancelled_retry(&self) {
        let attempt = self.reset_retry_budget();
        if attempt == 0 {
            return;
        }
        self.emit(AgentSessionEvent::AutoRetryEnd {
            success: false,
            attempt,
            final_error: Some("Retry cancelled".to_string()),
        });
    }
    pub(super) fn reset_retry_budget(&self) -> u64 {
        self.retry_attempt.swap(0, Ordering::SeqCst)
    }
    /// 自动重试的前置：检查设置与上限，按指数退避算出延迟并发出 `auto_retry_start`；
    /// 退避期间可被 `abort_retry` 取消（取消时发 `auto_retry_end(success=false)`）。
    pub(super) async fn prepare_retry(
        &self,
        message: &AssistantMessage,
    ) -> Result<bool, AgentSessionError> {
        let settings = self.settings_manager.get_retry_settings();
        if !settings.enabled {
            return Ok(false);
        }
        let attempt = self.retry_attempt.fetch_add(1, Ordering::SeqCst) + 1;
        if attempt as f64 > settings.max_retries {
            self.retry_attempt.fetch_sub(1, Ordering::SeqCst);
            return Ok(false);
        }
        let delay_ms = retry_delay_ms_js(
            settings.base_delay_ms,
            Some(settings.max_agent_delay_ms),
            attempt as f64,
        ) as u64;
        let error_message = message.error_message.clone().filter(|m| !m.is_empty());
        let error_message = error_message.unwrap_or_else(|| "Unknown error".to_string());
        self.telemetry
            .record_retry_event(&kiana_telemetry::error_class::RetryEvent {
                attempt: attempt as u32,
                reason: kiana_telemetry::error_class::classify_error(None, &error_message)
                    .to_string(),
                delay_ms,
                model_switched: false,
            });
        self.emit(AgentSessionEvent::AutoRetryStart {
            attempt,
            max_attempts: settings.max_retries.max(0.0) as u64,
            delay_ms,
            error_message,
        });
        // TS 不捕获：无法持久化恢复省略时错误直接冒泡出 prompt()，且不发出取消事件。
        self.omit_recovery_attempt(message)?;
        let token = CancellationToken::new();
        *lock(&self.retry_abort) = Some(token.clone());
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            token.cancel();
        }
        let cancelled = tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(delay_ms)) => false,
            _ = token.cancelled() => true,
        };
        *lock(&self.retry_abort) = None;
        if cancelled {
            self.finish_cancelled_retry();
            return Ok(false);
        }
        Ok(true)
    }

    pub(super) fn abort_retry(&self) {
        if let Some(token) = lock(&self.retry_abort).as_ref() {
            token.cancel();
        }
    }

    pub(super) fn is_retrying(&self) -> bool {
        lock(&self.retry_abort).is_some()
    }
}

/// `prepareRequest` 用到的认证结果。
struct RequestAuth {
    model: Model,
    api_key: Option<String>,
    headers: Option<ProviderHeaders>,
    env: Option<ProviderEnv>,
}

/// 摘要请求认证。
pub(super) struct SummarizationAuth {
    pub(super) model: Model,
    pub(super) api_key: Option<String>,
    pub(super) headers: Option<ProviderHeaders>,
    pub(super) env: Option<ProviderEnv>,
    pub(super) thinking_level: ModelThinkingLevel,
}
