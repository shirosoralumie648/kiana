# `kiana-agent-core` Rust API

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 工作区 Rust 调用方如何创建 Agent、接入模型流、注册工具、观察运行与使用诊断接口 |
| 负责维护者 | `crates/kiana-agent-core/` 维护者；涉及模型与凭据时由 `kiana-ai`、`kiana-config` 和 `kiana-session` 维护者共同核对 |
| 最后核对 | 2026-12-13 |
| 权威性 | 说明当前公开 Rust 类型和行为。签名以 crate 源码为准，本页示例用于解释接入方式 |

## 使用范围

`kiana-agent-core` 提供有状态的 Agent、低层 agent loop、工具执行、预算和运行观察接口。根工作区中的 `kiana-session` 使用它驱动会话。该 crate 在 `Cargo.toml` 中设置 `publish = false`，因此本文面向仓库工作区调用方，不承诺独立发布的外部兼容周期。

`crates/kiana-agent-core/src/lib.rs` 会把 crate 根目录的 README 纳入 Rust API 文档。crate README 保留本页链接，接口和接入说明集中在本文维护。

工作区调用方可以在 crate manifest 中声明：

```toml
[dependencies]
kiana-agent-core = { workspace = true }
kiana-ai = { workspace = true }
tokio = { workspace = true }
```

## 创建 Agent 并执行一轮

下面的例子使用本地构造的响应流，不访问模型服务，也不需要凭据。它展示 Agent 的最小生命周期。

```rust
use std::sync::Arc;

use kiana_agent_core::{Agent, AgentOptions};
use kiana_ai::{
    AssistantMessageEventStream,
    types::{
        AssistantContentBlock, AssistantMessage, StopReason, TextContent, TextKind,
    },
};

#[tokio::main]
async fn main() -> Result<(), kiana_agent_core::AgentError> {
    let agent = Agent::new(AgentOptions {
        stream_fn: Some(Arc::new(|_, _, _| {
            Box::pin(async {
                let stream = AssistantMessageEventStream::new();
                stream.end(AssistantMessage {
                    content: vec![AssistantContentBlock::Text(TextContent {
                        kind_text: TextKind::Text,
                        text: "Hello from Kiana".into(),
                        text_signature: None,
                    })],
                    stop_reason: StopReason::Stop,
                    ..AssistantMessage::default()
                });
                Ok(stream)
            })
        }))),
        ..Default::default()
    })?;

    agent.prompt_text("Say hello.").await?;
    assert_eq!(agent.messages().last().unwrap().role(), "assistant");
    Ok(())
}
```

`Agent::new` needs `AgentOptions::stream_fn` or a process-wide fallback installed with `set_default_stream_fn` before construction. The constructor keeps the resolved stream function. Replacing the fallback later affects new agents, while an existing agent keeps its copy.

`prompt_text` creates a user message and starts a run. `prompt` accepts one `AgentMessage`; `prompt_messages` accepts a batch; `prompt_text_with_images` creates a user message with text and image blocks. These methods return a future that waits for the run. In a Tokio runtime, the run is scheduled when the method is called. Dropping the returned future does not cancel the run. Call `abort()` to request cancellation and `wait_for_idle().await` to wait for it to finish.

## Connect a model stream

`StreamFn` receives a `Model`, a `TranscriptContext`, and optional `SimpleStreamOptions`. It returns a future resolving to `AssistantMessageEventStream` or `AiError`. A workspace caller may adapt a `kiana-ai` provider stream to this function shape. With `kiana-ai::compat::stream_simple`, the stream call accepts `&Model`, `transcript.as_context()`, and `SimpleStreamOptions`.

The minimal example above does not exercise provider selection or authentication. A live model requires a valid model definition and credentials resolved for that provider. Product sessions use `kiana-config::models::runtime::ModelRuntime` and session wiring for model selection and credential handling. A custom host should use the corresponding `kiana-ai` authentication path and verify its provider-specific behavior.

The process-wide default is convenient for hosts that share one stream adapter. `AgentOptions::stream_fn` keeps provider selection explicit per agent and avoids coupling agents with different runtime configuration.

## Register tools

`AgentTool` contains the model-visible name, description, JSON Schema parameters, and an `AgentToolExecute` implementation. Register tools through `AgentInitialState::tools` or `agent.set_tools(...)`. The loop validates model arguments against the declared schema before execution.

`AgentOptions::before_tool_call` can inspect or block a validated call. `after_tool_call` can revise the result of a call that ran. A tool executor returning `AgentToolError` produces an error tool result and does not reject the whole Agent run. Calls blocked or rejected before execution do not pass through the after hook.

