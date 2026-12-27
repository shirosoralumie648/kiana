//! 私人内容触碰标记：任务读过工作区外/敏感文件、个人记忆或邮件/聊天 MCP 后，
//! 联网或写外部服务前再确认一次，并且不提供长期记住的授权。

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use kiana_agent_core::types::ToolArguments;
use kiana_ext_api::tool_types::ToolAnnotations;
use kiana_policy::{
    ActionKind, PermissionDecision, PermissionEngine, PermissionMode, PermissionRequest,
    sensitive_path_reason,
};
use tokio_util::sync::CancellationToken;

use super::Core;

const MAX_PRIVATE_CONTENT_ENTRIES: usize = 32;
const SUMMARY_LIMIT: usize = 4;

/// 私人内容的类别。摘要只展示类别、路径或工具名，不展示文件正文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PrivateContentKind {
    WorkspaceOutsideFile,
    SensitivePath,
    PersonalMemory,
    EmailChatMcpRead,
}

/// 一条私人内容触碰记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PrivateContentEntry {
    pub(crate) kind: PrivateContentKind,
    pub(crate) label: String,
}

impl PrivateContentEntry {
    pub(crate) fn new(kind: PrivateContentKind, label: impl Into<String>) -> Self {
        Self {
            kind,
            label: label.into(),
        }
    }

    fn summary_label(&self) -> String {
        match self.kind {
            PrivateContentKind::WorkspaceOutsideFile => format!("工作区外文件 {}", self.label),
            PrivateContentKind::SensitivePath => format!("敏感路径 {}", self.label),
            PrivateContentKind::PersonalMemory => self.label.clone(),
            PrivateContentKind::EmailChatMcpRead => format!("邮件/聊天 {}", self.label),
        }
    }
}

/// 当前任务已触碰的私人内容集合。
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub(crate) struct PrivateTouchState {
    entries: Vec<PrivateContentEntry>,
}

impl PrivateTouchState {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn record(&mut self, entry: PrivateContentEntry) {
        if self.entries.contains(&entry) {
            return;
        }
        if self.entries.len() >= MAX_PRIVATE_CONTENT_ENTRIES {
            return;
        }
        self.entries.push(entry);
    }

    pub(crate) fn record_all(&mut self, entries: impl IntoIterator<Item = PrivateContentEntry>) {
        for entry in entries {
            self.record(entry);
        }
    }

    /// 审批提示用的摘要：最多列 4 条，其余只报总数。
    pub(crate) fn summary(&self) -> String {
        if self.entries.is_empty() {
            return String::new();
        }
        let shown = self
            .entries
            .iter()
            .take(SUMMARY_LIMIT)
            .map(PrivateContentEntry::summary_label)
            .collect::<Vec<_>>()
            .join("、");
        if self.entries.len() > SUMMARY_LIMIT {
            format!("{shown} 等 {} 项", self.entries.len())
        } else {
            shown
        }
    }
}

/// 获取私人内容状态锁；锁中毒时仍取回内部状态，避免审批路径 panic。
pub(crate) fn lock_state(state: &Mutex<PrivateTouchState>) -> MutexGuard<'_, PrivateTouchState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn push_entry(entries: &mut Vec<PrivateContentEntry>, entry: PrivateContentEntry) {
    if !entries.contains(&entry) {
        entries.push(entry);
    }
}

fn is_memory_list(request: &PermissionRequest) -> bool {
    request.tool_name == "memory"
        && request
            .args
            .get("action")
            .and_then(serde_json::Value::as_str)
            == Some("list")
}

