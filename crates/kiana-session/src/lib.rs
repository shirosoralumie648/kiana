//! 编排 CLI、主机进程与交互界面共用的会话运行时。
//!
//! # 这个 crate 解决什么问题
//! 一次提示词运行会同时产生模型消息、工具调用、审批和会话记录。本 crate 在同一会话中
//! 协调这些操作与扩展事件、历史压缩和重试，让各入口共用会话生命周期。
//!
//! # 在系统中的位置
//! CLI、TUI 与 `kiana-host` 提供用户入口和传输。`kiana-agent-core` 驱动模型和工具循环，
//! `kiana-session-core` 提供 JSONL 格式、历史投影及写入租约。
//!
//! # 核心概念与类型
//! - [`AgentSession`] 处理会话输入并把代理事件接入持久化、扩展和 Memory。
//! - [`AgentSessionRuntime`] 管理活动会话的创建、替换、分支和导入。
//! - [`work_engine::WorkEngine`] 提供 Work 台账、焦点和委派入口。[`fleet`] 按角色权限
//!   执行委派，[`workflow`] 执行带检查点和人工关口的声明式图，[`work_pm_v2`] 管理计划、
//!   预算、变更与恢复状态。
//!
//! # 一次典型调用
//! 入口使用 [`sdk`] 和 [`agent_session_services`] 准备工作区服务并建立会话。收到用户提示
//! 后，会话组装模型输入并运行代理，订阅者随后接收消息和工具事件，历史写入会话存储。
//! 等待审批的工具调用由 [`approval_broker`] 接收决定后恢复执行或拒绝。
//!
//! # 边界与失败模式
//! 扩展加载与本地编排依赖 Tokio `LocalSet`。启动可能因配置、文件 I/O 或写入租约冲突而
//! 失败。运行中的取消、错误及重试由会话处理，前端可以订阅事件来更新呈现。
//! [`doctor`] 用于诊断配置、环境和运行时问题。
//!
//! # 阅读顺序
//! 从 [`sdk`] 和 [`agent_session_runtime`] 跟到 [`agent_session`]，再按需看 Work、
//! [`memory_wiring`]、[`memory_admin`] 与 [`verification`]。
pub mod acceptance;
pub mod agent_definition;
pub mod agent_session;
pub mod agent_session_runtime;
pub mod agent_session_services;
pub mod approval_broker;
pub mod background;
pub mod checkpoint;
pub mod cockpit_projection;
pub mod command_registry;
mod confined_fs;
pub mod context_command;
pub mod context_edits;
pub mod context_shadow;
pub mod continuity;
mod denied_effects;
pub mod doctor;
pub(crate) mod durable_store;
pub mod execution;
#[cfg(feature = "tui")]
pub mod export_adapter;
pub mod fleet;
pub mod index;
pub mod integrations;
pub mod logging_bridge;
pub mod memory_admin;
pub mod memory_config;
pub mod memory_intent;
pub use agent_session::memory_dream;
pub mod memory_wiring;
pub mod panel_commands;
mod permission_audit;
pub mod personal_home;
mod process_identity;
pub mod project_rules;
pub mod projections;
pub mod provenance;
pub mod readonly_commands;
pub mod receipt;
pub mod requirements;
pub mod resource_panels;
pub mod role_charter;
pub mod sdk;
pub mod subagent;
pub mod verification;
pub mod work_context;
pub mod work_d0;
pub mod work_d1_shared;
pub mod work_d2;
pub mod work_d3;
pub mod work_engine;
pub mod work_ops;
pub mod work_pm_v2;
pub mod workflow;
mod workspace_confinement;
pub mod workspace_home;

// crate 根再导出面（`core/index.ts` 的会话层符号）。
pub use index::*;
pub use memory_admin::{AuditRecord, MemoryScope};

pub use agent_session::PendingMessageKind as QueuedDeliveryMode;
pub use agent_session::background_model::{BackgroundTaskUsage, BackgroundUsageSummary};

/// A drained user message with the content needed to restore it in an editor.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedUserEntry {
    pub id: String,
    pub text: String,
    pub images: Vec<kiana_ai::types::ImageContent>,
    pub mode: QueuedDeliveryMode,
}

pub type QueuedUserMessageSnapshot = QueuedUserEntry;

pub use agent_session::recovery_protocol::{
    AppliedRecovery, RecoveryEngine, RecoveryError, RecoveryReport, RecoveryTrigger,
};
pub use subagent::work_store::{ReconciliationFact, ReconciliationResolution};

/// Transfer an exclusively built local loader into the shared session API.
fn share_resource_loader(
    loader: Box<dyn kiana_resources::loader::ResourceLoader>,
) -> std::sync::Arc<dyn kiana_resources::loader::ResourceLoader> {
    std::sync::Arc::from(loader)
}