`AgentToolResult::content` is returned to the model. `details` and `structured_content` are additional structured data for logs or UI consumers. Keep those purposes separate when building host integrations.

## Observe events and manage input

Subscribe with `agent.subscribe(...)` to receive typed `AgentEvent` values. Events include run and turn boundaries, streaming message updates, and tool execution start, update, and end. Listeners are awaited serially in subscription order. Keep the returned `Subscription` and call `unsubscribe()` when observation should stop. Dropping the handle alone does not unsubscribe.

`agent.steer(message)` queues input for an active run at a later turn boundary. `agent.follow_up(message)` queues input for when the current run would otherwise stop. `agent.abort()` requests cancellation of the active run. `agent.wait_for_idle().await` waits until no run is active.

`agent.continue_().await` continues an existing transcript. An empty transcript or one containing only system messages returns `AgentError::NoMessagesToContinue`. If the last message is an assistant response, the agent needs queued steering or follow-up input. If the last message is a user or tool result, it continues from the existing transcript.

Read `agent.state()` and `agent.messages()` as snapshots. The returned state and message vectors are copies, so mutate the Agent through methods such as `set_model`, `set_tools`, `set_messages`, and `push_message`. `Agent::is_streaming()` reports the run lifecycle. `error_message()` exposes the most recent failed or aborted assistant turn until a later run starts or the agent is reset.

`AgentError` reports synchronous setup and lifecycle errors, such as starting another prompt while a run is active. Provider failures during a run are represented in the assistant message and events. Callers that need to display them should inspect `AgentEvent::TurnEnd`, the final assistant message, or `error_message()`.

## Low-level loop entry points

Use `agent_loop` and `agent_loop_continue` when an `AgentEventStream` is a suitable observation interface. They spawn the loop in the current Tokio runtime and return the event stream.

Use `run_agent_loop` and `run_agent_loop_continue` when the caller needs to await completion and receive `Result<Vec<AgentMessage>, AgentLoopError>`. They accept an event sink callback, a cancellation token, and an optional stream function. The returned vector contains messages produced by that run, not the original transcript. `run_tool_call` invokes the normal tool validation and hook pipeline directly, returns `AgentToolCallOutcome`, and does not append conversation messages or emit loop events.

## Budgets, loop protection, and diagnostics

| API | 用途与边界 |
| --- | --- |
| `BudgetConfig`、`BudgetController`、`budget_handle` | 限制轮数、累计 Token、美元费用或墙钟时间。通过 `AgentOptions::budget` 接入。Token 和费用取决于流函数及 usage 数据是否可用 |
| `LoopGuard`、`LoopGuardConfig` | 检测重复文本、工具调用或错误模式。通过 `AgentOptions::loop_guard` 接入，并从 guard 快照读取检测状态 |
| `build_context_report` | 按模型上下文和估算器重建下一次请求并统计各类 token。若会话使用自定义 `convert_to_llm`，用 `build_context_report_with` 传入相同的消息投影，避免估算漏掉自定义消息 |
| `AgentRunCollector` | 消费 Agent 事件并生成运行摘要与覆盖率。通用集成可调用 `observe_event`；要使用会话归一后的用量，调用 `observe_event_with_usage` |
| `SessionTelemetry` | 提供会话、turn、API、工具、压缩与 hook 的 spans 和日志接口。默认消息正文捕获关闭，显式启用时由 `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true` 控制或通过 `ContentCapture` 配置 |
| `proxy::stream_proxy` | 将模型流请求转发到配置的代理服务 `/api/stream`。传输失败经事件流表达，不从该函数返回 `Result` |

上下文报告是请求 Token 的估算结果。运行摘要里的 usage 和 cost 根据 assistant 响应或调用方显式传入的 canonical usage 生成，不能代替服务商账单。

## 源码入口

- [crate 导出与模块](../../../crates/kiana-agent-core/src/lib.rs)
- [Agent、选项与生命周期](../../../crates/kiana-agent-core/src/agent.rs)
- [消息、工具、事件与回调类型](../../../crates/kiana-agent-core/src/types.rs)
- [模型与工具执行循环](../../../crates/kiana-agent-core/src/agent_loop.rs)
- [运行预算](../../../crates/kiana-agent-core/src/budget.rs)
- [上下文报告](../../../crates/kiana-agent-core/src/context_report.rs)
- [运行统计收集器](../../../crates/kiana-agent-core/src/run_collector.rs)
- [会话遥测](../../../crates/kiana-agent-core/src/session_telemetry.rs)
- [代理流转发器](../../../crates/kiana-agent-core/src/proxy.rs)
