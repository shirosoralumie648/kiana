//! Offline replay of admission decisions against real storage and rendered recall.
use std::path::Path;

use kiana_memory::{
    DropReason, MemoryConfig, MemoryEntryDraft, MemoryError, MemoryScope, MemoryService,
    MemoryStore, MemoryType, RecallConfig, RecallSession, ScopePaths, WriteBatch, WriteSource,
    content_digest,
};
use serde_json::{Value, json};

const LIMIT: u64 = 2048;

fn open(root: &Path) -> MemoryService {
    let mut config = MemoryConfig::default();
    config.limits.max_total_bytes = LIMIT;
    let paths = ScopePaths::at_root(MemoryScope::Project, root);
    MemoryService::trusted(MemoryStore::open(paths, config).unwrap())
}

fn inspect(service: &MemoryService) -> Value {
    let snapshot = service.snapshot().unwrap();
    let mut entries = service.store().list_entries().unwrap();
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    json!({
        "index": snapshot.index,
        "revision": snapshot.revision,
        "count": entries.len(),
        "entries": entries.iter().map(|row| (&row.id, row.to_file_bytes())).collect::<Vec<_>>()
    })
}

fn draft(id: &str, topic: &str, value: &str, padding: usize) -> MemoryEntryDraft {
    let mut row = MemoryEntryDraft::new(
        id,
        id,
        MemoryType::User,
        format!("{topic}: {value}\n{}", "x".repeat(padding)),
    );
    row.description = topic.into();
    row
}

#[test]
fn rejection_preserves_nonempty_store_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let original = || draft("report", "monthly report", "REPORT-CURRENT", 0);
    let huge = || draft("overflow", "large excerpt", "OVERFLOW", 3000);
    let changed = || draft("report", "monthly report", "REPORT-EDITED", 0);
    open(root.path())
        .apply(WriteBatch::new().add(original()), WriteSource::User)
        .unwrap();
    let service = open(root.path());
    let before = inspect(&service);
    let digest = content_digest(
        &service
            .store()
            .read_entry("report")
            .unwrap()
            .to_file_bytes(),
    );
    for batch in [
        WriteBatch::new().add(huge()),
        WriteBatch::new().replace_if_unchanged("report", &digest, huge()),
        WriteBatch::new()
            .replace_if_unchanged("report", &digest, changed())
            .add(huge()),
    ] {
        let error = open(root.path())
            .apply(batch, WriteSource::Extraction)
            .unwrap_err();
        assert!(
            matches!(error, MemoryError::BudgetExceeded { limit: LIMIT, .. }),
            "{error:?}"
        );
        assert_eq!(inspect(&open(root.path())), before);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Explicit,
    Excerpt,
    Procedure,
    Task,
}

struct Event {
    id: &'static str,
    topic: &'static str,
    value: &'static str,
    kind: Kind,
    padding: usize,
}

fn event(id: &'static str, topic: &'static str, value: &'static str, kind: Kind) -> Event {
    Event {
        id,
        topic,
        value,
        kind,
        padding: 165,
    }
}

struct Need {
    id: &'static str,
    query: &'static str,
    current: &'static str,
    superseded: Option<&'static str>,
    budget: usize,
}

#[derive(Clone, Copy, Debug)]
enum Arm {
    Arrival,
    ShortestFirst,
    IntentGate,
}

fn write_wave(root: &Path, arm: Arm, events: &[&Event]) -> Vec<Value> {
    let mut ordered = events.to_vec();
    if matches!(arm, Arm::ShortestFirst) {
        ordered.sort_by_key(|event| {
            let candidate = draft(event.id, event.topic, event.value, event.padding);
            (event.kind != Kind::Explicit, candidate.body.len())
        });
    }
    let service = open(root);
    ordered
        .into_iter()
        .map(|event| {
            let explicit = event.kind == Kind::Explicit;
            let status = if matches!(arm, Arm::IntentGate) && event.kind == Kind::Excerpt {
                "skipped"
            } else {
                let exists = service
                    .store()
                    .list_entries()
                    .unwrap()
                    .into_iter()
                    .find(|row| row.id == event.id);
                let draft = draft(event.id, event.topic, event.value, event.padding);
                let batch = if let Some(current) = exists {
                    let digest = content_digest(&current.to_file_bytes());
                    WriteBatch::new().replace_if_unchanged(event.id, digest, draft)
                } else {
                    WriteBatch::new().add(draft)
                };
                match service.apply(
                    batch,
                    if explicit {
                        WriteSource::User
                    } else {
                        WriteSource::Extraction
                    },
                ) {
                    Ok(_) => "written",
                    Err(MemoryError::BudgetExceeded { .. }) => "capacity_rejected",
                    Err(error) => panic!("{}: {error}", event.id),
                }
            };
            json!({"id": event.id, "value": event.value, "status": status})
        })
        .collect()
}

async fn observe(root: &Path, need: &Need, writes: &[Value]) -> Value {
    let service = open(root);
    let report = RecallSession::new()
        .recall(
            service.store(),
            need.query,
            None,
            &RecallConfig {
                token_budget: need.budget,
                ..RecallConfig::default()
            },
        )
        .await
        .unwrap();
    let context = report.message.map(|msg| msg.content).unwrap_or_default();
    let entries = service.store().list_entries().unwrap();
    let current_stored = entries
        .iter()
        .any(|row| row.id == need.id && row.body.contains(need.current));
    let stale_rendered = need.superseded.is_some_and(|old| context.contains(old));
    let dropped_budget = report
        .dropped
        .iter()
        .any(|row| row.id == need.id && row.reason == DropReason::TokenBudget);
    let status = if context.contains(need.current) {
        "rendered_hit"
    } else if !current_stored {
        writes
            .iter()
            .rev()
            .find(|row| row["id"] == need.id && row["value"] == need.current)
            .and_then(|row| row["status"].as_str())
            .unwrap_or("no_write")
    } else if dropped_budget {
        "render_budget"
    } else {
        "recall_miss"
    };
    json!({
        "id": need.id, "status": status, "stale_rendered": stale_rendered,
        "selected": report.selected.iter().map(|row| &row.id).collect::<Vec<_>>(),
        "rendered": context,
    })
}

