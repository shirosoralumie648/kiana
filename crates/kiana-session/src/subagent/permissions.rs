//! 子代理权限上下文：在父会话策略之上做「只能收窄」的投影。
//!
//! 1. **工具集合**：父代理允许的工具 ∩ 子代理定义请求的工具。父代理的 `Deny` /
//!    allowlist 已经在父工具表里体现，因此这里是最终 schema 与 dispatch 的共同依据。
//! 2. **显式 denylist**：`disallowedTools` 在 schema 与 dispatch 两处都检查；即使
//!    父规则里有一条更宽的 `Allow`，也不能把 denied 工具放回来。
//! 3. **权限引擎**：复用父策略的规则、工作区及企业限制，模式取 `min(parent, requested)`；
//!    父会话的「总是允许」记录**不**继承（参考实现中 `allowedTools` 会替换全部
//!    allow 规则，避免父代理的批准泄漏给子代理）。
//!
//! headless 子代理没有交互 UI：引擎返回 `Ask` 时一律转换成 `Deny`。交互式子代理可以
//! 把 `Ask` 交给调用方（[`SubagentPermissionDecision::NeedsApproval`]），由上层决定
//! 是否弹审批卡；本模块绝不把 `Ask` 当允许。

mod authorization;
mod evaluate;
mod git_inspection;
mod safety;
mod standing_grant;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kiana_ext_api::tool_types::ToolAnnotations;
use kiana_policy::{PermissionEngine, PermissionMode, PermissionPolicy, PermissionRequest};

use crate::agent_session::private_content::PrivateTouchState;
use crate::workspace_confinement::WorkspaceConfinement;

use super::canonical_tool::{CanonicalToolId, ToolPattern, ToolPermissionSet};

/// 子代理的审批能力。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentApprovalMode {
    /// 无交互 UI：`Ask` → `Deny`。
    Headless,
    /// 有交互 UI：`Ask` 交给调用方处理。
    Interactive,
}

impl SubagentApprovalMode {
    /// 是否 headless。
    pub fn is_headless(self) -> bool {
        matches!(self, Self::Headless)
    }
}

/// 权限上下文产出的决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubagentPermissionDecision {
    /// 允许执行。
    Allow {
        /// 原因。
        reason: String,
    },
    /// 需要父会话审批（只有交互模式会返回）。
    NeedsApproval {
        /// 给审批 UI 的提示。
        prompt: String,
        /// 决策原因。
        reason: String,
    },
    /// 拒绝。
    Deny {
        /// 原因。
        reason: String,
    },
}

impl SubagentPermissionDecision {
    /// 是否允许。
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    /// 是否拒绝。
    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }

    /// 原因文本。
    pub fn reason(&self) -> &str {
        match self {
            Self::Allow { reason } | Self::Deny { reason } => reason,
            Self::NeedsApproval { reason, .. } => reason,
        }
    }
}

/// 子代理的权限上下文。
pub struct SubagentPermissionContext {
    engine: Option<PermissionEngine>,
    tools: ToolPermissionSet,
    denied: Vec<ToolPattern>,
    mode: PermissionMode,
    approval: SubagentApprovalMode,
    workspace_root: PathBuf,
    confinement: Option<WorkspaceConfinement>,
    /// 父会话快照的 MCP 工具 annotations：destructive/openWorld 必须强制 Ask，
    /// readOnly 只在 read-only 模式放宽。子代理不能因为绕开父会话的请求管线而丢失
    /// 这层收紧。
    mcp_annotations: BTreeMap<String, ToolAnnotations>,
    /// 确认来自内置扩展工厂的工具名。只有这份名单里的 `git_diff`/`git_status`
    /// 才允许只读审查自动放行；SDK/扩展注册的同名工具按普通 `Other` 工具处理。
    bundled_extension_tools: HashSet<String>,
    /// 与父会话共享的私人内容触碰状态。
    private_content: Arc<Mutex<PrivateTouchState>>,
    /// 与父会话共享的「用户明确拒绝过的稳定效果」记忆。
    denied_effects: Arc<Mutex<crate::denied_effects::DeniedEffectStore>>,
}

impl SubagentPermissionContext {
    /// 构造。
    ///
    /// - `parent_policy`：父会话策略；`None` 表示父会话没有启用权限层。
    /// - `parent_mode`：父会话有效模式（没有启用时传 `Default`）。
    /// - `requested_mode`：agent 定义里的 `permissionMode`。
    /// - `tools`：**已经**与父工具表求交后的集合（见
    ///   [`ToolPermissionSet::resolve`]）。
    /// - `denied`：`disallowedTools`。
    pub fn new(
        parent_policy: Option<&PermissionPolicy>,
        parent_mode: PermissionMode,
        requested_mode: Option<PermissionMode>,
        workspace_root: impl Into<PathBuf>,
        tools: ToolPermissionSet,
        denied: Vec<ToolPattern>,
        approval: SubagentApprovalMode,
    ) -> Self {
        let workspace_root = workspace_root.into();
        let mode = stricter_mode(parent_mode, requested_mode.unwrap_or(parent_mode));
        let policy_with_rules = |mut policy: PermissionPolicy| {
            policy.mode = mode;
            if policy.workspace_roots.is_empty() {
                policy.workspace_roots.push(workspace_root.clone());
            }
            policy
        };
        let engine = match parent_policy {
            Some(policy) => Some(PermissionEngine::new(policy_with_rules(policy.clone()))),
            None => requested_mode.map(|_| {
                PermissionEngine::new(policy_with_rules(PermissionPolicy::new(
                    mode,
                    workspace_root.clone(),
                )))
            }),
        };
        Self {
            engine,
            tools,
            denied,
            mode,
            approval,
            workspace_root,
            confinement: None,
            mcp_annotations: BTreeMap::new(),
            bundled_extension_tools: HashSet::new(),
            private_content: Arc::new(Mutex::new(PrivateTouchState::default())),
            denied_effects: Arc::new(Mutex::new(
                crate::denied_effects::DeniedEffectStore::default(),
            )),
        }
    }

