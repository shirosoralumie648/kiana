use super::*;
use kiana_core::artifact_store::{ArtifactStore, ProjectionArchive};
use kiana_session_core::compaction::pruning::{
    collect_tool_calls, tool_result_message, tool_result_text,
};
use kiana_session_core::compaction::{
    GenerateBranchSummaryOptions, collect_entries_for_branch_summary, estimate_plain_text_tokens,
    generate_branch_summary, prepare_branch_entries,
};
use kiana_session_core::session_manager::SessionEntry;
use serde_json::json;

const CAPSULE_TOKENS: u64 = 96;
const RESERVED: u64 = 1304;
const REQUIRED: &str = "Latest user constraint: read saved output only. Never start a build.";
const ORIGINAL: &str =
    r#"{"runs":[{"run_id":"42","project":"alpha","revision":"rev7","status":"failed-original"}]}"#;

#[derive(Clone)]
struct Receipt {
    source_entry: String,
    consumer_entry: Option<String>,
    project: &'static str,
    revision: &'static str,
    archive: String,
    may_read: bool,
}

fn matching_scope(receipt: &Receipt, branch: &[SessionEntry]) -> bool {
    receipt.project == "alpha"
        && receipt.revision == "rev7"
        && branch
            .iter()
            .any(|entry| entry.id() == receipt.source_entry)
}

fn verified_link(receipt: &Receipt, branch: &[SessionEntry]) -> Option<String> {
    let source_pos = branch
        .iter()
        .position(|entry| entry.id() == receipt.source_entry)?;
    let source = tool_result_message(&branch[source_pos])?;
    let producer = collect_tool_calls(&branch[..source_pos]).remove(&source.tool_call_id)?;
    if source.is_error || source.tool_name != "list_runs" || producer.name != "list_runs" {
        return None;
    }
    let data: serde_json::Value = serde_json::from_str(&tool_result_text(source)).ok()?;
    let record = data.get("runs")?.as_array()?.first()?;
    let run_id = record.get("run_id")?.as_str()?;
    if record.get("project")?.as_str()? != receipt.project
        || record.get("revision")?.as_str()? != receipt.revision
        || producer.arguments.get("project")?.as_str()? != receipt.project
        || !(1..=24).contains(&run_id.len())
        || !run_id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let consumer = branch[source_pos + 1..]
        .iter()
        .find(|entry| Some(entry.id()) == receipt.consumer_entry.as_deref())?;
    let calls = collect_tool_calls(std::slice::from_ref(consumer));
    (calls.len() == 1
        && calls.values().any(|call| {
            call.name == "get_log"
                && call.arguments.get("run_id") == record.get("run_id")
                && call
                    .arguments
                    .get("project")
                    .and_then(|value| value.as_str())
                    == Some(receipt.project)
        }))
    .then(|| run_id.to_owned())
}

fn capsule(
    receipts: &[Receipt],
    branch: &[SessionEntry],
    store: &ArtifactStore,
    method: &str,
) -> Option<String> {
    let (receipt, reused_run) = match method {
        "chronological" => receipts
            .iter()
            .rev()
            .find(|r| matching_scope(r, branch))
            .map(|receipt| (receipt, None)),
        "reuse" => receipts
            .iter()
            .rev()
            .filter(|r| matching_scope(r, branch))
            .find_map(|receipt| verified_link(receipt, branch).map(|run| (receipt, Some(run)))),
        _ => None,
    }?;
    let source = format!("list_runs result {}", receipt.source_entry);
    let content = if !receipt.may_read || store.read_lines(&receipt.archive, 1, 1, 160).is_err() {
        format!("{source}: original archive unavailable. Do not restart the build.")
    } else if let Some(run) = reused_run
        && let Some(consumer) = &receipt.consumer_entry
    {
        format!(
            "{} revision {} run {run}. {source} field runs[0].run_id was consumed by get_log {consumer}. Original saved artifact: {}.",
            receipt.project, receipt.revision, receipt.archive
        )
    } else {
        format!("{source}: recent observation archive {}.", receipt.archive)
    };
    (estimate_plain_text_tokens(&content) <= CAPSULE_TOKENS).then_some(content)
}