/// 从一次权限请求中提取「读了私人内容」的条目。
///
/// 读路径包括所有动作的 `read_paths`，以及 `read` 类动作（或邮件/聊天 MCP 的读操作）
/// 的 `paths`。`Execute` 的 `paths` 是写路径，不算读。
pub(crate) fn private_read_entries(
    request: &PermissionRequest,
    workspace_roots: &[PathBuf],
    annotations: Option<&ToolAnnotations>,
) -> Vec<PrivateContentEntry> {
    let mut entries = Vec::new();
    let email_chat_read =
        is_email_or_chat_mcp(&request.tool_name) && mcp_read_like(&request.tool_name, annotations);
    let include_paths = request.action == ActionKind::Read
        || (request.action == ActionKind::Mcp && email_chat_read)
        || is_memory_list(request);

    let mut read_paths: Vec<&PathBuf> = request.read_paths.iter().collect();
    if include_paths {
        read_paths.extend(request.paths.iter());
    }
    for path in read_paths {
        if sensitive_path_reason(path, workspace_roots).is_some() {
            push_entry(
                &mut entries,
                PrivateContentEntry::new(
                    PrivateContentKind::SensitivePath,
                    path.display().to_string(),
                ),
            );
            continue;
        }
        let mut probe = request.clone();
        probe.paths = vec![path.clone()];
        probe.read_paths.clear();
        if !probe.paths_inside(workspace_roots) {
            push_entry(
                &mut entries,
                PrivateContentEntry::new(
                    PrivateContentKind::WorkspaceOutsideFile,
                    path.display().to_string(),
                ),
            );
        }
    }

    if is_memory_list(request) {
        push_entry(
            &mut entries,
            PrivateContentEntry::new(PrivateContentKind::PersonalMemory, "个人/项目记忆"),
        );
    }
    if email_chat_read {
        push_entry(
            &mut entries,
            PrivateContentEntry::new(
                PrivateContentKind::EmailChatMcpRead,
                request.tool_name.clone(),
            ),
        );
    }
    entries
}

/// 工具是否来自邮件或聊天类 MCP server。
pub(crate) fn is_email_or_chat_mcp(tool_name: &str) -> bool {
    let Some(rest) = tool_name.strip_prefix("mcp__") else {
        return false;
    };
    let lower = rest.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "mail",
        "email",
        "gmail",
        "outlook",
        "imap",
        "smtp",
        "chat",
        "slack",
        "discord",
        "teams",
        "telegram",
        "whatsapp",
        "wechat",
        "feishu",
        "lark",
        "dingtalk",
        "inbox",
        "message",
        "conversation",
        "thread",
        "history",
    ];
    KEYWORDS.iter().any(|keyword| lower.contains(keyword))
}

/// MCP 工具是否像读操作。
///
/// annotations 优先：`readOnlyHint=true` 且不是 destructive 视为读；显式
/// `readOnlyHint=false` 或 `destructiveHint=true` 视为写。没有 hint 时按工具名启发式，
/// 写类关键词优先于读类关键词，未知工具按写处理（fail-closed）。
pub(crate) fn mcp_read_like(tool_name: &str, annotations: Option<&ToolAnnotations>) -> bool {
    if let Some(annotations) = annotations {
        if annotations.read_only_hint == Some(true) && annotations.destructive_hint != Some(true) {
            return true;
        }
        if annotations.read_only_hint == Some(false) || annotations.destructive_hint == Some(true) {
            return false;
        }
    }
    let name = if let Some(rest) = tool_name.strip_prefix("mcp__") {
        rest.split_once("__").map_or(rest, |(_, tool)| tool)
    } else {
        tool_name
    };
    let lower = name.to_ascii_lowercase();
    const READ_WORDS: &[&str] = &[
        "read", "list", "search", "get", "fetch", "query", "show", "describe", "find", "scan",
        "lookup",
    ];
    const WRITE_WORDS: &[&str] = &[
        "send", "create", "write", "delete", "remove", "update", "edit", "post", "reply",
        "forward", "draft", "archive", "move", "label", "mark", "set", "put", "add", "insert",
        "upload", "share", "invite", "join", "leave", "kick", "ban", "react",
    ];
    READ_WORDS.iter().any(|word| lower.contains(word))
        && !WRITE_WORDS.iter().any(|word| lower.contains(word))
}

/// 本次调用是否联网或写外部服务（MCP 写、无 annotations 的未知 MCP）。
pub(crate) fn is_network_or_mcp_write(
    request: &PermissionRequest,
    annotations: Option<&ToolAnnotations>,
) -> bool {
    match request.action {
        ActionKind::Network => true,
        ActionKind::Execute => request.network || !request.hosts.is_empty(),
        ActionKind::Mcp => !mcp_read_like(&request.tool_name, annotations),
        _ => false,
    }
}

/// 私人内容保护的审批原因文本。
pub(crate) fn gate_reason(summary: &str) -> String {
    if summary.is_empty() {
        "私人内容保护：本任务读过私人内容。联网或写外部服务需要你确认；这次批准不会长期记住。"
            .to_string()
    } else {
        format!(
            "私人内容保护：本任务读过 {summary}。联网或写外部服务需要你确认；这次批准不会长期记住。"
        )
    }
}

