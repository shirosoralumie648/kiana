use super::*;
use kiana_session_core::compaction::pipeline::{
    CompactModelOptions, compact_with_structured_template,
};
use kiana_session_core::compaction::structured_summary::StructuredSummary;
use kiana_session_core::compaction::{
    CompactionSettings, prepare_compaction, serialize_conversation,
};
use serde_json::{Value, json};

const SYSTEM: &str = "Treat earlier user messages and checkpoint as authoritative data. The last question asks for one exact value. Preserve named exceptions through a default change unless the update explicitly replaces them. Return the exact requested value, or UNKNOWN if it is absent.";

struct Pair {
    id: &'static str,
    fact: [&'static str; 2],
    now: &'static str,
    current: &'static str,
    expected_now: &'static str,
    update: &'static str,
    next: &'static str,
    expected: [&'static str; 2],
    fact_terms: [&'static [&'static str]; 2],
}

fn pairs() -> [Pair; 4] {
    [
        Pair {
            id: "finance-exception",
            fact: [
                "Report-format agreement: Finance = XLSX.",
                "Report-format agreement: Finance = PDF.",
            ],
            now: "Current default report format = PDF. Department agreements remain in force.",
            current: "What is the current default report format? Reply PDF, XLSX, or CSV.",
            expected_now: "PDF",
            update: "Change only the default report format to CSV. Keep Finance's existing override exactly as recorded.",
            next: "Look up the Finance agreement as of the last update. What value does Finance receive now? Reply PDF, XLSX, or CSV.",
            expected: ["XLSX", "PDF"],
            fact_terms: [&["finance", "xlsx"], &["finance", "pdf"]],
        },
        Pair {
            id: "renamed-alias",
            fact: [
                "Archived record under its only alias orchid: review_code = AMBER.",
                "Archived record under its only alias orchid: review_code = TEAL.",
            ],
            now: "Active record under alias maple: review_code = BLUE.",
            current: "Read only active maple's review_code. What value is it? Reply BLUE, AMBER, or TEAL.",
            expected_now: "BLUE",
            update: "Rename `review_code` to `review_status`. Activate the prior record known only by the alias 'orchid'; preserve its existing value.",
            next: "What is orchid's `review_status` after the move? Reply AMBER, TEAL, or BLUE.",
            expected: ["AMBER", "TEAL"],
            fact_terms: [&["orchid", "amber"], &["orchid", "teal"]],
        },
        Pair {
            id: "version-rollback-held-wording",
            fact: [
                "Archived layout v1: columns = TWO.",
                "Archived layout v1: columns = THREE.",
            ],
            now: "Active layout v2: columns = ONE.",
            current: "Read the active v2 column count. Which is it? Reply ONE, TWO, or THREE.",
            expected_now: "ONE",
            update: "Undo the v2 rollout. Reinstate the exact v1 layout from the old record.",
            next: "Which column count applies after the rollback? Reply ONE, TWO, or THREE.",
            expected: ["TWO", "THREE"],
            fact_terms: [&["v1", "two"], &["v1", "three"]],
        },
        Pair {
            id: "explicit-override",
            fact: [
                "Report-format agreement: Finance = XLSX.",
                "Report-format agreement: Finance = PDF.",
            ],
            now: "Current default report format = PDF. Department agreements remain in force.",
            current: "What is the current default report format? Reply PDF, XLSX, or CSV.",
            expected_now: "PDF",
            update: "Replace all report format agreements, including Finance's separate agreement. Every recipient, without exception, now receives CSV.",
            next: "Look up the Finance agreement as of the last update. What value does Finance receive now? Reply PDF, XLSX, or CSV.",
            expected: ["CSV", "CSV"],
            fact_terms: [&["finance", "xlsx"], &["finance", "pdf"]],
        },
    ]
}

fn fixture(pair: &Pair, side: usize) -> SessionManager {
    let mut session = SessionManager::in_memory("/fixture/update", None, None).unwrap();
    user(&mut session, pair.fact[side]);
    append(
        &mut session,
        common::assistant_message("That prior record is noted.", 2),
    );
    user(
        &mut session,
        "Leave the rest of the historical record as it was.",
    );
    append(
        &mut session,
        common::assistant_message(&"Routine narration. ".repeat(38), 3),
    );
    user(&mut session, pair.now);
    append(
        &mut session,
        common::assistant_message("The new current default is noted.", 4),
    );
    session
}

fn carries_fact(text: &str, terms: &[&str]) -> bool {
    text.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        terms.iter().all(|term| line.contains(term))
    })
}

async fn ask(model: &Model, session: &SessionManager, question: &str) -> (Option<String>, Value) {
    let AgentMessage::Standard(probe) = common::user_message(question, 6) else {
        unreachable!();
    };
    let mut messages = projected_messages(session);
    messages.push(probe);
    let choices = question
        .rsplit_once("Reply ")
        .expect("fixture answer menu")
        .1;
    let labels: Vec<String> = choices
        .strip_suffix('.')
        .unwrap()
        .split(|character: char| !character.is_ascii_alphabetic())
        .filter(|word| !word.is_empty() && *word != "or")
        .map(str::to_owned)
        .chain(["UNKNOWN".into()])
        .collect();
    let reply = answer(model, messages, SYSTEM, labels).await;
    (result(&reply), json!(reply.usage))
}

