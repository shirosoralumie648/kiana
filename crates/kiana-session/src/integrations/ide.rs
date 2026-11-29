//! WP20 IDE 集成抽象：`IdeIntegration` trait、状态快照与无连接/降级错误。
//!
//! `kiana-session` 只持有本模块的抽象句柄 [`IdeRuntimeHandle`]；具体的 lockfile 发现、
//! `tokio::sync::RwLock` 状态机与 MCP Streamable HTTP 传输实现在 `kiana-coding-agent::ide::runtime`。

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// IDE 选区位置（0-based 行列，协议层不做 +1 转换）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdePosition {
    pub line: u32,
    pub character: u32,
}

/// IDE 选区起止范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeSelection {
    pub start: IdePosition,
    pub end: IdePosition,
}

/// 运行时缓存的 IDE 打开文件与当前选区状态（来自 `selection_changed` 通知）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeSelectionState {
    pub open_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<IdeSelection>,
    #[serde(default)]
    pub truncated: bool,
}

/// 单个被扫描到的 IDE 锁文件状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdeDiscoveryStatus {
    Available,
    Stale,
    UnmatchedWorkspace,
    NoPid,
    UnsupportedTransport,
}

impl IdeDiscoveryStatus {
    /// `/ide status` 文本输出中的稳定状态标签。
    pub fn as_display_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Stale => "stale",
            Self::UnmatchedWorkspace => "unmatched workspace",
            Self::NoPid => "not connectable (no pid)",
            Self::UnsupportedTransport => "transport: ws (unsupported)",
        }
    }
}

/// 锁文件扫描条目（供 `/ide status` 展示，不触发文件清理）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeDiscoveryEntry {
    pub ide_name: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub transport: String,
    pub workspace_folders: Vec<String>,
    pub lock_path: PathBuf,
    pub status: IdeDiscoveryStatus,
}

/// 已连接 IDE 的元数据快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeConnectionInfo {
    pub ide_name: String,
    pub port: u16,
    pub transport: String,
    pub protocol_version: String,
    pub workspace: String,
    pub connected_at_ms: u64,
    pub last_context_update_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// `/ide status` 完整状态快照。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeStatus {
    pub connected: bool,
    pub auto_connect: bool,
    pub ide: Option<IdeConnectionInfo>,
    pub discovered: Vec<IdeDiscoveryEntry>,
}

/// `openDiff` 的结构化请求载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeDiffRequest {
    pub path: String,
    pub old_content: String,
    pub new_content: String,
    pub read_only: bool,
}

/// `openDiff` 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdeDiffOutcome {
    Accepted { content: String },
    Rejected,
}

/// IDE 集成错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdeIntegrationError {
    #[error("IDE not connected")]
    NotConnected,
    #[error("No IDE lockfile found")]
    NoLockfile,
    #[error("read-only diff cannot be opened in IDE")]
    ReadOnlyDiff,
    #[error("IDE request timed out after {timeout_ms} ms")]
    TimedOut { timeout_ms: u64 },
    #[error("IDE request cancelled")]
    Cancelled,
    #[error("IDE transport error: {0}")]
    Transport(String),
    #[error("IDE protocol error: {0}")]
    Protocol(String),
}

/// 会话与工具层共享的 IDE 运行时接口。
///
/// 实现必须满足 `Send + Sync`（因为会被 `ToolDefinitionExecute` 持有），
/// 同时不跨越单线程 `LocalSet` 的会话状态边界。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait IdeIntegration: Send + Sync {
    /// 查询当前连接状态及已发现的锁文件列表（不清理 stale 锁文件）。
    async fn status(&self) -> IdeStatus;

    /// 清理死锁文件并连接到当前 workspace 匹配的 IDE。
    async fn connect(
        &self,
        cancel: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError>;

    /// 断开当前连接（幂等；已断开时返回 `Ok(false)`，实际断开返回 `Ok(true)`）。
    async fn disconnect(&self) -> Result<bool, IdeIntegrationError>;

    /// 断开旧连接并重新发现/连接 IDE。
    async fn reconnect(
        &self,
        cancel: &CancellationToken,
    ) -> Result<IdeConnectionInfo, IdeIntegrationError>;

    /// 发送一次 `ide/contextUpdate`（包含当前缓存的 openFiles 与选区）；未连接或关闭时为 no-op。
    async fn send_turn_context_update(
        &self,
        trust: bool,
        cancel: &CancellationToken,
    ) -> Result<bool, IdeIntegrationError>;

    /// 发送通用 MCP JSON-RPC 请求（例如 `ide/getDiagnostics`）。
    async fn request(
        &self,
        method: &str,
        params: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, IdeIntegrationError>;

    /// 通过 IDE `openDiff` 展示编辑差异并等待接受/拒绝。
    async fn open_diff(
        &self,
        request: IdeDiffRequest,
        cancel: &CancellationToken,
    ) -> Result<IdeDiffOutcome, IdeIntegrationError>;

    /// 读取当前缓存的 IDE 选区状态。
    async fn selection_state(&self) -> IdeSelectionState;
}

/// 共享 IDE 运行时句柄。
pub type IdeRuntimeHandle = Arc<dyn IdeIntegration>;
