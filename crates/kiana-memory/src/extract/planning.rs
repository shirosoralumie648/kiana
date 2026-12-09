use super::{
    DAY_MS, ExtractionConfig, ExtractionPlan, ExtractionState, SessionCandidate, SessionProgress,
    SkipReason, SkippedSession,
};

/// 判断候选是否在报告水位之后。
pub fn is_after_watermark(state: &ExtractionState, candidate: &SessionCandidate) -> bool {
    is_after_checkpoint(
        candidate,
        state.watermark_ms,
        state.watermark_session.as_deref(),
    )
}

fn is_after_checkpoint(
    candidate: &SessionCandidate,
    cutoff_ms: u64,
    cutoff_id: Option<&str>,
) -> bool {
    if candidate.modified_ms > cutoff_ms {
        return true;
    }
    if candidate.modified_ms < cutoff_ms {
        return false;
    }
    cutoff_id.is_none_or(|id| candidate.session_id.as_str() > id)
}

impl ExtractionState {
    fn already_processed(&self, candidate: &SessionCandidate) -> bool {
        if let Some(modified_ms) = self.last_success_ms(&candidate.session_id) {
            return candidate.modified_ms <= modified_ms;
        }
        if self.version == 1 {
            return !is_after_watermark(self, candidate);
        }
        self.legacy_watermark.as_ref().is_some_and(|cutoff| {
            !is_after_checkpoint(candidate, cutoff.modified_ms, cutoff.session_id.as_deref())
        })
    }

    pub(super) fn last_success_ms(&self, session_id: &str) -> Option<u64> {
        match self.session_progress.get(session_id)? {
            SessionProgress::Processed { modified_ms } => Some(*modified_ms),
            SessionProgress::Failed {
                previous_success_ms,
                ..
            } => *previous_success_ms,
        }
    }

    pub(super) fn failed_attempts_today(&self, candidate: &SessionCandidate, day: u64) -> u32 {
        self.failure(candidate)
            .filter(|(attempt_day, _)| *attempt_day == day)
            .map_or(0, |(_, attempts)| attempts)
    }

    fn failure(&self, candidate: &SessionCandidate) -> Option<(u64, u32)> {
        match self.session_progress.get(&candidate.session_id)? {
            SessionProgress::Failed {
                modified_ms,
                day,
                attempts,
                ..
            } if candidate.modified_ms == *modified_ms => Some((*day, *attempts)),
            _ => None,
        }
    }
}

/// 计算本次抽取计划。
pub fn plan_extraction(
    mut candidates: Vec<SessionCandidate>,
    state: &ExtractionState,
    now_ms: u64,
    current_session_id: Option<&str>,
    config: &ExtractionConfig,
) -> ExtractionPlan {
    let day = now_ms / DAY_MS;
    candidates.sort_by(|left, right| {
        state
            .failure(left)
            .is_some()
            .cmp(&state.failure(right).is_some())
            .then_with(|| by_session_revision(left, right))
    });
    let mut plan = ExtractionPlan::default();
    for candidate in candidates {
        let skip = if current_session_id == Some(candidate.session_id.as_str()) {
            Some(SkipReason::CurrentSession)
        } else if candidate.is_subagent {
            Some(SkipReason::Subagent)
        } else if now_ms.saturating_sub(candidate.modified_ms) < config.min_session_age_ms {
            Some(SkipReason::TooNew)
        } else if state.already_processed(&candidate) {
            Some(SkipReason::BeforeWatermark)
        } else if state.failed_attempts_today(&candidate, day) >= config.max_consecutive_failures {
            Some(SkipReason::RetryExhausted)
        } else if plan.selected.len() >= config.max_sessions_per_run {
            Some(SkipReason::RunLimit)
        } else {
            None
        };
        match skip {
            Some(reason) => plan.skipped.push(SkippedSession {
                session_id: candidate.session_id,
                reason,
            }),
            None => plan.selected.push(candidate),
        }
    }
    // 优先给初次尝试分配名额，已选会话仍按时间执行整合。
    plan.selected.sort_by(by_session_revision);
    plan
}

fn by_session_revision(left: &SessionCandidate, right: &SessionCandidate) -> std::cmp::Ordering {
    left.modified_ms
        .cmp(&right.modified_ms)
        .then_with(|| left.session_id.cmp(&right.session_id))
}
