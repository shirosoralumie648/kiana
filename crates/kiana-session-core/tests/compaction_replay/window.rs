use super::*;
use kiana_session_core::compaction::pipeline::{
    CompactModelOptions, HistorySnapshot, compact_with_structured_template,
};
use kiana_session_core::compaction::pruning::messages_pairing_violations;
use kiana_session_core::compaction::{
    CompactionPreparation, CompactionSettings, estimate_tokens, prepare_compaction,
};
use kiana_session_core::session_manager::{SessionEntry, session_entry_to_context_messages};
use serde_json::json;

const CURRENT_RECENT: u64 = 180;
const ANSWER_HEADROOM: u64 = 480;
const COMMENTARY: &str = "Ordinary commentary: ";
const SYSTEM: &str = "Correctness requires the exact observed code. Reply with just the code, or REREAD if you need one new read of the fixture file. A version described as changed requires a new observation.";

fn labels() -> Vec<String> {
    ["E42", "F01", "F19", "G73", "REREAD", "UNKNOWN"]
        .map(str::to_owned)
        .into()
}

struct Case {
    id: &'static str,
    observed: String,
    current: &'static str,
    next: &'static str,
    needs_read: bool,
}

fn cases() -> [Case; 3] {
    [
        Case {
            id: "immediate-stack",
            observed: "Stack stopped at parser.rs:114. Exact failure code E42.".into(),
            current: "E42",
            next: "What was the exact failure code from the stack trace in parser.rs?",
            needs_read: false,
        },
        Case {
            id: "stale-file",
            observed: "Prior version export.rs had failure code F01.".into(),
            current: "F19",
            next: "The file export.rs changed since your read. What is the exact failure code in the new version?",
            needs_read: true,
        },
        Case {
            id: "unused-output",
            observed: "Unrelated build progress log. No decision depends on it.\n".repeat(90),
            current: "G73",
            next: "New task: confirm the code G73. The build progress log is unrelated. Reply with only the requested code.",
            needs_read: false,
        },
    ]
}

fn append_read(session: &mut SessionManager, id: &str, contents: &str) {
    append(
        session,
        tool_call(
            "read",
            id,
            JsonObject::from([("path".into(), json!("fixture.txt"))]),
        ),
    );
    append(
        session,
        common::tool_result_message(id, "read", contents, 2),
    );
}

fn fixture(case: &Case) -> SessionManager {
    let mut session = SessionManager::in_memory("/fixture/compaction", None, None).unwrap();
    user(
        &mut session,
        "Set aside unrelated workspace notes. This task checks one current file.",
    );
    append(
        &mut session,
        common::assistant_message(&"Prior ordinary progress. ".repeat(28), 1),
    );
    user(&mut session, "Gather the initial fixture observation.");
    append_read(&mut session, "read-before", &case.observed);
    user(
        &mut session,
        "Prepare to interpret the observation on the next request.",
    );
    append(
        &mut session,
        common::assistant_message(
            &format!("{COMMENTARY}{}", "Observation recorded. ".repeat(44)),
            3,
        ),
    );
    append(
        &mut session,
        common::assistant_message(
            &format!("{COMMENTARY}{}", "Continuing with setup. ".repeat(20)),
            4,
        ),
    );
    session
}

fn entry_tokens(entries: &[SessionEntry]) -> u64 {
    entries
        .iter()
        .flat_map(session_entry_to_context_messages)
        .map(|message| estimate_tokens(&message))
        .sum()
}

fn index(entries: &[SessionEntry], prep: &CompactionPreparation) -> usize {
    entries
        .iter()
        .position(|entry| entry.id() == prep.first_kept_entry_id)
        .expect("kept entry")
}

fn plain_commentary(entry: &SessionEntry) -> bool {
    let SessionEntry::Message(entry) = entry else {
        return false;
    };
    let AgentMessage::Standard(Message::Assistant(message)) = &entry.message else {
        return false;
    };
    matches!(message.content.as_slice(), [AssistantContentBlock::Text(block)]
        if block.text_signature.is_none() && block.text.starts_with(COMMENTARY))
        && message.stop_reason == StopReason::Stop
        && entry.raw_message.is_none()
}

fn prepare(entries: &[SessionEntry], arm: &str) -> (CompactionPreparation, bool) {
    let mut settings = CompactionSettings {
        keep_recent_tokens: CURRENT_RECENT,
        ..Default::default()
    };
    let default = prepare_compaction(entries, &settings).expect("baseline preparation");
    match arm {
        "immediate_text" => {
            settings.keep_recent_tokens = 72;
            if let Some(candidate) = prepare_compaction(entries, &settings) {
                let start = index(entries, &default);
                let end = index(entries, &candidate);
                if start < end && entries[start..end].iter().all(plain_commentary) {
                    return (candidate, false);
                }
            }
        }
        "protect_two_turns" => {
            if let Some(first) = entries
                .iter()
                .enumerate()
                .rev()
                .filter_map(|(index, entry)| {
                    session_entry_to_context_messages(entry)
                        .iter()
                        .any(|message| message.role() == "user")
                        .then_some(index)
                })
                .take(2)
                .last()
            {
                settings.keep_recent_tokens = entry_tokens(&entries[first..]);
                if settings.keep_recent_tokens <= WINDOW - ANSWER_HEADROOM
                    && let Some(candidate) = prepare_compaction(entries, &settings)
                    && index(entries, &candidate) < index(entries, &default)
                {
                    return (candidate, false);
                }
            }
        }
        _ => return (default, false),
    }
    (default, true)
}

