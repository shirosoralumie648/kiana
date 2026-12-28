use super::*;

pub(super) fn valid_answers(request: &AskUserRequest, answers: &[AskUserPromptAnswer]) -> bool {
    request.questions.len() == answers.len()
        && request
            .questions
            .iter()
            .zip(answers)
            .all(|(question, answer)| {
                let mut indices = answer.selected_indices.clone();
                indices.sort_unstable();
                let original_count = indices.len();
                indices.dedup();
                let count = indices.len() + usize::from(answer.other.is_some());
                count > 0
                    && (question.multi_select || count == 1)
                    && indices.len() == original_count
                    && indices.iter().all(|index| *index < question.options.len())
                    && answer
                        .other
                        .as_ref()
                        .is_none_or(|text| !text.trim().is_empty() && text.len() <= 8192)
            })
}

impl UiBridge {
    pub(in crate::daemon) fn pending(&self) -> Response<ServerBody> {
        let pending = lock_unpoisoned(&self.pending);
        let now = Instant::now();
        let requests: Vec<&Value> = pending
            .values()
            .filter(|entry| {
                entry.deadline.is_none_or(|deadline| deadline > now)
                    && !entry.signal.is_cancelled()
                    && !entry.shutdown.is_cancelled()
            })
            .filter_map(|entry| entry.view.as_ref())
            .collect();
        json_response(&json!({"requests": requests}))
    }
}

pub(super) fn ask_user(
    ui: &HttpExtensionUiContext,
    request: AskUserRequest,
    opts: Option<ExtensionUIDialogOptions>,
) -> LocalBoxFuture<'_, Result<Vec<AskUserPromptAnswer>, String>> {
    Box::pin(async move {
        let expected = AnswerKind::AskUser(request.clone());
        match ui
            .dialog(UiRequest::AskUser { request }, expected, opts)
            .await
        {
            Some(Answer::Questions(answers)) => Ok(answers),
            _ => Err(ASK_USER_DECLINED.into()),
        }
    })
}

pub(super) fn review_plan(
    ui: &HttpExtensionUiContext,
    request: PlanApprovalRequest,
    opts: Option<ExtensionUIDialogOptions>,
) -> LocalBoxFuture<'_, Result<PlanReviewResponse, String>> {
    Box::pin(async move {
        let view = UiRequest::PlanApproval {
            strict: request.strict,
        };
        match ui.dialog(view, AnswerKind::PlanApproval, opts).await {
            Some(Answer::Plan(review)) => Ok(review),
            _ => Ok(PlanReviewResponse {
                choice: PlanApprovalChoice::KeepPlanning,
                feedback: None,
            }),
        }
    })
}