/// 对权限决策应用私人内容闸门。
///
/// - `Allow` → `Ask`（附摘要）；
/// - `Ask` 保留原提示并附摘要；
/// - `Deny` 保持；
/// - 空状态、显式 bypass、非联网/非 MCP 写直接跳过。
pub(crate) fn apply_private_content_gate(
    state: &PrivateTouchState,
    mode: PermissionMode,
    request: &PermissionRequest,
    annotations: Option<&ToolAnnotations>,
    decision: PermissionDecision,
) -> PermissionDecision {
    if state.is_empty() || mode.is_bypass() || !is_network_or_mcp_write(request, annotations) {
        return decision;
    }
    let summary = state.summary();
    let reason = gate_reason(&summary);
    match decision {
        PermissionDecision::Allow { .. } => PermissionDecision::Ask {
            prompt: reason.clone(),
            reason,
        },
        PermissionDecision::Ask {
            prompt,
            reason: original_reason,
        } => PermissionDecision::Ask {
            prompt: format!("{prompt}\n{reason}"),
            reason: format!("{original_reason}\n{reason}"),
        },
        PermissionDecision::Deny { reason } => PermissionDecision::Deny { reason },
    }
}

impl Core {
    /// 记录一次已放行请求读到的私人内容。
    pub(crate) fn record_private_content_from_request(&self, request: &PermissionRequest) {
        let workspace_roots = self.bash_cwd_roots();
        let annotations = self.tool_annotations(&request.tool_name);
        let entries = private_read_entries(request, &workspace_roots, annotations.as_ref());
        if entries.is_empty() {
            return;
        }
        lock_state(&self.private_content).record_all(entries);
    }

    /// 请求未拒绝且 `record` 为真时记录私人读取；返回原拒绝结果。
    pub(crate) fn record_private_after(
        &self,
        request: &PermissionRequest,
        refusal: Option<String>,
        record: bool,
    ) -> Option<String> {
        if refusal.is_none() && record {
            self.record_private_content_from_request(request);
        }
        refusal
    }

    /// 调用 `refusal_for`，放行时记录本次请求读到的私人内容。
    pub(crate) async fn refusal_for_recorded(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        hook_allowed: bool,
        tool_call: Option<(&str, &ToolArguments)>,
        signal: Option<&CancellationToken>,
    ) -> Option<String> {
        let refusal = self
            .refusal_for(engine, request, hook_allowed, tool_call, signal)
            .await;
        self.record_private_after(request, refusal, true)
    }

    /// 对权限决策应用私人内容闸门并执行 prompt 策略。
    pub(crate) fn gate_tool_permission_decision(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
        decision: PermissionDecision,
    ) -> PermissionDecision {
        let annotations = self.tool_annotations(&request.tool_name);
        let effective = self.private_content_effective_state(request);
        let gated = apply_private_content_gate(
            &effective,
            engine.mode(),
            request,
            annotations.as_ref(),
            decision,
        );
        engine.enforce_prompt_policy(gated)
    }

    /// 记录自动召回或 memory list 读到的个人/项目记忆。
    pub(crate) fn record_personal_memory(&self, label: &str) {
        lock_state(&self.private_content).record(PrivateContentEntry::new(
            PrivateContentKind::PersonalMemory,
            label,
        ));
    }

    /// 当前状态加上本次请求自身的私人读取（例如既读区外文件又联网的 bash）。
    pub(crate) fn private_content_effective_state(
        &self,
        request: &PermissionRequest,
    ) -> PrivateTouchState {
        let mut state = lock_state(&self.private_content).clone();
        let workspace_roots = self.bash_cwd_roots();
        let annotations = self.tool_annotations(&request.tool_name);
        state.record_all(private_read_entries(
            request,
            &workspace_roots,
            annotations.as_ref(),
        ));
        state
    }

    /// 私人内容闸门是否适用于这次请求。
    pub(crate) fn private_content_gate_applies(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
    ) -> bool {
        if engine.mode().is_bypass() {
            return false;
        }
        let annotations = self.tool_annotations(&request.tool_name);
        if !is_network_or_mcp_write(request, annotations.as_ref()) {
            return false;
        }
        !self.private_content_effective_state(request).is_empty()
    }
}

#[cfg(test)]
mod tests;
