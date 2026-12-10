use super::*;
use crate::workspace_confinement::SPACE_PATH_DENIAL;

impl SubagentPermissionContext {
    pub(in crate::subagent) fn with_confinement(
        mut self,
        confinement: Option<WorkspaceConfinement>,
    ) -> Self {
        self.confinement = confinement;
        self
    }

    pub(in crate::subagent) fn read_path_denied(&self, request: &PermissionRequest) -> bool {
        if !self.mode.is_bypass()
            && kiana_policy::request_floor_denial(
                request,
                std::slice::from_ref(&self.workspace_root),
                false,
            )
            .is_some()
        {
            return true;
        }
        self.engine.as_ref().is_some_and(|engine| {
            matches!(engine.evaluate(request), PermissionDecision::Deny { .. })
        })
    }

    pub(super) fn boundary_refusal(
        &self,
        request: &PermissionRequest,
    ) -> Option<SubagentPermissionDecision> {
        if self
            .confinement
            .as_ref()
            .is_some_and(|confinement| !confinement.allows(request))
        {
            return Some(SubagentPermissionDecision::Deny {
                reason: SPACE_PATH_DENIAL.to_owned(),
            });
        }
        // ADR-005 Stage 1：凭据路径地板不依赖权限引擎；只有显式 bypass 才跳过。
        if !self.mode.is_bypass()
            && let Some(reason) = kiana_policy::request_floor_denial(
                request,
                std::slice::from_ref(&self.workspace_root),
                false,
            )
        {
            return Some(SubagentPermissionDecision::Deny { reason });
        }
        None
    }
}
