//! 为 Core 安装 Agent 钩子，处理 Agent 事件、上下文刷新与恢复重放。
//! 会话运行和恢复入口通过这些方法同步消息、运行状态与遥测。

use super::*;

impl Core {
    // -- 安装 Agent 钩子 ----------------------------------------------------

    /// `_installAgentHooks`：把会话层逻辑挂到 [`Agent`] 的各个钩子上（工具调用前后、
    /// `finishTurn`、`prepareNextTurnWithContext`、`prepareRequest`、两层
    /// `transformContext`）并订阅 agent 事件。钩子闭包只捕获注册 id（usize），以及需要
    /// 链式调用的前一层钩子（`previous_finish_turn`/`previous_prepare_next`/
    /// `previous_prepare_request`/`previous_transform`，用于会话释放或钩子链式转发）；
    /// 运行时经 `CORE_REGISTRY` 升级回 `Arc<Core>`，再经 [`dispatch_local`] 把 `!Send` 的
    /// 扩展派发桥回本线程；会话已释放时钩子退化为只调前一层钩子。
    pub(super) fn install_agent_hooks(self: &Arc<Self>) {
        self.snapshot.set_owner(self);
        let weak = Arc::downgrade(self);
        *lock(&self.self_ref) = weak.clone();
        let session_id = register_core(self);
        self.registry_id.store(session_id as u64, Ordering::SeqCst);

        // 工具调用 / 结果钩子（扩展派发经 `spawn_local_task` 桥回当前 LocalSet）。
        let before_id = session_id;
        self.agent
            .set_before_tool_call(Some(Arc::new(move |context, _signal| {
                Box::pin(async move {
                    match dispatch_local(async move {
                        match lookup_core(before_id) {
                            Some(core) => core.before_tool_call(context, None).await,
                            None => None,
                        }
                    })
                    .await
                    {
                        // 授权链路的桥不可用时必须 fail-closed；`None` 在 agent loop 里
                        // 表示“没有 block”，不能用来表达执行环境失败。
                        Some(result) => result,
                        None => Some(kiana_agent_core::types::BeforeToolCallResult {
                            block: Some(true),
                            reason: Some(
                                "permission context unavailable: session runtime dispatch failed or is not running"
                                    .to_string(),
                            ),
                            terminate: Some(false),
                        }),
                    }
                })
            })));
        let after_id = session_id;
        self.agent
            .set_after_tool_call(Some(Arc::new(move |context, _signal| {
                Box::pin(async move {
                    dispatch_local(async move {
                        match lookup_core(after_id) {
                            Some(core) => core.after_tool_call(context, None).await,
                            None => None,
                        }
                    })
                    .await
                    .flatten()
                })
            })));

        // finishTurn：turn_end 边界。
        let previous_finish_turn = self.agent.finish_turn();
        let finish_id = session_id;
        self.agent
            .set_finish_turn(Some(Arc::new(move |turn, signal| {
                let previous = previous_finish_turn.clone();
                Box::pin(async move {
                    let previous_snapshot = previous.clone();
                    dispatch_local(async move {
                        let Some(core) = lookup_core(finish_id) else {
                            return match &previous_snapshot {
                                Some(previous) => previous(turn, signal).await,
                                None => None,
                            };
                        };
                        // `message_end` 扩展替换后的 assistant/toolResult 才是 TS 里被原地修改、
                        // 也被持久化的那个对象。
                        let effective_assistant = match core.effective_message(
                            &AgentMessage::Standard(Message::Assistant(turn.message.clone())),
                        ) {
                            AgentMessage::Standard(Message::Assistant(assistant)) => assistant,
                            _ => turn.message.clone(),
                        };
                        let effective_tool_results: Vec<ToolResultMessage> = turn
                            .tool_results
                            .iter()
                            .map(|result| {
                                match core.effective_message(&AgentMessage::Standard(
                                    Message::ToolResult(result.clone()),
                                )) {
                                    AgentMessage::Standard(Message::ToolResult(updated)) => updated,
                                    _ => result.clone(),
                                }
                            })
                            .collect();
                        lock(&core.boundary_dispatched_messages).insert(message_key(
                            &AgentMessage::Standard(Message::Assistant(
                                effective_assistant.clone(),
                            )),
                        ));
                        let extension_continue = core
                            .dispatch_turn_end_boundary(
                                &effective_assistant,
                                &effective_tool_results,
                            )
                            .await;
                        let previous_decision = match &previous_snapshot {
                            Some(previous) => previous(turn, signal).await,
                            None => None,
                        };
                        if previous_decision
                            == Some(kiana_agent_core::types::AgentTurnDecision::End)
                        {
                            return previous_decision;
                        }
                        if extension_continue
                            || previous_decision
                                == Some(kiana_agent_core::types::AgentTurnDecision::Continue)
                        {
                            return Some(kiana_agent_core::types::AgentTurnDecision::Continue);
                        }
                        None
                    })
                    .await
                    .flatten()
                })
            })));

        // prepareNextTurnWithContext：compaction + loadout 刷新。
        let previous_prepare_next = self.agent.prepare_next_turn_with_context().or_else(|| {
            self.agent.prepare_next_turn().map(|previous| {
                Arc::new(
                    move |_turn: PrepareNextTurnContext, signal: Option<CancellationToken>| {
                        let previous = previous.clone();
                        Box::pin(async move {
                            previous(signal).await.map(|update| AgentLoopTurnUpdate {
                                context: update.context,
                                messages: update.messages,
                                model: update.model,
                                thinking_level: update.thinking_level,
                            })
                        })
                            as kiana_agent_core::types::BoxFuture<
                                'static,
                                Option<AgentLoopTurnUpdate>,
                            >
                    },
                ) as kiana_agent_core::agent::AgentPrepareNextTurnWithContextFn
            })
        });
        let next_id = session_id;
        self.agent
            .set_prepare_next_turn_with_context(Some(Arc::new(move |turn, signal| {
                let previous = previous_prepare_next.clone();
                Box::pin(async move {
                    let previous_snapshot = previous.clone();
                    dispatch_local(async move {
                        match lookup_core(next_id) {
                            Some(core) => {
                                core.prepare_next_turn(turn, signal, previous_snapshot)
                                    .await
                            }
                            None => match &previous_snapshot {
                                Some(previous) => previous(turn, signal).await,
                                None => None,
                            },
                        }
                    })
                    .await
                    .flatten()
                })
            })));

        // prepareRequest：canonical context + 虚拟模型路由 + 阈值压缩。
        let previous_prepare_request = self.agent.prepare_request();
        let request_id = session_id;
        self.agent
            .set_prepare_request(Some(Arc::new(move |request, signal| {
                let previous = previous_prepare_request.clone();
                Box::pin(async move {
                    dispatch_local(async move {
                        match lookup_core(request_id) {
                            Some(core) => core.prepare_request(request, signal, previous).await,
                            None => None,
                        }
                    })
                    .await
                    .flatten()
                })
            })));

        // transformContext：隐藏声明投影。
        let previous_transform = self.agent.transform_context();
        let hidden_id = session_id;
        self.agent
            .set_transform_context(Some(Arc::new(move |messages, signal| {
                let previous = previous_transform.clone();
                Box::pin(async move {
                    dispatch_local(async move {
                        match lookup_core(hidden_id) {
                            Some(core) => {
                                core.transform_hidden_declarations(messages, signal, previous)
                                    .await
                            }
                            None => messages,
                        }
                    })
                    .await
                    .unwrap_or_default()
                })
            })));

        // transformContext：强制系统提示投影（在隐藏声明投影之后）。
        let previous_transform = self.agent.transform_context();
        let forced_id = session_id;
        self.agent
            .set_transform_context(Some(Arc::new(move |messages, signal| {
                let previous = previous_transform.clone();
                Box::pin(async move {
                    dispatch_local(async move {
                        match lookup_core(forced_id) {
                            Some(core) => {
                                core.transform_forced_prompt(messages, signal, previous)
                                    .await
                            }
                            None => messages,
                        }
                    })
                    .await
                    .unwrap_or_default()
                })
            })));

        // 订阅 agent 事件。
        let listener: AgentListener = Arc::new(move |event, _signal| {
            Box::pin(async move {
                dispatch_local(async move {
                    if let Some(core) = lookup_core(session_id) {
                        core.handle_agent_event(event).await;
                    }
                })
                .await;
            })
        });
        let subscription = self.agent.subscribe(listener);
        *lock(&self.subscription) = Some(subscription);
    }

