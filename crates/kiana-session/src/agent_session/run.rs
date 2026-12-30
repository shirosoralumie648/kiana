//! 处理 prompt、Agent 运行循环、取消、手动压缩与 Bash 结果记录。
//! 会话门面和会话内部事件处理通过这些方法驱动运行。

use super::*;

mod closeout;
mod condensation;
mod handoff;
mod turn_context;

pub(super) use handoff::PromptQueueHandoff;
use handoff::RunPromptDelivery;

use crate::integrations::ide::{IdeIntegrationError, IdeRuntimeHandle};
use crate::requirements::RequirementSource;

// Agent 的取消令牌在模型运行开始时才创建。这里登记仍在提交阶段的 IDE 回合。
static PENDING_IDE_TURNS: Mutex<Vec<(Weak<Core>, Arc<CancellationToken>)>> = Mutex::new(Vec::new());
const PROMPT_CANCELLED: &str = "Prompt submission was cancelled";

struct IdeTurnCancellation(Arc<CancellationToken>);

impl IdeTurnCancellation {
    fn new(core: &Core) -> Self {
        let token = Arc::new(core.config_watch_cancel.child_token());
        let weak_core = lock(&core.self_ref).clone();
        lock(&PENDING_IDE_TURNS).push((weak_core, Arc::clone(&token)));
        Self(token)
    }
}

impl Drop for IdeTurnCancellation {
    fn drop(&mut self) {
        lock(&PENDING_IDE_TURNS).retain(|(_, token)| !Arc::ptr_eq(token, &self.0));
    }
}

struct IdeContextUpdate<'a>(&'a Core);

impl Drop for IdeContextUpdate<'_> {
    fn drop(&mut self) {
        self.0.is_agent_run_active.store(false, Ordering::SeqCst);
        self.0.prompt_queue_handoff.reopen();
        self.0.resolve_idle_wait_if_idle();
    }
}

struct RewakePause<'a>(&'a HookRuntime);

impl Drop for RewakePause<'_> {
    fn drop(&mut self) {
        self.0.rewake_pauses.fetch_sub(1, Ordering::SeqCst);
        self.0.rewake_ready.notify_one();
    }
}

impl Core {
    /// `prompt()`（Core 版本；技能/prompt 模板来自命令快照）。分支顺序：
    /// `agent_settled` 派发期间延后扩展发起的输入；`/` 开头先试扩展命令
    /// （命中即 Handled）；手动压缩进行中报 `CompactionInProgress`；流式时必须带
    /// `streaming_behavior`（入队返回 Queued）；否则检查模型与认证后进入 `start_run`
    /// （Started）。`preflight_result` 只在非错误的返回分支（Handled/Queued/Started）
    /// 回调；延后与出错的分支不回调。
    pub(super) async fn prompt(
        &self,
        text: String,
        options: PromptOptions,
    ) -> Result<(), AgentSessionError> {
        // Callers may race prompt execution with a cancellation future.
        Box::pin(self.prompt_with_replay_session(text, options, None, None)).await
    }