    /// 共享父会话的私人内容触碰状态（默认独立空状态，不继承）。
    pub(crate) fn with_private_content(mut self, state: Arc<Mutex<PrivateTouchState>>) -> Self {
        self.private_content = state;
        self
    }

    /// 共享父会话「用户明确拒绝过的稳定效果」记忆（默认独立空状态，不继承）。
    pub(crate) fn with_denied_effects(
        mut self,
        state: Arc<Mutex<crate::denied_effects::DeniedEffectStore>>,
    ) -> Self {
        self.denied_effects = state;
        self
    }

    /// 记录用户明确拒绝的稳定效果（会话级，与父会话共享）。
    pub(crate) fn record_denied_effect(&self, request: &PermissionRequest) {
        self.denied_effects
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .record_request(request);
    }

    /// 只有用户明确拒绝才记稳定效果；取消、超时等不记。
    pub(crate) fn record_user_rejection(
        &self,
        decided_by: Option<&str>,
        reason: &str,
        request: &PermissionRequest,
    ) {
        if crate::denied_effects::is_explicit_user_rejection(decided_by, reason) {
            self.record_denied_effect(request);
        }
    }

    /// 当前请求是否命中用户此前明确拒绝的稳定效果。
    pub(crate) fn denied_effect_match(
        &self,
        request: &PermissionRequest,
    ) -> Option<crate::denied_effects::DeniedEffectMatch> {
        self.denied_effects
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .match_request(request)
    }

    /// 注入 MCP 工具 annotations 快照（来自父会话的工具注册表）。
    pub fn with_mcp_annotations(mut self, annotations: BTreeMap<String, ToolAnnotations>) -> Self {
        self.mcp_annotations = annotations;
        self
    }

    /// 注入确认来自内置扩展工厂的工具名（来自父会话的工具注册表）。
    pub fn with_bundled_extension_tools(mut self, tools: impl IntoIterator<Item = String>) -> Self {
        self.bundled_extension_tools = tools.into_iter().collect();
        self
    }

    /// 有效模式（父/子取更严者）。
    pub fn mode(&self) -> PermissionMode {
        self.mode
    }

    /// 有效工具集合。
    pub fn tools(&self) -> &ToolPermissionSet {
        &self.tools
    }

    /// 工作区根。
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// 是否显式 denied。
    pub fn is_denied(&self, id: &CanonicalToolId, raw_name: &str) -> bool {
        self.denied
            .iter()
            .any(|pattern| pattern.matches(id, raw_name))
    }

    /// 工具集合是否允许（不含引擎规则）。
    pub fn allows_tool(&self, id: &CanonicalToolId, raw_name: &str) -> bool {
        !self.is_denied(id, raw_name) && self.tools.allows(id)
    }
}

/// 四个非 Workspace 模式的严格度：`ReadOnly < Default < AcceptEdits < BypassPermissions`。
///
/// `Workspace` 与它们在读/写/执行三个维度上都不是全序（读边界更紧、区内执行更宽），
/// 因此由 [`stricter_mode`] 单独处理，不能只靠 rank 比较。
fn mode_rank(mode: PermissionMode) -> u8 {
    match mode {
        PermissionMode::ReadOnly => 0,
        PermissionMode::Workspace => 1,
        PermissionMode::Default => 2,
        PermissionMode::AcceptEdits => 3,
        PermissionMode::BypassPermissions => 4,
    }
}

/// 取更严的模式（子代理永远不能获得父会话没有的授权）。
///
/// - 父不是 `Workspace`：请求 `Workspace` 一律降回父模式——否则子代理会凭空获得
///   区内写/执行自动放行（ADR-005「Worker 权限不超过父会话」）。
/// - 父是 `Workspace`：只有 `ReadOnly` 能进一步收窄；`Default`/`AcceptEdits` 的读边界
///   反而更松（区外读 Allow），保持 `Workspace`；`Bypass` 永远不可能。
/// - 其余组合按 `mode_rank` 取更严者。
pub fn stricter_mode(parent: PermissionMode, requested: PermissionMode) -> PermissionMode {
    use PermissionMode::{ReadOnly, Workspace};
    if requested == Workspace
        && matches!(
            parent,
            PermissionMode::Default | PermissionMode::AcceptEdits
        )
    {
        return parent;
    }
    if parent == Workspace {
        return if requested == ReadOnly {
            ReadOnly
        } else {
            Workspace
        };
    }
    if mode_rank(requested) <= mode_rank(parent) {
        requested
    } else {
        parent
    }
}

#[cfg(test)]
mod tests;