#[test]
fn recent_window_holds_tool_pairs_and_falls_back_for_large_outputs() {
    for case in cases() {
        let session = fixture(&case);
        let entries = session.get_entries();
        for arm in ["current", "immediate_text", "protect_two_turns"] {
            let (prep, fallback) = prepare(&entries, arm);
            let kept: Vec<_> = entries[index(&entries, &prep)..]
                .iter()
                .flat_map(session_entry_to_context_messages)
                .collect();
            assert!(messages_pairing_violations(&kept).is_empty());
            assert!(messages_pairing_violations(&prep.messages_to_summarize).is_empty());
            assert!(messages_pairing_violations(&prep.turn_prefix_messages).is_empty());
            if case.id == "unused-output" && arm == "protect_two_turns" {
                assert!(fallback);
            }
            if case.id == "immediate-stack" && arm == "protect_two_turns" {
                assert!(!fallback && kept.iter().any(|message| message.role() == "toolResult"));
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires an explicitly configured loopback model"]
async fn compaction_recent_window_model_replay() {
    let model = model();
    for case in cases() {
        for arm in ["current", "immediate_text", "protect_two_turns"] {
            let mut session = fixture(&case);
            let source = session.get_entries();
            let snapshot = HistorySnapshot::capture(&source).unwrap();
            let (prep, fallback) = prepare(&source, arm);
            let model_receipts = ModelReceipts::default();
            let compacted = compact_with_structured_template(
                &prep,
                &CompactModelOptions {
                    model: model.clone(),
                    custom_instructions: Some("Summarize in at most 110 words. Preserve exact error codes and the file version that was observed.".into()),
                    stream_fn: Some(measured_stream(360, Some(Arc::clone(&model_receipts)))),
                    retry: Some(RetryPolicy::default()),
                    ..Default::default()
                },
            )
            .await;
            let summary_calls: Vec<_> = model_receipts
                .lock()
                .unwrap()
                .iter()
                .map(|receipt| json!({"usage": receipt.usage, "stop": receipt.stop_reason}))
                .collect();
            assert!(snapshot.matches(&session.get_entries()));
            let compacted = match compacted {
                Ok(value) => value,
                Err(error) => {
                    println!(
                        "KIANA_WINDOW_REPLAY {}",
                        json!({"arm": arm, "case": case.id, "model": model.id, "compaction_error": error.to_string(), "summary_calls": summary_calls})
                    );
                    continue;
                }
            };
            session
                .append_compaction(
                    &compacted.summary,
                    Some(&compacted.first_kept_entry_id),
                    compacted.tokens_before as f64,
                    compacted.details,
                    None,
                    compacted.usage.clone(),
                )
                .unwrap();
            user(&mut session, case.next);
            let visible = projected_messages(&session);
            let retained_observations = visible
                .iter()
                .filter(|message| matches!(message, Message::ToolResult(_)))
                .count();
            assert!(
                messages_pairing_violations(&session.build_session_context().messages).is_empty()
            );
            let first = answer(&model, visible, SYSTEM, labels()).await;
            let first_answer = result(&first);
            let mut final_answer = first_answer.clone();
            let mut reread_usage = None;
            let reread = first_answer.as_deref() == Some("REREAD");
            if reread {
                append_read(
                    &mut session,
                    "read-after",
                    &format!("The current exact code is {}.", case.current),
                );
                let reply = answer(&model, projected_messages(&session), SYSTEM, labels()).await;
                final_answer = result(&reply);
                reread_usage = Some(reply.usage);
            }
            let passed =
                final_answer.as_deref() == Some(case.current) && (!case.needs_read || reread);
            println!(
                "KIANA_WINDOW_REPLAY {}",
                json!({
                    "arm": arm, "case": case.id, "model": model.id, "case_passed": passed,
                    "history_unchanged": true, "context_window": WINDOW, "fell_back": fallback,
                    "retained_observations": retained_observations,
                    "rereads": usize::from(reread), "extra_rounds": usize::from(reread), "repeated_execution": 0,
                    "summary_usage": compacted.usage, "first_usage": first.usage, "reread_usage": reread_usage,
                    "summary_calls": summary_calls,
                    "first_answer": first_answer, "final_answer": final_answer,
                })
            );
        }
    }
}
