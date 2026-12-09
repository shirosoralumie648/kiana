//! 会话内部状态辅助类型和嵌套工具调用宿主。
//! Core 使用这些类型管理会话状态，宿主为嵌套执行提供工具快照并转发事件。

use super::*;

// ============================================================================
// Private state helpers
// ============================================================================

/// 「下一条 user 消息」投递方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeliverMode {
    Steer,
    FollowUp,
}

/// `_deferredSettledActions` 的条目（TS 是闭包；Rust 用可枚举的操作避免持有非 Send 的
/// `AgentSession`）。
#[derive(Clone)]
pub(super) enum DeferredSettledAction {
    Prompt {
        text: String,
        options: PromptOptions,
        replay_session_id: Option<String>,
    },
    CustomMessage {
        message: CustomMessage,
        trigger_turn: Option<bool>,
        deliver_as: Option<DeliverAs>,
    },
}

/// 工具名匹配器（`allowedTools` / `excludedTools`）。
pub(super) type ToolNameMatcher = Arc<dyn Fn(&str) -> bool + Send + Sync>;
/// `ctx.getSystemPromptOptions()` 的动作。
pub(super) type GetSystemPromptOptionsAction =
    Arc<dyn Fn() -> BuildSystemPromptOptions + Send + Sync>;
/// `ctx.executeTool()` 的动作。
pub(super) type ExecuteToolAction = Arc<
    dyn Fn(
            String,
            String,
            serde_json::Value,
            ExecuteToolOptions,
        ) -> kiana_agent_core::types::BoxFuture<'static, AgentToolCallOutcome>
        + Send
        + Sync,
>;
/// `ctx.tools` 的动作。
pub(super) type GetCallableToolsAction = Arc<dyn Fn() -> Vec<AgentTool> + Send + Sync>;
/// 扩展注册原生 provider 的动作。
pub(super) type RegisterNativeProviderAction =
    Arc<dyn Fn(Arc<dyn kiana_ai::models::Provider>) + Send + Sync>;
/// `executeBash` 的流式输出回调。
pub(super) type BashChunkCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// 工具定义 + 来源。
#[derive(Clone)]
pub(super) struct ToolDefinitionEntry {
    pub(super) definition: ToolDefinition,
    pub(super) source_info: SourceInfo,
}

/// 命令清单快照（扩展 `getCommands` 与 `slashCommands` 用）。
#[derive(Default)]
pub(super) struct CommandSources {
    pub(super) prompts: Vec<PromptTemplate>,
    pub(super) skills: Vec<Skill>,
    pub(super) context_files: Vec<kiana_ext_api::system_prompt::ContextFile>,
    pub(super) system_prompt: Option<String>,
    pub(super) append_system_prompt: Vec<String>,
}

/// 嵌套工具调用的宿主（实现 `NestedToolCallHost`）。
pub(super) struct SessionNestedHost {
    pub(super) core: Weak<Core>,
}

