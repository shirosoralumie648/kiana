use super::*;
use crate::memory_wiring::SessionMemory;
use kiana_memory::{MemoryEntryDraft, MemoryType, WriteBatch, WriteSource};
use kiana_policy::{PermissionEngine, PermissionMode, PermissionPolicy};
use std::fs;
use tempfile::tempdir;

fn stamp(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap()
        .to_rfc3339()
}

fn fixture(
    root: &std::path::Path,
    session_dir: &std::path::Path,
    rows: &[(&str, Option<&str>, &str, &str)],
) {
    fs::create_dir_all(session_dir).unwrap();
    let now = crate::memory_wiring::now_millis() as i64;
    let mut lines = vec![kiana_json::stringify_native(&serde_json::json!({
        "type":"session","version":3,"id":"history-main","timestamp":stamp(now-60_000),
        "cwd":root.to_string_lossy()
    }))];
    for (i, (id, parent, role, text)) in rows.iter().enumerate() {
        let ms = now - 50_000 + i as i64 * 1_000;
        lines.push(kiana_json::stringify_native(&serde_json::json!({
            "type":"message","id":id,"parentId":parent,"timestamp":stamp(ms),
            "message":{"role":role,"content":[{"type":"text","text":text}],"timestamp":ms}
        })));
    }
    fs::write(
        session_dir.join("history-main.jsonl"),
        lines.join("\n") + "\n",
    )
    .unwrap();
}

fn new_memory(root: &std::path::Path, sessions: &std::path::Path) -> std::sync::Arc<SessionMemory> {
    let cwd = root.to_string_lossy().to_string();
    SessionMemory::new(
        &MemoryWiringOptions {
            enabled: true,
            auto_extract: false,
            root: Some(root.join("memory")),
            user_scope: false,
            user_root: None,
            session_dir: Some(sessions.into()),
        },
        &cwd,
        Some(Arc::new(PermissionEngine::new(PermissionPolicy::new(
            PermissionMode::BypassPermissions,
            root,
        )))),
        false,
        true,
    )
    .unwrap()
    .unwrap()
}

#[test]
fn dynamic_query_can_pass_an_early_same_word_to_find_the_supported_rationale() {
    let rows = [
        ("u1", None, "user", "Coffee is okay."),
        ("a1", Some("u1"), "assistant", "I will note that."),
        (
            "u2",
            Some("a1"),
            "user",
            "The Project Alpha meeting starts today.",
        ),
        ("a2", Some("u2"), "assistant", "The test starts at noon."),
        ("u3", Some("a2"), "user", "The test starts at noon."),
        (
            "a3",
            Some("u3"),
            "assistant",
            "I will check the current plan.",
        ),
        (
            "u4",
            Some("a3"),
            "user",
            "Can we get a release update Friday?",
        ),
        (
            "a4",
            Some("u4"),
            "assistant",
            "I will check the current plan.",
        ),
        (
            "u5",
            Some("a4"),
            "user",
            "For Project Alpha, migration failed.",
        ),
        ("a5", Some("u5"), "assistant", "Which project?"),
        (
            "u6",
            Some("a5"),
            "user",
            "The database outage blocked release.",
        ),
        ("a6", Some("u6"), "assistant", "I see."),
        (
            "u7",
            Some("a6"),
            "user",
            "Project Alpha release moves to Monday because migration failed.",
        ),
        ("a7", Some("u7"), "assistant", "I will retain the reason."),
    ];
    let turns = rows
        .iter()
        .step_by(2)
        .map(|(id, _, _, text)| Turn {
            id: (*id).into(),
            at: "2026-12-22T00:00:00Z".into(),
            text: (*text).into(),
        })
        .collect::<Vec<_>>();
    let question = "Project Alpha release delay Monday because database outage migration failed";
    let dynamic_started = std::time::Instant::now();
    let selected = search::span(&turns, question, search::BUDGET).unwrap();
    let dynamic_us = dynamic_started.elapsed().as_micros();
    let fixed_started = std::time::Instant::now();
    let baseline = search::fixed(&turns, question, search::BUDGET).unwrap();
    let fixed_us = fixed_started.elapsed().as_micros();
    assert!(selected.contains(&6));
    assert!(selected.contains(&5));
    assert!(!selected.contains(&1));
    assert!(
        !baseline.contains(&6) && selected.contains(&6),
        "fixed window: {baseline:?}, dynamic: {selected:?}"
    );
    let fixed_tokens = turns[baseline.clone()]
        .iter()
        .map(Turn::tokens)
        .sum::<usize>();
    let dynamic_tokens = turns[selected.clone()]
        .iter()
        .map(Turn::tokens)
        .sum::<usize>();
    assert!(dynamic_tokens <= search::BUDGET);
    println!(
        "fixed={baseline:?} tokens={} time={fixed_us}us dynamic={selected:?} tokens={} time={dynamic_us}us",
        fixed_tokens, dynamic_tokens,
    );
}

