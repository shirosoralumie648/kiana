//! Work 独立宿主验证与冻结工作区。

pub mod types;
pub mod verifier;
pub mod workspace;

pub use types::{AcceptanceProjection, VerificationReceipt, VerificationRequest};
