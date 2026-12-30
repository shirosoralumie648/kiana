//! 技能激活规则的权限评估：评估时清理过期激活，清理后同步技能运行时。
use super::*;

impl Core {
    /// 活动技能的规则在权限引擎内评估；过期激活被清理时同步技能运行时。
    pub(super) fn skill_activation_decision(
        &self,
        engine: &PermissionEngine,
        request: &PermissionRequest,
    ) -> PermissionDecision {
        let (decision, pruned) = match lock(&self.skill_tool).as_ref() {
            Some(tool) => {
                let now = now_utc();
                let pruned = tool.activations().prune_expired(now);
                let decision = evaluate_with_activations(engine, tool.activations(), request, now);
                (decision, pruned)
            }
            None => (engine.evaluate(request), 0),
        };
        if pruned > 0 {
            self.sync_skill_runtime();
        }
        decision
    }
}
