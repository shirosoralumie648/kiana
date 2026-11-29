//! WP-D2 上下文编译、Concord 对账与精确失效模块。
//!
//! 子模块划分（每个切片独立落点）：
//! - [`types`]：共享窄类型（`ContextStrategy`、`ModelTierProfile`、`InputStamp`、`CompiledContext`、`DependencyChange`）；
//! - `compiler`（S1）：四区编译（Zone A/B/C/D）、同 epoch 前缀稳定与完整 envelope 容量终检；
//! - `concord`（S2）：编译前文件重算、差异重定位与行级淘汰/重戳事务；
//! - `invalidation`（S3）：意图条款反向索引、历史恢复门禁与派工现行证据校验；
//! - `strategies`（S4/S5）：C1 Masking、C2 ReFold k=3 精确恢复、C3 SCH 有界回放与默认关闭的 TRACE 扩展位。

pub mod compiler;
pub mod concord;
pub mod invalidation;
pub mod strategies;
pub mod types;

pub use types::{
    AuthorityDigest, CompiledContext, CompletionCap, ContextEpoch, ContextStrategy,
    DependencyChange, EffectiveThinking, EvidenceRevision, InputStamp, InvalidReason,
    ModelTierProfile, PhysicalEndpointId,
};
