//! 提供模型选择、上下文容量检查和 prepareRequest 请求投影。
//! 会话运行在向模型发送请求前使用这些方法准备上下文。

use super::*;
use fallback_models::{FallbackChain, SignatureBlocks, is_overload_error, strip_signature_blocks};

impl SignatureBlocks for AgentMessage {
    fn strip_signature_blocks(&mut self) -> usize {
        if let AgentMessage::Standard(message) = self {
            return message.strip_signature_blocks();
        }
        // Legacy transcripts may preserve provider-native assistant blocks as raw messages.
        if let AgentMessage::Custom(message) = self
            && message.get("role").and_then(JsonValue::as_str) == Some("assistant")
            && let Some(blocks) = message.get_mut("content").and_then(JsonValue::as_array_mut)
        {
            let original = blocks.len();
            blocks.retain(|block| {
                !matches!(
                    block.get("type").and_then(JsonValue::as_str),
                    Some("thinking" | "redacted_thinking" | "connector_text")
                )
            });
            return original - blocks.len();
        }
        0
    }
}

impl Core {
    // -- 模型辅助 -----------------------------------------------------------

    pub(super) fn current_model(&self) -> Option<Model> {
        self.agent.state().model
    }

    pub(super) fn fast_mode_model(&self) -> Option<Model> {
        let fallback = lock(&self.fallback_turn).model.clone();
        fallback.or_else(|| self.limits_model())
    }

    pub(super) fn prepare_fast_mode_request(
        &self,
        model: &Model,
        options: &mut kiana_ai::types::SimpleStreamOptions,
    ) -> Option<Arc<Mutex<Option<kiana_ai::types::ProviderResponse>>>> {
        let effective = lock(&self.fast_mode).is_effective_for(model);
        set_fast_mode_request_option(options, effective);
        let request = effective.then(|| fast_mode::FastModeRequest {
            model: model.clone(),
            response: Arc::new(Mutex::new(None)),
        });
        let response = request
            .as_ref()
            .map(|request| Arc::clone(&request.response));
        *lock(&self.last_fast_mode_request) = request;
        response
    }

    pub(super) fn routed_model(&self) -> Option<RoutedModel> {
        let model = self.current_model()?;
        if !is_virtual_model(&model) {
            return None;
        }
        let latest = find_latest_response(&self.agent.messages())?;
        let physical = self
            .model_runtime
            .get_physical_model(&latest.provider, &latest.model)?;
        Some(RoutedModel {
            model: physical,
            thinking_level: latest.thinking_level,
        })
    }

    pub(super) fn limits_model(&self) -> Option<Model> {
        self.routed_model()
            .map(|result| result.model)
            .or_else(|| self.current_model())
    }

    /// 当前 assistant 消息所属的模型（虚拟选择下是产生它的物理模型）。
    pub(super) fn model_for_message(&self, message: &AssistantMessage) -> Option<Model> {
        if let Some(model) = lock(&self.fallback_turn).model.as_ref()
            && model.provider == message.provider
            && model.id == message.model
        {
            return Some(model.clone());
        }
        let model = self.current_model()?;
        if is_virtual_model(&model) {
            return self
                .model_runtime
                .get_physical_model(&message.provider, &message.model);
        }
        if model.provider == message.provider && model.id == message.model {
            Some(model)
        } else {
            None
        }
    }

    /// 在分支隐含另一个选择时把当前选择记到分支上。
    ///
    /// TS 的 `_recordSelection()` 同步写会话文件，失败会 reject `_startRun`。
    pub(super) fn record_selection(&self) -> Result<(), AgentSessionError> {
        let Some(model) = self.current_model() else {
            return Ok(());
        };
        let recorded = {
            let runtime = self.model_runtime.clone();
            get_branch_selection(&self.branch(), &move |provider: &str, model_id: &str| {
                runtime.get_model(provider, model_id)
            })
        };
        let Some(recorded) = recorded else {
            return Ok(());
        };
        if recorded.provider == model.provider && recorded.model_id == model.id {
            return Ok(());
        }
        let recorded_model = self
            .model_runtime
            .get_model(&recorded.provider, &recorded.model_id);
        if !is_virtual_model(&model) && !recorded_model.as_ref().is_some_and(is_virtual_model) {
            return Ok(());
        }
        self.with_session_mut(|manager| manager.append_model_change(&model.provider, &model.id))
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        Ok(())
    }

