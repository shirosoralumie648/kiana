//! WP-D0 Work 薄内核领域契约模块。
//!
//! 子模块划分（每个切片独立落点，互不重叠）：
//! - [`types`]：稳定窄类型、摘要、证据引用与提交错误；
//! - `intent`（S1）：`GoalContract`、`IntentEdit`/`IntentChange`、`Tombstone` 与 `must_not` 原文投影；
//! - `ledger` / `migration`（S2）：`WorkLedgerV3`、`WorkWriter`、原子批次、v2→v3 迁移与 C1–C4 崩溃矩阵；
//! - `observation`（S3）：`SourceDep`、`Observation`、`ObservationRegistry` 与内容寻址归档；
//! - `extensions`（S4）：四组只读/提案扩展 trait 与一致性测试替身；
//! - `verification`（S5）：`VerificationOutcome`、`VerificationRecord`、wire golden 与写权守卫。

pub mod extensions;
pub mod intent;
pub mod ledger;
pub mod migration;
pub mod observation;
pub mod types;
pub mod verification;

pub use types::{
    ArchiveId, CandidateRevision, ClauseId, CommitError, CommitReceipt, ConfirmationRef,
    ConversationId, Digest, EvidenceRef, IntentRevision, JournalSeq, ObservationId, WorkRevision,
    WorkUid, canonical_json_digest, canonical_json_string,
};
