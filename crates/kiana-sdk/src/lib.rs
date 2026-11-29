//! 通过子进程的 `stream-json` 协议驱动 Kiana。
//!
//! ```no_run
//! use kiana_sdk::{KianaClient, KianaOptions, SdkError};
//!
//! #[tokio::main]
//! async fn main() -> Result<(), SdkError> {
//!     let session = KianaClient::connect(KianaOptions::default()).await?;
//!     let mut query = session.query("用一句话介绍 Kiana").await?;
//!     println!("{}", query.result().await?.result);
//!     session.close().await
//! }
//! ```

mod client;
mod error;
mod permission;
mod process;
mod query;

pub use client::{KianaClient, KianaOptions, KianaSession};
pub use error::SdkError;
pub use kiana_headless_protocol::control::{
    ControlRequest, ControlRequestPayload, ControlResponse,
};
pub use kiana_headless_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
pub use kiana_headless_protocol::result::{
    BudgetKind, PermissionDenial, ProtocolStopReason, ResultBudget, ResultObject, ResultSubtype,
    ResultUsage,
};
pub use permission::{BoxFuture, PermissionError, PermissionHandler};
pub use query::{ProtocolEvent, Query};
pub use tokio_util::sync::CancellationToken;
