#![deny(missing_docs)]

//! 按工作区和文件选用通过标准输入输出通信的语言服务器。
//!
//! # 这个 crate 解决什么问题
//! 语言服务器协议（LSP）要求调用方跟踪子进程、文档版本和未完成的请求。这里集中管理
//! 这些状态，使同一服务器与项目根下的请求能复用已经启动的客户端。
//!
//! # 在系统中的位置
//! `kiana-tools` 的 LSP 工具传入文件路径、操作参数和取消令牌。本 crate 以 [`jsonrpc`]
//! 编解码子进程消息。调用方提供工作区与权限策略，并决定是否应用服务器提出的编辑。
//!
//! # 核心概念与类型
//! [`LspConfig`] 定义发现和匹配规则，[`LspServerManager`] 管理进程生命周期，[`LspClient`]
//! 同步文档状态、匹配回复，并收集诊断和工作进度。[`WorkspaceEditPlan`] 提供编辑预览。
//!
//! # 一次典型调用
//! 调用 `LspServerManager::request_operation` 时，管理器选择并按需启动服务器。客户端
//! 同步文件后发送请求，按 JSON-RPC 请求 id 收到应答，再返回归一化的 [`LspResponse`]。
//!
//! # 边界与失败模式
//! 服务器未匹配、初始化失败、超时、取消和进程退出通过 [`LspError`] 报告。可获取的
//! 进程诊断随相关错误返回。编辑计划会核验路径，带版本的编辑需要调用方提供当前文档版本。
//!
//! # 阅读顺序
//! 先读 [`config`] 与 [`manager`]，再读 [`client`]、[`jsonrpc`]，最后读 [`normalize`] 与
//! [`workspace_edit`]。

pub mod client;
pub mod config;
mod discovery;
mod error;
pub mod jsonrpc;
pub mod manager;
pub mod normalize;
pub mod relations;
pub mod workspace_edit;

pub use client::{
    DEFAULT_OPEN_DOCUMENT_LIMIT, Diagnostic, DiagnosticCode, DiagnosticCodeDescription,
    DiagnosticRelatedInformation, DiagnosticReport, DiagnosticSeverity, FileChangeKind, LspClient,
    LspNotification, PrepareRenameResult, ProgressToken, WorkDoneProgress,
};
pub use config::{DiscoveryPolicy, LspConfig, LspConfigError, LspServerConfig};
pub use error::{LspError, ProcessDiagnostics};
pub use manager::{
    LspServerManager, ServerId, ServerLifecyclePolicy, ServerResult, ServerState, ServerStatus,
};
pub use normalize::{LspOperation, LspResponse, resolve_symbol_position};
pub use relations::{
    AnalysisLevel, AnchorRequest, AstLanguage, FileIndexEntry, FileRelationsSummary, FileRevision,
    FileSymbol, HunkSymbolMapping, IndexPathError, IndexStats, IndexUpdateOutcome, LineSpan,
    LspEnrichmentInput, LspEnrichmentOutcome, ReanchorResult, ReanchorStatus, RelationEdge,
    RelationKind, RelationNodeRef, RelationSource, RelationsProjection, SymbolId, SymbolIndex,
    SymbolKind, SymbolRange, enrich_file_with_live_lsp, enrich_with_lsp, extract_file_index,
    map_hunk_to_symbols, map_hunk_with_entry, reanchor_range,
};
pub use workspace_edit::{WorkspaceEditError, WorkspaceEditPlan, WorkspaceFileEdit};

fn lock_unpoisoned<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