#[tokio::test]
async fn preview_is_single_use_and_rechecks_project_leaf_and_deleted_history() {
    let dir = tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let sessions = dir.path().join("sessions");
    let messages = [
        (
            "u1",
            None,
            "user",
            "The release was blocked by the database outage.",
        ),
        (
            "a1",
            Some("u1"),
            "assistant",
            "I will leave the date unchanged.",
        ),
        (
            "u2",
            Some("a1"),
            "user",
            "I decided to move release to Monday.",
        ),
        (
            "a2",
            Some("u2"),
            "assistant",
            "The database remains the blocker.",
        ),
    ];
    fixture(&project, &sessions, &messages);
    let memory = new_memory(&project, &sessions);
    let destinations = "current-session:last-leaf";
    assert!(
        memory
            .history_command(destinations, "history")
            .unwrap()
            .contains("history-main")
    );
    assert!(
        memory
            .history_command(destinations, "history history-main")
            .unwrap()
            .contains("a2")
    );
    assert!(
        memory
            .history_command(destinations, "history history-main u1 release")
            .is_err()
    );
    assert!(
        memory
            .history_command(destinations, "history history-main a2 snowboarding")
            .is_err()
    );
    let preview = memory
        .history_command(
            destinations,
            "history history-main a2 release Monday database outage",
        )
        .unwrap();
    assert!(
        preview.contains("database outage") && preview.contains("Monday"),
        "{preview}"
    );
    let ticket = preview.split("history-use ").nth(1).unwrap().trim();
    assert!(
        memory
            .history_command(destinations, &format!("history-use {ticket}"))
            .unwrap()
            .contains("下一条消息")
    );
    let delivered = memory.take_history(destinations, true).unwrap().unwrap();
    assert!(
        delivered.contains("Historical evidence only") && delivered.contains("database outage")
    );
    assert!(memory.take_history(destinations, true).unwrap().is_none());

    let preview = memory
        .history_command(destinations, "history history-main a2 release Monday")
        .unwrap();
    let ticket = preview.split("history-use ").nth(1).unwrap().trim();
    memory
        .history_command(destinations, &format!("history-use {ticket}"))
        .unwrap();
    assert!(
        memory
            .take_history("another-session:leaf", true)
            .unwrap()
            .is_none()
    );
    let preview = memory
        .history_command(destinations, "history history-main a2 release Monday")
        .unwrap();
    let ticket = preview.split("history-use ").nth(1).unwrap().trim();
    memory
        .history_command(destinations, &format!("history-use {ticket}"))
        .unwrap();
    let session = sessions.join("history-main.jsonl");
    fs::write(
        &session,
        fs::read_to_string(&session)
            .unwrap()
            .replace("database outage", "changed database"),
    )
    .unwrap();
    assert!(memory.take_history(destinations, true).is_err());

    let project_memory = memory.project.as_ref().unwrap();
    project_memory
        .service
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "forget-boundary",
                "temporary fixture",
                MemoryType::User,
                "a test fact that will be forgotten",
            )),
            WriteSource::User,
        )
        .unwrap();
    project_memory
        .service
        .forget(
            "forget-boundary",
            "history cutoff test",
            crate::memory_wiring::now_millis(),
            WriteSource::User,
        )
        .unwrap();
    assert!(
        memory
            .history_command(
                destinations,
                "history history-main a2 release Monday database outage"
            )
            .is_err()
    );
}

#[test]
fn repository_listing_ignores_forks_and_other_worktrees() {
    let dir = tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let sessions = dir.path().join("sessions");
    let rows = [("u1", None, "user", "literal")];
    fixture(&project, &sessions, &rows);
    fs::write(
        sessions.join("fork.jsonl"),
        kiana_json::stringify_native(&serde_json::json!({
            "type":"session","version":3,"id":"foreign-fork","parentSession":"elsewhere",
            "cwd":project.to_string_lossy()
        })),
    )
    .unwrap();
    fs::write(sessions.join("other.jsonl"),kiana_json::stringify_native(&serde_json::json!({
        "type":"session","version":3,"id":"foreign-root","cwd":dir.path().join("other").to_string_lossy()
    }))).unwrap();
    let source = SessionFileSource::new(sessions, Some(project.to_string_lossy().into_owned()));
    assert_eq!(
        project_paths(&source)
            .unwrap()
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["history-main"]
    );
}

