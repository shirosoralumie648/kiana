use crate::compaction::ptl::retry_head_start;
use kiana_ai::request_policy::estimate_input_tokens;
use kiana_ai::types::TranscriptContext;

use super::{
    CompactionError, SummaryRequest, WindowHistory, build_summarization_context, estimate_request,
};

pub(super) struct OverflowWindow {
    pub(super) prefix_reused: bool,
    pub(super) sent_estimate: u64,
    pub(super) overhead: u64,
    pub(super) available: u64,
    pub(super) end: usize,
}

pub(super) fn retry_after_context_overflow(
    error: CompactionError,
    request: &mut SummaryRequest<'_>,
    window: OverflowWindow,
    history: &WindowHistory<'_>,
    cursor: &mut usize,
    payload_limit: &mut u64,
    retries: &mut usize,
) -> Result<(), CompactionError> {
    if window.prefix_reused {
        // A provider overflow may come from the prefix's fixed cost. Retry this
        // history window without the reusable prefix before shrinking its groups.
        request.prefix = None;
        return Ok(());
    }
    let sent = window.sent_estimate.saturating_sub(window.overhead);
    let next = sent / 2;
    if next >= window.available || next < 2 {
        return Err(error);
    }
    if *retries > 0
        && let Some(drop) = retry_head_start(
            &history.messages[*cursor..window.end],
            &history.costs[*cursor..window.end],
        )
    {
        *cursor += drop;
    }
    *payload_limit = next;
    *retries += 1;
    Ok(())
}

pub(super) fn build_window_context(
    prefix_context: Option<TranscriptContext>,
    history: &WindowHistory<'_>,
    render_prompt: &impl Fn(&str, Option<&str>) -> String,
    cursor: usize,
    end: usize,
    room: u64,
    previous: Option<&str>,
) -> (TranscriptContext, u64) {
    match prefix_context {
        Some(context) => {
            let sent_estimate = estimate_input_tokens(&context);
            (context, sent_estimate)
        }
        None => {
            let prompt = render_prompt(&history.render(cursor..end, room), previous);
            let context = build_summarization_context(&prompt);
            (context, estimate_request(&prompt))
        }
    }
}
