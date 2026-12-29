//! 子代理一次工具调用的完整权限决策：工具集合、边界、权限引擎、MCP annotations 与私人内容闸门。

use super::super::canonical_tool::CanonicalToolId;
use super::{SubagentApprovalMode, SubagentPermissionContext, SubagentPermissionDecision};
use crate::agent_session::private_content;
use kiana_policy::{ActionKind, PermissionDecision, PermissionRequest, RuleDecision};
use kiana_resources::mcp_annotations::apply_mcp_annotations;

impl SubagentPermissionContext {
    /// 对一次调用做完整决策。
    pub fn evaluate(&self, request: &PermissionRequest) -> SubagentPermissionDecision {
        let id = CanonicalToolId::parse(&request.tool_name);
        if self.is_denied(&id, &request.tool_name) {
            return SubagentPermissionDecision::Deny {
                reason: format!("tool `{}` is disallowed for this subagent", id.display()),
            };
        }
        if !self.tools.allows(&id) {
            return SubagentPermissionDecision::Deny {
                reason: format!(
                    "tool `{}` is not in the subagent's allowed tool set",
                    id.display()
                ),
            };
        }
        if let Some(refusal) = self.boundary_refusal(request) {
            return refusal;
        }
        let annotations = self.mcp_annotations.get(&request.tool_name);
        let workspace_roots = self
            .engine
            .as_ref()
            .map(|engine| engine.policy().workspace_roots)
            .filter(|roots| !roots.is_empty())
            .unwrap_or_else(|| vec![self.workspace_root.clone()]);
        let entries = private_content::private_read_entries(request, &workspace_roots, annotations);
        let mut effective = private_content::lock_state(&self.private_content).clone();
        effective.record_all(entries.clone());
        let decision = if let Some(engine) = &self.engine {
            let bundled_git_inspection =
                matches!(request.tool_name.as_str(), "git_diff" | "git_status")
                    && self.bundled_extension_tools.contains(&request.tool_name);
            let decision = if bundled_git_inspection {
                self.evaluate_bundled_git_inspection(engine, request)
            } else {
                engine.evaluate(request)
            };
            // MCP annotations 只对 MCP 工具生效，且不能把 Deny 翻成 Allow；显式 deny 规则
            // 优先于任何 hint。父会话在 permission_refusal_inner 里做同样的处理，子代理
            // 必须保持一致，否则 destructiveHint 工具会在无确认的情况下执行。
            if request.action == ActionKind::Mcp {
                let explicit_deny = engine
                    .policy()
                    .rules
                    .iter()
                    .any(|rule| rule.decision() == RuleDecision::Deny && rule.matches(request));
                engine.enforce_prompt_policy(apply_mcp_annotations(
                    annotations,
                    self.mode,
                    decision,
                    explicit_deny,
                ))
            } else {
                decision
            }
        } else {
            PermissionDecision::Allow {
                reason: "parent session has no permission layer".to_string(),
            }
        };
        let decision = private_content::apply_private_content_gate(
            &effective,
            self.mode,
            request,
            annotations,
            decision,
        );
        let decision = match &self.engine {
            Some(engine) => engine.enforce_prompt_policy(decision),
            None => decision,
        };
        let denied_effect = self.denied_effect_match(request);
        let result = if let Some(matched) = denied_effect
            && !matches!(&decision, PermissionDecision::Deny { .. })
        {
            let text = matched.describe();
            match self.approval {
                SubagentApprovalMode::Headless => SubagentPermissionDecision::Deny { reason: text },
                SubagentApprovalMode::Interactive => SubagentPermissionDecision::NeedsApproval {
                    prompt: text.clone(),
                    reason: text,
                },
            }
        } else {
            match decision {
                PermissionDecision::Allow { reason } => {
                    SubagentPermissionDecision::Allow { reason }
                }
                PermissionDecision::Deny { reason } => SubagentPermissionDecision::Deny { reason },
                PermissionDecision::Ask { prompt, reason } => match self.approval {
                    SubagentApprovalMode::Headless => SubagentPermissionDecision::Deny {
                        reason: format!(
                            "headless subagent cannot request approval: {reason}\n{}",
                            request.approval_summary()
                        ),
                    },
                    SubagentApprovalMode::Interactive => {
                        SubagentPermissionDecision::NeedsApproval { prompt, reason }
                    }
                },
            }
        };
        if !result.is_deny() {
            private_content::lock_state(&self.private_content).record_all(entries);
        }
        result
    }
}
