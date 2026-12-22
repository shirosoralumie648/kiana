use std::time::Duration;

use kiana_config::settings::PlanMode;
use kiana_ext_api::ui::{
    ExtensionUIDialogOptions, ExtensionUiContext, PlanApprovalChoice, PlanApprovalRequest,
    PlanReviewResponse,
};
use tokio_util::sync::CancellationToken;

use super::{Core, lock};

pub(super) fn keep_planning() -> PlanReviewResponse {
    PlanReviewResponse {
        choice: PlanApprovalChoice::KeepPlanning,
        feedback: None,
    }
}

pub(super) async fn request(
    ui: &dyn ExtensionUiContext,
    signal: &CancellationToken,
    remaining_ms: i64,
    mode: PlanMode,
    default_choice: PlanApprovalChoice,
) -> Result<PlanReviewResponse, String> {
    let strict = mode == PlanMode::Strict;
    let request = PlanApprovalRequest {
        strict,
        default_choice: if strict {
            PlanApprovalChoice::KeepPlanning
        } else {
            default_choice
        },
    };
    let opts = ExtensionUIDialogOptions {
        signal: Some(signal.clone()),
        timeout: Some(remaining_ms as f64),
    };
    tokio::select! {
        biased;
        () = signal.cancelled() => Ok(keep_planning()),
        () = tokio::time::sleep(Duration::from_millis(remaining_ms as u64)) => Ok(keep_planning()),
        response = ui.review_plan(request, Some(opts)) => response,
    }
}

pub(super) fn record_feedback(
    core: &Core,
    resolved: bool,
    decision: PlanApprovalChoice,
    feedback: Option<String>,
) {
    if resolved
        && decision == PlanApprovalChoice::KeepPlanning
        && let Some(feedback) = feedback
    {
        lock(&core.pending_hook_contexts).push(format!(
            "The user requested these changes to the unapproved plan:\n{feedback}"
        ));
    }
}
