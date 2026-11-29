use kiana_session_core::work_protocol::{
    WireState,
    commands::WorkCommand,
    envelope::Request,
    errors::ErrorCode,
    partitions::{MemoryCandidate, MemoryCandidateState, MemoryCandidatesParams, ReadPage},
};
use kiana_tui::sanitizer::sanitize_single_line;
use serde_json::json;

use super::{
    WriteTarget,
    governance::{MEMORY_DELETE, MEMORY_SEARCH, Unconnected},
    i18n::{Locale, MessageKey as Key, append_line, display_ref, state_key},
    request,
};

pub struct MemoryCandidatePanel<'a> {
    work_uid: &'a str,
    candidates: &'a [MemoryCandidate],
}

impl<'a> MemoryCandidatePanel<'a> {
    pub fn new(work_uid: &'a str, page: &'a ReadPage<MemoryCandidate>) -> Self {
        Self {
            work_uid,
            candidates: &page.items,
        }
    }

    pub fn read(id: &str, params: &MemoryCandidatesParams) -> Result<Request, ErrorCode> {
        request(id, "memory_candidates.list", params)
    }

    /// A candidate is only eligible for review while it is proposed. Retrieval uses its own gate.
    pub fn reviewable(candidate: &MemoryCandidate) -> bool {
        candidate.state == WireState::Known(MemoryCandidateState::Proposed)
            && !candidate.trust_label.eq_ignore_ascii_case("Quarantined")
    }

    pub fn render(&self, locale: Locale) -> String {
        let mut output = String::new();
        if self.candidates.is_empty() {
            append_line(&mut output, &locale.text(Key::Empty));
        }
        for candidate in self.candidates {
            let state = match &candidate.state {
                WireState::Known(state) => state_key("MemoryCandidateState", state.as_str()),
                WireState::UnsupportedState(state) if state == "Quarantined" => {
                    Key::MemoryQuarantined
                }
                WireState::UnsupportedState(_) => Key::Unsupported,
            };
            append_line(
                &mut output,
                &locale.format(
                    Key::MemoryCandidate,
                    &[
                        &display_ref(&candidate.candidate_id),
                        &locale.text(state),
                        &display_ref(&candidate.trust_label),
                    ],
                ),
            );
            if Self::reviewable(candidate) {
                for source in candidate
                    .source_refs
                    .iter()
                    .chain(std::iter::once(&candidate.summary_ref))
                {
                    let source = display_ref(source);
                    if !source.is_empty() {
                        append_line(
                            &mut output,
                            &locale.format(Key::MemoryReference, &[&source]),
                        );
                    }
                }
                append_line(&mut output, &locale.text(Key::MemoryApprove));
                append_line(&mut output, &locale.text(Key::MemorySuppress));
            }
        }
        for (key, entry) in [
            (Key::MemoryDelete, MEMORY_DELETE),
            (Key::MemorySearch, MEMORY_SEARCH),
        ] {
            append_line(&mut output, &locale.format(key, &[&entry.render(locale)]));
        }
        output
    }

    pub fn prepare(
        &self,
        target: WriteTarget<'a>,
        candidate_id: &str,
        action: MemoryAction,
    ) -> Result<MemoryConfirmation<'a>, ErrorCode> {
        let action = match action {
            MemoryAction::Approve => ReviewAction::Promote,
            MemoryAction::Suppress(reason) => {
                let reason = sanitize_single_line(&reason);
                if reason.trim().is_empty() {
                    return Err(ErrorCode::InvalidParams);
                }
                ReviewAction::Discard(reason)
            }
            MemoryAction::Delete | MemoryAction::Search => return Err(ErrorCode::FeatureDeferred),
        };
        if self.work_uid != target.work_uid || candidate_id.trim().is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        let mut matches = self
            .candidates
            .iter()
            .filter(|candidate| candidate.candidate_id == candidate_id);
        let candidate = matches.next().ok_or(ErrorCode::NotFound)?;
        if matches.next().is_some() || !Self::reviewable(candidate) {
            return Err(ErrorCode::Conflict);
        }
        Ok(MemoryConfirmation {
            target,
            candidate_id: &candidate.candidate_id,
            action,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryAction {
    Approve,
    Suppress(String),
    Delete,
    Search,
}

impl MemoryAction {
    pub fn unconnected(&self) -> Option<Unconnected> {
        match self {
            Self::Delete => Some(MEMORY_DELETE),
            Self::Search => Some(MEMORY_SEARCH),
            _ => None,
        }
    }
}

enum ReviewAction {
    Promote,
    Discard(String),
}

#[must_use]
pub struct MemoryConfirmation<'a> {
    target: WriteTarget<'a>,
    candidate_id: &'a str,
    action: ReviewAction,
}

impl<'a> MemoryConfirmation<'a> {
    pub fn target(&self) -> WriteTarget<'a> {
        self.target
    }

    pub fn label(&self, locale: Locale) -> String {
        locale.text(match self.action {
            ReviewAction::Promote => Key::MemoryApprove,
            ReviewAction::Discard(_) => Key::MemorySuppress,
        })
    }

    pub fn cancel(self) {}

    pub fn confirm(
        self,
        id: &str,
        idempotency_key: &str,
    ) -> Result<MemoryConfirmed<'a>, ErrorCode> {
        match self.action {
            ReviewAction::Promote => Ok(MemoryConfirmed::ConfirmAgain(PromotionConfirmation {
                target: self.target,
                candidate_id: self.candidate_id,
            })),
            ReviewAction::Discard(reason) => Ok(MemoryConfirmed::Request(self.target.command(
                id,
                WorkCommand::MemoryCandidateDiscard,
                json!({"candidate_id": self.candidate_id, "reason": reason}),
                idempotency_key,
            )?)),
        }
    }
}

#[must_use]
pub enum MemoryConfirmed<'a> {
    ConfirmAgain(PromotionConfirmation<'a>),
    Request(Request),
}

#[must_use]
pub struct PromotionConfirmation<'a> {
    target: WriteTarget<'a>,
    candidate_id: &'a str,
}

impl PromotionConfirmation<'_> {
    pub fn label(&self, locale: Locale) -> String {
        locale.text(Key::MemoryApproveAgain)
    }

    pub fn cancel(self) {}

    pub fn confirm(self, id: &str, idempotency_key: &str) -> Result<Request, ErrorCode> {
        self.target.command(
            id,
            WorkCommand::MemoryCandidatePromote,
            json!({"candidate_id": self.candidate_id, "confirm": true}),
            idempotency_key,
        )
    }
}
