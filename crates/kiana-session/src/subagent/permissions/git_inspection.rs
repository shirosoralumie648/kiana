use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionRequest, PermissionRule, RuleDecision,
};

use crate::integrations::git::inspection::{
    git_inspection_restriction, primary_git_dir, require_known_git_scope,
};

use super::SubagentPermissionContext;

impl SubagentPermissionContext {
    pub(super) fn evaluate_bundled_git_inspection(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
    ) -> PermissionDecision {
        let git_dir = primary_git_dir(&request.cwd, &self.workspace_root);
        let decision = if git_dir.is_some() {
            const REASON: &str = "Read-only subagent git inspection tool";
            let temporary_allow =
                [
                    PermissionRule::tool(request.tool_name.clone(), RuleDecision::Allow)
                        .with_reason(REASON),
                ];
            engine.evaluate_with_temporary_allow_rules(request, &temporary_allow, REASON)
        } else {
            engine.evaluate(request)
        };
        if matches!(decision, PermissionDecision::Deny { .. }) {
            return decision;
        }
        let known = git_dir.is_some();
        let decision = git_inspection_restriction(engine, request, &self.workspace_root, git_dir)
            .unwrap_or(decision);
        require_known_git_scope(request, known, decision)
    }
}