    pub(super) async fn prompt_with_replay_session(
        &self,
        text: String,
        options: PromptOptions,
        replay_session_id: Option<String>,
        explicit_requirement_source: Option<RequirementSource>,
    ) -> Result<(), AgentSessionError> {
        let _follower_activity = self.follower_activity();
        let original_text = text.clone();
        let req_source = explicit_requirement_source
            .unwrap_or_else(|| RequirementSource::from_input_source(options.source));
        let req = (original_text.as_str(), req_source);
        self.bind_async_hook_dispatch();
        self.sync_skill_runtime();
        self.rewake_pauses.fetch_add(1, Ordering::SeqCst);
        let _rewake_pause = RewakePause(&self.hook_runtime);
        let ensure_replay_session = || {
            if replay_session_id
                .as_ref()
                .is_some_and(|id| *id != self.session_id() || lock(&self.subscription).is_none())
            {
                return Err(AgentSessionError::other(
                    "The session changed before the queued message could be sent.",
                ));
            }
            Ok(())
        };
        ensure_replay_session()?;
        if options.source == Some(InputSource::Extension)
            && self.is_emitting_agent_settled.load(Ordering::SeqCst)
        {
            lock(&self.deferred_settled_actions).push(DeferredSettledAction::Prompt {
                text,
                options,
                replay_session_id,
                requirement_source: Some(req_source),
            });
            return Ok(());
        }
        if self.is_emitting_agent_settled.load(Ordering::SeqCst) {
            self.prompt_queue_handoff.wait().await;
            ensure_replay_session()?;
        }
        let expand = options.expand_prompt_templates.unwrap_or(true);
        let preflight = options.preflight_result.clone();
        if expand && text.starts_with('/') && self.try_execute_extension_command(&text).await {
            if let Some(preflight) = &preflight {
                preflight(PromptDisposition::Handled);
            }
            return Ok(());
        }
        if lock(&self.compaction_abort).is_some() {
            return Err(AgentSessionError::CompactionInProgress);
        }
        let streaming = self.is_agent_run_active.load(Ordering::SeqCst);
        let new_turn = !streaming && options.streaming_behavior.is_none();
        let direct_memory_intent = !streaming
            && replay_session_id.is_none()
            && options.source != Some(InputSource::Extension)
            && options.images.as_ref().is_none_or(Vec::is_empty)
            && !text.trim_start().starts_with('/')
            && lock(&self.replay_seed).is_none()
            && !self.on_pm_home()
            && !self.is_pm();
        let raw_memory_text = direct_memory_intent.then(|| text.clone());
        // Only the original, unexpanded text of a manual Home turn is eligible.
        let home_input = (!streaming
            && replay_session_id.is_none()
            && options.source != Some(InputSource::Extension)
            && options.images.as_ref().is_none_or(Vec::is_empty)
            && !text.trim_start().starts_with('/')
            && lock(&self.replay_seed).is_none()
            && self.on_pm_home())
        .then(|| text.clone());
        let mut ide_cancel = (!streaming && self.turn_context_runtime().is_some())
            .then(|| IdeTurnCancellation::new(self));
        let Some((current_text, current_images)) = self
            .run_input_handlers(
                text,
                options.images.clone(),
                options.source.unwrap_or(InputSource::Interactive),
                if streaming {
                    options.streaming_behavior
                } else {
                    None
                },
            )
            .await
        else {
            if let Some(preflight) = &preflight {
                preflight(PromptDisposition::Handled);
            }
            return Ok(());
        };
        self.wait_for_prompt_delivery(new_turn).await;
        ensure_replay_session()?;
        let mut expanded = current_text;
        if expand {
            expanded = self.expand_skill_command_async(&expanded).await;
            expanded = kiana_resources::prompts::expand_prompt_template(
                &expanded,
                &self.prompt_templates_snapshot(),
            );
        }
        // 新回合从 deny 计数归零开始（保留 `KIANA_HOOK_DEPTH`）；流式期间排队的 steering/follow-up 属于当前回合，不重置上限。
        let submit_while_streaming = self.is_streaming_active();
        if !submit_while_streaming {
            lock(&self.hook_turn).reset_turn();
            self.begin_async_hooks();
        }
        if let Some(outcome) = self.user_prompt_submit_hook(&expanded).await? {
            if let Some(reason) = outcome.blocking_error() {
                return Err(AgentSessionError::other(reason.to_string()));
            }
            if !outcome.continue_execution {
                let reason = outcome
                    .stop_reason
                    .clone()
                    .unwrap_or_else(|| "Prompt submission was stopped by a hook".to_string());
                return Err(AgentSessionError::other(reason));
            }
            if let Some(context) = outcome.additional_context_xml() {
                // `additional_context_xml` 已做 XML 转义；不要二次转义。
                expanded.push_str("\n\n<hook-context>");
                expanded.push_str(&context);
                expanded.push_str("</hook-context>");
            }
        }
        expanded = self.note_attached_reads(expanded).await;
        self.wait_for_prompt_delivery(new_turn).await;
        ensure_replay_session()?;
        if self.is_streaming_active() {
            return self.queue_streaming_prompt(expanded, current_images, &options, req);
        }
        if let Some(raw) = raw_memory_text
            && self.handle_explicit_memory_intent(&raw).await
        {
            if let Some(preflight) = &preflight {
                preflight(PromptDisposition::Handled);
            }
            return Ok(());
        }
        if ide_cancel
            .as_ref()
            .is_some_and(|cancel| cancel.0.is_cancelled())
        {
            return Err(AgentSessionError::other(PROMPT_CANCELLED));
        }
        // P2：Work-enabled 但无焦点必须在任何持久化/压缩/provider 请求之前失败。
        self.refresh_work_scope().await;
        ensure_replay_session()?;
        if let Err(error) = self.check_work_scope() {
            *lock(&self.last_context_error) = Some(error.clone());
            return Err(AgentSessionError::ContextScope(error));
        }
        let Some(model) = self.current_model() else {
            return Err(AgentSessionError::NoModelSelected);
        };
        // TS: `hasConfiguredAuth(p) || (await checkAuth(p)) !== undefined` —— 短路求值，
        // 且 checkAuth 的 rejection 会原样 reject prompt()（不能当成“未配置”）。
        let configured = if self.account_bound {
            self.model_runtime
                .validate_account_model(&model)
                .map_err(|error| AgentSessionError::other(error.message))?;
            true
        } else if self.model_runtime.has_configured_auth(&model.provider) {
            true
        } else {
            match self
                .model_runtime
                .check_auth(&model.provider, Default::default())
                .await
            {
                Ok(check) => check.is_some(),
                Err(error) => return Err(AgentSessionError::other(error.message)),
            }
        };
        if !configured {
            if self.model_runtime.is_using_oauth(&model.provider) {
                return Err(AgentSessionError::AuthenticationFailed {
                    provider: model.provider,
                });
            }
            return Err(AgentSessionError::NoApiKey {
                provider: model.provider,
            });
        }
        ensure_replay_session()?;
        self.prepare_run_owner().await?;
        self.wait_for_prompt_delivery(new_turn).await;
        ensure_replay_session()?;
        if self.is_streaming_active() {
            return self.queue_streaming_prompt(expanded, current_images, &options, req);
        }
        if submit_while_streaming {
            lock(&self.hook_turn).reset_turn();
            self.begin_async_hooks();
        }
        if let Some(runtime) = self.turn_context_runtime() {
            let cancel = &ide_cancel
                .get_or_insert_with(|| IdeTurnCancellation::new(self))
                .0;
            if cancel.is_cancelled() {
                return Err(AgentSessionError::other(PROMPT_CANCELLED));
            }
            // 等待 IDE 时也允许交互入口中止本轮，并按流式规则处理并发输入。
            if self.is_agent_run_active.swap(true, Ordering::SeqCst) {
                return self.queue_streaming_prompt(expanded, current_images, &options, req);
            }
            self.prompt_queue_handoff.close();
            let _update = IdeContextUpdate(self);
            let trust = self.settings_manager.is_project_trusted();
            let update = tokio::select! {
                biased;
                result = runtime.send_turn_context_update(trust, cancel) => result,
                () = cancel.cancelled() => return Err(AgentSessionError::other(PROMPT_CANCELLED)),
            };
            if cancel.is_cancelled() || matches!(update, Err(IdeIntegrationError::Cancelled)) {
                return Err(AgentSessionError::other(PROMPT_CANCELLED));
            }
            // IDE 运行时自行记录连接错误，断开或更新失败时继续提交回合。
            ensure_replay_session()?;
        }
        if ide_cancel
            .as_ref()
            .is_some_and(|cancel| cancel.0.is_cancelled())
        {
            return Err(AgentSessionError::other(PROMPT_CANCELLED));
        }
        drop(ide_cancel);
        if let Some(manager) = self
            .continuity
            .as_ref()
            .and_then(|c| c.background_manager())
        {
            manager.clear_closeout(&self.session_id());
        }
        let on_started: Option<Arc<dyn Fn() + Send + Sync>> = preflight.map(|preflight| {
            Arc::new(move || preflight(PromptDisposition::Started)) as Arc<dyn Fn() + Send + Sync>
        });
        let home_input = home_input
            .filter(|text| text == &expanded && current_images.as_ref().is_none_or(Vec::is_empty));
        self.start_run_with_input(
            BeforeAgentStartTrigger::User {
                prompt: expanded,
                images: current_images,
            },
            on_started,
            home_input,
            Some((original_text, req_source)),
            None,
        )
        .await
    }

