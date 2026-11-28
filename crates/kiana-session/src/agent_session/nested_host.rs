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
///
/// TS 的 `getTools` 是活回调（`() => this._getCallableTools()`），因此这里每次读取都
/// 重新解析；`NestedToolCallHost::get_tools` 返回借用切片，所以刷新后的快照必须是稳定
/// 地址（见 [`SessionNestedHost::get_tools`]）。
pub(super) struct SessionNestedHost {
    pub(super) core: Weak<Core>,
    pub(super) tools: Mutex<NestedToolCache>,
}

/// `get_tools` 的稳定快照缓存。
pub(super) struct NestedToolCache {
    pub(super) signature: Vec<(String, Option<kiana_agent_core::types::ToolExecutionMode>)>,
    pub(super) tools: &'static [AgentTool],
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
    fn get_tools(&self) -> &[AgentTool] {
        // 与 TS 的活回调一致：按调用时的 callable 工具集决定独占执行（`run_tool_call`
        // 本身已经重新解析工具）。返回类型是借用切片，因此快照只在签名变化时替换；
        // 旧快照泄漏是有界的（每次工具集/执行模式变化一次）。
        let Some(core) = self.core.upgrade() else {
            return &[];
        };
        let current = core.get_callable_tools();
        let signature: Vec<(String, Option<kiana_agent_core::types::ToolExecutionMode>)> = current
            .iter()
            .map(|tool| (tool.name.clone(), tool.execution_mode))
            .collect();
        let mut cache = lock(&self.tools);
        if cache.signature != signature {
            cache.tools = Box::leak(current.into_boxed_slice());
            cache.signature = signature;
        }
        cache.tools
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
                        .flatten()
                    })
                }));

            // `on_update` 是带 `'a` 生命周期的局部 future 工厂，而 `ToolUpdateSink` 要求
            // `'static + Send + Sync`。sink 由本次 `run_tool_call` 独占，只在其 poll 期间被
            // 调用（调用栈仍在 `on_update` 的借用期内），因此用裸指针跨过类型系统的 `'a`
            // 是安全的；本地 future 用同线程 LocalSet 桥同步驱动。
            struct UpdatePtr<F>(usize, std::marker::PhantomData<fn() -> F>);
            impl<F> Copy for UpdatePtr<F> {}
            impl<F> Clone for UpdatePtr<F> {
                fn clone(&self) -> Self {
                    *self
                }
            }
            let on_update_ptr =
                UpdatePtr::<F>(&on_update as *const F as usize, std::marker::PhantomData);
            let on_update_sink: kiana_agent_core::agent_loop::ToolUpdateSink =
                Arc::new(move |partial| {
                    let address = on_update_ptr.0;
                    Box::pin(async move {
                        // SAFETY: 见上；run_tool_call 在 `on_update` 仍存活时调用 sink。
                        let on_update = unsafe { &*(address as *const F) };
                        let _ = run_local_blocking(on_update(partial));
                    })
                });

            run_tool_call(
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
            )
            .await
        })
    }

    fn emit<'a>(&'a self, event: NestedToolExecutionEvent) -> LocalFuture<'a, ()> {
        let core = self.core.clone();
        Box::pin(async move {
            // 扩展派发需要同线程 LocalSet（`runner.emit` 是 !Send），但 trait 的 future
            // 带 `Send` 约束：用同步桥把 !Send 部分留在当前线程。
            dispatch_local(async move {
                if let Some(core) = core.upgrade() {
                    emit_nested_tool_event(&core, event).await;
                }
            })
            .await;
        })
    }
}
