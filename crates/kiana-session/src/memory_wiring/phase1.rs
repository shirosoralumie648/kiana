use super::*;

pub(super) struct ProviderPhase1Extractor {
    pub(super) decisions: admission::Decisions,
    pub(super) bridge: Arc<dyn MemoryModelBridge>,
    pub(super) cancel: tokio_util::sync::CancellationToken,
}

#[async_trait]
impl Phase1Extractor for ProviderPhase1Extractor {
    async fn extract(&self, transcript: &SessionTranscript) -> MemoryResult<ExtractionDraft> {
        self.extract_timed(&TimedTranscript {
            transcript: transcript.clone(),
            spoken_at: Vec::new(),
        })
        .await
    }

    async fn extract_timed(&self, timed: &TimedTranscript) -> MemoryResult<ExtractionDraft> {
        let transcript = &timed.transcript;
        let system = r#"Extract durable memories from this session transcript. Return only JSON:
{"memories":[{"name":"verbatim topic","type":"user|feedback|project|reference","body":"verbatim complete claim","evidence":{"message":0,"kind":"confirmed","quote":"verbatim complete claim"}}]}.
Use the displayed absolute message index. Distinguish confirmed, preference, confirmed_observation,
assistant_plan, hypothesis, tool_observation, reported and negated. A tool observation requires
a user message explicitly confirming the value. Discard superseded claims. Do not promote
quoted, simulated or hypothetical text. For project or feedback keep Why: and How to apply:
only when supplied by the user. Preserve exact user changes or withdrawals. Never include secrets.
The timestamp beside each message is its speaking time, not an event date or proof an event happened.
It does not establish the user local timezone. If that timezone or the timestamp is unknown,
do not infer a calendar date for relative expressions. Keep quotes verbatim."#;
        let prefix = format!("Session {}:\n", transcript.session_id);
        let budget = MAX_BACKGROUND_CONTEXT_BYTES
            .saturating_sub(json_escaped_len(system) + json_escaped_len(&prefix) + 512);
        let body = render_messages(timed, budget);
        if body.is_empty() {
            return Ok(ExtractionDraft::default());
        }
        let user = format!("{prefix}{body}");
        let response = self
            .bridge
            .complete(
                "memory_phase1",
                system,
                &user,
                1_500,
                Some(self.cancel.clone()),
            )
            .await
            .map_err(MemoryError::Provider)?;
        let payload: ExtractionJson = serde_json::from_value(
            parse_json_payload(&response)
                .ok_or_else(|| MemoryError::Provider("phase 1 returned invalid JSON".into()))?,
        )
        .map_err(|error| MemoryError::Provider(format!("phase 1 JSON shape: {error}")))?;
        Ok(admission::filter(transcript, payload, &self.decisions))
    }
}

/// Keep the newest 200 candidate messages, then fit whole lines within the budget.
pub(super) fn render_messages(timed: &TimedTranscript, mut budget: usize) -> String {
    let mut body = String::new();
    for (index, message) in timed.transcript.messages.iter().enumerate().rev().take(200) {
        let time = timed
            .spoken_at
            .get(index)
            .and_then(Option::as_deref)
            .unwrap_or("unknown");
        let line = format!(
            "[{index}] {} (spoken_at: {time}): {}\n",
            message.role, message.text
        );
        let cost = json_escaped_len(&line);
        if cost > budget {
            continue;
        }
        budget -= cost;
        body.insert_str(0, &line);
    }
    body
}

#[cfg(test)]
#[path = "dates_tests.rs"]
mod dates_tests;