    fn queue_streaming_prompt(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        options: &PromptOptions,
        requirement: (&str, RequirementSource),
    ) -> Result<(), AgentSessionError> {
        let kind = match options.streaming_behavior {
            Some(StreamingBehavior::Steer) => PendingMessageKind::Steering,
            Some(StreamingBehavior::FollowUp) => PendingMessageKind::FollowUp,
            None => return Err(AgentSessionError::StreamingBehaviorRequired),
        };
        self.queue_message(
            kind,
            text,
            images,
            Some((requirement.0.to_owned(), requirement.1)),
        );
        if let Some(preflight) = &options.preflight_result {
            preflight(PromptDisposition::Queued);
        }
        Ok(())
    }

    /// `sendCustomMessage`。投递方式按优先级：`deliverAs: nextTurn` 入 `pending_next_turn`
    /// （下一轮 `prepare_run` 并入输入）；run 中且允许触发 → agent 队列（steer/followUp）；
    /// `triggerTurn: true` → 新开一个 run（settled 派发期间则延后）；run 中不触发 →
    /// `pending_custom_messages`（turn 结束冲刷）；空闲 → 直接写会话文件。
    pub(super) async fn send_custom_message(
        &self,
        mut message: CustomMessage,
        trigger_turn: Option<bool>,
        deliver_as: Option<DeliverAs>,
    ) -> Result<(), AgentSessionError> {
        let _follower_activity = self.follower_activity();
        // TS: `content: message.content ?? []`（未类型化扩展可能传 null/缺省）。
        if message.content.is_null() {
            message.content = JsonValue::Array(Vec::new());
        }
        if deliver_as != Some(DeliverAs::NextTurn) && self.prompt_queue_handoff.is_closed() {
            let session = self.session_id();
            self.wait_for_custom_message_delivery().await;
            if self.session_id() != session {
                return Err(AgentSessionError::other(
                    "The session changed before the custom message could be sent.",
                ));
            }
        }
        let agent_message = message.to_agent_message();
        let requirement_text = agent_message_text(&agent_message);
        if deliver_as == Some(DeliverAs::NextTurn) {
            lock(&self.pending_next_turn_messages).push(message);
            self.record_requirement_best_effort(&requirement_text, RequirementSource::System);
        } else if self.is_agent_run_active.load(Ordering::SeqCst) && trigger_turn != Some(false) {
            match deliver_as {
                Some(DeliverAs::FollowUp) => self.agent.follow_up(agent_message),
                _ => self.agent.steer(agent_message),
            }
            self.note_steering_and_record_requirement(&requirement_text);
        } else if trigger_turn == Some(true) {
            if self.is_emitting_agent_settled.load(Ordering::SeqCst) {
                lock(&self.deferred_settled_actions).push(DeferredSettledAction::CustomMessage {
                    message,
                    trigger_turn,
                    deliver_as,
                });
                return Ok(());
            }
            self.begin_async_hooks();
            self.start_run(
                BeforeAgentStartTrigger::Custom {
                    message: message.clone(),
                },
                None,
            )
            .await?;
        } else if self.is_agent_run_active.load(Ordering::SeqCst) {
            lock(&self.pending_custom_messages).push(message);
            self.record_requirement_best_effort(&requirement_text, RequirementSource::System);
        } else {
            // TS `_appendCustomMessage` 直接写文件，失败会 reject sendCustomMessage。
            self.append_custom_message(&message)
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            self.record_requirement_best_effort(&requirement_text, RequirementSource::System);
        }
        Ok(())
    }

    /// `sendUserMessage(content, options)`。
    pub(super) async fn send_user_message(
        &self,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) -> Result<(), AgentSessionError> {
        let (text, images) = match &content {
            UserContent::Text(text) => (text.clone(), None),
            UserContent::Blocks(blocks) => {
                let mut text_parts = Vec::new();
                let mut images = Vec::new();
                for block in blocks {
                    match block {
                        UserContentBlock::Text(text) => text_parts.push(text.text.clone()),
                        UserContentBlock::Image(image) => images.push(image.clone()),
                    }
                }
                (
                    text_parts.join("\n"),
                    if images.is_empty() {
                        None
                    } else {
                        Some(images)
                    },
                )
            }
        };
        let options = options.unwrap_or_default();
        self.prompt(
            text,
            PromptOptions {
                expand_prompt_templates: Some(options.expand_prompt_templates.unwrap_or(false)),
                images,
                streaming_behavior: options.deliver_as.map(|deliver| match deliver {
                    SendUserMessageDeliverAs::Steer => StreamingBehavior::Steer,
                    SendUserMessageDeliverAs::FollowUp => StreamingBehavior::FollowUp,
                }),
                source: Some(InputSource::Extension),
                preflight_result: None,
            },
        )
        .await
    }