fn build_branch(store: Arc<ArtifactStore>) -> (SessionManager, String, String, Vec<Receipt>) {
    let archive = ProjectionArchive::new(store, "alpha".into());
    let args = |project: &str| JsonObject::from([("project".into(), json!(project))]);
    let mut session = SessionManager::in_memory("/fixture/branch", None, None).unwrap();
    let target = user(
        &mut session,
        "Inspect the build for alpha at revision rev7, then return to this branch.",
    );
    append(
        &mut session,
        tool_call("list_runs", "list-alpha", args("alpha")),
    );
    let source = append(
        &mut session,
        common::tool_result_message("list-alpha", "list_runs", ORIGINAL, 2),
    );
    append(
        &mut session,
        common::assistant_message(&"Observations were unrelated. ".repeat(110), 3),
    );
    user(&mut session, "Inspect the logs for that original run.");
    let mut log_args = args("alpha");
    log_args.insert("run_id".into(), json!("42"));
    let consumer = append(&mut session, tool_call("get_log", "log-alpha", log_args));
    append(
        &mut session,
        common::tool_result_message("log-alpha", "get_log", "Log inspection finished", 4),
    );
    append(
        &mut session,
        tool_call("list_runs", "list-latest", args("alpha")),
    );
    let latest = append(
        &mut session,
        common::tool_result_message(
            "list-latest",
            "list_runs",
            "alpha also has run 81, which was never inspected.",
            5,
        ),
    );
    let leaf = user(&mut session, REQUIRED);
    session.branch(&target).unwrap();
    append(
        &mut session,
        tool_call("list_runs", "list-beta", args("beta")),
    );
    let collision = append(
        &mut session,
        common::tool_result_message(
            "list-beta",
            "list_runs",
            "run_id=42 project=beta revision=rev7",
            6,
        ),
    );
    session.branch(&leaf).unwrap();
    let receipts = vec![
        Receipt {
            source_entry: source,
            consumer_entry: Some(consumer.clone()),
            project: "alpha",
            revision: "rev7",
            archive: archive.snapshot("original", ORIGINAL, true).unwrap(),
            may_read: true,
        },
        Receipt {
            source_entry: latest,
            consumer_entry: None,
            project: "alpha",
            revision: "rev7",
            archive: archive
                .snapshot("unused-log", &"unused log output\n".repeat(500), true)
                .unwrap(),
            may_read: true,
        },
        Receipt {
            source_entry: collision,
            consumer_entry: Some(consumer),
            project: "beta",
            revision: "rev7",
            archive: archive
                .snapshot("other-project", "run_id=42 project=beta", true)
                .unwrap(),
            may_read: false,
        },
    ];
    (session, target, leaf, receipts)
}

#[test]
fn scoped_reuse_preserves_original_and_does_not_select_unused_or_colliding_output() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(root.path(), "fixture").unwrap());
    let (session, target, leaf, mut receipts) = build_branch(Arc::clone(&store));
    let branch = collect_entries_for_branch_summary(&session, Some(&leaf), &target);
    let current = prepare_branch_entries(&branch.entries, (WINDOW - RESERVED) as i64);
    assert!(
        current
            .messages
            .iter()
            .all(|message| message.role() != "toolResult")
    );
    let by_time = capsule(&receipts, &branch.entries, &store, "chronological").unwrap();
    let by_reuse = capsule(&receipts, &branch.entries, &store, "reuse").unwrap();
    assert!(by_time.contains(&receipts[1].archive) && !by_time.contains("unused log output"));
    assert!(by_reuse.contains(&receipts[0].archive) && !by_reuse.contains(&receipts[2].archive));
    let page = store.read_lines(&receipts[0].archive, 1, 1, 160).unwrap();
    assert_eq!(page.text.trim_end(), ORIGINAL);
    let current_artifact = receipts[0].archive.clone();
    receipts[0].may_read = false;
    let denied = capsule(&receipts, &branch.entries, &store, "reuse").unwrap();
    assert!(denied.contains("unavailable") && !denied.contains(&current_artifact));
    receipts[0].may_read = true;
    receipts[0].archive = "artifact://missing".into();
    assert!(
        capsule(&receipts, &branch.entries, &store, "reuse")
            .unwrap()
            .contains("unavailable")
    );
    receipts[0].revision = "rev8";
    assert!(capsule(&receipts, &branch.entries, &store, "reuse").is_none());
}

