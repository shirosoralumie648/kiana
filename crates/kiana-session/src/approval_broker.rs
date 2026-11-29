//! P3：会话级 Approval Broker（append-only 审批事实 + 同一 Run 恢复）。
//!
//! 设计约束（`docs/implementation/kiana-v1/APPROVAL-AND-VERIFICATION.md` §2）：
//!
//! - `PermissionEngine` 仍是唯一裁决者；Broker 只消费 `Ask`，不重新裁决、不提供
//!   全局 bypass。
//! - 请求/决定是会话 JSONL 里的 append-only custom entry；同一 `approvalId` 的第一个
//!   decision 生效（first-wins）。
//! - Work/Run 的 `awaiting_approval` 是派生状态；批准后同一个 Run 回到 `running`，
//!   拒绝/过期让同一个 Run 进入 `failed`。
//! - 绑定 `approvalId + toolCallId + argsDigest + work/run`；模型不能替换参数。
//!
//! 本模块只负责事实、折叠与进程内等待者；持久化与 Work 状态转移由 `Core` 完成。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_ai::types::JsonValue;
use kiana_permissions::PermissionRequest;
use kiana_session_core::session_manager::SessionEntry;
use serde::{Deserialize, Serialize};

/// 审批请求 custom entry 类型。
pub const APPROVAL_REQUEST_CUSTOM_TYPE: &str = "kiana.approval.request";
/// 审批决定 custom entry 类型。
pub const APPROVAL_DECISION_CUSTOM_TYPE: &str = "kiana.approval.decision";
/// 审批执行阶段 custom entry 类型（dispatch / result / outcome_unknown）。
pub const APPROVAL_EXECUTION_CUSTOM_TYPE: &str = "kiana.approval.execution";
/// 审批绑定/记录策略版本。
pub const APPROVAL_POLICY_VERSION: u32 = 1;

/// 默认审批 TTL（10 分钟）；宿主/测试可通过 `AgentSession::set_approval_ttl_ms` 覆盖。
pub const DEFAULT_APPROVAL_TTL_MS: u64 = 600_000;

/// 一条持久化审批请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRecord {
    /// 唯一审批 id。
    pub approval_id: String,
    /// Work 全局 uid（账本可用时填充）。
    pub work_uid: Option<String>,
    /// 会话内 Work id（十进制）。
    pub work_id: i64,
    /// Run id。
    pub run_id: String,
    /// 触发 Ask 的工具调用 id。
    pub tool_call_id: String,
    /// 工具名。
    pub tool: String,
    /// 审批提示（脱敏）。
    pub prompt: String,
    /// 策略原因。
    pub reason: String,
    /// 执行参数的规范化摘要（kiana-json + sha256）。
    pub args_digest: String,
    /// 资源范围（cwd/paths/命令摘要），用于审计与绑定。
    pub resource_scope: JsonValue,
    /// 记录生成策略版本。
    pub policy_version: u32,
    /// 子代理 profile 指纹。
    pub profile_hash: Option<String>,
    /// 产生 Ask 的权限模式。
    pub permission_mode: String,
    /// 创建时间（Unix 毫秒）。
    pub created_at_ms: u64,
    /// 过期时间（Unix 毫秒）。
    pub expires_at_ms: u64,
}

/// 审批决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecisionKind {
    /// 批准。
    Approved,
    /// 拒绝。
    Denied,
    /// 过期。
    Expired,
}

impl ApprovalDecisionKind {
    /// wire 文本。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}

/// 一条持久化审批决定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalDecisionRecord {
    /// 对应审批 id。
    pub approval_id: String,
    /// 决定。
    pub decision: ApprovalDecisionKind,
    /// 决定者（`user` / `policy`）。
    pub decided_by: String,
    /// 决定时间（Unix 毫秒）。
    pub decided_at_ms: u64,
    /// 拒绝/过期原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 折叠后的审批状态（派生，不落盘）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// 等待决定。
    Pending,
    /// 已批准，等待同一 Run 执行。
    ApprovedPendingExecution,
    /// 已拒绝。
    Denied,
    /// 已过期。
    Expired,
}

impl ApprovalStatus {
    /// wire 文本。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::ApprovedPendingExecution => "approved_pending_execution",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }

