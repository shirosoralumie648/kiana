//! WP-D4 单机信任、审批绑定与本地 egress 授权模块。
//!
//! 子模块划分（每个切片独立落点）：
//! - [`types`]：共享窄类型（`TrustLabel`、`ApprovalBindingV3`、`ApprovalToken`、`Decision`、`Admission`）；
//! - `trust`（S1）：WP04 规则适配、最弱 `TrustLabel` 传播与项目定义信任门禁；
//! - `approval_v3`（S2）：审批绑定、序号 CAS 竞争与一次性令牌原子消费；
//! - `egress`（S3）：默认拒绝本地 egress、重定向重授与副作用对账。

pub mod approval_v3;
pub mod egress;
pub mod recovery;
pub mod trust;
pub mod types;

pub use types::{
    ActionDigest, Admission, ApprovalBindingV3, ApprovalId, ApprovalToken, ApprovalTransport,
    AuthorityDigestV4, Deadline, Decision, DecisionSeq, DenyReason, ExecutionPermit,
    PolicyRevision, ProfileDigest, ScopeDigest, TrustLabel,
};
