# `kiana-sdk` (Rust)

Lightweight Rust SDK for driving the `kiana` CLI programmatically over its headless `stream-json` JSONL protocol.

## Quickstart

`KianaOptions::new()` defaults to a safe **read-only baseline** (`PermissionMode::ReadOnly`) so programmatic calls never silently enable unrestricted writes or shell execution.

```rust,no_run
use kiana_sdk::{KianaClient, KianaOptions, ResultObjectExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let answer = KianaClient::prompt(KianaOptions::new(), "Summarize this repository").await?;
    let ok = answer.result.into_ok()?;
    println!("session={} text={}", ok.session_id, answer.text);
    Ok(())
}
```

## Explicit Capabilities & Permissions

```rust,no_run
use kiana_sdk::{CapabilitiesConfig, KianaClient, KianaOptions, PermissionPromptOutcome, PermissionPromptOutcomeExt};

# async fn run() -> Result<(), kiana_sdk::SdkError> {
let options = KianaOptions::new()
    .cwd("/path/to/repo")
    .capabilities(CapabilitiesConfig::workspace_execute())
    .on_permission(|req, _cancel| async move {
        if req.tool_name == "read" {
            Ok(PermissionPromptOutcome::allow())
        } else {
            Ok(PermissionPromptOutcome::deny("Writes require manual review"))
        }
    });

let session = KianaClient::connect(options).await?;
println!("Connected session_id={:?}", session.session_id());
session.close().await?;
# Ok(())
# }
```

## Custom Host Tools, Multimodal Input, Structured Output & Turn Summary

- **Host-side custom tool callbacks**. `KianaOptions::new().on_tool(name, description, schema, async |req, cancel| ...)` sends the tool definition during the headless handshake and handles the server's `call_host_tool` requests.
- **Multimodal input**: `session.query_blocks(vec![InputBlock::text("Explain"), InputBlock::image_bytes("image/png", bytes)])` or `InputBlock::attachment("notes.md")`.
- **Per-turn typed structured output**: `session.prompt_structured::<MyReport>(prompt, Some(schema)).await?` (supports objects and top-level arrays).
- **Turn aggregation**: `session.run_turn(prompt).await?` returns `TurnSummary` containing `text`, `thinking`, `bash_output`, `tool_calls`, `permission_events`, `work_events`, and `result`.
- **Semantic errors & `CiExitCode`**: `SdkError` distinguishes `BinaryNotFound`, `InvalidConfig`, `AuthRequired`, `PermissionDenied`, `BudgetExceeded`, `UnsupportedProtocol`, `TurnFailed`, `Timeout`, `Cancelled`, `Protocol`, `Io`, and `Exit`, with `.ci_exit_code()` mapping cleanly to `0/2/3/4/5/130`.

## Deterministic Offline Testing

Use `kiana_sdk::testing::{MockTransport, MockTurn, ReplayTransport}` to test streaming deltas, permission callbacks, custom tools, startup crashes, and recorded JSONL transcripts in memory with zero subprocess or LLM dependency.

## Module Boundaries

- **Local Programmatic SDK**: `KianaClient`, `KianaSession`, `KianaOptions`, `CapabilitiesConfig`, `Query`, `TurnSummary`, `SdkError`, `PermissionHandler`, `ToolHandler`, `testing`.
- **Cloud / Remote-Control Pure Wire Contracts** (transport-agnostic data contracts with zero coupling to `KianaClient`): `gateway`, `identity`, `mesh`, `sync`.
