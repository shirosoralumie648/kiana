//! WP-D3 独立验收与 Incumbent 保护模块。
//!
//! 子模块划分（每个切片独立落点，互不重叠）：
//! - [`types`]：共享窄类型（`VerificationRequest`、`VerificationReceipt`、`Incumbent`、`AcceptanceProjection`、`IndependentVerifier` 等）；
//! - `workspace`（S1）：冻结清单、干净工作区物化、防路径逃逸与符号链接绕过；
//! - `verifier`（S2）：ImpossibleBench 只读测试保护、`SUITE_RAN` 运行见证与 `SpecTestConflict` 最小复现退出；
//! - `incumbent`（S3）：裁决 CAS、PDR 跨波次与重启 Incumbent 保护；
//! - `profiles`（S4）：非编码结构化交付 profile 与显式人工确认 `UserAcceptedUnverified` 投影；
//! - `composite`（S5）：单 Work 内 composite / diverged 独立验收与工作区漂移防线。

pub mod composite;
pub mod incumbent;
pub mod profiles;
pub use kiana_session::work_d3::types;
pub use kiana_session::work_d3::verifier;
pub use kiana_session::work_d3::workspace;

pub use types::{
    AcceptanceProjection, ArtifactManifestDigest, CompositeRevision, DecisionId, DivergedCandidate,
    EnvironmentDigest, FrozenSpecDigest, Incumbent, IndependentVerifier, NonCodingProfile,
    ReceiptId, SuiteRunEvidence, TestManifestDigest, ValidatedVerdict, VerificationReceipt,
    VerificationRequest, VerificationRequestDigest, VerifiedScore, VerifierError,
    VerifierProfileDigest, WorkspaceDigest,
};