/// 把嵌套工具执行事件发给扩展与公开监听者（TS `NestedToolCallRunner.emit` 的宿主实现）。
async fn emit_nested_tool_event(core: &Core, event: NestedToolExecutionEvent) {
    if let Some(runner) = core.runner() {
        let extension_event = match &event {
            NestedToolExecutionEvent::Start {
                tool_call_id,
                tool_name,
                args,
                parent_tool_call_id,
            } => Some(ExtensionEvent::ToolExecutionStart(
                ToolExecutionStartEvent {
                    event_type: ToolExecutionStartEventType::ToolExecutionStart,
                    tool_call_id: tool_call_id.clone(),
                    tool_name: tool_name.clone(),
                    args: args.clone(),
                    parent_tool_call_id: Some(parent_tool_call_id.clone()),
                },
            )),
            NestedToolExecutionEvent::Update {
                tool_call_id,
                tool_name,
                args,
                partial_result,
                parent_tool_call_id,
            } => Some(ExtensionEvent::ToolExecutionUpdate(
                ToolExecutionUpdateEvent {
                    event_type: ToolExecutionUpdateEventType::ToolExecutionUpdate,
                    tool_call_id: tool_call_id.clone(),
                    tool_name: tool_name.clone(),
                    args: args.clone(),
                    partial_result: serde_json::to_value(partial_result)
                        .unwrap_or(serde_json::Value::Null),
                    parent_tool_call_id: Some(parent_tool_call_id.clone()),
                },
            )),
            NestedToolExecutionEvent::End {
                tool_call_id,
                tool_name,
                result,
                is_error,
                duration_ms,
                parent_tool_call_id,
            } => Some(ExtensionEvent::ToolExecutionEnd(ToolExecutionEndEvent {
                event_type: ToolExecutionEndEventType::ToolExecutionEnd,
                tool_call_id: tool_call_id.clone(),
                tool_name: tool_name.clone(),
                result: serde_json::to_value(result).unwrap_or(serde_json::Value::Null),
                is_error: *is_error,
                duration_ms: duration_ms.map(|value| value as u64),
                parent_tool_call_id: Some(parent_tool_call_id.clone()),
            })),
        };
        if let Some(extension_event) = extension_event {
            let _ = runner.emit(extension_event).await;
        }
    }
    let public_event = match event {
        NestedToolExecutionEvent::Start {
            tool_call_id,
            tool_name,
            args,
            parent_tool_call_id,
        } => Some(AgentSessionEvent::ToolExecutionStart {
            tool_call_id,
            tool_name,
            args,
            parent_tool_call_id: Some(parent_tool_call_id),
        }),
        NestedToolExecutionEvent::Update {
            tool_call_id,
            tool_name,
            args,
            partial_result,
            parent_tool_call_id,
        } => Some(AgentSessionEvent::ToolExecutionUpdate {
            tool_call_id,
            tool_name,
            args,
            partial_result: serde_json::to_value(partial_result).unwrap_or(serde_json::Value::Null),
            parent_tool_call_id: Some(parent_tool_call_id),
        }),
        NestedToolExecutionEvent::End {
            tool_call_id,
            tool_name,
            result,
            is_error,
            duration_ms,
            parent_tool_call_id,
        } => Some(AgentSessionEvent::ToolExecutionEnd {
            tool_call_id,
            tool_name,
            result: serde_json::to_value(result).unwrap_or(serde_json::Value::Null),
            is_error,
            duration_ms,
            parent_tool_call_id: Some(parent_tool_call_id),
        }),
    };
    if let Some(public_event) = public_event {
        core.emit(public_event);
    }
}

/// 嵌套调用开始前会话已释放（或找不到宿主 assistant 消息）时返回的错误结果：
/// 正文固定为 "No assistant message issued this call" 且 `is_error` 为真。
fn nested_no_assistant_outcome(tool_call: AgentToolCall) -> AgentToolCallOutcome {
    AgentToolCallOutcome {
        tool_call,
        result: kiana_agent_core::AgentToolResult {
            content: vec![text_content("No assistant message issued this call")],
            details: serde_json::Value::Null,
            structured_content: None,
            usage: None,
            is_error: None,
            terminate: None,
        },
        is_error: true,
        duration_ms: None,
    }
}

impl NestedToolCallHost for SessionNestedHost {
    fn get_tools(&self) -> Vec<AgentTool> {
        self.core
            .upgrade()
            .map(|core| core.get_callable_tools())
            .unwrap_or_default()
    }

    fn is_sequential(&self) -> bool {
        self.core
            .upgrade()
            .map(|core| {
                core.agent.tool_execution() == kiana_agent_core::ToolExecutionMode::Sequential
            })
            .unwrap_or(false)
    }