    /// `_prepareRun`：run 的前置阶段。对最后一条 assistant 消息做压缩检查（可抛错），
    /// 派发 `before_agent_start`（扩展可追加消息、改系统提示选项与工具集），组装本轮
    /// 输入消息（用户文本 + 图片归一化 + `deliverAs: nextTurn` 的 custom 消息 + 扩展
    /// 追加的消息），最后按 run 选项与当前消息算增量 system 消息插到最前。返回完整
    /// 的 `prompt_messages` 输入。
    async fn prepare_run(
        &self,
        trigger: BeforeAgentStartTrigger,
    ) -> Result<Vec<AgentMessage>, AgentSessionError> {
        let (_, scoped_for_compaction) = self.scoped_request_projection();
        let last_assistant = if scoped_for_compaction.status.is_filtered() {
            scoped_for_compaction
                .messages
                .iter()
                .rev()
                .find_map(|message| as_assistant(message).cloned())
        } else {
            self.find_last_assistant_message()
        };
        if let Some(last_assistant) = last_assistant {
            self.check_compaction(&last_assistant, false).await?;
        }
        let base = {
            let mut base = lock(&self.base_system_prompt_options);
            if let Some(options) = base.as_mut() {
                // SDK 在构造会话之后绑定启动快照，首次请求需要同步缓存的提示词。
                self.update_dynamic_prompt_sections(&mut options.sections);
            }
            base.clone()
        };
        let selected_before = base
            .as_ref()
            .map(|options| options.selected_tools.clone())
            .unwrap_or_default();
        let base_options = base
            .as_ref()
            .map(normalized_to_build_options)
            .unwrap_or_else(|| BuildSystemPromptOptions {
                cwd: self.cwd.clone(),
                ..Default::default()
            });
        let runner = self.runner();
        let mut result = match &runner {
            Some(runner) => {
                let _notes = self.prompt_queue_handoff.collect_start_notes();
                runner
                    .emit_before_agent_start(trigger.clone(), base_options)
                    .await
                    .map_err(|error| AgentSessionError::other(error.to_string()))?
            }
            None => kiana_extensions::runner::BeforeAgentStartCombinedResult {
                messages: Vec::new(),
                system_prompt_options: normalize_build_system_prompt_options(&base_options),
            },
        };
        let handler_edited_tools = result.system_prompt_options.selected_tools.len()
            != selected_before.len()
            || result
                .system_prompt_options
                .selected_tools
                .iter()
                .zip(selected_before.iter())
                .any(|(a, b)| a != b);
        if !handler_edited_tools {
            result.system_prompt_options.selected_tools = self.get_active_tool_names();
        }

        let mut messages: Vec<AgentMessage> = Vec::new();
        let mut recall_query: Option<String> = None;
        match trigger {
            BeforeAgentStartTrigger::Custom { message } => {
                messages.push(message.to_agent_message());
            }
            BeforeAgentStartTrigger::User { prompt, images } => {
                // 恢复重放：把原 user 消息原样送进请求，不重新构造、也不写新 user entry。
                if let Some(seed) = lock(&self.replay_seed).as_ref() {
                    messages.push(seed.message.clone());
                } else {
                    let (images, hints) = self.normalize_prompt_images(images);
                    let text = if hints.is_empty() {
                        prompt
                    } else {
                        format!("{prompt}\n\n{}", hints.join("\n"))
                    };
                    recall_query = Some(text.clone());
                    let mut content = vec![text_content(text)];
                    content.extend(images.into_iter().map(UserContentBlock::Image));
                    messages.push(AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Blocks(content),
                        timestamp: now_ms(),
                    })));
                }
            }
        }
        // 自动召回属于当前项目。Home 只接收用户授权的个人偏好和受限的 Work 摘要。
        // 即使这条消息没有普通召回查询，也要消费一次性历史授权，避免延后到下一轮。
        // 消息在 `handle_agent_event` 的 MessageEnd 分支被识别并跳过持久化；它只
        // 参与当前请求，不会变成用户真实输入。
        let query = if self.on_pm_home() {
            None
        } else {
            recall_query.as_deref()
        };
        if let Some(memory) = self.active_memory()
            && let Some(content) = self.recall_for_turn(&memory, query).await?
        {
            self.record_personal_memory("个人/项目记忆");
            let memory_message = AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Blocks(vec![text_content(content)]),
                timestamp: now_ms(),
            }));
            lock(&self.pending_memory_contexts).push(PendingMemoryContext {
                message_key: message_key(&memory_message),
                message: memory_message.clone(),
            });
            messages.push(memory_message);
        }
        messages.extend(
            std::mem::take(&mut *lock(&self.pending_next_turn_messages))
                .into_iter()
                .map(|message| message.to_agent_message()),
        );
        // 后台任务终态通知：父 turn 结束后任务可能才完成，通知在下一轮 run 开始时作为
        // 自定义消息进入请求与 canonical（按 task id + terminal seq 去重由 journal 保证）。
        for notification in self.take_background_notification_messages() {
            let message = notification.to_agent_message();
            let text = agent_message_text(&message);
            self.record_requirement_best_effort(&text, RequirementSource::System);
            messages.push(message);
        }
        for message in result.messages {
            let custom = CustomMessage {
                role: kiana_session_core::messages::CustomRole::Custom,
                custom_type: message.custom_type,
                content: serde_json::to_value(&message.content).unwrap_or(serde_json::Value::Null),
                display: message.display,
                details: message.details,
                timestamp: now_ms() as f64,
            };
            messages.push(custom.to_agent_message());
        }
        let (_, scoped) = self.scoped_request_projection();
        let update_message =
            self.prepare_prompt_and_tool_loadout(&result.system_prompt_options, &scoped.messages);
        *lock(&self.run_system_prompt_options) = Some(result.system_prompt_options);
        if let Some(update_message) = update_message {
            messages.insert(0, AgentMessage::Standard(Message::System(update_message)));
        }
        Ok(messages)
    }

    /// `_startRun` 的入口：执行所有权拒绝与 run 序号在这里处理，主体委托
    /// [`Self::start_run_inner`]。
    pub(super) async fn start_run(
        &self,
        trigger: BeforeAgentStartTrigger,
        on_started: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<(), AgentSessionError> {
        let _follower_activity = self.follower_activity();
        self.prepare_run_owner().await?;
        self.start_run_with_input(trigger, on_started, None, None, None)
            .await
    }

    fn ensure_run_writable(&self) -> Result<(), AgentSessionError> {
        if self.with_session(SessionManager::is_read_only) {
            return Err(AgentSessionError::other(
                "会话正在只读跟随，不能发送消息。请先接手这个会话。",
            ));
        }
        Ok(())
    }

    pub(super) async fn prepare_run_owner(&self) -> Result<(), AgentSessionError> {
        self.ensure_run_writable()?;
        self.prepare_takeover_tools().await?;
        self.ensure_run_writable()
    }

    pub(super) async fn start_run_with_input(
        &self,
        trigger: BeforeAgentStartTrigger,
        on_started: Option<Arc<dyn Fn() + Send + Sync>>,
        home_input: Option<String>,
        requirement: Option<(String, RequirementSource)>,
        replay_seed: Option<RecoveryReplaySeed>,
    ) -> Result<(), AgentSessionError> {
        self.ensure_run_writable()?;
        if self.is_streaming_active() || self.prompt_queue_handoff.is_closed() {
            return Err(AgentSessionError::other(
                "Cannot start a run while another run is active.",
            ));
        }
        let interruption = self.interruption_scope();
        self.bind_async_hook_dispatch();
        if let Some(refusal) = &self.execution_refusal {
            return Err(AgentSessionError::other(format!(
                "Cannot start a run: {refusal}"
            )));
        }
        self.ensure_thinking_level_entry()
            .map_err(AgentSessionError::other)?;
        self.run_sequence.fetch_add(1, Ordering::SeqCst);
        // 第 11 周后半：execution claim 是 per-run 的。会话构造时已经取得首个 claim；
        // 每次 run 结束（成功/失败/取消）都会在下面释放并发布 Terminal 事件，因此后续
        // run 在这里重新获取（另一个存活进程在此期间可以接手）。
        if let Some(continuity) = &self.continuity {
            continuity
                .begin_run(&self.session_id())
                .map_err(AgentSessionError::other)?;
        }
        let delivery = RunPromptDelivery(self);
        self.prompt_queue_handoff.close();
        *lock(&self.replay_seed) = replay_seed;
        let result = self
            .start_run_inner(trigger, on_started, home_input, requirement)
            .await;
        if let Some(continuity) = &self.continuity {
            let aborted = self.agent_run_abort_requested.load(Ordering::SeqCst);
            let status = if aborted {
                crate::execution::ExecutionStatus::Cancelled
            } else if result.is_ok() {
                crate::execution::ExecutionStatus::Completed
            } else {
                crate::execution::ExecutionStatus::Failed
            };
            continuity.finish_run(status, result.as_ref().err().map(|error| error.to_string()));
        }
        self.rewake_ready.notify_one();
        drop(interruption);
        drop(delivery);
        self.drain_deferred_settled_actions().await.and(result)
    }

    /// `_startRun`：一次完整 run 的驱动器。阶段划分：
    /// 1. 复位运行标志与错误槽，`prepare_run` 组装本轮输入消息（压缩检查 + before_agent_start）；
    /// 2. 冲刷 bash/custom 待写消息，记录模型选择，再调用 `on_started`（preflight）；
    /// 3. 循环：`prompt_messages` / `continue_` 推进 agent，`handle_post_agent_run` 决定
    ///    重试/压缩/继续，`run_before_settle_boundary` 决定是否再续一轮；
    /// 4. 收尾：清 failed_response、冲刷待写消息，派发 `agent_settled`。释放本轮所有权后，
    ///    再执行该事件派发期间收集的动作。
    ///
    /// 错误来源：`prepare_run` 的检查（模型/认证/压缩）、`prompt_messages`/`continue_`
    /// 的 `AgentError`（经 `to_string` 包装为 `AgentSessionError::other`）、
    /// 以及监听器记录的 `persistence_error`；取消（abort）不返回错误，只提前退出循环。
    async fn start_run_inner(
        &self,
        trigger: BeforeAgentStartTrigger,
        on_started: Option<Arc<dyn Fn() + Send + Sync>>,
        home_input: Option<String>,
        requirement: Option<(String, RequirementSource)>,
    ) -> Result<(), AgentSessionError> {
        *lock(&self.pm_inspection) = Default::default();
        lock(&self.pm_recall).take();
        lock(&self.pm_brief).take();
        self.is_agent_run_active.store(true, Ordering::SeqCst);
        self.agent_run_abort_requested
            .store(false, Ordering::SeqCst);
        lock(&self.pending_stream_error).take();
        // 每次 run 都是新的错误作用域（TS 的异常按调用传播）。
        self.take_persistence_error();
        // 上一次 run 若在 MessageEnd 前中止，未消费的召回消息不能留到下一轮。
        lock(&self.pending_memory_contexts).clear();
        {
            // 新 run 不复用上一轮的工具批次与拒绝记录。
            let mut invocation = lock(&self.invocation);
            invocation.current_batch = None;
            invocation.rejected_batch = None;
        }
        let rewake_trigger = matches!(
            &trigger,
            BeforeAgentStartTrigger::Custom { message }
                if message.custom_type == hook_runtime::ASYNC_REWAKE_MESSAGE
        );
        let requirement = requirement.or_else(|| match &trigger {
            BeforeAgentStartTrigger::Custom { message } => Some((
                agent_message_text(&message.to_agent_message()),
                RequirementSource::System,
            )),
            _ => None,
        });
        let mut messages = match self.prepare_run(trigger).await {
            Ok(messages) => messages,
            Err(error) => {
                self.is_agent_run_active.store(false, Ordering::SeqCst);
                self.flush_pending_failed_assistant();
                self.flush_pending_bash_messages();
                self.flush_pending_custom_messages();
                // TS 的 catch 分支里 flush 抛出的错误会替换掉原始错误。
                if let Some(message) = self.take_persistence_error() {
                    return Err(AgentSessionError::other(message));
                }
                self.resolve_idle_wait_if_idle();
                return Err(error);
            }
        };
        self.flush_pending_failed_assistant();
        self.flush_pending_bash_messages();
        self.flush_pending_custom_messages();
        // TS 在 try 之前 flush，写失败会中断 run（这里同样返回错误；额外复位 run 状态，
        // 避免把会话卡在“运行中”，见交付报告 deviations）。
        if let Some(message) = self.take_persistence_error() {
            self.is_agent_run_active.store(false, Ordering::SeqCst);
            self.resolve_idle_wait_if_idle();
            return Err(AgentSessionError::other(message));
        }
        lock(&self.failed_response).take();
        // 新一轮从干净的内容重试状态开始：提醒只属于上一次重试的下一份请求。
        lock(&self.pending_content_retry_reminder).take();
        self.content_retry_attempt.store(0, Ordering::SeqCst);
        if let Err(error) = self.record_selection() {
            // TS 在这里抛错会中断 run（并且漏掉复位，见 deviations；这里复位避免卡死）。
            self.is_agent_run_active.store(false, Ordering::SeqCst);
            self.resolve_idle_wait_if_idle();
            return Err(error);
        }
        if lock(&self.replay_seed).is_none()
            && let Some((text, source)) = requirement
        {
            self.record_requirement_best_effort(&text, source);
        }
        if let Some(on_started) = &on_started {
            on_started();
        }
        lock(&self.pending_tool_names).clear();
        if let Some(guard) = self.agent.loop_guard() {
            lock(&guard).reset_for_new_run();
        }

        let share = if self.agent_run_abort_requested.load(Ordering::SeqCst)
            || Box::pin(self.prepare_personal_recall(home_input.as_deref())).await
        {
            None
        } else {
            Box::pin(self.begin_pm_sync(home_input)).await
        };
        let run = async {
            // A cancelled manual input must still emit its terminal message.
            // AgentStart handles that abort before any model request is sent.
            if rewake_trigger
                && (self.config_watch_cancel.is_cancelled()
                    || self.agent_run_abort_requested.load(Ordering::SeqCst))
            {
                return Ok(());
            }
            messages.extend(
                self.take_rewakes(usize::MAX)
                    .into_iter()
                    .map(|(_, message)| message.to_agent_message()),
            );
            if !self.agent_run_abort_requested.load(Ordering::SeqCst) {
                self.prompt_queue_handoff.reopen();
            }
            self.agent
                .prompt_messages(messages)
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            loop {
                if self.agent_run_abort_requested.load(Ordering::SeqCst) {
                    break;
                }
                // 监听器记录的持久化失败：TS 里监听器抛错会立刻中断 agent.prompt。
                if self.should_stop_post_run() {
                    break;
                }
                if self.handle_post_agent_run().await? {
                    if self.agent_run_abort_requested.load(Ordering::SeqCst) {
                        break;
                    }
                    if self.continue_agent_if_ready().await? {
                        continue;
                    }
                }
                if self.agent_run_abort_requested.load(Ordering::SeqCst)
                    || !self.run_before_settle_boundary().await
                {
                    break;
                }
                if self.agent_run_abort_requested.load(Ordering::SeqCst) {
                    break;
                }
                if !self.continue_agent_if_ready().await? {
                    break;
                }
            }
            Ok::<(), AgentSessionError>(())
        }
        .await;

        self.prompt_queue_handoff.close();
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            self.finish_cancelled_retry();
        }
        lock(&self.failed_response).take();
        *lock(&self.run_system_prompt_options) = None;
        self.flush_pending_failed_assistant();
        self.flush_pending_bash_messages();
        self.flush_pending_custom_messages();
        let persistence_error = self.take_persistence_error();
        self.finish_desk_recall(run.is_ok() && persistence_error.is_none());
        if let Some(share) = share {
            Box::pin(self.finish_pm_sync(share, run.is_ok() && persistence_error.is_none())).await;
        }
        if run.is_ok() && persistence_error.is_none() {
            self.begin_background_closeout().await;
        }
        self.emit_agent_settled().await;
        match persistence_error {
            Some(message) => Err(AgentSessionError::other(message)),
            None => run,
        }
    }

    async fn continue_agent_if_ready(&self) -> Result<bool, AgentSessionError> {
        match self.agent.continue_().await {
            Ok(()) => Ok(true),
            // A queued continuation can disappear while the UI edits the queue.
            Err(AgentError::CannotContinueFromAssistant) => Ok(false),
            Err(error) => Err(AgentSessionError::other(error.to_string())),
        }
    }

    /// `_emitAgentSettled`。
    async fn emit_agent_settled(&self) {
        if let Some(warmer) = &self.cache_warmer {
            warmer.on_agent_settled();
        }
        self.is_agent_run_active.store(false, Ordering::SeqCst);
        self.is_emitting_agent_settled.store(true, Ordering::SeqCst);
        let aborted = self.agent_run_abort_requested.load(Ordering::SeqCst);
        if let Some(runner) = self.runner() {
            let _ = runner
                .emit(ExtensionEvent::AgentSettled(AgentSettledEvent {
                    event_type: AgentSettledEventType::AgentSettled,
                    aborted,
                }))
                .await;
        }
        self.emit(AgentSessionEvent::AgentSettled { aborted });
        self.is_emitting_agent_settled
            .store(false, Ordering::SeqCst);
        self.after_agent_settled(aborted);
    }

    pub(super) fn is_streaming_active(&self) -> bool {
        self.is_agent_run_active.load(Ordering::SeqCst)
    }

    pub(super) fn clear_queue(&self) -> (Vec<String>, Vec<String>) {
        let cleared = self
            .agent
            .clear_and_collect_tracked_messages(|_, message| agent_message_text(message));
        self.emit_queue_update();
        cleared
    }

    pub(super) fn request_abort(&self) {
        for (core, token) in lock(&PENDING_IDE_TURNS).iter() {
            if std::ptr::eq(core.as_ptr(), self) {
                token.cancel();
            }
        }
        self.cancel_async_hooks();
        if self.is_agent_run_active.load(Ordering::SeqCst) {
            self.prompt_queue_handoff.close();
            self.agent_run_abort_requested.store(true, Ordering::SeqCst);
        }
        self.abort_retry();
        self.abort_compaction();
        self.abort_branch_summary();
        if self.is_before_settle.load(Ordering::SeqCst) {
            self.abort_during_before_settle
                .store(true, Ordering::SeqCst);
        }
        self.agent.abort();
    }

    pub(super) async fn abort(&self) {
        self.request_abort();
        self.wait_for_idle().await;
    }

    pub(super) fn abort_compaction(&self) {
        // dispose 也经过这里，随后取消会话生命周期令牌。首次 prompt 之前启动的
        // hook 同样需要观察这个令牌。
        self.bind_lifetime(&self.config_watch_cancel);
        if let Some(token) = lock(&self.compaction_abort).as_ref() {
            token.cancel();
        }
        if let Some(token) = lock(&self.condensation_abort).as_ref() {
            token.cancel();
        }
        if let Some(token) = lock(&self.auto_compaction_abort).as_ref() {
            token.cancel();
        }
    }

    pub(super) fn abort_branch_summary(&self) {
        if let Some(token) = lock(&self.branch_summary_abort).as_ref() {
            token.cancel();
        }
    }

    /// `AgentSession.compact`：手动压缩。先 `abort()`（等 idle），登记 `compaction_abort`
    /// 令牌，然后与自动压缩同构：`session_before_compact`（可取消/可替换结果）→ 默认或
    /// 扩展压缩 → 落盘 → 事件。区别是没有 `will_retry`，且失败消息带 `Compaction failed:`
    /// 前缀。`NothingToCompact`/`AlreadyCompacted` 的判定来自 `prepare_compaction`
    /// 失败时分支末尾条目的类型。
    pub(super) async fn compact_inner(
        &self,
        custom_instructions: Option<String>,
        condensation_config: Option<CondensationConfig>,
    ) -> Result<CompactionResult, AgentSessionError> {
        self.abort().await;
        self.bind_async_hook_dispatch();
        self.begin_async_hooks();
        // 基线必须在提交压缩前采集：压缩会把旧消息移出 projection，之后再取就只剩
        // 压缩后的值。`saved_tokens` 以同一估算器（`estimate_messages_tokens`）的差值
        // 为准，与 `context_tokens()` 暴露给调用方的数字一致。
        self.refresh_work_scope().await;
        let baseline_tokens = self.estimate_messages_tokens();
        let compaction_started = std::time::Instant::now();
        let token = CancellationToken::new();
        *lock(&self.compaction_abort) = Some(token.clone());
        self.emit(AgentSessionEvent::CompactionStart {
            reason: CompactionReason::Manual,
        });
        let mut from_extension = false;
        let mut cancelled_by_extension = false;
        let outcome: Result<CompactionResult, AgentSessionError> = async {
            let Some(model) = self.current_model() else {
                return Err(AgentSessionError::NoModelSelected);
            };
            let settings = self.compaction_settings(Some(&model));
            let path_entries = self.branch();
            // P2-A：与自动压缩相同的作用域判定；Applied 下只写 Work checkpoint。
            let applied_scope = match self.resolve_scope_sync(&self.projection()) {
                Ok(scope) if scope.status.is_filtered() => Some(scope),
                Ok(_) => None,
                Err(error) => return Err(AgentSessionError::ContextScope(error)),
            };
            let history_snapshot = CompactionHistorySnapshot::capture(&path_entries)
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            let history_hash = history_snapshot.hash();
            // 手动压缩忽略 no-op 缓存（用户显式要求），但仍复用 prune/事务/fallback。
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
                let last = path_entries.last();
                if last.is_some_and(|entry| entry.kind() == "compaction") {
                    return Err(AgentSessionError::AlreadyCompacted);
                }
                if let Some(scope) = applied_scope.as_ref()
                    && let Some(last_entry) = last
                    && scope.latest_checkpoint(&path_entries, &self.session_id())
                        .is_some_and(|(checkpoint_id, _)| checkpoint_id == last_entry.id())
                {
                    return Err(AgentSessionError::AlreadyCompacted);
                }
                return Err(AgentSessionError::NothingToCompact);
            };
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
            // PreCompact：在扩展压缩决定与真正压缩之前运行；deny 取消手动压缩，
            // additionalContext 追加到自定义指令（已转义，不再二次转义）。
            let mut custom_instructions = custom_instructions;
            if let Some(outcome) = self
                .pre_compact_hook("manual", custom_instructions.as_deref())
                .await
            {
                if outcome.is_denied() || !outcome.continue_execution {
                    return Err(AgentSessionError::CompactionCancelled);
                }
                if let Some(context) = outcome.additional_context_xml() {
                    let mut instructions = custom_instructions.take().unwrap_or_default();
                    if !instructions.is_empty() {
                        instructions.push_str("\n\n");
                    }
                    instructions.push_str(&context);
                    custom_instructions = Some(instructions);
                }
            }
            let mut extension_compaction: Option<CompactionResult> = None;
            if let Some(runner) = self.runner()
                && runner.has_handlers("session_before_compact") {
                    let result = runner
                        .emit(ExtensionEvent::Session(SessionEvent::BeforeCompact(
                            kiana_ext_api::events::SessionBeforeCompactEvent {
                                event_type: kiana_ext_api::events::SessionBeforeCompactEventType::SessionBeforeCompact,
                                preparation: preparation.clone(),
                                branch_entries: path_entries.clone(),
                                custom_instructions: custom_instructions.clone(),
                                reason: CompactionReason::Manual,
                                will_retry: false,
                                signal: token.clone(),
                            },
                        )))
                        .await;
                    if let Ok(Some(ExtensionEventResult::SessionBeforeCompact(result))) = result {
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
            let mut compaction = match extension_compaction {
                Some(compaction) => compaction,
                None => match self
                    .run_default_compaction(
                        &preparation,
                        &model,
                        custom_instructions.clone(),
                        token.clone(),
                        CompactionReason::Manual,
                    )
                    .await
                {
                    Ok(compaction) => compaction,
                    Err(error) => build_fallback_result_with_language(
                        &preparation,
                        &FallbackConfig::default(),
                        Some(&self.output_language()),
                    )
                    .map(|fallback| fallback.result)
                    .ok_or(error)?,
                },
            };
            if token.is_cancelled() {
                return Err(AgentSessionError::CompactionCancelled);
            }
            let retained = compaction_budget::retain_and_archive(
                &self.projection(), work_input.as_ref(), &mut compaction, from_extension,
                settings.keep_recent_tokens, &prune_config,
            )?;
            // 与自动压缩相同的 all-or-nothing 提交：prune context_edit + compaction/checkpoint。
            let checkpoint_entry_id = self.with_session_mut(
                |manager| -> Result<Option<String>, AgentSessionError> {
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
                },
            )?;
            self.refresh_finalized_context();
            self.refresh_after_compaction();
            // 压缩删除 read 结果后，旧的读记录不能再授权 write/edit；随后按压缩前
            // 快照恢复仍能验证指纹的文件。
            self.read_state.clear();
            let read_state = Arc::clone(&self.read_state);
            let snapshots = read_snapshots.clone();
            let scoped = include_ids.is_some();
            let validated_snapshots = tokio::task::spawn_blocking(move || read_state.restore_snapshots(snapshots, scoped))
                .await
                .map_err(|error| AgentSessionError::other(format!("recovery snapshot restore failed: {error}")))?;
            let attachment = build_recovery_attachment(
                &RecoveryInput {
                    files: validated_snapshots,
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
            self.post_compact_hook("manual", custom_instructions.as_deref())
                .await;
            let estimated_tokens_after = self.estimate_messages_tokens();
            let _ = self
                .telemetry
                .record_compaction(&CompactionRecord {
                    trigger: "manual".to_string(),
                    duration_ms: compaction_started.elapsed().as_secs_f64() * 1_000.0,
                    input_tokens: compaction.tokens_before,
                    output_tokens: estimated_tokens_after,
                    outcome: "ok".to_string(),
                })
                .await;
            // TS：`newEntries.find(...)` 取第一条摘要相同的压缩条目。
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
                            reason: CompactionReason::Manual,
                            will_retry: false,
                            work_checkpoint_entry_id: checkpoint_entry_id.clone(),
                        })))
                        .await;
                }
            let result = CompactionResult {
                estimated_tokens_after: Some(estimated_tokens_after),
                ..compaction
            };
            // 先登记观测令牌，确保清理压缩状态和派发结束事件期间也可取消。
            let observed_run = self.run_sequence.load(Ordering::SeqCst);
            let observation_token = Arc::new(token.clone());
            *lock(&self.condensation_abort) = Some(Arc::clone(&observation_token));
            self.clear_manual_compaction_state();
            self.emit(AgentSessionEvent::CompactionEnd {
                reason: CompactionReason::Manual,
                result: Some(result.clone()),
                aborted: false,
                will_retry: false,
                error_message: None,
            });
            let condensation = self.observe_manual_commit(
                observed_run,
                baseline_tokens,
                estimated_tokens_after,
                compaction_started,
                &observation_token,
                condensation_config.unwrap_or_default(),
            ).await;
            *lock(&self.last_condensation) = Some(condensation.clone());
            self.emit(AgentSessionEvent::Condensation { event: condensation });
            let mut slot = lock(&self.condensation_abort);
            if slot.as_ref().is_some_and(|current| Arc::ptr_eq(current, &observation_token)) {
                slot.take();
            }
            Ok(result)
        }
        .await;
        let result = match outcome {
            Ok(result) => Ok(result),
            Err(error) => {
                let aborted = token.is_cancelled() || cancelled_by_extension;
                let error_message = if aborted {
                    None
                } else {
                    Some(format!("Compaction failed: {}", error))
                };
                // 失败/取消也发 CondensationEvent（Failed），否则调用方只能看到
                // compaction_end 的 errorMessage，无法区分“压缩没发生”和“收敛超时”。
                let after_tokens = self.estimate_messages_tokens();
                let condensation = CondensationEvent {
                    phase: CondensationPhase::Failed,
                    before_tokens: baseline_tokens,
                    after_tokens,
                    saved_tokens: baseline_tokens.saturating_sub(after_tokens),
                    elapsed_ms: compaction_started.elapsed().as_millis() as u64,
                    error: Some(error_message.clone().unwrap_or_else(|| error.to_string())),
                };
                self.clear_manual_compaction_state();
                self.emit(AgentSessionEvent::CompactionEnd {
                    reason: CompactionReason::Manual,
                    result: None,
                    aborted,
                    will_retry: false,
                    error_message: error_message.clone(),
                });
                self.emit_session_compact_failed(SessionCompactFailedEvent {
                    event_type: SessionCompactFailedEventType::SessionCompactFailed,
                    reason: CompactionReason::Manual,
                    error_message,
                    aborted,
                    will_retry: false,
                    from_extension,
                })
                .await;
                *lock(&self.last_condensation) = Some(condensation.clone());
                self.emit(AgentSessionEvent::Condensation {
                    event: condensation,
                });
                Err(error)
            }
        };
        self.rewake_ready.notify_one();
        result
    }
}