#[test]
fn a_sibling_correction_cannot_be_mixed_in_and_a_removed_source_cannot_be_confirmed() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let sessions = root.join("sessions");
    fixture(
        root,
        &sessions,
        &[
            ("first", None, "user", "项目月报最初定在周一。"),
            ("left", Some("first"), "user", "更正，项目月报推迟到周二。"),
            ("right", Some("first"), "user", "更正，项目月报推迟到周六。"),
        ],
    );
    let memory = new_memory(root, &sessions);
    let query = "history history-main left 月报推迟";
    let preview = memory.history_command("target", query).unwrap();
    assert!(preview.contains("周二") && !preview.contains("周六"));
    let code = preview.rsplit_once("history-use ").unwrap().1;
    fs::remove_file(sessions.join("history-main.jsonl")).unwrap();
    assert!(
        memory
            .history_command("target", &format!("history-use {code}"))
            .is_err()
    );
    assert!(memory.take_history("target", true).unwrap().is_none());
}

/// Export only built-in synthetic examples to the optional local evaluator.
#[test]
fn history_replay_pairs() {
    type Case<'a> = (&'a str, &'a str, &'a [&'a str], &'a [usize]);
    let cases: &[Case<'_>] = &[
        (
            "corrected",
            "When is the final Atlas release?",
            &[
                "Atlas release is Friday.",
                "Coffee break.",
                "A visitor is here.",
                "Keep the office tidy.",
                "Correction: Atlas release is Monday.",
            ],
            &[4],
        ),
        (
            "shared_code",
            "When is the final Atlas release?",
            &["Atlas release is Tuesday."],
            &[0],
        ),
        (
            "rationale",
            "Why was the Atlas release postponed?",
            &[
                "Atlas marketing meeting.",
                "Coffee break.",
                "Read the menu.",
                "The database outage blocked testing.",
                "Migration failed because of the outage.",
                "Atlas release postponed.",
            ],
            &[3, 4, 5],
        ),
        (
            "chat",
            "When is the final Atlas release?",
            &[
                "Coffee break.",
                "Lunch is ready.",
                "Decision: Atlas release is Monday.",
                "Buy more tea.",
                "Take a walk.",
            ],
            &[2],
        ),
        (
            "unrelated",
            "Which train reaches Milan?",
            &["Coffee break.", "The release is Tuesday."],
            &[],
        ),
    ];
    for (name, question, words, required) in cases {
        let rows: Vec<_> = words
            .iter()
            .enumerate()
            .map(|(i, text)| Turn {
                id: format!("u{i}"),
                at: "2026-01-01T00:00:00Z".into(),
                text: text.to_string(),
            })
            .collect();
        for dynamic in [false, true] {
            let started = std::time::Instant::now();
            let range = if dynamic {
                search::span(&rows, question, search::BUDGET)
            } else {
                search::fixed(&rows, question, search::BUDGET)
            }
            .unwrap_or(0..0);
            let micros = started.elapsed().as_micros() as u64;
            let complete = required.iter().all(|i| range.contains(i));
            if dynamic {
                assert!(complete, "{name} {range:?}");
            }
            if required.is_empty() {
                assert!(range.is_empty());
            }
            let irrelevant: usize = range
                .clone()
                .filter(|i| !required.contains(i))
                .map(|i| rows[i].tokens())
                .sum();
            let evidence = rows[range.clone()]
                .iter()
                .map(Turn::render)
                .collect::<Vec<_>>()
                .join("\n");
            let tokens: usize = rows[range].iter().map(Turn::tokens).sum();
            assert!(tokens <= search::BUDGET);
            if std::env::var_os("KIANA_TEST_HISTORY_REPLAY").is_some() {
                let row = json!({"case":name, "question":question, "evidence":evidence, "complete":complete,
                    "dynamic":dynamic, "irrelevant":irrelevant, "estimated": tokens, "search_us":micros});
                println!("KIANA_TEST_HISTORY {}", kiana_json::stringify_native(&row));
            }
        }
    }
}