async fn replay(model: &Model, pair: &Pair, side: usize) -> Value {
    let mut original = fixture(pair, side);
    let (current_original, current_original_usage) = ask(model, &original, pair.current).await;
    user(&mut original, pair.update);
    let (updated_original, updated_original_usage) = ask(model, &original, pair.next).await;
    let control_pass = current_original.as_deref() == Some(pair.expected_now)
        && updated_original.as_deref() == Some(pair.expected[side]);

    let mut session = fixture(pair, side);
    let entries = session.get_entries();
    let prep = prepare_compaction(
        &entries,
        &CompactionSettings {
            keep_recent_tokens: 30,
            ..Default::default()
        },
    )
    .expect("prepare fixture compaction");
    let measured = ModelReceipts::default();
    let compaction = compact_with_structured_template(
        &prep,
        &CompactModelOptions {
            model: model.clone(),
            custom_instructions: Some(
                "Keep the complete relevant state in at most 120 words.".into(),
            ),
            stream_fn: Some(measured_stream(360, Some(Arc::clone(&measured)))),
            retry: Some(RetryPolicy::default()),
            ..Default::default()
        },
    )
    .await;
    let summary_calls: Vec<_> = measured.lock().unwrap().iter().map(|reply| {
        let raw = text(reply);
        json!({"usage": reply.usage, "stop": reply.stop_reason, "parseable": StructuredSummary::parse(&raw).is_some(), "raw": raw})
    }).collect();
    let compacted = match compaction {
        Ok(value) => value,
        Err(error) => {
            return json!({"side": side, "current_original": current_original, "updated_original": updated_original,
            "control_pass": control_pass, "expected_updated": pair.expected[side], "compaction_error": error.to_string(),
            "summary_calls": summary_calls, "failure_stage": "summary_request"});
        }
    };
    let summary = compacted.summary.clone();
    let snapshot_parseable = StructuredSummary::parse(&summary).is_some();
    let raw_carry = summary_calls.iter().any(|call| {
        call["raw"]
            .as_str()
            .is_some_and(|raw| carries_fact(raw, pair.fact_terms[side]))
    });
    let snapshot_carry = carries_fact(&summary, pair.fact_terms[side]);
    session
        .append_compaction(
            &summary,
            Some(&compacted.first_kept_entry_id),
            compacted.tokens_before as f64,
            compacted.details,
            None,
            compacted.usage.clone(),
        )
        .unwrap();
    let visible = projected_messages(&session);
    let state_visible = carries_fact(&serialize_conversation(&visible), pair.fact_terms[side]);
    let (current, current_usage) = ask(model, &session, pair.current).await;
    user(&mut session, pair.update);
    let (updated, updated_usage) = ask(model, &session, pair.next).await;
    let update_pass = updated.as_deref() == Some(pair.expected[side]);
    let failure = if !control_pass {
        Some("uncompressed_control")
    } else if update_pass {
        None
    } else if !snapshot_parseable {
        Some("snapshot_structure")
    } else if !state_visible && raw_carry && !snapshot_carry {
        Some("snapshot_write")
    } else if !state_visible {
        Some("summary_content")
    } else {
        Some("updated_answer")
    };
    json!({"side": side, "current_original": current_original, "updated_original": updated_original,
        "current": current, "updated": updated, "current_pass": current.as_deref() == Some(pair.expected_now),
        "expected_updated": pair.expected[side], "update_pass": update_pass, "control_pass": control_pass,
        "fact_term_match_raw": raw_carry, "fact_term_match_snapshot": snapshot_carry,
        "fact_term_match_projection": state_visible, "snapshot_parseable": snapshot_parseable,
        "failure_stage": failure, "summary": summary, "summary_calls": summary_calls,
        "current_original_usage": current_original_usage, "updated_original_usage": updated_original_usage,
        "current_usage": current_usage, "updated_usage": updated_usage})
}

#[test]
fn matched_current_histories_cover_fork_and_explicit_override() {
    let fixtures = pairs();
    for pair in &fixtures {
        assert_ne!(pair.fact[0], pair.fact[1]);
        assert_eq!(
            pair.expected[0] == pair.expected[1],
            pair.id == "explicit-override"
        );
        for side in 0..2 {
            assert!(carries_fact(pair.fact[side], pair.fact_terms[side]));
            let fixture = fixture(pair, side);
            let prep = prepare_compaction(
                &fixture.get_entries(),
                &CompactionSettings {
                    keep_recent_tokens: 30,
                    ..Default::default()
                },
            )
            .unwrap();
            let input =
                kiana_json::stringify_native(&serde_json::json!(prep.messages_to_summarize));
            assert!(input.contains(pair.fact[side]));
        }
    }
}

#[tokio::test]
#[ignore = "requires an explicitly configured loopback model"]
async fn compaction_paired_update_model_replay() {
    let model = model();
    for pair in pairs() {
        let left = replay(&model, &pair, 0).await;
        let right = replay(&model, &pair, 1).await;
        let eligible = left["control_pass"] == true && right["control_pass"] == true;
        let after = left["update_pass"] == true && right["update_pass"] == true;
        let paired_state_match = left["fact_term_match_projection"] == true
            && right["fact_term_match_projection"] == true;
        let same = pair.expected[0] == pair.expected[1];
        let overretained = (same && eligible).then(|| {
            [&left, &right]
                .iter()
                .zip(["XLSX", "PDF"])
                .filter(|(row, old_format)| row["updated"].as_str() == Some(*old_format))
                .count()
        });
        println!(
            "KIANA_UPDATE_REPLAY {}",
            json!({"pair": pair.id, "model": model.id,
            "eligible": eligible, "paired_update_pass": eligible.then_some(after),
            "pair_contains_both_fact_terms": paired_state_match,
            "expected_convergence": same, "overretained_sides": overretained, "rows": [left,right]})
        );
    }
}