    /// 是否仍需用户处理。
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

/// 折叠后的一次审批（request + first decision + 派生状态）。
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalView {
    /// 请求事实。
    pub record: ApprovalRecord,
    /// 生效的决定（first-wins）。
    pub decision: Option<ApprovalDecisionRecord>,
    /// 派生状态。
    pub status: ApprovalStatus,
}

/// 当前 Unix 毫秒。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// 构造 `append_custom_entry` 的请求 data（camelCase 键）。
pub fn request_data(record: &ApprovalRecord) -> JsonValue {
    serde_json::json!({
        "approvalId": record.approval_id,
        "workUid": record.work_uid,
        "workId": record.work_id,
        "runId": record.run_id,
        "toolCallId": record.tool_call_id,
        "tool": record.tool,
        "prompt": record.prompt,
        "reason": record.reason,
        "argsDigest": record.args_digest,
        "resourceScope": record.resource_scope,
        "policyVersion": record.policy_version,
        "profileHash": record.profile_hash,
        "permissionMode": record.permission_mode,
        "createdAtMs": record.created_at_ms,
        "expiresAtMs": record.expires_at_ms,
    })
}

/// 构造 `append_custom_entry` 的决定 data。
pub fn decision_data(record: &ApprovalDecisionRecord) -> JsonValue {
    serde_json::json!({
        "approvalId": record.approval_id,
        "decision": record.decision.as_str(),
        "decidedBy": record.decided_by,
        "decidedAtMs": record.decided_at_ms,
        "reason": record.reason,
    })
}

/// 从一条 custom entry 解析审批请求。
pub fn parse_request(entry: &SessionEntry) -> Option<ApprovalRecord> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != APPROVAL_REQUEST_CUSTOM_TYPE {
        return None;
    }
    serde_json::from_value(custom.data.clone()?).ok()
}

/// 从一条 custom entry 解析审批决定。
pub fn parse_decision(entry: &SessionEntry) -> Option<ApprovalDecisionRecord> {
    let SessionEntry::Custom(custom) = entry else {
        return None;
    };
    if custom.custom_type != APPROVAL_DECISION_CUSTOM_TYPE {
        return None;
    }
    serde_json::from_value(custom.data.clone()?).ok()
}

/// 按 append 顺序折叠：第一条 request 与第一条 decision 生效；无 decision 时按
/// `now_ms` 判定过期。
pub fn fold_approvals(entries: &[SessionEntry], now: u64) -> Vec<ApprovalView> {
    let mut order: Vec<String> = Vec::new();
    let mut requests: HashMap<String, ApprovalRecord> = HashMap::new();
    let mut decisions: HashMap<String, ApprovalDecisionRecord> = HashMap::new();
    let mut recovery_expired = std::collections::HashSet::new();
    for entry in entries {
        if let SessionEntry::Custom(custom) = entry
            && custom.custom_type == crate::agent_session::recovery_protocol::RECOVERY_EXPIRY
            && let Some(id) = custom.data.as_ref().and_then(JsonValue::as_str)
        {
            recovery_expired.insert(id);
        }
        if let Some(request) = parse_request(entry)
            && !requests.contains_key(&request.approval_id)
        {
            order.push(request.approval_id.clone());
            requests.insert(request.approval_id.clone(), request);
        }
        if let Some(decision) = parse_decision(entry) {
            decisions
                .entry(decision.approval_id.clone())
                .or_insert(decision);
        }
    }
    order
        .into_iter()
        .filter_map(|approval_id| {
            let record = requests.remove(&approval_id)?;
            let decision = decisions.remove(&approval_id);
            let status = match &decision {
                Some(decision) => match decision.decision {
                    ApprovalDecisionKind::Approved
                        if recovery_expired.contains(approval_id.as_str()) =>
                    {
                        ApprovalStatus::Expired
                    }
                    ApprovalDecisionKind::Approved => ApprovalStatus::ApprovedPendingExecution,
                    ApprovalDecisionKind::Denied => ApprovalStatus::Denied,
                    ApprovalDecisionKind::Expired => ApprovalStatus::Expired,
                },
                None if now >= record.expires_at_ms => ApprovalStatus::Expired,
                None => ApprovalStatus::Pending,
            };
            Some(ApprovalView {
                record,
                decision,
                status,
            })
        })
        .collect()
}

/// 执行参数摘要：`kiana-json`（JS 键序/数字规则）+ sha256。
pub fn args_digest(args: &JsonValue) -> String {
    // kiana-json 复刻 JS `JSON.stringify`：数字按 JS 规则格式化，对象键保持插入序
    // （JS 的整数键优先规则由 kiana-json 负责）。摘要绑定的是这次调用的确切参数。
    let normalized = kiana_json::normalize_numbers(args.clone());
    let text = kiana_json::stringify(&normalized);
    crate::subagent::result::sha256_hex(text.as_bytes())
}

