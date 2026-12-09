//! WP-D1 动态派工、等待图、MAST 探针与 ALAS 局部事务修复。
//!
//! 子模块划分（每个切片独立落点）：
//! - [`types`]：共享窄类型（`PlanRevision`、`Generation`、`AttemptKey`、`Topology`、`PathScope`）；
//! - `graph`（S1）：计划验图、保守兼容宽度、安全点与预算预留；
//! - `routing`（S2）：动态路由（`choose_topology`）、校准与降级、O1/O0m 预注册；
//! - `sync_mast`（S3）：`SyncPlan` 等待图死锁检测与 MAST 在线探针；
//! - `repair`（S4）：ALAS 最小子图修复、staging、四道 fence CAS 与迟到回执去重。

pub mod graph;
pub mod repair;
pub mod routing;
pub mod sync_mast;
pub mod types;

pub use routing::{DegradationReason, RoutingDecision};
pub use types::{
    ArtifactId, AttemptKey, AttemptNo, CalibrationId, Generation, PathScope, PlanRevision,
    ReservationId, StepId, Topology, WorkerSlots, WorkspaceDigest,
};
