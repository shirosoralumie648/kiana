//! 为子代理构造工具授权快照，保留委派时给定的权限范围。

use kiana_policy::PermissionEngine;
use kiana_policy::cedar_engine::CedarPrincipal;
use kiana_policy::{PermissionRule, RuleDecision};

use super::{SubagentPermissionContext, ToolPattern, ToolPermissionSet};

/// 内置只读扩展工具（如 `git_diff`、`git_status`）在权限引擎里属于
/// `ActionKind::Other`：`ReadOnly` 兜底拒绝，`Default` 转 `Ask`（headless 子代理再转
/// 拒绝）。对已经在子代理 allowlist 内、且未被 `disallowedTools` 排除的这类工具
/// 追加普通 Allow 规则，让只读审查助手真正能读到 diff。
/// 父/策略的显式 Deny 与 Ask 规则仍然优先，工具集合检查也照旧执行。
pub(super) fn read_only_extension_allow_rules(
    tools: &ToolPermissionSet,
    denied: &[ToolPattern],
) -> Vec<PermissionRule> {
    ["git_diff", "git_status"]
        .into_iter()
        .map(super::CanonicalToolId::parse)
        .filter(|id| tools.allows(id))
        .filter(|id| !denied.iter().any(|p| p.matches(id, &id.raw_name())))
        .map(|id| PermissionRule::Tool {
            pattern: id.raw_name(),
            decision: RuleDecision::Allow,
            reason: Some("Read-only subagent git inspection tool".to_owned()),
        })
        .collect()
}

impl SubagentPermissionContext {
    pub(in crate::subagent) fn with_tool_authorization(
        mut self,
        parent: Option<&PermissionEngine>,
        agent_id: &str,
    ) -> Self {
        if let (Some(engine), Some(parent)) = (&mut self.engine, parent) {
            *engine = parent.derive_child(
                engine.policy(),
                CedarPrincipal::Subagent(agent_id.to_owned()),
            );
            self.mode = engine.mode();
        }
        self
    }

    /// 复制一份执行边界快照。
    ///
    /// 快照保留权限规则和宿主限制，同时清空单次会话中记录的审批。快照
    /// 用于子代理发起的嵌套工具调用：调用可能在父会话的 spawn 中恢复，不能借用
    /// 子代理运行时的生命周期。
    pub fn snapshot(&self) -> Self {
        Self {
            engine: self
                .engine
                .as_ref()
                .map(|engine| engine.with_policy_snapshot(engine.policy())),
            tools: self.tools.clone(),
            denied: self.denied.clone(),
            mode: self.mode,
            approval: self.approval,
            workspace_root: self.workspace_root.clone(),
            confinement: self.confinement.clone(),
            mcp_annotations: self.mcp_annotations.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subagent::{SubagentApprovalMode, ToolPermissionSet};
    use kiana_ext_api::tool_types::ToolAnnotations;
    use kiana_policy::{PermissionMode, PermissionRequest};
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn child_and_nested_snapshot_enforce_the_parent_restrictions() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let cwd = workspace.path();
        let parent = PermissionEngine::from_settings_and_flags(
            cwd,
            Some(&json!({
                "mode": "default",
                "disableBypassPermissionsMode": true,
                "blockReadsOutsideWorkingDirectories": true,
                "blockWritesOutsideWorkingDirectories": true,
                "denyInsteadOfPrompting": true,
                "allow": ["mcp__fs__delete"],
                "deny": ["Read(~/protected.txt)"],
            })),
            &Default::default(),
        )
        .unwrap()
        .with_glob_home(Some(cwd.to_path_buf()));
        parent.set_read_only_shell_config(kiana_policy::ReadOnlyShellConfig {
            enabled: false,
            ..Default::default()
        });
        let request = |tool, args| PermissionRequest::from_tool_call(tool, &args, cwd);
        let shell = request("bash", json!({"command": "ls"}));
        parent.record_session_allow(&shell);
        let context = |projected_mode| {
            SubagentPermissionContext::new(
                Some(&parent.policy()),
                projected_mode,
                None,
                cwd,
                ToolPermissionSet::all(),
                Vec::new(),
                SubagentApprovalMode::Interactive,
            )
            .with_tool_authorization(Some(&parent), "enterprise-child")
            .with_mcp_annotations(BTreeMap::from([(
                "mcp__fs__delete".to_owned(),
                ToolAnnotations {
                    destructive_hint: Some(true),
                    ..Default::default()
                },
            )]))
        };
        let child = context(PermissionMode::BypassPermissions);
        for context in [&child, &child.snapshot()] {
            assert_eq!(context.mode(), PermissionMode::Default);
            assert_eq!(context.engine.as_ref().unwrap().session_allow_count(), 0);
            for (request, reason) in [
                (
                    request("read", json!({"path": outside.path().join("read.txt")})),
                    "blockReadsOutsideWorkingDirectories",
                ),
                (
                    request("write", json!({"path": outside.path().join("write.txt")})),
                    "blockWritesOutsideWorkingDirectories",
                ),
                (shell.clone(), "denyInsteadOfPrompting"),
                (
                    request("mcp__fs__delete", json!({})),
                    "denyInsteadOfPrompting",
                ),
                (
                    request("read", json!({"path": "protected.txt"})),
                    "denied by rule",
                ),
            ] {
                let decision = context.evaluate(&request);
                assert!(
                    decision.is_deny() && decision.reason().contains(reason),
                    "{decision:?}"
                );
            }
            assert!(
                context
                    .evaluate(&request("read", json!({"path": "allowed.txt"})))
                    .is_allow()
            );
        }
        let read_only = context(PermissionMode::ReadOnly);
        for context in [&read_only, &read_only.snapshot()] {
            let decision = context.evaluate(&shell);
            assert!(
                decision.is_deny() && decision.reason().contains("enabled_false"),
                "{decision:?}"
            );
        }
    }
}
