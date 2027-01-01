//! Persist the baseline when no model-visible note is needed.
use super::*;

#[derive(Debug, thiserror::Error)]
#[error(
    "Instructions changed or became unavailable before dispatch; retry after checking the file and permissions."
)]
pub(crate) struct PromptInstructionsChanged;

impl From<PromptInstructionsChanged> for kiana_ai::AiError {
    fn from(error: PromptInstructionsChanged) -> Self {
        Self::new(kiana_ai::AiErrorKind::Other, error.to_string())
    }
}

impl Core {
    pub(crate) fn record_request_sent_with_prompt(
        &self,
        context: &kiana_ai::types::TranscriptContext,
    ) -> Result<(), PromptInstructionsChanged> {
        let candidate = lock(&self.prompt_snapshot).pending_note.clone();
        if let Some(candidate) = candidate.as_ref() {
            let included = context.0.messages.iter().any(|message| {
                format!(
                    "prompt-note:{}",
                    message_key(&AgentMessage::Standard(message.clone()))
                ) == candidate.key
            });
            if included && !self.prompt_note_paths_current(candidate) {
                self.reject_prompt_note_request();
                return Err(PromptInstructionsChanged);
            }
        }
        self.telemetry.record_request_sent();
        let entries = self.with_session(SessionManager::current_request_branch);
        let guard = scope::branch_guard(&entries);
        let (base, eligible_key) = {
            let state = lock(&self.prompt_snapshot);
            let note = state.pending_note.as_ref().filter(|note| {
                scope::guard_matches(&entries, &note.guard)
                    && context.0.messages.iter().any(|message| {
                        format!(
                            "prompt-note:{}",
                            message_key(&AgentMessage::Standard(message.clone()))
                        ) == note.key
                    })
            });
            (
                note.map(|note| note.snapshot.clone()).or_else(|| {
                    state
                        .snapshot_guard
                        .as_ref()
                        .filter(|guard| scope::guard_matches(&entries, guard))
                        .and_then(|_| state.snapshot.clone())
                }),
                note.map(|note| note.key.clone()),
            )
        };
        let paths = base
            .as_ref()
            .map(|snapshot| self.reread_paths_in_request(context, snapshot))
            .unwrap_or_default();
        let mut state = lock(&self.prompt_snapshot);
        state.eligible_note = eligible_key.clone();
        state.eligible_reread = None;
        if let Some(key) = eligible_key {
            if let Some(note) = state.pending_note.as_mut().filter(|note| note.key == key) {
                note.guard = guard;
                reread::apply_reread_paths(&mut note.snapshot, &paths);
                note.reread_paths = paths.iter().map(|(path, _)| path.clone()).collect();
            }
        } else if !paths.is_empty()
            && let Some(mut snapshot) = base
        {
            reread::apply_reread_paths(&mut snapshot, &paths);
            snapshot.schema_version = SCHEMA_VERSION;
            snapshot.revision = snapshot.revision.saturating_add(1).min(MAX_PROMPT_REVISION);
            state.eligible_reread = Some(reread::RereadConfirmation {
                snapshot,
                guard,
                paths,
            });
        }
        Ok(())
    }

    pub(crate) fn reject_prompt_note_request(&self) {
        let mut state = lock(&self.prompt_snapshot);
        state.eligible_note = None;
        state.eligible_reread = None;
    }

    /// A successful response is the first point at which the request-only note is durable.
    pub(crate) fn confirm_prompt_note(&self) -> bool {
        let candidate = {
            let state = lock(&self.prompt_snapshot);
            state
                .pending_note
                .as_ref()
                .filter(|note| state.eligible_note.as_ref() == Some(&note.key))
                .cloned()
        };
        let Some(candidate) = candidate else {
            return self.confirm_eligible_reread();
        };
        let rereads: Vec<(String, String)> = candidate
            .reread_paths
            .iter()
            .filter_map(|path| {
                candidate
                    .snapshot
                    .instructions
                    .iter()
                    .find(|file| &file.path == path)
                    .map(|file| (path.clone(), file.content.clone()))
            })
            .collect();
        if rereads.len() != candidate.reread_paths.len()
            || (!rereads.is_empty() && !self.reread_paths_still_current(&rereads))
        {
            return false;
        }
        if !self.persist_confirmed_snapshot(&candidate) {
            return false;
        }
        {
            let mut state = lock(&self.prompt_snapshot);
            if state
                .pending_note
                .as_ref()
                .is_some_and(|note| note.key == candidate.key)
            {
                state.last_skill_reminder = candidate
                    .skill_reminder
                    .clone()
                    .or_else(|| state.last_skill_reminder.clone());
                state.pending_note = None;
                state.eligible_note = None;
                state.revision = candidate.snapshot.revision;
                state.snapshot = Some(candidate.snapshot);
                state.snapshot_guard = Some(candidate.guard);
            }
        }
        lock(&self.pending_instruction_overlays)
            .retain(|pending| pending.message_key != candidate.key);
        true
    }

