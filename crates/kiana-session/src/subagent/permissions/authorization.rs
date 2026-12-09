use kiana_policy::PermissionEngine;
use kiana_policy::cedar_engine::CedarPrincipal;

use super::SubagentPermissionContext;

impl SubagentPermissionContext {
    pub(in crate::subagent) fn with_tool_authorization(
        mut self,
        parent: Option<&PermissionEngine>,
        agent_id: &str,
    ) -> Self {
        if let (Some(engine), Some(parent)) = (&mut self.engine, parent) {
            engine
                .inherit_tool_authorization(parent, CedarPrincipal::Subagent(agent_id.to_owned()));
        }
        self
    }

    /// 复制一份执行边界快照。
    ///
    /// `PermissionEngine` 不实现 `Clone`；用同一份 `PermissionPolicy` 重建即可。快照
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
            mcp_annotations: self.mcp_annotations.clone(),
        }
    }
}