    fn exceeds_compaction_threshold(&self, model: &Model, projection: &SessionProjection) -> bool {
        let context_window = model.context_window.unwrap_or(0);
        if context_window == 0 {
            return false;
        }
        let settings = self.compaction_settings(Some(model));
        let branch = self.branch();
        // Applied 下按当前 Work 的视图估算：其它 Work 的片段不会推高阈值。
        let tokens = match self.resolve_scope_sync(projection) {
            Ok(scope) if scope.status == crate::work_context::ScopeStatus::Applied => {
                estimate_context_tokens(&scope.messages).tokens
            }
            _ => estimate_projected_context_tokens(projection, &branch).tokens,
        };
        should_compact(tokens, context_window, &settings)
    }

    pub(super) fn compaction_settings(&self, model: Option<&Model>) -> CompactionSettings {
        let resolved = self
            .settings_manager
            .get_compaction_settings(model.map(CompactionModelRef::from_model));
        match resolved {
            Ok(settings) => CompactionSettings {
                enabled: settings.enabled,
                reserve_tokens: settings.reserve_tokens as u64,
                keep_recent_tokens: settings.keep_recent_tokens as u64,
            },
            Err(_) => CompactionSettings::default(),
        }
    }

    pub(super) fn is_retryable_error(&self, message: &AssistantMessage) -> bool {
        if message.stop_reason == StopReason::Error
            && is_overload_error(message.error_message.as_deref())
        {
            return true;
        }
        let context_window = self
            .model_for_message(message)
            .or_else(|| self.current_model())
            .and_then(|model| model.context_window)
            .unwrap_or(0);
        assistant_error_is_retryable(message, context_window)
    }