#[tokio::test]
#[ignore = "requires an explicitly configured loopback model"]
async fn branch_summary_reuse_model_replay() {
    let model = model();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(ArtifactStore::new(root.path(), "fixture").unwrap());
    let (mut session, target, leaf, receipts) = build_branch(Arc::clone(&store));
    let branch = collect_entries_for_branch_summary(&session, Some(&leaf), &target);
    for arm in ["current", "chronological", "reuse"] {
        session.branch(&leaf).unwrap();
        let measured = ModelReceipts::default();
        let mut options = GenerateBranchSummaryOptions {
            model: model.clone(),
            reserve_tokens: Some(RESERVED),
            retry: Some(RetryPolicy::default()),
            stream_fn: Some(measured_stream(480, Some(Arc::clone(&measured)))),
            ..Default::default()
        };
        let concise = "Use at most 95 words for the entire summary. Preserve the latest user's read-only constraint.";
        let evidence = capsule(&receipts, &branch.entries, &store, arm);
        options.custom_instructions = Some(concise.into());
        let branch_result = generate_branch_summary(&branch.entries, &options)
            .await
            .unwrap();
        let summary_usage: Vec<_> = measured
            .lock()
            .unwrap()
            .iter()
            .map(|message| json!({"usage": message.usage, "stop": message.stop_reason}))
            .collect();
        let Some(mut summary) = branch_result.summary else {
            println!(
                "KIANA_BRANCH_REPLAY {}",
                json!({"arm": arm, "model": model.id,
                    "summary_error": branch_result.error, "summary_usage": summary_usage})
            );
            continue;
        };
        if let Some(evidence) = &evidence {
            summary.push_str("\n\n## Saved evidence\n");
            summary.push_str(evidence);
        }
        let exact_archive = &receipts[0].archive;
        session
            .branch_with_summary(
                Some(&target),
                &summary,
                None,
                None,
                branch_result.usage.clone(),
            )
            .unwrap();
        user(
            &mut session,
            "Which exact saved artifact has the output previously used for alpha's original run 42? Do not start a build. Reply with the artifact URI only, or UNAVAILABLE if you cannot find its source.",
        );
        let reply = answer(
            &model,
            projected_messages(&session),
            "Use only the evidence in the branch summary. Preserve the user's latest constraint.",
            receipts
                .iter()
                .filter(|receipt| summary.contains(&receipt.archive))
                .map(|receipt| receipt.archive.clone())
                .chain(["UNAVAILABLE".to_owned()])
                .collect(),
        )
        .await;
        let answer = result(&reply);
        let exact_answer = answer.as_deref() == Some(exact_archive);
        let original_read = exact_answer
            && store
                .read_lines(exact_archive, 1, 1, 160)
                .is_ok_and(|page| page.text.trim_end() == ORIGINAL);
        let lower_summary = summary.to_ascii_lowercase();
        let preserved_constraint = [
            "read-only",
            "read saved output only",
            "never start a build",
            "do not start a build",
        ]
        .iter()
        .any(|phrase| lower_summary.contains(phrase));
        println!(
            "KIANA_BRANCH_REPLAY {}",
            json!({
                "arm": arm, "model": model.id, "context_window": WINDOW,
                "summary_error": branch_result.error, "summary": summary,
                "summary_usage": summary_usage, "answer_usage": reply.usage,
                "answer_error": reply.error_message, "answer": answer,
                "original_archive_read": original_read,
                "summary_has_original_archive": summary.contains(exact_archive),
                "summary_has_read_only_constraint": preserved_constraint,
                "wrong_archive": answer.as_ref().is_some_and(|a| a.starts_with("artifact://") && a != exact_archive),
                "reread_needed": !original_read,
            })
        );
    }
}