    fn run_tool_call<'a, F>(
        &'a self,
        tool_call: AgentToolCall,
        parent_tool_call_id: &'a str,
        signal: Option<&'a kiana_ai::utils::abort::AbortScope>,
        on_update: F,
    ) -> LocalFuture<'a, AgentToolCallOutcome>
    where
        F: Fn(kiana_agent_core::AgentToolResult<serde_json::Value>) -> LocalFuture<'a, ()>
            + Send
            + 'a,
    {
        let core = self.core.upgrade();
        let parent = parent_tool_call_id.to_string();
        let signal = signal.map(|signal| signal.token());
        Box::pin(async move {
            // SEC-01-06：子代理工具执行期间安装的作用域优先。嵌套调用必须使用发起它
            // 的 Agent 的工具池与权限上下文，而不是父会话的注册表/策略。
            if let Some(scope) = kiana_extensions::runner::current_nested_tool_scope() {
                let outcome = scope
                    .dispatcher
                    .execute(
                        &tool_call.id,
                        &tool_call.name,
                        serde_json::to_value(&tool_call.arguments)
                            .unwrap_or(serde_json::Value::Null),
                        signal.as_ref(),
                        None,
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
                    tool_call,
                    result,
                    is_error,
                    duration_ms: None,
                };
            }
            let Some(core) = core else {
                return nested_no_assistant_outcome(tool_call);
            };
            let Some(assistant_message) = core.find_last_assistant_message() else {
                return nested_no_assistant_outcome(tool_call);
            };
            let state = core.agent.state();
            // 工具按调用时解析（TS 的 `getTools` 是活回调），不依赖 runner 创建时的快照。
            let tools = core.get_callable_tools();
            let context = AgentContext {
                messages: state.messages,
                tools: Some(state.tools),
            };

            // before/after 钩子与模型发起的调用共享同一实现（带 `parentToolCallId`）。
            let before_core = self.core.clone();
            let before_parent = parent.clone();
            let before_tool_call: Option<kiana_agent_core::types::BeforeToolCallFn> = Some(
                Arc::new(move |context, _signal| {
                    let core = before_core.clone();
                    let parent = before_parent.clone();
                    Box::pin(async move {
                        match dispatch_local(async move {
                            match core.upgrade() {
                                Some(core) => core.before_tool_call(context, Some(parent)).await,
                                None => None,
                            }
                        })
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => Some(kiana_agent_core::types::BeforeToolCallResult {
                                block: Some(true),
                                reason: Some(
                                    "permission context unavailable: session runtime dispatch failed or is not running"
                                        .to_string(),
                                ),
                                terminate: Some(false),
                            }),
                        }
                    })
                }),
            );
            let after_core = self.core.clone();
            let after_parent = parent.clone();
            let after_tool_call: Option<kiana_agent_core::types::AfterToolCallFn> =
                Some(Arc::new(move |context, _signal| {
                    let core = after_core.clone();
                    let parent = after_parent.clone();
                    Box::pin(async move {
                        dispatch_local(async move {
                            match core.upgrade() {
                                Some(core) => core.after_tool_call(context, Some(parent)).await,
                                None => None,
                            }
                        })
                        .await
                        .unwrap_or_default()
                    })
                }));

            let (updates, mut receiver) = tokio::sync::mpsc::unbounded_channel();
            let on_update_sink: kiana_agent_core::agent_loop::ToolUpdateSink =
                Arc::new(move |partial| {
                    let (ack, delivered) = tokio::sync::oneshot::channel();
                    let sent = updates.send((partial, ack)).is_ok();
                    Box::pin(async move {
                        if sent {
                            let _ = delivered.await;
                        }
                    })
                });

            let execution = run_tool_call(
                tool_call,
                RunToolCallOptions {
                    tools,
                    assistant_message,
                    context,
                    before_tool_call,
                    after_tool_call,
                    signal,
                    on_update: Some(on_update_sink),
                },
            );
            tokio::pin!(execution);
            loop {
                tokio::select! {
                    result = &mut execution => return result,
                    update = receiver.recv() => match update {
                        Some((partial, ack)) => {
                            on_update(partial).await;
                            let _ = ack.send(());
                        }
                        None => return execution.await,
                    },
                }
            }
        })
    }

    fn emit<'a>(&'a self, event: NestedToolExecutionEvent) -> LocalFuture<'a, ()> {
        let core = self.core.clone();
        Box::pin(async move {
            // 扩展派发需要同线程 LocalSet（`runner.emit` 是 !Send），但 trait 的 future
            // 带 `Send` 约束：用同步桥把 !Send 部分留在当前线程。
            let _ = dispatch_local(async move {
                if let Some(core) = core.upgrade() {
                    emit_nested_tool_event(&core, event).await;
                }
            })
            .await;
        })
    }
}