    fn confirm_eligible_reread(&self) -> bool {
        let candidate = lock(&self.prompt_snapshot).eligible_reread.clone();
        let Some(candidate) = candidate else {
            return true;
        };
        if !self.reread_paths_still_current(&candidate.paths) {
            return false;
        }
        let mut legacy = candidate.snapshot.clone();
        legacy.schema_version = 1;
        legacy.pending_instructions.clear();
        let encode = |value: &PromptSnapshot| {
            serde_json::to_value(value).ok().and_then(|data| {
                kiana_json::parse(&kiana_json::stringify(&kiana_json::sort_js_keys(&data))).ok()
            })
        };
        let (Some(current), Some(legacy)) = (encode(&candidate.snapshot), encode(&legacy)) else {
            return false;
        };
        let stored = self.with_session_mut(|manager| {
            if !scope::guard_commit_ok(&manager.get_branch(None), &candidate.guard) { return false; }
            if manager.append_custom_entry(PROMPT_SNAPSHOT_ENTRY, Some(current)).is_err() { return false; }
            if let Err(error) = manager.append_custom_entry(PROMPT_SNAPSHOT_ENTRY, Some(legacy)) {
                kiana_core::tracing::warn!(target: "kiana::prompt_snapshot", "legacy reread snapshot persist failed: {error}");
            }
            true
        });
        if !stored {
            return false;
        }
        let mut state = lock(&self.prompt_snapshot);
        if state.eligible_reread.as_ref().is_some_and(|pending| {
            pending.guard == candidate.guard
                && pending.snapshot.revision == candidate.snapshot.revision
                && pending.paths == candidate.paths
        }) {
            state.revision = candidate.snapshot.revision;
            state.snapshot = Some(candidate.snapshot);
            state.snapshot_guard = Some(candidate.guard);
            state.eligible_reread = None;
        }
        true
    }

    pub(super) fn persist_prompt_snapshot(&self, snapshot: &PromptSnapshot) {
        if self.persist_snapshot_record(snapshot) {
            // The first snapshot can be the first entry on an empty branch. Anchor
            // to that entry before appending the compatibility copy.
            let guard = scope::branch_guard(&self.branch());
            {
                let mut state = lock(&self.prompt_snapshot);
                if state.revision == snapshot.revision {
                    state.snapshot_guard = Some(guard);
                }
            }
            self.persist_legacy_snapshot(snapshot);
        }
    }

    fn persist_confirmed_snapshot(&self, candidate: &PendingPromptNote) -> bool {
        let AgentMessage::Standard(Message::User(user)) = &candidate.message else {
            return false;
        };
        let (Ok(content), Ok(message)) = (
            serde_json::to_value(&user.content),
            serde_json::to_value(&candidate.message),
        ) else {
            return false;
        };
        let mut legacy = candidate.snapshot.clone();
        legacy.schema_version = 1;
        legacy.pending_instructions.clear();
        let encode = |value: &PromptSnapshot| {
            serde_json::to_value(value).ok().and_then(|data| {
                kiana_json::parse(&kiana_json::stringify(&kiana_json::sort_js_keys(&data))).ok()
            })
        };
        let (Some(current), Some(legacy)) = (encode(&candidate.snapshot), encode(&legacy)) else {
            return false;
        };
        self.with_session_mut(|manager| {
            if !scope::guard_commit_ok(&manager.get_branch(None), &candidate.guard) { return false; }
            if let Err(error) = manager.append_custom_message_entry(
                "kiana.prompt.note.v1", content, false,
                Some(serde_json::json!({"schemaVersion": 1, "message": message, "snapshot": current})),
            ) {
                kiana_core::tracing::warn!(target: "kiana::prompt_snapshot", "confirmed note persist failed: {error}");
                return false;
            }
            if let Err(error) = manager.append_custom_entry(PROMPT_SNAPSHOT_ENTRY, Some(legacy)) {
                kiana_core::tracing::warn!(target: "kiana::prompt_snapshot", "legacy snapshot persist failed: {error}");
            }
            true
        })
    }

    fn persist_legacy_snapshot(&self, snapshot: &PromptSnapshot) {
        let mut legacy = snapshot.clone();
        legacy.schema_version = 1;
        legacy.pending_instructions.clear();
        self.persist_snapshot_record(&legacy);
    }

    fn persist_snapshot_record(&self, snapshot: &PromptSnapshot) -> bool {
        let Ok(data) = serde_json::to_value(snapshot) else {
            kiana_core::tracing::warn!(
                target: "kiana::prompt_snapshot",
                "{}: encode failed",
                PROMPT_SNAPSHOT_ENTRY
            );
            return false;
        };
        let data = match kiana_json::parse(&kiana_json::stringify(&kiana_json::sort_js_keys(&data)))
        {
            Ok(data) => data,
            Err(error) => {
                kiana_core::tracing::warn!(
                    target: "kiana::prompt_snapshot",
                    "{}: encode failed: {error}",
                    PROMPT_SNAPSHOT_ENTRY
                );
                return false;
            }
        };
        if let Err(error) = self.with_session_mut(|manager| {
            manager.append_custom_entry(PROMPT_SNAPSHOT_ENTRY, Some(data))
        }) {
            kiana_core::tracing::warn!(
                target: "kiana::prompt_snapshot",
                "{}: persist failed: {error}",
                PROMPT_SNAPSHOT_ENTRY
            );
            return false;
        }
        true
    }
}