#[tokio::test]
async fn compare_admission_and_rendered_recall() {
    use Kind::*;
    // Keep this schedule separate from Need. Policies receive only the current wave.
    let timelines = [
        (
            "calibration",
            ["ledger convention", "shipment rollout", "schema dialect"],
            ["LEDGER-JADE", "SHIPMENT-PLUM", "DIALECT-OLD", "DIALECT-NEW"],
        ),
        (
            "held_out",
            ["payroll cadence", "inventory migration", "billing currency"],
            [
                "PAYROLL-RUBY",
                "MIGRATION-TEAL",
                "CURRENCY-OLD",
                "CURRENCY-NEW",
            ],
        ),
    ];
    for (timeline, topics, values) in timelines {
        let explicit = event(
            "requested",
            "personally requested",
            "KEEP-EXPLICIT",
            Explicit,
        );
        let excerpts = [
            "excerpt-a",
            "excerpt-b",
            "excerpt-c",
            "excerpt-d",
            "excerpt-e",
        ]
        .map(|id| event(id, id, "UNOBSERVED", Excerpt));
        let unexpectedly_needed = event(
            "incident-excerpt",
            "incident quartz",
            "QUARTZ-RECEIPT",
            Excerpt,
        );
        let mut procedure = event("procedure", topics[0], values[0], Procedure);
        procedure.padding = 220;
        let task = event("task", topics[1], values[1], Task);
        let old = event("correction", topics[2], values[2], Procedure);
        let corrected = event("correction", topics[2], values[3], Procedure);
        for arm in [Arm::Arrival, Arm::ShortestFirst, Arm::IntentGate] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let mut writes = write_wave(root, arm, &[&explicit]);
            let mut wave: Vec<_> = excerpts.iter().chain([&procedure, &task, &old]).collect();
            if timeline == "held_out" {
                wave.insert(0, &unexpectedly_needed);
            }
            writes.extend(write_wave(root, arm, &wave));
            let short_term = Need {
                id: task.id,
                query: topics[1],
                current: values[1],
                superseded: None,
                budget: 2000,
            };
            let first = observe(root, &short_term, &writes).await;
            writes.extend(write_wave(root, arm, &[&corrected]));
            let mut outcomes = vec![first];
            for need in [
                short_term,
                Need {
                    id: procedure.id,
                    query: topics[0],
                    current: values[0],
                    superseded: None,
                    budget: 2000,
                },
                Need {
                    id: old.id,
                    query: topics[2],
                    current: values[3],
                    superseded: Some(values[2]),
                    budget: 2000,
                },
                Need {
                    id: procedure.id,
                    query: topics[0],
                    current: values[0],
                    superseded: None,
                    budget: 1,
                },
            ] {
                outcomes.push(observe(root, &need, &writes).await);
            }
            outcomes.push(
                observe(
                    root,
                    &Need {
                        id: procedure.id,
                        query: "zebrafish ultraviolet",
                        current: values[0],
                        superseded: None,
                        budget: 2000,
                    },
                    &writes,
                )
                .await,
            );
            if timeline == "held_out" {
                outcomes.push(
                    observe(
                        root,
                        &Need {
                            id: unexpectedly_needed.id,
                            query: unexpectedly_needed.topic,
                            current: unexpectedly_needed.value,
                            superseded: None,
                            budget: 2000,
                        },
                        &writes,
                    )
                    .await,
                );
            }
            let entries = open(root).store().list_entries().unwrap();
            let bytes = entries
                .iter()
                .map(|row| row.to_file_bytes().len())
                .sum::<usize>();
            assert!(entries.iter().any(|row| row.id == explicit.id));
            assert!(bytes as u64 <= LIMIT);
            let hits = outcomes
                .iter()
                .filter(|row| row["status"] == "rendered_hit")
                .count();
            let stale = outcomes
                .iter()
                .filter(|row| row["stale_rendered"] == true)
                .count();
            let rejected = writes
                .iter()
                .filter(|row| row["status"] == "capacity_rejected")
                .count();
            println!(
                "{}",
                json!({
                    "timeline":timeline,"arm":format!("{arm:?}"),"bytes":bytes,"rejected":rejected,
                    "hits":hits,"needs":outcomes.len(),"stale":stale,"writes":writes,"outcomes":outcomes,
                    "unobserved_candidates":excerpts.len()
                })
            );
            assert_eq!(stale, 0);
            if matches!(arm, Arm::IntentGate) {
                assert_eq!(
                    outcomes[3]["status"], "rendered_hit",
                    "correction is current"
                );
                assert_eq!(outcomes[4]["status"], "render_budget");
                assert_eq!(outcomes[5]["status"], "recall_miss");
                if timeline == "held_out" {
                    assert_eq!(outcomes[6]["status"], "skipped");
                }
            } else {
                assert!(rejected > 0, "fixture must hit the hard capacity limit");
                if timeline == "held_out" && matches!(arm, Arm::Arrival) {
                    assert_eq!(outcomes[6]["status"], "rendered_hit");
                }
            }
        }
    }
}
