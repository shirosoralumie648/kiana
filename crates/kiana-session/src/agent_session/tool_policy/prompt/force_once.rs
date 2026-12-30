//! 命中用户明确拒绝过的效果时：把持久允许降级为本次批准，无人值守直接拒绝。

use super::*;

pub(super) fn downgrade_resolution(
    resolution: PromptResolution,
    force_once: bool,
) -> PromptResolution {
    if !force_once {
        return resolution;
    }
    match resolution {
        PromptResolution::AllowSessionDirectory => PromptResolution::AllowOnce,
        PromptResolution::Persist(ApprovalDecision::AllowAlways { .. }, _) => {
            PromptResolution::AllowOnce
        }
        other => other,
    }
}

pub(super) async fn no_ui_denial(
    core: &Core,
    request: &PermissionRequest,
    prompt: &str,
) -> Option<String> {
    let message = format!("{prompt}\n\nNo interactive UI is available to approve this action.");
    core.report_permission_denial_with_target(request, "denied-effect", &message, None)
        .await;
    Some(core.permission_denied_message(request, message).await)
}