    /// `Agent` 事件的总入口（`install_agent_hooks` 订阅的监听器）。按顺序做六件事：
    /// 1. 应用扩展 `message_end` 替换到 `agent_end`/`turn_end` 的快照消息（TS 是原地改对象）；
    /// 2. 处理 `AgentStart` 期间的待定 abort 与嵌套工具结果的 usage 合并；
    /// 3. 用户消息开始时把文本从 steering/follow-up 队列摘除并发 `queue_update`；
    /// 4. 先派发扩展事件（`message_end` 可能返回替换消息），再发公开事件；
    /// 5. 持久化 `message_end`（custom 或标准角色）——写失败时记录 `persistence_error`
    ///    并 abort 当前 run（监听器没有错误通道），本轮后续逻辑不再执行；
    /// 6. turn 结束时冲刷上下文型 custom 消息（`flush_pending_custom_messages`）。
    ///
    /// 第 9 周：把 AgentEvent 喂给 run collector，并按事件记录 OTel span/指标。
    ///
    /// 遥测失败只影响可观测性，不改变 agent 行为（全部忽略错误）。
    async fn observe_run_telemetry(&self, event: &AgentEvent) {
        if matches!(event, AgentEvent::AgentStart) {
            let collector = Arc::new(AgentRunCollector::new());
            collector
                .note_available_tools(self.agent.tools().iter().map(|tool| tool.name.as_str()));
            *lock(&self.run_collector) = Some(Arc::clone(&collector));
            if let Ok(span) = self.telemetry.begin_agent_run("kiana").await {
                *lock(&self.agent_run_span) = Some(span);
            }
        }
        if let Some(collector) = lock(&self.run_collector).clone() {
            // 第 9 周：summary 的 token/cost 与遥测 API call 同源。turn_end 时把
            // canonical 记账结果交给 collector，避免 provider 上报 cost=0 时两边不一致。
            let accounted_usage = match event {
                AgentEvent::TurnEnd {
                    message: AgentMessage::Standard(Message::Assistant(assistant)),
                    ..
                } => self
                    .model_for_message(assistant)
                    .map(|model| account_provider_usage(&model, &assistant.usage, None).usage),
                _ => None,
            };
            collector.observe_event_with_usage(event, accounted_usage.as_ref());
        }
        match event {
            AgentEvent::TurnStart => {
                *lock(&self.turn_tracker) = Some(TurnTracker::new());
                let turn_index = self.turn_index.load(Ordering::SeqCst);
                let model = self
                    .current_model()
                    .map(|model| model.id)
                    .unwrap_or_default();
                if let Ok(span) = self.telemetry.begin_turn(turn_index, &model).await {
                    *lock(&self.turn_span) = Some(span);
                }
            }
            AgentEvent::TurnEnd { message, .. } => {
                let tracker = lock(&self.turn_tracker).take();
                // 先取出 span，避免 `if let` 的临时 MutexGuard 活到 `finish().await`
                // 期间（同一 LocalSet 上的其它任务可能在 await 点阻塞拿锁）。
                let turn_span = lock(&self.turn_span).take();
                if let Some(span) = turn_span {
                    let mut attributes = kiana_telemetry::SpanAttributes::new();
                    if let Some(tracker) = &tracker {
                        attributes.insert(
                            "kiana.turn.duration_ms".into(),
                            kiana_telemetry::AttributeValue::Number(tracker.elapsed_ms()),
                        );
                    }
                    if let AgentMessage::Standard(Message::Assistant(assistant)) = message {
                        attributes.insert(
                            "kiana.turn.stop_reason".into(),
                            kiana_telemetry::AttributeValue::String(stop_reason_label(
                                assistant.stop_reason,
                            )),
                        );
                    }
                    span.span().set_attributes(attributes);
                    span.finish().await;
                }
                self.telemetry.end_turn();
            }
            AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::Assistant(assistant)),
            } => {
                let is_error = assistant.stop_reason == StopReason::Error;
                // 第 9 周成功路径 usage 记账：canonical 价格可用时重算，否则保持
                // provider 上报值；`cost_source` 进入遥测属性。
                let (usage, cost_source) = match self.model_for_message(assistant) {
                    Some(model) => {
                        let accounted = account_provider_usage(&model, &assistant.usage, None);
                        (
                            accounted.usage,
                            Some(accounted.cost_source.as_str().to_string()),
                        )
                    }
                    None => (assistant.usage.clone(), None),
                };
                let _ = self
                    .telemetry
                    .record_api_call(&ApiCallRecord {
                        provider: assistant.provider.clone(),
                        model: assistant.model.clone(),
                        response_model: assistant.response_model.clone(),
                        duration_ms: assistant.duration_ms.unwrap_or(0.0),
                        ttft_ms: None,
                        ttfm_ms: None,
                        usage,
                        cost_source,
                        stop_reason: Some(stop_reason_label(assistant.stop_reason).to_string()),
                        error_type: is_error.then(|| {
                            assistant
                                .error_message
                                .clone()
                                .unwrap_or_else(|| "provider_error".to_string())
                        }),
                    })
                    .await;
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                is_error,
                duration_ms,
                ..
            } => {
                let _ = self
                    .telemetry
                    .record_tool_call(&ToolCallRecord {
                        tool_name: tool_name.clone(),
                        tool_call_id: tool_call_id.clone(),
                        status: if *is_error {
                            ToolStatus::Error
                        } else {
                            ToolStatus::Ok
                        },
                        duration_ms: duration_ms.unwrap_or(0.0),
                        error_type: is_error.then(|| "tool_error".to_string()),
                    })
                    .await;
            }
            AgentEvent::AgentEnd { .. } => {
                let agent_run_span = lock(&self.agent_run_span).take();
                if let Some(span) = agent_run_span {
                    span.finish().await;
                }
                self.telemetry.end_agent_run();
            }
            _ => {}
        }
    }

    async fn handle_agent_event(&self, event: AgentEvent) {
        // TS 里 `message_end` 的替换是原地改对象，因此 `agent_end.messages` 也看到替换后的
        // 消息；Rust 的消息是值，这里用一张 run 内映射把替换应用到 agent_end 的快照。
        let mut event = match event {
            AgentEvent::AgentEnd { messages } => {
                let messages = self.apply_message_replacements(messages);
                AgentEvent::AgentEnd { messages }
            }
            AgentEvent::TurnEnd {
                message,
                tool_results,
            } => {
                // TS 的 `message_end` 替换是原地对象修改，`turn_end.message`/`toolResults` 因此
                // 也是替换后的值；Rust 用替换表映射回来。
                let message = self.effective_message(&message);
                let tool_results: Vec<ToolResultMessage> = tool_results
                    .into_iter()
                    .map(|result| {
                        let effective = self.effective_message(&AgentMessage::Standard(
                            Message::ToolResult(result.clone()),
                        ));
                        match effective {
                            AgentMessage::Standard(Message::ToolResult(updated)) => updated,
                            _ => result,
                        }
                    })
                    .collect();
                AgentEvent::TurnEnd {
                    message,
                    tool_results,
                }
            }
            other => other,
        };
        if !matches!(event, AgentEvent::MessageEnd { .. }) {
            self.observe_run_telemetry(&event).await;
        }
        match &event {
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } if tool_name == "read" => self.remember_instruction_read(tool_call_id, args),
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                is_error,
                ..
            } if tool_name == "read" => self.finish_instruction_read(tool_call_id, *is_error),
            AgentEvent::AgentEnd { .. } => self.clear_instruction_reads(),
            _ => {}
        }
        // run 启动期间请求的 abort 在这里生效（before_agent_start 期间）。
        if matches!(event, AgentEvent::AgentStart)
            && self.agent_run_abort_requested.load(Ordering::SeqCst)
        {
            self.agent.abort();
        }

        // 记录 ctx.executeTool() 的嵌套调用与用量。
        //
        // TS 在 `message_start` 里**原地**给同一条 toolResult 消息补上 `nestedCalls` 与
        // 合并后的 usage，agent-core 在 `message_end` 时推入状态的就是同一个对象。Rust 的
        // 消息是值，agent-core 只在 `message_end` 才把消息放进 state，所以这里分两步：
        // `message_start` 造出替换消息并缓存，事件本身也换成替换消息（扩展/监听者看到与
        // TS 相同的对象）；`message_end` 再把缓存应用到此刻已在 state 里的那条消息。
        if lock(&self.nested_tool_calls).is_some() {
            match &event {
                AgentEvent::MessageStart {
                    message: AgentMessage::Standard(Message::ToolResult(result)),
                } => {
                    let summary = lock(&self.nested_tool_calls)
                        .as_ref()
                        .and_then(|runner| runner.take_record(&result.tool_call_id));
                    if let Some(summary) = summary {
                        let mut updated = result.clone();
                        if let Some(calls) = summary.calls {
                            updated.nested_calls = Some(calls);
                        }
                        if let Some(usage) = summary.usage {
                            updated.usage = Some(match updated.usage {
                                Some(existing) => combine_usage(&existing, &usage),
                                None => usage,
                            });
                        }
                        lock(&self.nested_result_replacements)
                            .insert(result.tool_call_id.clone(), updated.clone());
                        event = AgentEvent::MessageStart {
                            message: AgentMessage::Standard(Message::ToolResult(updated)),
                        };
                    }
                }
                AgentEvent::AgentEnd { .. } => {
                    if let Some(runner) = lock(&self.nested_tool_calls).as_ref() {
                        runner.clear();
                    }
                    lock(&self.nested_result_replacements).clear();
                }
                _ => {}
            }
        }
        if let AgentEvent::MessageEnd { message } = &event
            && let AgentMessage::Standard(Message::ToolResult(result)) = message
            && let Some(updated) =
                lock(&self.nested_result_replacements).remove(&result.tool_call_id)
        {
            let replacement = AgentMessage::Standard(Message::ToolResult(updated.clone()));
            // `turn_end` / `agent_end` / 扩展边界通过这张表把 agent-core 手里的旧值映射
            // 成实际写进 state 与会话文件的值；嵌套 `ctx.executeTool()` 的 usage 与
            // nestedCalls 也必须在这里登记，否则边界 payload 看不到它们。
            lock(&self.message_replacements).insert(
                message_key(message),
                MessageReplacement {
                    original: message.clone(),
                    replacement: replacement.clone(),
                },
            );
            self.replace_agent_message(message, replacement);
            event = AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::ToolResult(updated)),
            };
        }

        // A delivered message has already been drained from the agent's queue.
        if let AgentEvent::MessageStart { message } = &event
            && message.role() == "user"
        {
            self.overflow_recovery_attempted
                .store(false, Ordering::SeqCst);
            self.emit_queue_update();
        } else if matches!(event, AgentEvent::AgentEnd { .. }) {
            self.emit_queue_update();
        }

        // 先发给扩展，再通知公开监听者。
        let replaced_message = self.emit_extension_event(&event).await;
        if let (AgentEvent::MessageEnd { message }, Some(replacement)) = (&event, &replaced_message)
        {
            // TS `_replaceMessageInPlace`：后续请求、agent_end 与监听者都看到替换后的消息。
            self.replace_agent_message(message, replacement.clone());
            lock(&self.message_replacements).insert(
                message_key(message),
                MessageReplacement {
                    original: message.clone(),
                    replacement: replacement.clone(),
                },
            );
        }
        if matches!(event, AgentEvent::AgentEnd { .. }) {
            lock(&self.message_replacements).clear();
        }
        // 第 9 周：collector / OTel 必须看到替换后的消息（与扩展、监听者、会话文件一致）。
        // 放在 `message_end` 替换之后：遥测里的 usage/cost/stop_reason 与持久化值同源。
        if matches!(event, AgentEvent::MessageEnd { .. }) {
            if let Some(replacement) = &replaced_message {
                self.observe_run_telemetry(&AgentEvent::MessageEnd {
                    message: replacement.clone(),
                })
                .await;
            } else {
                self.observe_run_telemetry(&event).await;
            }
        }
        let public_event = match &event {
            AgentEvent::AgentEnd { messages } => {
                // `<memory-context>` 是 per-turn 参考数据，不属于用户 transcript。
                let visible: Vec<AgentMessage> = messages
                    .iter()
                    .filter(|message| !self.is_pending_memory_context(message))
                    .cloned()
                    .collect();
                Some(AgentSessionEvent::AgentEnd {
                    messages: visible,
                    will_retry: self.will_retry_after_agent_end(messages),
                })
            }
            AgentEvent::MessageStart { message } | AgentEvent::MessageEnd { message }
                if self.is_pending_memory_context(message) =>
            {
                None
            }
            _ => match &replaced_message {
                Some(replacement) => session_event_from_agent_event_with_message(
                    &event,
                    ReplacementMessage::Replace(replacement.clone()),
                ),
                None => session_event_from_agent_event(&event),
            },
        };
        if let Some(public_event) = public_event {
            self.emit(public_event);
        }

        // 会话持久化。
        if let AgentEvent::MessageEnd { message } = &event {
            let final_message = replaced_message.clone().unwrap_or_else(|| message.clone());
            let mut entry_id: Option<String> = None;
            // 召回注入的 `<memory-context>` 只参与当前请求，不写会话文件。
            if !self.is_pending_memory_context(&final_message) {
                // InterruptedPrompt 的重放：原 user 消息已经是一条 canonical entry，这里
                // 只建立消息键到原 entry id 的映射，绝不 append 新 user entry。
                let replay = if final_message.role() == "user" {
                    // seed 记录的是扩展替换**之前**的 canonical user 消息键；替换后的
                    // `message_end` 值可能已经不同，因此两个键都要接受。
                    let key = message_key(&final_message);
                    let original_key = message_key(message);
                    let seed = lock(&self.replay_seed);
                    seed.as_ref()
                        .filter(|seed| seed.message_key == key || seed.message_key == original_key)
                        .map(|seed| (seed.entry_id.clone(), seed.message.clone()))
                } else {
                    None
                };
                if let Some((replay_entry_id, seed_message)) = replay {
                    // 扩展替换后的 user 消息不能只存在于 agent state：追加一条
                    // `context_edit` 让会话投影、刷新与恢复都使用替换值（分支里仍然只有
                    // 一条 user entry，不会产生重复 prompt）。
                    if seed_message != final_message
                        && let Some(content) = Self::editable_message_content(&final_message)
                    {
                        let result = self.with_session_mut(|manager| {
                            manager.append_context_edit(
                                &replay_entry_id,
                                Some(ContextEditReplacement { content }),
                            )
                        });
                        if let Err(error) = result {
                            self.record_persistence_error(&error);
                            self.agent.abort();
                            return;
                        }
                    }
                    lock(&self.replay_seed).take();
                    entry_id = Some(replay_entry_id);
                } else if final_message.role() == "custom" {
                    if let Some(custom) = CustomMessage::from_agent_message(&final_message) {
                        match self.with_session_mut(|manager| {
                            manager.append_custom_message_entry(
                                &custom.custom_type,
                                custom.content.clone(),
                                custom.display,
                                custom.details.clone(),
                            )
                        }) {
                            Ok(id) => {
                                // 后台任务终态通知真正落成 canonical 条目后才确认
                                // durable 投递；落盘失败时保持未确认，重启 sweep 会重放。
                                self.ack_background_notification_message(&custom);
                                entry_id = Some(id);
                            }
                            Err(error) => {
                                // TS 的 append 直接抛错：记录并停止当前 run（监听器没有错误通道，
                                // 见 `Core::persistence_error`），后续 message_end 逻辑不再执行。
                                self.record_persistence_error(&error);
                                self.agent.abort();
                                return;
                            }
                        }
                    }
                } else if matches!(
                    final_message.role(),
                    "system" | "user" | "assistant" | "toolResult"
                ) {
                    match self
                        .with_session_mut(|manager| manager.append_message(final_message.clone()))
                    {
                        Ok(id) => entry_id = Some(id),
                        Err(error) => {
                            self.record_persistence_error(&error);
                            self.agent.abort();
                            return;
                        }
                    }
                }
            }
            if let Some(entry_id) = entry_id {
                let mut ids = lock(&self.entry_ids_by_message);
                ids.insert(message_key(message), entry_id.clone());
                ids.insert(message_key(&final_message), entry_id);
            }
            if let Some(assistant) = as_assistant(&final_message) {
                lock(&self.invocation).last_stop_reason = Some(assistant.stop_reason);
                *lock(&self.last_assistant_message) = Some(assistant.clone());
                if assistant.stop_reason != StopReason::Error
                    && assistant.stop_reason != StopReason::Length
                {
                    self.overflow_recovery_attempted
                        .store(false, Ordering::SeqCst);
                }
                let retry_attempt = self.retry_attempt.load(Ordering::SeqCst);
                if assistant.stop_reason != StopReason::Error && retry_attempt > 0 {
                    self.emit(AgentSessionEvent::AutoRetryEnd {
                        success: true,
                        attempt: retry_attempt,
                        final_error: None,
                    });
                    self.retry_attempt.store(0, Ordering::SeqCst);
                }
            }
        }

        // turn 结束后冲刷上下文型自定义消息。
        if matches!(event, AgentEvent::TurnEnd { .. }) {
            self.flush_pending_custom_messages();
        }
    }

    /// 把 run 内记录的消息替换应用到一组快照消息（对应 TS 原地替换后的可见性）。
    fn apply_message_replacements(&self, messages: Vec<AgentMessage>) -> Vec<AgentMessage> {
        if lock(&self.message_replacements).is_empty() {
            return messages;
        }
        messages
            .into_iter()
            .map(|message| self.effective_message(&message))
            .collect()
    }

    /// 单条消息的有效值：扩展 `message_end` 的替换（TS 的原地改对象在 Rust 里是值替换）。
    ///
    /// agent-core 的循环仍持有替换前的值（`turn_end.message`、`agent_end.messages` 等），
    /// 这里沿替换链查找最终值（嵌套 tool result 的替换 → 扩展替换是两跳）。命中不到时，
    /// assistant 消息按 toolCall 身份兜底：`prepareArguments` 在 `message_end` 之后改写参数，
    /// 内容键已经和替换登记时不同。
    fn effective_message(&self, message: &AgentMessage) -> AgentMessage {
        let replacements = lock(&self.message_replacements);
        if replacements.is_empty() {
            return message.clone();
        }
        let key = message_key(message);
        let mut prepared = None;
        let mut current = message;
        if !replacements.contains_key(&key)
            && let Some(entry) = replacements.values().rev().find(|entry| {
                entry.replacement != *message
                    && Self::same_assistant_tool_calls(&entry.original, message)
            })
        {
            let mut replacement = entry.replacement.clone();
            Self::merge_tool_call_arguments(&mut replacement, message, &entry.original);
            current = prepared.insert(replacement);
        }
        let mut visited = HashSet::new();
        while let Some((key, entry)) = replacements.get_key_value(&message_key(current)) {
            if !visited.insert(key) {
                break;
            }
            current = &entry.replacement;
        }
        current.clone()
    }

    /// 用替换消息更新 agent 状态（对应 TS 的 `_replaceMessageInPlace`）。
    fn replace_agent_message(&self, target: &AgentMessage, replacement: AgentMessage) {
        let key = message_key(target);
        let mut messages = self.agent.messages();
        if let Some(index) = messages
            .iter()
            .position(|message| message_key(message) == key)
        {
            messages[index] = replacement;
            self.agent.set_messages(messages);
        }
    }

    /// 发扩展事件；`message_end` 可能返回替换消息。
    async fn emit_extension_event(&self, event: &AgentEvent) -> Option<AgentMessage> {
        let runner = self.runner()?;
        match event {
            AgentEvent::AgentStart => {
                self.turn_index.store(0, Ordering::SeqCst);
                let _ = runner
                    .emit(ExtensionEvent::AgentStart(AgentStartEvent {
                        event_type: AgentStartEventType::AgentStart,
                    }))
                    .await;
                None
            }
            AgentEvent::AgentEnd { messages } => {
                let _ = runner
                    .emit(ExtensionEvent::AgentEnd(AgentEndEvent {
                        event_type: AgentEndEventType::AgentEnd,
                        messages: messages.clone(),
                    }))
                    .await;
                None
            }
            AgentEvent::TurnStart => {
                let turn_index = self.turn_index.load(Ordering::SeqCst);
                let _ = runner
                    .emit(ExtensionEvent::TurnStart(TurnStartEvent {
                        event_type: TurnStartEventType::TurnStart,
                        turn_index,
                        timestamp: now_ms(),
                    }))
                    .await;
                None
            }
            AgentEvent::TurnEnd {
                message,
                tool_results,
            } => {
                if let AgentMessage::Standard(Message::Assistant(assistant)) = message {
                    let key = message_key(message);
                    let was_dispatched = lock(&self.boundary_dispatched_messages).remove(&key);
                    if !was_dispatched {
                        let _ = self
                            .dispatch_turn_end_boundary(assistant, tool_results)
                            .await;
                    }
                }
                self.turn_index.fetch_add(1, Ordering::SeqCst);
                None
            }
            AgentEvent::MessageStart { message } => {
                let _ = runner
                    .emit(ExtensionEvent::MessageStart(MessageStartEvent {
                        event_type: MessageStartEventType::MessageStart,
                        message: message.clone(),
                    }))
                    .await;
                None
            }
            AgentEvent::MessageUpdate {
                assistant_message_event,
                message,
            } => {
                let _ = runner
                    .emit(ExtensionEvent::MessageUpdate(MessageUpdateEvent {
                        event_type: MessageUpdateEventType::MessageUpdate,
                        message: message.clone(),
                        assistant_message_event: assistant_message_event.clone(),
                    }))
                    .await;
                None
            }
            AgentEvent::MessageEnd { message } => {
                match runner
                    .emit_message_end(MessageEndEvent {
                        event_type: kiana_ext_api::events::MessageEndEventType::MessageEnd,
                        message: message.clone(),
                    })
                    .await
                {
                    Ok(replacement) => replacement.map(|replacement| {
                        if replacement.role() != "user"
                            && replacement.role() != "assistant"
                            && replacement.role() != "toolResult"
                            && replacement.role() != "custom"
                        {
                            return replacement;
                        }
                        // `content == null` 归一为空数组（未类型化扩展可能返回 null）。
                        normalize_message_content(replacement)
                    }),
                    Err(_) => None,
                }
            }
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                let _ = runner
                    .emit(ExtensionEvent::ToolExecutionStart(
                        ToolExecutionStartEvent {
                            event_type: ToolExecutionStartEventType::ToolExecutionStart,
                            tool_call_id: tool_call_id.clone(),
                            tool_name: tool_name.clone(),
                            args: args.clone(),
                            parent_tool_call_id: None,
                        },
                    ))
                    .await;
                None
            }
            AgentEvent::ToolExecutionUpdate {
                tool_call_id,
                tool_name,
                args,
                partial_result,
            } => {
                let _ = runner
                    .emit(ExtensionEvent::ToolExecutionUpdate(
                        ToolExecutionUpdateEvent {
                            event_type: ToolExecutionUpdateEventType::ToolExecutionUpdate,
                            tool_call_id: tool_call_id.clone(),
                            tool_name: tool_name.clone(),
                            args: args.clone(),
                            partial_result: partial_result.clone(),
                            parent_tool_call_id: None,
                        },
                    ))
                    .await;
                None
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                result,
                is_error,
                duration_ms,
            } => {
                let _ = runner
                    .emit(ExtensionEvent::ToolExecutionEnd(ToolExecutionEndEvent {
                        event_type: ToolExecutionEndEventType::ToolExecutionEnd,
                        tool_call_id: tool_call_id.clone(),
                        tool_name: tool_name.clone(),
                        result: result.clone(),
                        is_error: *is_error,
                        duration_ms: duration_ms.map(|value| value as u64),
                        parent_tool_call_id: None,
                    }))
                    .await;
                None
            }
        }
    }

    fn will_retry_after_agent_end(&self, messages: &[AgentMessage]) -> bool {
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            return false;
        }
        let settings = self.settings_manager.get_retry_settings();
        let retry_attempt = self.retry_attempt.load(Ordering::SeqCst);
        if !settings.enabled || retry_attempt as f64 >= settings.max_retries {
            return false;
        }
        for message in messages.iter().rev() {
            if let Some(assistant) = as_assistant(message) {
                return self.is_retryable_error(assistant);
            }
        }
        false
    }

    // -- 消息身份 -----------------------------------------------------------

    /// 找到一条消息对应的持久化条目 id（边界事件需要）。三级查找：先查
    /// `entry_ids_by_message` 缓存，再倒序扫描当前分支，最后按 agent state 的消息
    /// 位置对齐到投影条目（第三级命中后写入缓存）。返回 `None` 表示消息还没有落盘。
    pub(super) fn find_persisted_message_entry_id(&self, message: &AgentMessage) -> Option<String> {
        // 扩展 message_end 替换后的消息才是 agent state / 会话里持久化的那个值。
        let effective = self.effective_message(message);
        let message = &effective;
        let key = message_key(message);
        if let Some(mapped) = lock(&self.entry_ids_by_message).get(&key) {
            return Some(mapped.clone());
        }
        for entry in self.branch().iter().rev() {
            if let SessionEntry::Message(entry_message) = entry
                && (message_key(&entry_message.message) == key
                    || Self::same_assistant_tool_calls(&entry_message.message, message))
            {
                let id = entry.id().to_string();
                // 工具参数被 `prepareArguments` 就地改写后，消息键与落盘时不同；按
                // toolCall id 命中的条目同样缓存到改写后的键上，后续边界查询直接命中。
                lock(&self.entry_ids_by_message).insert(key, id.clone());
                return Some(id);
            }
        }
        let messages = self.agent.messages();
        let message_index = messages
            .iter()
            .position(|candidate| message_key(candidate) == key)?;
        let projection = self.projection();
        let mut projected_index = 0usize;
        for entry in &projection.entries {
            for _ in 0..entry.messages.len() {
                if projected_index == message_index {
                    let id = entry.source_entry.id().to_string();
                    lock(&self.entry_ids_by_message).insert(key, id.clone());
                    return Some(id);
                }
                projected_index += 1;
            }
        }
        None
    }

    /// 重放 user 消息中可写进 `context_edit` 的 content。
    fn editable_message_content(message: &AgentMessage) -> Option<serde_json::Value> {
        let content = match message {
            AgentMessage::Standard(Message::User(user)) => {
                serde_json::to_value(&user.content).ok()?
            }
            AgentMessage::Custom(object) => object.get("content")?.clone(),
            _ => return None,
        };
        (content.is_string() || content.is_array()).then_some(content)
    }

    /// 按 toolCall id 合并实际改写的参数，保留其他调用的扩展编辑。
    fn merge_tool_call_arguments(
        target: &mut AgentMessage,
        source: &AgentMessage,
        original: &AgentMessage,
    ) {
        let (
            AgentMessage::Standard(Message::Assistant(target)),
            AgentMessage::Standard(Message::Assistant(source)),
            AgentMessage::Standard(Message::Assistant(original)),
        ) = (target, source, original)
        else {
            return;
        };
        use kiana_ai::types::AssistantContentBlock::ToolCall;
        for (source, original) in source.content.iter().zip(&original.content) {
            if let (ToolCall(source), ToolCall(original)) = (source, original)
                && source.id == original.id
                && source.arguments != original.arguments
                && let Some(ToolCall(target)) = target
                    .content
                    .iter_mut()
                    .find(|block| matches!(block, ToolCall(call) if call.id == source.id))
            {
                target.arguments = source.arguments.clone();
            }
        }
    }

    /// 两条 assistant 消息是否是同一轮输出的“同一身份”。
    ///
    /// `prepareArguments` 会在 `message_end` 之后原地改写 toolCall 参数，导致消息键变化，
    /// 但 toolCall id 序列、timestamp 与内容块结构不变。持久化条目只可能是改写前的值，
    /// 边界查询靠这个判据把它找回来。
    fn same_assistant_tool_calls(left: &AgentMessage, right: &AgentMessage) -> bool {
        let (
            AgentMessage::Standard(Message::Assistant(left)),
            AgentMessage::Standard(Message::Assistant(right)),
        ) = (left, right)
        else {
            return false;
        };
        if left.timestamp != right.timestamp {
            return false;
        }
        let ids = |message: &kiana_ai::types::AssistantMessage| -> Vec<String> {
            message
                .content
                .iter()
                .filter_map(|block| match block {
                    kiana_ai::types::AssistantContentBlock::ToolCall(call) => Some(call.id.clone()),
                    _ => None,
                })
                .collect()
        };
        let left_ids = ids(left);
        !left_ids.is_empty() && left_ids == ids(right)
    }

    pub(super) fn find_last_assistant_message(&self) -> Option<AssistantMessage> {
        self.agent
            .messages()
            .iter()
            .rev()
            .find_map(|message| as_assistant(message).cloned())
    }

    // -- 上下文刷新 ---------------------------------------------------------

    /// 按会话文件的持久化投影整体重建 agent 消息与「消息键 → 条目 id」映射。
    /// 任何直接改写会话（压缩、树导航、context_edit）之后都必须调用它，让 agent 状态
    /// 与磁盘状态重新对齐。
    pub(super) fn refresh_finalized_context(&self) {
        self.refresh_finalized_context_inner(false);
    }

    /// 会话打开时的恢复刷新：在重建消息视图的同时只修请求视图。
    ///
    /// 孤儿/重复 tool result 从本次请求的 messages 中移除，但 canonical transcript
    /// 不变（[`repair_request_view`] 不写回 SessionManager）。
    pub(super) fn refresh_finalized_context_with_recovery(&self) {
        self.refresh_finalized_context_inner(true);
    }

    fn refresh_finalized_context_inner(&self, _apply_recovery: bool) {
        let projection = self.projection();
        {
            let mut ids = lock(&self.entry_ids_by_message);
            ids.clear();
            for entry in &projection.entries {
                for message in &entry.messages {
                    ids.insert(message_key(message), entry.source_entry.id().to_string());
                }
            }
        }
        // 每次重建 finalized 视图都重新分类并应用请求视图修复。只在会话打开时修一次会
        // 让树导航/压缩之后的刷新把未修复的 canonical 投影重新灌回 agent 历史，孤儿/
        // 重复 tool_result 会重新进入请求视图（wire-E §6.9）。
        let plan = self.with_session(plan_manager_recovery);
        let messages = repair_request_view(&projection.messages, &plan).messages;
        self.agent.set_messages(messages);
    }

    /// 会话打开时的分类是否需要刷新消息视图（Clean 不需要）。
    pub(super) fn recovery_needs_refresh(&self) -> bool {
        lock(&self.initial_recovery)
            .as_ref()
            .is_some_and(|plan| plan.classification.class != RecoveryClass::Clean)
    }

    /// 该 entry id 是否已经**派发过**重放（canonical 里的 `kiana.recovery-replay` 标记）。
    ///
    /// 只看 dispatched，不看 intent：intent 表示“计划重放”，失败后允许重试。
    pub(super) fn recovery_replay_recorded(&self, entry_id: &str) -> bool {
        self.branch().iter().any(|entry| match entry {
            kiana_session_core::session_manager::SessionEntry::Custom(custom) => {
                custom.custom_type == RECOVERY_REPLAY_MARKER
                    && custom
                        .data
                        .as_ref()
                        .and_then(JsonValue::as_str)
                        .is_some_and(|value| value == entry_id)
            }
            _ => false,
        })
    }

    /// 持久化“已派发”标记（custom entry，不进入 LLM 上下文）。
    pub(super) fn record_recovery_replay(&self, entry_id: &str) -> Result<(), AgentSessionError> {
        let data = JsonValue::String(entry_id.to_string());
        self.with_session_mut(|manager| {
            manager.append_custom_entry(RECOVERY_REPLAY_MARKER, Some(data.clone()))
        })
        .map_err(|error| AgentSessionError::other(error.to_string()))?;
        Ok(())
    }

    /// 该 entry id 是否已有重放意图（避免重试时重复写 intent）。
    pub(super) fn recovery_replay_intent_recorded(&self, entry_id: &str) -> bool {
        self.branch().iter().any(|entry| match entry {
            kiana_session_core::session_manager::SessionEntry::Custom(custom) => {
                custom.custom_type == RECOVERY_REPLAY_INTENT
                    && custom
                        .data
                        .as_ref()
                        .and_then(JsonValue::as_str)
                        .is_some_and(|value| value == entry_id)
            }
            _ => false,
        })
    }

    /// 持久化重放意图（发请求前写入；失败不阻止本次尝试）。
    pub(super) fn record_recovery_replay_intent(
        &self,
        entry_id: &str,
    ) -> Result<(), AgentSessionError> {
        let data = JsonValue::String(entry_id.to_string());
        self.with_session_mut(|manager| {
            manager.append_custom_entry(RECOVERY_REPLAY_INTENT, Some(data.clone()))
        })
        .map_err(|error| AgentSessionError::other(error.to_string()))?;
        Ok(())
    }

    /// 用原 user 消息启动一次重放 run：不新增 canonical user entry。
    pub(super) async fn start_recovery_replay(
        &self,
        message: kiana_agent_core::AgentMessage,
        entry_id: String,
    ) -> Result<(), AgentSessionError> {
        let text = agent_message_text(&message);
        let key = message_key(&message);
        *lock(&self.replay_seed) = Some(RecoveryReplaySeed {
            entry_id,
            message_key: key,
            message,
        });
        self.start_run(
            BeforeAgentStartTrigger::User {
                prompt: text,
                images: None,
            },
            None,
        )
        .await
    }
}