/// 审批的资源范围（脱敏、有界；用于展示与审计）。
pub fn resource_scope(request: &PermissionRequest) -> JsonValue {
    let command = request
        .command
        .as_deref()
        .map(|command| command.chars().take(200).collect::<String>());
    serde_json::json!({
        "tool": request.tool_name,
        "action": format!("{:?}", request.action),
        "cwd": request.cwd.to_string_lossy(),
        "paths": request.paths.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<_>>(),
        "readPaths": request.read_paths.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<_>>(),
        "command": command,
        "builtin": request.builtin,
        "network": request.network,
    })
}

/// 一次审批的执行阶段事实（由 append-only custom entry 折叠）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecutionFacts {
    /// 是否已记录 `dispatch`（工具执行已开始）。
    pub dispatched: bool,
    /// 是否已记录 `result`（工具执行已返回）。
    pub result_recorded: bool,
    /// 是否已记录 `outcome_unknown`（重启后的对账结论）。
    pub outcome_unknown: bool,
}

/// 折叠 `kiana.approval.execution` 条目。
pub fn fold_executions(entries: &[SessionEntry]) -> HashMap<String, ExecutionFacts> {
    let mut facts: HashMap<String, ExecutionFacts> = HashMap::new();
    for entry in entries {
        let SessionEntry::Custom(custom) = entry else {
            continue;
        };
        if custom.custom_type != APPROVAL_EXECUTION_CUSTOM_TYPE {
            continue;
        }
        let Some(data) = custom.data.as_ref() else {
            continue;
        };
        let Some(approval_id) = data.get("approvalId").and_then(JsonValue::as_str) else {
            continue;
        };
        let phase = data.get("phase").and_then(JsonValue::as_str).unwrap_or("");
        let slot = facts.entry(approval_id.to_string()).or_default();
        match phase {
            "dispatch" => slot.dispatched = true,
            "result" => slot.result_recorded = true,
            "outcome_unknown" => slot.outcome_unknown = true,
            _ => {}
        }
    }
    facts
}

/// 子代理运行绑定（在 Work 生命周期内注入）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalBinding {
    /// Work uid（账本可用时）。
    pub work_uid: Option<String>,
    /// Work id。
    pub work_id: i64,
    /// Run id。
    pub run_id: String,
    /// profile 指纹。
    pub profile_hash: Option<String>,
}

/// 一次审批请求的输入。
#[derive(Debug, Clone)]
pub struct ApprovalRequestInput {
    /// 子代理运行绑定。
    pub binding: ApprovalBinding,
    /// 工具调用 id。
    pub tool_call_id: String,
    /// 工具名。
    pub tool: String,
    /// 审批提示。
    pub prompt: String,
    /// 策略原因。
    pub reason: String,
    /// 实际执行参数（不带 shell 前缀的运行参数）。
    pub args: JsonValue,
    /// 权限请求的资源范围。
    pub resource_scope: JsonValue,
    /// 产生 Ask 的权限模式。
    pub permission_mode: String,
}

/// 等待结果。
#[derive(Debug, Clone, PartialEq)]
pub enum ApprovalOutcome {
    /// 批准；携带签发时的完整绑定，执行前必须逐项重算比对。
    Approved {
        /// 审批 id（执行前后记录使用）。
        approval_id: String,
        /// 批准绑定的参数摘要。
        args_digest: String,
        /// 批准时的资源范围。
        resource_scope: JsonValue,
        /// 产生 Ask 的策略版本。
        policy_version: u32,
        /// 子代理行为指纹。
        profile_hash: Option<String>,
        /// 产生 Ask 的权限模式。
        permission_mode: String,
    },
    /// 拒绝。
    Denied {
        /// 原因。
        reason: String,
    },
    /// 过期。
    Expired,
    /// Broker/会话不可用：调用方必须 fail-closed。
    Unavailable {
        /// 原因。
        reason: String,
    },
}

/// Broker 等待者表：`approvalId -> oneshot sender`。
pub type ApprovalWaiters =
    Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<ApprovalDecisionKind>>>>;

/// 可克隆的 Broker 句柄（进程内，经 Core registry 访问会话）。
#[derive(Clone)]
pub struct ApprovalBrokerHandle {
    registry_id: usize,
    waiters: ApprovalWaiters,
    ttl_ms: u64,
}

