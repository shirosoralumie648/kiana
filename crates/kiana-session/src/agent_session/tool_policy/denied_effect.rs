//! 用户明确拒绝过的稳定效果：记录与查询，以及无权限引擎时的拒绝。

use super::*;

impl Core {
    /// 记下用户明确拒绝的稳定效果（会话级，仅内存）。
    pub(in crate::agent_session) fn record_denied_effect(&self, request: &PermissionRequest) {
        lock(&self.denied_effects).record_request(request);
    }

    /// 当前请求是否命中用户此前明确拒绝的稳定效果。
    pub(in crate::agent_session) fn denied_effect_match(
        &self,
        request: &PermissionRequest,
    ) -> Option<crate::denied_effects::DeniedEffectMatch> {
        lock(&self.denied_effects).match_request(request)
    }
}

pub(super) async fn refusal(core: &Core, request: &PermissionRequest) -> Option<String> {
    let matched = core.denied_effect_match(request)?;
    let reason = matched.describe();
    core.report_permission_denial(request, "denied-effect", &reason)
        .await;
    Some(core.permission_denied_message(request, reason).await)
}
