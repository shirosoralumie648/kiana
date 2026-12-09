# kiana-agent-core

Run a streaming, tool-using model from Rust. `Agent` manages the transcript, tool calls, and queued input. It emits typed `AgentEvent` values for hosts that display progress or persist a run.

## Set up a workspace consumer

For a workspace member, declare these dependencies in its `Cargo.toml`.

```toml
[dependencies]
kiana-agent-core = { workspace = true }
kiana-ai = { workspace = true }
tokio = { workspace = true }
```

## Run an agent

This example uses an in-process stream with a fixed reply, so it runs without credentials or a server.

```rust
use std::sync::Arc;
use kiana_agent_core::{Agent, AgentOptions};
use kiana_ai::{AssistantMessageEventStream, types::{
    AssistantContentBlock, AssistantMessage, StopReason, TextContent, TextKind,
}};

#[tokio::main]
async fn main() -> Result<(), kiana_agent_core::AgentError> {
    let agent = Agent::new(AgentOptions {
        stream_fn: Some(Arc::new(|_, _, _| Box::pin(async {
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
        }))),
        ..Default::default()
    })?;
    agent.prompt_text("Say hello.").await?;
    assert_eq!(agent.messages().last().unwrap().role(), "assistant");
    Ok(())
}
```

For a live provider, set the model with `AgentInitialState::model` or `agent.set_model(model)`. Supply a `StreamFn` that returns the provider's `AssistantMessageEventStream`. For a model supported by `kiana-ai`, the closure can use `kiana_ai::compat::stream_simple(&model, context.as_context(), options.unwrap_or_default())` with the provider's credentials. A host can also register a shared fallback with `set_default_stream_fn` before constructing agents.

## Use tools, events, and queued input

- Register `AgentTool` values with `agent.set_tools`. Each tool declares a JSON Schema and an async executor that returns an `AgentToolResult`. Assign `AgentOptions::before_tool_call` to perform approval checks and `after_tool_call` to inspect completed results.
- Use `agent.subscribe` to observe events such as `AgentEvent::TurnEnd` or `AgentEvent::AgentEnd`. The agent awaits subscribers in registration order. Call `Subscription::unsubscribe` when the listener is no longer needed.
- Call `agent.steer` to queue new user input for an active run, or `agent.follow_up` to queue input for when the run would otherwise end. Use `agent.abort()` to request cancellation and `agent.wait_for_idle().await` to wait for the run to settle.
- Use `agent.continue_()` to continue from a user or tool-result message. If the transcript ends with an assistant response, queue a steering or follow-up message first. A new `prompt_text` also starts a run using the current transcript.
- Check `agent.error_message()` or the assistant message on `TurnEnd` for provider failures and loop stops. When you need the low-level loop to return asynchronous errors directly, await `agent_loop::run_agent_loop` or `run_agent_loop_continue` with an event sink.

## Configure guardrails and diagnostics

| API | Use |
| --- | --- |
| `BudgetConfig` / `BudgetController` | Set turn, token, cost, or wall-clock limits. Use `budget_handle(config, &model)` to attach the controller through `AgentOptions::budget`. |
| `LoopGuard` / `LoopGuardConfig` | Detect repeated text, tool calls, and errors. Pass an `Arc<Mutex<LoopGuard>>` through `AgentOptions::loop_guard` and read its snapshot for the detection reason. |
| `ContextReport` | Use `build_context_report` to estimate context-window consumption for a model and an `AgentContext`. |
| `AgentRunCollector` | Forward events to `observe_event`, then read a `snapshot()` for usage, costs, and tool activity. |
| `SessionTelemetry` | Record spans and logs for model calls, tools, and runs. Message content capture is opt-in. |
| `proxy::stream_proxy` | Forward a request to the configured backend's `/api/stream` endpoint and consume the returned assistant events. |

## License

MIT
