#![deny(missing_docs)]

//! Kiana 轻量 Rust SDK：通过子进程的 `stream-json` 协议程序化驱动 `kiana` 二进制。
//!
//! # 快速开始（默认安全只读基线）
//!
//! [`KianaOptions::new`] 默认启用 `PermissionMode::ReadOnly`（安全只读基线），
//! 如需写入工作区或执行命令，请显式通过 [`CapabilitiesConfig`] 或 [`KianaOptions::permission_mode`] 授权。
//!
//! ```no_run
//! use kiana_sdk::{KianaClient, KianaOptions, ResultObjectExt};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let answer = KianaClient::prompt(KianaOptions::new(), "用一句话介绍 Kiana").await?;
//!     if !answer.diagnostics.stderr.is_empty() {
//!         eprint!("{}", answer.diagnostics.stderr);
//!     }
//!     let ok = answer.result.into_ok()?;
//!     println!("session={} answer={}", ok.session_id, answer.text);
//!     Ok(())
//! }
//! ```
//!
//! # 模块边界导览
//!
//! 本 crate 明确区分两类职责，二者之间零运行时耦合：
//!
//! | 分组 | 入口 | 适用对象 |
//! | --- | --- | --- |
//! | **本地程序化 SDK** | [`KianaClient`]、[`KianaSession`]、[`KianaOptions`]、[`CapabilitiesConfig`]、[`Query`]、[`TurnSummary`]、[`SdkError`]、[`PermissionHandler`]、[`ToolHandler`] | 驱动本地 `kiana` 子进程的应用开发者、IDE 与 CI 自动化 |
//! | **离线测试替身** | [`testing::MockTransport`]、[`testing::ReplayTransport`] | 编写毫秒级确定性离线单测的下游应用 |
//! | **云端 / 远控纯契约** | [`gateway`]、[`identity`]、[`mesh`]、[`sync`] | Cloudflare Worker、移动 PWA 与跨端同步宿主（无网络/加密运行时，与 `KianaClient` 零关联） |

mod client;
mod error;
pub mod gateway;
pub mod identity;
mod input;
pub mod mesh;
mod options;
mod permission;
mod process;
mod query;
pub mod sync;
pub mod testing;
mod tools;
mod turn;

const MAX_SAFE_JSON_INTEGER: u64 = (1 << 53) - 1;

pub use client::{
    ConfiguredKianaClient, KianaClient, KianaSession, PromptResult, SessionDiagnostics,
    StructuredPromptResult,
};
pub use error::SdkError;
pub use input::{InputBlock, QueryInput, QueryOptions};
pub use kiana_protocol::control::{
    ClientInfo, ControlRequest, ControlRequestPayload, ControlResponse, ControlResponseFrame,
    EventProfile, HostToolCall, HostToolDefinition, InitializeRequest, InitializeResponse,
    ProtocolCapabilities, VersionRange,
};
pub use kiana_protocol::error::{ErrorInfo, ProtocolErrorCode};
pub use kiana_protocol::event::{
    AssistantDoneReason, AssistantErrorReason, AssistantStreamEvent, CondensationEvent,
    CondensationPhase, EventContext, StreamEvent, SubagentEventKind, SummarizationRetrySource,
    SystemInitMetadata, WorkEvent, WorkEventKind,
};
pub use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
pub use kiana_protocol::result::{
    BudgetKind, CiExitCode, PermissionDenial, ProtocolStopReason, ResultBudget, ResultContentBlock,
    ResultContentKind, ResultErrorCategory, ResultObject, ResultSubtype, ResultUsage,
};
pub use kiana_protocol::stream_input::{
    StreamInputFrame, UserInputBlock, UserInputContent, UserInputFrame,
};
pub use options::{
    CapabilitiesConfig, KianaOptions, PermissionMode, SandboxMode, SessionMode, StderrLineCallback,
    ThinkingLevel,
};
pub use permission::{
    BoxFuture, PermissionCallback, PermissionError, PermissionHandler, PermissionPromptOutcomeExt,
};
pub use query::{ProtocolEvent, Query, ResultObjectExt, StreamEventExt, TypedProtocolEvent};
pub use testing::{MockTransport, MockTurn, ReplayTransport};
pub use tokio_util::sync::CancellationToken;
pub use tools::{
    RegisteredTool, ToolCallError, ToolCallOutput, ToolCallRequest, ToolCallback, ToolDefinition,
    ToolHandler,
};
pub use turn::{PermissionEventKind, PermissionEventRecord, ToolCallRecord, TurnSummary};

fn lock_unpoisoned<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