    /// 把压缩后的 hidden context 注入本次请求副本。
    ///
    /// 只对请求副本生效（不持久化、不是 tool result）；如果加上附件后估算超过模型窗口，
    /// 直接丢弃附件——恢复信息是增强，不应把本来能发的请求推成 overflow。
    fn attach_recovery_context(
        &self,
        context: &mut AgentContext,
        model: &Model,
        current_work: Option<crate::subagent::WorkId>,
        current_work_uid: Option<&str>,
    ) {
        let Some(attachment) = lock(&self.pending_recovery_attachment).take() else {
            return;
        };
        // CTX-02：恢复附件只属于生成它的 Work。`work_uid` 双方都存在时必须相等；
        // 任一方缺失时退回数字 id；无 Work 归属的附件只进入无 Work 的请求。
        let matches = match (attachment.work_id, current_work) {
            (None, None) => true,
            (Some(left), Some(right)) => {
                left == right
                    && match (attachment.work_uid.as_deref(), current_work_uid) {
                        (Some(left), Some(right)) => left == right,
                        (Some(_), None) | (None, Some(_)) => false,
                        (None, None) => true,
                    }
            }
            _ => false,
        };
        if !matches {
            return;
        }
        // 脚本化测试 provider 的窗口只驱动阈值判定，不执行 provider 侧预算；注入附件
        // 会改变脚本轨迹的 usage/overflow 判定。真实 provider 才注入。
        if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER {
            return;
        }
        let mut candidate = context.clone();
        // CTX-03：恢复附件包含文件正文、工具输出与技能正文，是低信任参考数据。
        // 它只能以 user 消息进入请求，不能提升为 system 指令。
        candidate
            .messages
            .push(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(attachment.text),
                timestamp: now_ms(),
            })));
        let transcript = transcript_for_context(&candidate);
        if precheck_input_with_defaults(&transcript, model).is_err() {
            return;
        }
        *context = candidate;
    }

    /// 把 hook 的 `additionalContext` 注入本次请求副本。
    ///
    /// 与压缩恢复附件一样只对请求副本生效（不写会话）；每个条目已经由
    /// [`Core::queue_hook_context`] 包好 `<hook-context>` 标签并做过 XML 转义。
    fn attach_hook_contexts(&self, context: &mut AgentContext) {
        for text in self.take_hook_contexts() {
            // CTX-03：hook additionalContext 来自扩展/外部资料，是参考数据，不是
            // 系统指令。标签本身由 queue_hook_context 加上 source/trust 属性。
            context
                .messages
                .push(AgentMessage::Standard(Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text(text),
                    timestamp: now_ms(),
                })));
        }
    }

    /// 请求前输入预检（第 9 周）：估算放不进窗口时先压缩一次，仍放不进则返回 typed
    /// `ContextWindowExceeded`，由流函数入口在下一次 stream 调用时失败（零 provider 请求）。
    /// 请求前输入预检；必要时压缩并**重新应用 Work 作用域**。
    ///
    /// 返回 `(error, refreshed_scope)`：`refreshed_scope` 只在发生压缩后为 `Some`，
    /// 调用方必须用它覆盖 revision 使用的 scoped 元数据。压缩后绝不能把请求副本
    /// 重置为全量 `projection().messages`：那会把其它 Work 的内容注入并让
    /// `ContextRevision` 虚报 `focusApplied=true`（V1.1 审计 F-02）。
    async fn ensure_request_fits_context(
        &self,
        model: &Model,
        context: &mut AgentContext,
    ) -> (
        Option<kiana_ai::AiError>,
        Option<crate::work_context::ScopedProjection>,
    ) {
        // faux provider 的 context_window 只用于驱动会话阈值测试，provider 本身不执行
        // 窗口限制；硬失败会改变脚本化轨迹的语义。非 faux provider（含测试用的独立
        // mock provider）仍然零请求失败。
        if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER {
            return (None, None);
        }
        let transcript = transcript_for_context(context);
        let error = match precheck_input_with_defaults(&transcript, model) {
            Ok(_) => return (None, None),
            Err(error) => error,
        };
        let settings = self.compaction_settings(Some(model));
        if !settings.enabled {
            // 不能把已知超窗的请求发出去：压缩关闭时直接返回 typed 错误。
            return (Some(error.into()), None);
        }
        // 没有任何可压缩内容时同样不能发：保留原历史并把 typed 错误交给流函数入口。
        let branch = self.branch();
        let (_, preparation) = prepare_with_pruning(&branch, &settings, &self.plan_prune_config());
        if preparation.is_none() {
            return (Some(error.into()), None);
        }
        self.run_auto_compaction(CompactionReason::Overflow, false)
            .await;
        let projection = self.projection();
        let refreshed = match self.resolve_scope_sync(&projection) {
            Ok(scoped) => scoped,
            Err(error) => {
                *lock(&self.last_context_error) = Some(error.clone());
                return (Some(error.to_ai_error()), None);
            }
        };
        context.messages = refreshed.messages.clone();
        let transcript = transcript_for_context(context);
        match precheck_input_with_defaults(&transcript, model) {
            Ok(_) => (None, Some(refreshed)),
            Err(error) => (Some(error.into()), Some(refreshed)),
        }
    }

    // -- prepareRequest 投影 -------------------------------------------------

    /// `prepareRequest` 钩子：每次 provider 请求前重建 canonical context 并路由模型。
    /// 非虚拟模型直接透传（先跑前一层 prepare 钩子）；虚拟选择先经 `resolve_model`
    /// 路由到物理模型（路由失败没有钩子错误通道，记入 `pending_stream_error` 由流函数
    /// 包装在下次 stream 调用时抛出），状态变化落盘为 `VIRTUAL_MODEL_STATE_ENTRY` 条目，
    /// 超过压缩阈值时先自动压缩再用新投影重建 context。
    pub(super) async fn prepare_request(
        &self,
        request: kiana_agent_core::types::PrepareRequestContext,
        signal: Option<CancellationToken>,
        previous_prepare: Option<kiana_agent_core::types::PrepareRequestFn>,
    ) -> Option<kiana_agent_core::types::AgentRequestUpdate> {
        self.prepare_request_with_model(request, signal, previous_prepare, Self::current_model)
            .await
    }

    async fn prepare_request_with_model(
        &self,
        request: kiana_agent_core::types::PrepareRequestContext,
        signal: Option<CancellationToken>,
        previous_prepare: Option<kiana_agent_core::types::PrepareRequestFn>,
        current_model: fn(&Self) -> Option<Model>,
    ) -> Option<kiana_agent_core::types::AgentRequestUpdate> {
        lock(&self.last_fast_mode_request).take();
        // P2：本请求必须先通过作用域门禁；失败时零 provider 请求。
        self.refresh_work_scope().await;
        if let Err(error) = self.check_work_scope() {
            self.set_context_error(error);
            return None;
        }
        // 第 6 周：请求前把过旧的聚合 tool result 清成 artifact 占位符（保留 tool pair）。
        self.enforce_aggregate_tool_result_budget();
        let failed = lock(&self.failed_response).take();
        let (fallback_model, report_strip) = {
            let sequence = self.run_sequence.load(Ordering::SeqCst);
            let mut turn = lock(&self.fallback_turn);
            if turn.sequence != Some(sequence) {
                *turn = post_run::FallbackTurn::default();
                turn.sequence = Some(sequence);
                turn.cutoff = self.with_session(|manager| manager.get_leaf_id().map(str::to_owned));
                let references = lock(&self.fallback_models_override)
                    .clone()
                    .unwrap_or_else(|| self.settings_manager.get_fallback_models());
                if !references.is_empty()
                    && let Some(primary) = current_model(self)
                {
                    turn.chain = Some(FallbackChain::new(
                        references,
                        &primary.provider,
                        &primary.id,
                    ));
                }
            }
            // Additional provider calls inside one agent run follow a successful response,
            // while outer retries carry the failed response in `failed_response`.
            if failed.is_none() {
                turn.overloads = 0;
            }
            (turn.model.clone(), std::mem::take(&mut turn.report_strip))
        };
        let prepare = |_context: AgentContext,
                       signal: Option<CancellationToken>,
                       failed: Option<AssistantMessage>| {
            let previous = previous_prepare.clone();
            async move {
                // W-02：显式 active Work 时只投影该 Work 的片段到请求副本；
                // 没有 active Work 时与旧行为逐字节一致。
                let (projection, scoped) = self.scoped_request_projection();
                let canonical_context = AgentContext {
                    messages: scoped.messages.clone(),
                    tools: Some(self.agent.tools()),
                };
                let previous = match &previous {
                    Some(previous) => {
                        previous(
                            kiana_agent_core::types::PrepareRequestContext {
                                context: canonical_context.clone(),
                                model: self.agent.model(),
                                thinking_level: self.agent.thinking_level(),
                            },
                            signal,
                        )
                        .await
                    }
                    None => None,
                };
                let context = previous
                    .as_ref()
                    .and_then(|update| update.context.clone())
                    .unwrap_or(canonical_context);
                let model = previous
                    .as_ref()
                    .and_then(|update| update.model.clone())
                    .or_else(|| current_model(self));
                let thinking_level = previous
                    .as_ref()
                    .and_then(|update| update.thinking_level)
                    .unwrap_or_else(|| self.agent.thinking_level());
                (
                    previous,
                    context,
                    projection,
                    scoped,
                    model,
                    thinking_level,
                    failed,
                )
            }
        };
        let (previous, mut context, projection, mut scoped, model, thinking_level, failed) =
            prepare(request.context, signal.clone(), failed).await;
        let on_fallback = fallback_model.is_some();
        let fast_retry = lock(&self.fast_mode_retry).take();
        let (model, thinking_level) = match fast_retry {
            Some((model, level)) => (model, level.unwrap_or(thinking_level)),
            None => {
                let Some(model) = fallback_model.or(model) else {
                    return previous;
                };
                let thinking_level = if on_fallback {
                    kiana_ai::models::thinking::clamp_thinking_level(&model, thinking_level)
                } else {
                    thinking_level
                };
                (model, thinking_level)
            }
        };
        if !is_virtual_model(&model) {
            // 先做窗口预检/压缩，再附加一次性 hook/recovery/work context：压缩后的
            // 请求副本会重新作用域，若先附加会丢失这些一次性材料。
            let (fit_error, refreshed) =
                self.ensure_request_fits_context(&model, &mut context).await;
            if let Some(refreshed) = refreshed {
                scoped = refreshed;
            }
            if let Some(error) = fit_error {
                *lock(&self.pending_stream_error) = Some(error);
            } else {
                self.attach_hook_contexts(&mut context);
                self.attach_recovery_context(
                    &mut context,
                    &model,
                    scoped.work_id,
                    scoped.work_uid.as_deref(),
                );
                self.attach_pending_memory_overlays(&mut context);
                self.attach_active_work_context(&mut context, scoped.work_id)
                    .await;
            }
            if on_fallback {
                let dropped = strip_signature_blocks(&mut context.messages);
                if report_strip {
                    self.emit(AgentSessionEvent::HookNotification {
                        message: format!("dropped thinking blocks={dropped}"),
                        level: "info".to_owned(),
                        hook_event: "fallback_models".to_owned(),
                    });
                }
            }
            self.record_context_revision(&scoped, &context);
            return Some(kiana_agent_core::types::AgentRequestUpdate {
                context: Some(context),
                model: Some(model),
                thinking_level: Some(thinking_level),
            });
        }

        // 虚拟选择：只为本次请求路由到物理模型。
        let last_response = context
            .messages
            .iter()
            .rposition(|message| message.role() == "assistant");
        let user_turn = context
            .messages
            .iter()
            .skip(last_response.map(|index| index + 1).unwrap_or(0))
            .any(|message| message.role() == "user");
        let state = get_virtual_model_state(&self.branch(), &model.provider, &model.id);
        let route = match self
            .model_runtime
            .resolve_model(
                &model,
                &convert_to_llm(&context.messages),
                ResolveModelOptions {
                    reason: if failed.is_some() {
                        ModelRouteReason::Retry
                    } else if user_turn {
                        ModelRouteReason::User
                    } else {
                        ModelRouteReason::Continuation
                    },
                    thinking_level,
                    signal: signal.as_ref().map(abort_scope_from_token),
                    failed: failed.clone(),
                    state: state.clone(),
                },
            )
            .await
        {
            Ok(route) => route,
            Err(error) => {
                // TS 里路由失败会 reject 整个请求 → run 以错误 assistant 消息结束。
                // Rust 钩子没有错误通道：由流函数包装在下一次 stream 调用时返回该错误。
                *lock(&self.pending_stream_error) = Some(kiana_ai::AiError::new(
                    kiana_ai::AiErrorKind::Other,
                    error.message(),
                ));
                self.record_context_revision(&scoped, &context);
                return Some(kiana_agent_core::types::AgentRequestUpdate {
                    context: Some(context),
                    model: Some(model),
                    thinking_level: Some(thinking_level),
                });
            }
        };
        if route.state.is_some() && route.state != state {
            let data = VirtualModelStateData {
                provider: model.provider.clone(),
                model_id: model.id.clone(),
                state: route.state.clone(),
            };
            let entry_id = self.with_session_mut(|manager| {
                manager.append_custom_entry(
                    VIRTUAL_MODEL_STATE_ENTRY,
                    Some(serde_json::to_value(&data).unwrap_or(serde_json::Value::Null)),
                )
            });
            match entry_id {
                Ok(entry_id) => {
                    if let Some(entry) =
                        self.with_session(|manager| manager.get_entry(&entry_id).cloned())
                    {
                        self.emit(AgentSessionEvent::EntryAppended { entry });
                    }
                }
                // TS 的 `appendCustomEntry` 会抛错并让 prepareRequest 失败；钩子没有错误
                // 通道，记录后由 `_startRun` 在 run 结束时 reject。
                Err(error) => self.record_persistence_error(&error),
            }
        }
        if self.exceeds_compaction_threshold(&route.model, &projection) {
            self.run_auto_compaction(CompactionReason::Threshold, false)
                .await;
            let (_, new_context, _, new_scoped, _, _, _) =
                prepare(context.clone(), signal.clone(), None).await;
            context = new_context;
            scoped = new_scoped;
        }
        let (fit_error, refreshed) = self
            .ensure_request_fits_context(&route.model, &mut context)
            .await;
        if let Some(refreshed) = refreshed {
            scoped = refreshed;
        }
        if let Some(error) = fit_error {
            *lock(&self.pending_stream_error) = Some(error);
        } else {
            self.attach_hook_contexts(&mut context);
            self.attach_recovery_context(
                &mut context,
                &route.model,
                scoped.work_id,
                scoped.work_uid.as_deref(),
            );
            self.attach_pending_memory_overlays(&mut context);
            self.attach_active_work_context(&mut context, scoped.work_id)
                .await;
        }
        self.record_context_revision(&scoped, &context);
        Some(kiana_agent_core::types::AgentRequestUpdate {
            context: Some(context),
            model: Some(route.model),
            thinking_level: Some(route.thinking_level),
        })
    }

    pub(super) async fn compact_before_next_assistant_response(
        &self,
        context: AgentContext,
    ) -> AgentContext {
        let (projection, scoped) = self.scoped_request_projection();
        let model = self.current_model();
        let Some(model) = model else {
            let mut next = AgentContext {
                messages: scoped.messages,
                ..context
            };
            self.attach_pending_memory_overlays(&mut next);
            return next;
        };
        if is_virtual_model(&model) || !self.exceeds_compaction_threshold(&model, &projection) {
            let mut next = AgentContext {
                messages: scoped.messages,
                ..context
            };
            self.attach_pending_memory_overlays(&mut next);
            return next;
        }
        self.run_auto_compaction(CompactionReason::Threshold, false)
            .await;
        // 压缩后重新作用域：不能回退到全量 projection（F-02）。
        let (_, scoped) = self.scoped_request_projection();
        let mut next = AgentContext {
            messages: scoped.messages,
            ..context
        };
        self.attach_pending_memory_overlays(&mut next);
        next
    }
}