impl std::fmt::Debug for ApprovalBrokerHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ApprovalBrokerHandle")
            .field("registry_id", &self.registry_id)
            .field("ttl_ms", &self.ttl_ms)
            .finish()
    }
}

impl ApprovalBrokerHandle {
    /// 构造。
    pub fn new(registry_id: usize, waiters: ApprovalWaiters, ttl_ms: u64) -> Self {
        Self {
            registry_id,
            waiters,
            ttl_ms,
        }
    }

    /// 进程内唤醒等待者；返回是否有等待者。
    pub fn resolve_local(&self, approval_id: &str, decision: ApprovalDecisionKind) -> bool {
        let sender = self
            .waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(approval_id);
        match sender {
            Some(sender) => sender.send(decision).is_ok(),
            None => false,
        }
    }

    /// 记录一次审批执行阶段（best-effort 由调用方决定是否 fail-closed）。
    pub fn record_execution(
        &self,
        approval_id: &str,
        phase: &str,
        data: JsonValue,
    ) -> Result<(), String> {
        let Some(core) = crate::agent_session::lookup_core(self.registry_id) else {
            return Err("session is not available for approval execution record".to_string());
        };
        core.record_approval_execution(approval_id, phase, data)
    }

    pub(crate) async fn freeze_unknown_execution(&self, approval_id: &str) {
        if let Some(core) = crate::agent_session::lookup_core(self.registry_id) {
            core.freeze_unknown_approval_execution(approval_id).await;
        }
    }

    /// 发起一次审批并等待决定/过期/取消。
    ///
    /// 必须在会话 LocalSet 上调用（子代理工具执行路径满足）；`lookup_core` 失败或
    /// 持久化失败都返回 [`ApprovalOutcome::Unavailable`]，调用方必须拒绝执行。
    pub async fn request(
        &self,
        input: ApprovalRequestInput,
        signal: Option<tokio_util::sync::CancellationToken>,
    ) -> ApprovalOutcome {
        let Some(core) = crate::agent_session::lookup_core(self.registry_id) else {
            return ApprovalOutcome::Unavailable {
                reason: "session is not available for approval".to_string(),
            };
        };
        let now = now_ms();
        let record = ApprovalRecord {
            approval_id: format!("approval-{}", uuid::Uuid::new_v4()),
            work_uid: input.binding.work_uid.clone(),
            work_id: input.binding.work_id,
            run_id: input.binding.run_id.clone(),
            tool_call_id: input.tool_call_id.clone(),
            tool: input.tool.clone(),
            prompt: input.prompt.clone(),
            reason: input.reason.clone(),
            args_digest: args_digest(&input.args),
            resource_scope: input.resource_scope.clone(),
            policy_version: APPROVAL_POLICY_VERSION,
            profile_hash: input.binding.profile_hash.clone(),
            permission_mode: input.permission_mode.clone(),
            created_at_ms: now,
            expires_at_ms: now.saturating_add(self.ttl_ms),
        };
        let approval_id = record.approval_id.clone();
        let expected_digest = record.args_digest.clone();
        let expected_scope = record.resource_scope.clone();
        let expected_policy_version = record.policy_version;
        let expected_profile_hash = record.profile_hash.clone();
        let expected_permission_mode = record.permission_mode.clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(approval_id.clone(), sender);
        if let Err(error) = core.begin_approval(record).await {
            self.waiters
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&approval_id);
            return ApprovalOutcome::Unavailable {
                reason: error.to_string(),
            };
        }
        let expires_at_ms = now.saturating_add(self.ttl_ms);
        let wait = async {
            tokio::select! {
                decision = receiver => match decision {
                    Ok(ApprovalDecisionKind::Approved) => ApprovalOutcome::Approved {
                        approval_id: approval_id.clone(),
                        args_digest: expected_digest,
                        resource_scope: expected_scope,
                        policy_version: expected_policy_version,
                        profile_hash: expected_profile_hash,
                        permission_mode: expected_permission_mode,
                    },
                    Ok(ApprovalDecisionKind::Denied) => ApprovalOutcome::Denied {
                        reason: "approval denied by user".to_string(),
                    },
                    Ok(ApprovalDecisionKind::Expired) => ApprovalOutcome::Expired,
                    Err(_) => ApprovalOutcome::Unavailable {
                        reason: "approval waiter was dropped".to_string(),
                    },
                },
                _ = tokio::time::sleep(Duration::from_millis(
                    expires_at_ms.saturating_sub(now_ms()),
                )) => {
                    let decision = core.expire_approval(&approval_id).await;
                    match decision {
                        Ok(view) => match view.status {
                            ApprovalStatus::Expired => ApprovalOutcome::Expired,
                            ApprovalStatus::ApprovedPendingExecution => ApprovalOutcome::Approved {
                                approval_id: view.record.approval_id.clone(),
                                args_digest: view.record.args_digest.clone(),
                                resource_scope: view.record.resource_scope.clone(),
                                policy_version: view.record.policy_version,
                                profile_hash: view.record.profile_hash.clone(),
                                permission_mode: view.record.permission_mode.clone(),
                            },
                            ApprovalStatus::Denied => ApprovalOutcome::Denied {
                                reason: view
                                    .decision
                                    .and_then(|decision| decision.reason)
                                    .unwrap_or_else(|| "approval denied".to_string()),
                            },
                            ApprovalStatus::Pending => ApprovalOutcome::Unavailable {
                                reason: "approval expiry did not resolve".to_string(),
                            },
                        },
                        Err(error) => ApprovalOutcome::Unavailable {
                            reason: error.to_string(),
                        },
                    }
                }
                _ = async {
                    match signal {
                        Some(token) => token.cancelled().await,
                        None => std::future::pending().await,
                    }
                } => {
                    self.waiters
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&approval_id);
                    ApprovalOutcome::Unavailable {
                        reason: "approval wait was cancelled".to_string(),
                    }
                }
            }
        };
        wait.await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_entry(id: &str, approval_id: &str, expires_at_ms: u64) -> SessionEntry {
        serde_json::from_value(serde_json::json!({
            "type": "custom",
            "customType": APPROVAL_REQUEST_CUSTOM_TYPE,
            "id": id,
            "data": {
                "approvalId": approval_id,
                "workUid": "uid-1",
                "workId": 1,
                "runId": "run-1",
                "toolCallId": "call-1",
                "tool": "bash",
                "prompt": "first",
                "reason": "policy",
                "argsDigest": "digest",
                "resourceScope": {},
                "policyVersion": 1,
                "profileHash": null,
                "permissionMode": "workspace",
                "createdAtMs": 10,
                "expiresAtMs": expires_at_ms
            }
        }))
        .expect("request entry")
    }

    fn decision_entry(id: &str, approval_id: &str, decision: &str, at: u64) -> SessionEntry {
        serde_json::from_value(serde_json::json!({
            "type": "custom",
            "customType": APPROVAL_DECISION_CUSTOM_TYPE,
            "id": id,
            "data": {
                "approvalId": approval_id,
                "decision": decision,
                "decidedBy": "user",
                "decidedAtMs": at,
                "reason": null
            }
        }))
        .expect("decision entry")
    }

    #[test]
    fn fold_keeps_the_first_request_and_first_decision() {
        let entries = vec![
            request_entry("e1", "a", 100),
            request_entry("e2", "a", 200),
            decision_entry("e3", "a", "denied", 30),
            decision_entry("e4", "a", "approved", 40),
            request_entry("e5", "b", 100),
        ];
        let views = fold_approvals(&entries, 50);
        let a = views
            .iter()
            .find(|view| view.record.approval_id == "a")
            .expect("a");
        assert_eq!(a.record.prompt, "first");
        assert_eq!(a.record.expires_at_ms, 100);
        assert_eq!(a.status, ApprovalStatus::Denied);
        assert_eq!(
            a.decision.as_ref().map(|decision| decision.decision),
            Some(ApprovalDecisionKind::Denied)
        );

        let expired = fold_approvals(&entries, 150)
            .into_iter()
            .find(|view| view.record.approval_id == "b")
            .expect("b");
        assert_eq!(expired.status, ApprovalStatus::Expired);
        assert!(expired.decision.is_none());
    }

    #[test]
    fn args_digest_is_canonical_and_sensitive() {
        let first: JsonValue = serde_json::json!({"b": 1, "a": "x"});
        // 同一参数值稳定；不同参数（含数字语义）必须不同。
        assert_eq!(args_digest(&first), args_digest(&first.clone()));
        assert_ne!(
            args_digest(&first),
            args_digest(&serde_json::json!({"a": "x", "b": 2}))
        );
        // JS 数字规则：1 与 1.0 序列化相同，摘要一致。
        assert_eq!(
            args_digest(&serde_json::json!({"n": 1})),
            args_digest(&serde_json::json!({"n": 1.0}))
        );
        assert_eq!(args_digest(&first).len(), 64);
    }
}