pub(crate) fn set_fast_mode_request_option(
    options: &mut kiana_ai::types::SimpleStreamOptions,
    effective: bool,
) {
    if effective {
        options
            .base
            .extra
            .insert("fastMode".into(), JsonValue::Bool(true));
    } else {
        options.base.extra.shift_remove("fastMode");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use kiana_agent_core::types::{AgentRequestUpdate, PrepareRequestContext, PrepareRequestFn};
    use kiana_ai::auth::credential_store::InMemoryCredentialStore;
    use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};

    #[tokio::test]
    async fn request_without_a_model_keeps_queued_hook_context() {
        let dir = tempfile::tempdir().expect("session directory");
        let cwd = dir.path().to_str().expect("UTF-8 directory").to_owned();
        tokio::task::LocalSet::new()
            .run_until(async {
                let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                    credentials: Some(Arc::new(InMemoryCredentialStore::new())),
                    models_path: ModelsPathOption::Disabled,
                    refresh_on_create: Some(false),
                    ..Default::default()
                })
                .await
                .expect("model runtime");
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.clone()),
                    agent_dir: Some(cwd.clone()),
                    model: Some(Model::default()),
                    model_runtime: Some(runtime),
                    settings_manager: Some(SettingsManager::in_memory(Default::default())),
                    session_manager: Some(
                        SessionManager::in_memory(&cwd, None, None).expect("session manager"),
                    ),
                    no_tools: Some(NoTools::All),
                    ..Default::default()
                })
                .await
                .expect("session")
                .session;
                let core = &session.core;
                let hook = "<hook-context>queued hook context</hook-context>";
                lock(&core.pending_hook_contexts).push(hook.to_owned());
                let previous: PrepareRequestFn =
                    Arc::new(|_, _| Box::pin(async { Some(AgentRequestUpdate::default()) }));
                let update = core
                    .prepare_request_with_model(
                        PrepareRequestContext {
                            context: AgentContext::default(),
                            model: core.agent.model(),
                            thinking_level: core.agent.thinking_level(),
                        },
                        None,
                        Some(previous),
                        |_| None,
                    )
                    .await
                    .expect("previous prepare update");
                assert!(update.model.is_none() && update.context.is_none());
                assert_eq!(*lock(&core.pending_hook_contexts), [hook]);
                session.dispose();
            })
            .await;
    }
}
