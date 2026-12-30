use std::collections::BTreeMap;

use super::check_sample::{
    CheckSampleCandidate, CheckSampleDraft, CheckSampleSaveRequest, SamplePreviewContext,
    SampleSaveContext, delete_check_sample_file, list_check_samples_file, lookup_check_sample_file,
    preview_check_sample_draft, preview_check_sample_file, retest_check_sample_value, samples_path,
    save_check_sample_file,
};
use super::usage_feedback::{
    FeedbackHandling, OutcomeStatus, UsageFeedbackFile, UsageFeedbackRequest, UsageIssueKind,
    commit_feedback_plan, encode_feedback_file, feedback_overview_value, feedback_path,
    load_feedback_file, persist_feedback_file, prepare_feedback_submission,
    preview_feedback_target,
};
use super::*;
use crate::acceptance::{AcceptanceFamily, AcceptanceLeaf, AcceptanceReport, AcceptanceStatus};
use crate::receipt::{ReceiptSigner, WorkReceiptScope};
use crate::subagent::result::{ReceiptStatus, ToolReceipt, sha256_json, spill_evidence_value};
use crate::subagent::work::{RunId, WorkAcceptance, WorkRequest, WorkTerminal};
use crate::subagent::work_store::WorkState;
use serde_json::json;

fn build(
    header: &WorkHeader,
    current_revision: Option<&str>,
    agent_dir: &Path,
    artifacts: Option<&ArtifactStore>,
) -> Option<ReworkHandoff> {
    build_scoped(
        header,
        current_revision,
        &crate::receipt::canonical_workdir(agent_dir),
        agent_dir,
        artifacts,
    )
}

const WORK: &str = "work-1";
const RUN: &str = "run-1";
const OWNER: &str = "owner";
const WORKER: &str = "worker";
const REVISION: &str = "git:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TEST: &str = "cargo test attachment";
const ASSERT: &str = "assertion failed: attachment missing";

fn header() -> WorkHeader {
    serde_json::from_value(json!({
        "workUid":WORK,"workId":1,"conversationId":OWNER,"ownerConversationId":OWNER,"objective":"export",
        "defaultProfile":"worker","state":"open","createdAtMs":0,"updatedAtMs":1,"createdBy":"user",
        "control":{"review":{"disposition":"change_requested","reason":"Fix the attachment","assignee":null}}
    })).unwrap()
}

fn populate(
    header: &mut WorkHeader,
    criteria: Vec<AcceptanceLeaf>,
    evidence: Vec<WorkEvidence>,
    context: ReceiptContext,
) {
    header.acceptance_criteria = criteria.iter().map(|leaf| leaf.criterion.clone()).collect();
    let request: WorkRequest = serde_json::from_value(json!({
        "protocol":1,"workId":1,"runId":RUN,"profile":"worker","prompt":"export",
        "mode":"task","approval":"headless","recovery":"fail","acceptancePolicy":"report_only",
        "depth":1,"readOnly":true,"resumable":false
    }))
    .unwrap();
    let mut run = WorkRecord::new(request, OWNER, None, None, 1);
    run.request.acceptance_criteria = header.acceptance_criteria.clone();
    run.worker_session_ids = vec![WORKER.into()];
    let count = evidence.len() as u64;
    run.state = WorkState::Terminal {
        result: Box::new(WorkResult {
            protocol: 1,
            execution: None,
            work_id: run.work_id,
            run_id: Some(run.run_id.clone()),
            terminal: WorkTerminal::Success { output: None },
            usage: Default::default(),
            acceptance: Some(WorkAcceptance {
                policy: run.request.acceptance_policy,
                report: AcceptanceReport {
                    leaves: criteria,
                    status: AcceptanceStatus::Failed,
                    unchecked: Vec::new(),
                    workdir: context.workdir.clone(),
                },
            }),
            evidence,
            receipt_scopes: vec![WorkReceiptScope {
                first_seq: 1,
                last_seq: count,
                context,
            }],
            session_file: None,
            isolation: None,
            review_gate: None,
            started_at_ms: 1,
            finished_at_ms: 2,
        }),
        terminal_seq: 1,
    };
    header.runs.insert(RUN.into(), run);
}

fn tool(
    seq: u64,
    status: ReceiptStatus,
    output: Value,
    context: &ReceiptContext,
    signer: &ReceiptSigner,
    store: Option<&ArtifactStore>,
) -> WorkEvidence {
    let arguments = json!({"command":TEST});
    let call = format!("call-{seq}");
    let (output, output_artifact, output_sha256) = spill_evidence_value(
        store,
        "bash",
        "output",
        &call,
        &output,
        Some(true),
        Some(REVISION),
    );
    let mut receipt = ToolReceipt {
        tool: "bash".into(),
        tool_call_id: call,
        args_sha256: sha256_json(&arguments),
        output_sha256,
        arguments: Some(arguments),
        output,
        args_artifact: None,
        output_artifact,
        status,
        failure_stage: None,
        host_builtin: Some(true),
        signed_receipt: None,
        seq,
    };
    receipt.signed_receipt = Some(signer.sign(&receipt.binding(context)));
    WorkEvidence::from(&receipt)
}

fn receipt_context(path: &Path) -> ReceiptContext {
    let mut context = ReceiptContext::for_session(OWNER, WORKER, path);
    context.work_uid = Some(WORK.into());
    context.work_id = Some(1);
    context.run_id = Some(RUN.into());
    context.workspace_revision = Some(REVISION.into());
    context.workspace_revision_before = Some(REVISION.into());
    context
}

fn test_leaf() -> AcceptanceLeaf {
    AcceptanceLeaf {
        criterion: format!("tests_passed:{TEST}"),
        family: AcceptanceFamily::TestsPassed,
        checked: true,
        holds: false,
        detail: String::new(),
    }
}

#[test]
fn rework_reads_an_original_assertion_without_running_again() {
    let home = tempfile::tempdir().unwrap();
    let signer = ReceiptSigner::load_or_create(home.path()).unwrap();
    let store = ArtifactStore::new(home.path(), OWNER).unwrap();
    let context = receipt_context(home.path());
    let output = json!({"structuredContent":{"output":format!("{}{}","progress record\n".repeat(1999),ASSERT),"exit_code":1}});
    let evidence = tool(
        1,
        ReceiptStatus::Failed,
        output,
        &context,
        &signer,
        Some(&store),
    );
    let archive = evidence.output_artifact.clone().unwrap();
    let mut header = header();
    populate(
        &mut header,
        vec![test_leaf()],
        vec![evidence.clone()],
        context.clone(),
    );
    let handoff = build(&header, Some(REVISION), home.path(), Some(&store)).unwrap();
    let failure = handoff.failure.unwrap();
    assert_eq!(failure.line, Some(2000));
    assert_eq!(failure.excerpt.as_deref(), Some(ASSERT));
    assert_eq!(failure.exit_code, 1);
    assert_eq!(failure.archive_uri.as_deref(), Some(archive.uri.as_str()));
    assert!(
        build(&header, None, home.path(), Some(&store))
            .unwrap()
            .failure
            .is_none()
    );
    assert!(
        build(&header, Some(REVISION), home.path(), None)
            .unwrap()
            .failure
            .is_none()
    );
    let conflicting = tool(
        2,
        ReceiptStatus::Succeeded,
        json!({"exit_code":0}),
        &context,
        &signer,
        Some(&store),
    );
    populate(
        &mut header,
        vec![test_leaf()],
        vec![evidence, conflicting],
        context.clone(),
    );
    let conflict = build(&header, Some(REVISION), home.path(), Some(&store)).unwrap();
    assert!(conflict.failure.is_none());
    assert_eq!(
        conflict.recheck[0].disposition,
        "contradictory_or_non_failure_receipts"
    );
    for status in [ReceiptStatus::Succeeded, ReceiptStatus::Cancelled] {
        let e = tool(
            1,
            status,
            json!({"exit_code":0}),
            &context,
            &signer,
            Some(&store),
        );
        populate(&mut header, vec![test_leaf()], vec![e], context.clone());
        assert!(
            build(&header, Some(REVISION), home.path(), Some(&store))
                .unwrap()
                .failure
                .is_none()
        );
    }
    println!("handoff prior_execution_count=1 assertion_line=2000 repeated_execution_count=0");
}

#[test]
fn unchecked_twelfth_item_is_prioritized_and_no_legacy_pass_inherits() {
    let home = tempfile::tempdir().unwrap();
    let mut header = header();
    let criteria = (1..=13)
        .map(|n| AcceptanceLeaf {
            criterion: if n == 12 {
                "attachment check".into()
            } else {
                format!("file:export-{n} exists")
            },
            family: AcceptanceFamily::FileExists,
            checked: n != 12,
            holds: n != 12,
            detail: String::new(),
        })
        .collect();
    populate(&mut header, criteria, vec![], receipt_context(home.path()));
    let candidate = build(&header, Some(REVISION), home.path(), None).unwrap();
    assert_eq!(candidate.pending[0].criterion, "attachment check");
    assert_eq!(candidate.recheck.len(), 12);
    assert!(candidate.historical.is_empty());
    let projected = prompt(&candidate);
    assert!(projected.contains("attachment check") && projected.contains("Fix the attachment"));
    assert!(projected.contains("recheckTotal&quot;:12"));
    header.work_uid = "different-work".into();
    header.runs.get_mut(RUN).unwrap().parent_session_id = "another-owner".into();
    assert!(
        build(&header, None, home.path(), None)
            .unwrap()
            .run_id
            .is_none()
    );
}

fn add_terminal_run(header: &mut WorkHeader, run_id: &str, run_seq: u64) {
    let mut run = header.runs.get(RUN).unwrap().clone();
    run.run_id = RunId(run_id.to_owned());
    run.request.run_id = run.run_id.clone();
    run.run_seq = run_seq;
    if let WorkState::Terminal { result, .. } = &mut run.state {
        result.run_id = Some(run.run_id.clone());
    }
    header.runs.insert(run_id.to_owned(), run);
}

fn feedback_request(
    run_id: &str,
    delivery_version: &str,
    kind: UsageIssueKind,
    expected: &str,
    actual: &str,
    handling: FeedbackHandling,
) -> UsageFeedbackRequest {
    UsageFeedbackRequest {
        run_id: run_id.into(),
        delivery_version: Some(delivery_version.into()),
        kind,
        expected: expected.into(),
        actual: actual.into(),
        handling,
    }
}

#[test]
fn usage_feedback_preserves_multiline_unicode_and_quotes() {
    let home = tempfile::tempdir().unwrap();
    let mut header = header();
    populate(
        &mut header,
        vec![test_leaf()],
        vec![],
        receipt_context(home.path()),
    );
    let mut file = UsageFeedbackFile::default();
    let expected = "  第一行 \"列名\"\n第二行 🐱  ";
    let actual = "实际\n顺序错了";
    let plan = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            expected,
            actual,
            FeedbackHandling::RecordOnly,
        ),
        100,
    )
    .unwrap();
    let record = commit_feedback_plan(&mut file, plan).unwrap();
    assert_eq!(record.expected, expected);
    assert_eq!(record.actual, actual);
    let uid = WorkUid::new(WORK).unwrap();
    persist_feedback_file(home.path(), OWNER, &uid, &file).unwrap();
    let restored = load_feedback_file(home.path(), OWNER, &uid).unwrap();
    assert_eq!(restored.feedback[0].expected, expected);
    assert_eq!(restored.feedback[0].actual, actual);
    // The old writer stripped line breaks and outer whitespace before hashing.
    let retry = prepare_feedback_submission(
        &header,
        &restored,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            "第一行 \"列名\"第二行 🐱",
            "实际顺序错了",
            FeedbackHandling::RecordOnly,
        ),
        101,
    )
    .unwrap();
    assert!(retry.is_duplicate());
}

#[test]
fn usage_feedback_legacy_key_and_length_boundary() {
    let home = tempfile::tempdir().unwrap();
    let mut header = header();
    populate(
        &mut header,
        vec![test_leaf()],
        vec![],
        receipt_context(home.path()),
    );
    let mut file = UsageFeedbackFile::default();
    // Recreate a legacy record: the old algorithm redacted before removing controls.
    let raw = format!("sk-\u{1}{}", "a".repeat(16));
    let normalized = super::safe_text(raw.trim(), 2048).trim().to_owned();
    let plan = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            "placeholder",
            "actual",
            FeedbackHandling::RecordOnly,
        ),
        100,
    )
    .unwrap();
    commit_feedback_plan(&mut file, plan).unwrap();
    file.feedback[0].dedup_key = crate::subagent::result::sha256_json(&serde_json::json!([
        header.work_uid,
        RUN,
        "v1",
        "delivery_defect",
        normalized,
        "actual"
    ]));
    let retry = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            &raw,
            "actual",
            FeedbackHandling::RecordOnly,
        ),
        101,
    )
    .unwrap();
    assert!(retry.is_duplicate());
    let mut empty = UsageFeedbackFile::default();
    let plan = prepare_feedback_submission(
        &header,
        &empty,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            &raw,
            "actual",
            FeedbackHandling::RecordOnly,
        ),
        102,
    )
    .unwrap();
    let saved = commit_feedback_plan(&mut empty, plan).unwrap();
    assert_eq!(saved.expected, "[REDACTED:openai_key]");
    let padded = format!(" {} ", "x".repeat(2048));
    assert!(
        prepare_feedback_submission(
            &header,
            &empty,
            feedback_request(
                RUN,
                "v1",
                UsageIssueKind::DeliveryDefect,
                &padded,
                "actual",
                FeedbackHandling::RecordOnly
            ),
            103,
        )
        .is_err()
    );
}

#[test]
fn feedback_ui_preview_changes_with_run_owner_and_revision() {
    let home = tempfile::tempdir().unwrap();
    let mut header = header();
    populate(
        &mut header,
        vec![test_leaf()],
        vec![],
        receipt_context(home.path()),
    );
    header.runs.get_mut(RUN).unwrap().run_seq = 1;
    let file = UsageFeedbackFile::default();
    let digest = super::usage_feedback::ui::preview(&header, &file, RUN)
        .unwrap()
        .preview_digest;
    header.revision += 1;
    assert_ne!(
        digest,
        super::usage_feedback::ui::preview(&header, &file, RUN)
            .unwrap()
            .preview_digest
    );
    header.revision -= 1;
    header.owner_epoch += 1;
    assert_ne!(
        digest,
        super::usage_feedback::ui::preview(&header, &file, RUN)
            .unwrap()
            .preview_digest
    );
    header.owner_epoch -= 1;
    add_terminal_run(&mut header, "run-new", 2);
    assert_ne!(
        digest,
        super::usage_feedback::ui::preview(&header, &file, RUN)
            .unwrap()
            .preview_digest
    );
    let mut writable = file;
    let request = feedback_request(
        RUN,
        "v1",
        UsageIssueKind::DeliveryDefect,
        "预期",
        "实际",
        FeedbackHandling::RecordOnly,
    );
    assert!(
        super::usage_feedback::ui::prepare_confirmed(
            &header,
            &mut writable,
            request.clone(),
            &digest
        )
        .is_err()
    );
    assert!(writable.feedback.is_empty());
    let fresh = super::usage_feedback::ui::preview(&header, &writable, RUN)
        .unwrap()
        .preview_digest;
    let (_, duplicate) =
        super::usage_feedback::ui::prepare_confirmed(&header, &mut writable, request, &fresh)
            .unwrap();
    assert!(!duplicate);
    assert_eq!(writable.feedback.len(), 1);
}

#[test]
fn feedback_baseline_includes_runs_already_started_before_rework() {
    let home = tempfile::tempdir().unwrap();
    let mut header = header();
    populate(
        &mut header,
        vec![test_leaf()],
        vec![],
        receipt_context(home.path()),
    );
    header.runs.get_mut(RUN).unwrap().run_seq = 1;
    add_terminal_run(&mut header, "run-started", 2);
    header.runs.get_mut("run-started").unwrap().state = WorkState::Running { session_file: None };
    let mut file = UsageFeedbackFile::default();
    let plan = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            "id,name",
            "name,id",
            FeedbackHandling::RequestRework,
        ),
        100,
    )
    .unwrap();
    let mut record = commit_feedback_plan(&mut file, plan).unwrap();
    assert_eq!(record.complete_run_baseline, Some(2));
    record.pending_rework = None;
    record.outcome.status = OutcomeStatus::ReworkRequested;
    record.outcome.rework_requested_at_ms = Some(101);
    add_terminal_run(&mut header, "run-started", 2);
    assert!(super::usage_feedback::link::preview(&header, &record, "run-started").is_err());
    add_terminal_run(&mut header, "run-new", 3);
    assert!(super::usage_feedback::link::preview(&header, &record, "run-new").is_ok());
    header.owner_epoch += 1;
    assert!(super::usage_feedback::link::preview(&header, &record, "run-new").is_err());
    header.owner_epoch -= 1;
    record.complete_run_baseline = None;
    assert!(super::usage_feedback::link::preview(&header, &record, "run-new").is_err());
}

#[test]
fn usage_feedback_separates_defects_from_changes_and_keeps_unknown_unsatisfied() {
    let home = tempfile::tempdir().unwrap();
    let uid = WorkUid::new(WORK).unwrap();
    let mut header = header();
    populate(
        &mut header,
        vec![test_leaf()],
        vec![],
        receipt_context(home.path()),
    );
    header.runs.get_mut(RUN).unwrap().run_seq = 1;
    header.control.acceptance.proof = Some(
        serde_json::from_value(json!({
            "runId":RUN,"verdict":"rejected","workspaceRevision":REVISION,
            "reasons":["attachment missing"],"evidenceRefs":["ev-1"],
            "criteriaHash":null,"evidenceMismatches":0,"evidenceUnverifiable":0,
            "decidedAtMs":123
        }))
        .unwrap(),
    );
    add_terminal_run(&mut header, "run-2", 2);
    let mut file = UsageFeedbackFile::default();

    let old_draft = preview_feedback_target(&header, &file, RUN, Some("v1")).unwrap();
    assert!(old_draft.is_old_draft);
    assert_eq!(old_draft.newer_run_id.as_deref(), Some("run-2"));
    assert_eq!(old_draft.newer_run_seq, Some(2));
    assert_eq!(old_draft.acceptance_verdict.as_deref(), Some("rejected"));
    assert!(old_draft.text.contains("旧稿是否有更新版：有"));
    let latest = preview_feedback_target(&header, &file, "run-2", None).unwrap();
    assert!(!latest.is_old_draft);
    assert!(latest.newer_run_id.is_none());
    assert!(latest.text.contains("旧稿是否有更新版：没有"));

    let defect = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            "列顺序为 id,name,amount",
            "实际是 name,id,amount",
            FeedbackHandling::RecordOnly,
        ),
        100,
    )
    .unwrap();
    assert!(!defect.request_rework());
    assert!(!defect.is_duplicate());
    let defect = commit_feedback_plan(&mut file, defect).unwrap();
    assert!(defect.old_draft);
    assert_eq!(defect.newer_run_id_at_submit.as_deref(), Some("run-2"));
    assert_eq!(defect.outcome.status, OutcomeStatus::Recorded);
    assert!(defect.outcome.rework_reason.is_none());
    assert_eq!(defect.original_acceptance.lifecycle, "unknown");
    assert_eq!(defect.original_acceptance.run_terminal, "success");
    assert_eq!(
        defect.original_acceptance.verdict.as_deref(),
        Some("rejected")
    );
    assert_eq!(
        defect.original_acceptance.report_status.as_deref(),
        Some("failed")
    );
    assert_eq!(
        defect.original_acceptance.workspace_revision.as_deref(),
        Some(REVISION)
    );
    assert_eq!(defect.original_acceptance.decided_at_ms, Some(123));
    assert_eq!(
        defect.original_acceptance.proof_run_id.as_deref(),
        Some(RUN)
    );
    assert_eq!(
        defect.original_acceptance.acceptance_criteria,
        vec![format!("tests_passed:{TEST}")]
    );

    let change = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            "run-2",
            "v2",
            UsageIssueKind::RequirementChange,
            "新增金额列并放在最后",
            "交付没有金额列",
            FeedbackHandling::RequestRework,
        ),
        200,
    )
    .unwrap();
    assert!(change.request_rework());
    let change = commit_feedback_plan(&mut file, change).unwrap();
    assert!(
        change
            .outcome
            .rework_reason
            .as_deref()
            .unwrap()
            .contains("需求变更")
    );
    assert_eq!(change.outcome.status, OutcomeStatus::ReworkPending);
    // The current proof belongs to RUN, not run-2.
    assert!(change.original_acceptance.verdict.is_none());
    assert!(change.original_acceptance.proof_run_id.is_none());
    assert_eq!(file.feedback.len(), 2);

    let overview = feedback_overview_value(&header, &file);
    assert_eq!(overview.actual_use_issues.len(), 2);
    assert_eq!(overview.delivery_defects.len(), 1);
    assert_eq!(overview.requirement_changes.len(), 1);
    assert_eq!(overview.unknown_deliveries, 0);
    assert_eq!(overview.satisfied_deliveries, 0);
    assert!(
        overview
            .deliveries
            .iter()
            .all(|item| !item.counted_as_satisfied)
    );
    assert!(overview.text.contains("交付缺陷 1 条，需求变更 1 条"));
    assert!(overview.text.contains("未知（不计为满意）"));

    add_terminal_run(&mut header, "run-3", 3);
    let overview = feedback_overview_value(&header, &file);
    assert_eq!(overview.unknown_deliveries, 1);
    assert_eq!(overview.satisfied_deliveries, 0);
    assert!(overview.text.contains("未知（不计为满意）：1 个交付"));
    let change = &overview.requirement_changes[0];
    // An unrelated later terminal run cannot close the feedback.
    assert_eq!(change.outcome.status, OutcomeStatus::ReworkPending);
    assert!(change.outcome.follow_up_run_id.is_none());
    assert!(change.correspondence.is_none());
    let unknown = overview
        .deliveries
        .iter()
        .find(|item| item.run_id == "run-3")
        .unwrap();
    assert_eq!(unknown.status, "unknown");
    assert_eq!(unknown.status_label, "未知（不计为满意）");
    assert!(!unknown.counted_as_satisfied);
    assert!(unknown.feedback_ids.is_empty());

    persist_feedback_file(home.path(), OWNER, &uid, &file).unwrap();
    let loaded = load_feedback_file(home.path(), OWNER, &uid).unwrap();
    assert_eq!(loaded.feedback.len(), 2);
    assert_eq!(loaded.feedback[0].id, file.feedback[0].id);
    assert_eq!(loaded.feedback[1].kind, UsageIssueKind::RequirementChange);

    // A version 1 file remains readable, without inventing an operation ID
    // or silently replaying its historical rework request.
    let legacy_home = tempfile::tempdir().unwrap();
    let mut legacy = serde_json::to_value(&file).unwrap();
    legacy["version"] = json!(1);
    for item in legacy["feedback"].as_array_mut().unwrap() {
        let object = item.as_object_mut().unwrap();
        object.remove("pendingRework");
        object.remove("completeRunBaseline");
        object.remove("reworkOwnerEpoch");
        if object["handling"] == "request_rework" {
            object.get_mut("outcome").unwrap()["status"] = json!("rework_requested");
        }
    }
    let path = feedback_path(legacy_home.path(), OWNER, &uid);
    let original = kiana_json::stringify_native(&legacy);
    std::fs::write(&path, &original).unwrap();
    let migrated = load_feedback_file(legacy_home.path(), OWNER, &uid).unwrap();
    assert_eq!(migrated.feedback.len(), 2);
    assert!(
        migrated
            .feedback
            .iter()
            .all(|item| item.pending_rework.is_none())
    );
    assert_eq!(
        migrated.feedback[1].outcome.status,
        OutcomeStatus::ReworkRequested
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    legacy["feedback"][0]["workUid"] = json!("another-work");
    std::fs::write(&path, kiana_json::stringify_native(&legacy)).unwrap();
    assert!(load_feedback_file(legacy_home.path(), OWNER, &uid).is_err());
}

#[test]
fn usage_feedback_is_idempotent_and_record_only_can_upgrade_to_rework() {
    let home = tempfile::tempdir().unwrap();
    let uid = WorkUid::new(WORK).unwrap();
    let mut header = header();
    populate(
        &mut header,
        vec![test_leaf()],
        vec![],
        receipt_context(home.path()),
    );
    header.runs.get_mut(RUN).unwrap().run_seq = 1;
    let mut file = UsageFeedbackFile::default();

    let first = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            "列顺序应为 id,name,amount",
            "实际为 name,id,amount",
            FeedbackHandling::RequestRework,
        ),
        100,
    )
    .unwrap();
    assert!(first.request_rework());
    let first = commit_feedback_plan(&mut file, first).unwrap();
    assert_eq!(file.feedback.len(), 1);

    // Individually valid Unicode fields can exceed the file budget well before
    // the record count limit. Reject them before requesting rework.
    let mut oversized = file.clone();
    let mut large = first.clone();
    large.expected = "表".repeat(2048);
    large.actual = "列".repeat(2048);
    oversized.feedback = vec![large; 200];
    assert!(encode_feedback_file(&file).is_ok());
    assert!(encode_feedback_file(&oversized).is_err());

    let duplicate = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::DeliveryDefect,
            "列顺序应为 id,name,amount",
            "实际为 name,id,amount",
            FeedbackHandling::RequestRework,
        ),
        150,
    )
    .unwrap();
    assert!(duplicate.is_duplicate());
    assert!(!duplicate.request_rework());
    let duplicate = commit_feedback_plan(&mut file, duplicate).unwrap();
    assert_eq!(duplicate.id, first.id);
    assert_eq!(
        duplicate.pending_rework.as_ref().unwrap().command_id,
        first.pending_rework.as_ref().unwrap().command_id
    );
    assert_eq!(
        duplicate.pending_rework.as_ref().unwrap().expected_revision,
        first.pending_rework.as_ref().unwrap().expected_revision
    );
    assert_eq!(file.feedback.len(), 1);

    let recorded = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::RequirementChange,
            "新增金额列并放在最后",
            "交付没有金额列",
            FeedbackHandling::RecordOnly,
        ),
        200,
    )
    .unwrap();
    assert!(!recorded.is_duplicate());
    assert!(!recorded.request_rework());
    let recorded = commit_feedback_plan(&mut file, recorded).unwrap();
    assert_eq!(file.feedback.len(), 2);
    assert_eq!(recorded.handling, FeedbackHandling::RecordOnly);
    assert_eq!(recorded.outcome.status, OutcomeStatus::Recorded);
    assert!(recorded.outcome.rework_reason.is_none());

    let upgrade = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::RequirementChange,
            "新增金额列并放在最后",
            "交付没有金额列",
            FeedbackHandling::RequestRework,
        ),
        300,
    )
    .unwrap();
    assert!(!upgrade.is_duplicate());
    assert!(upgrade.request_rework());
    let upgrade = commit_feedback_plan(&mut file, upgrade).unwrap();
    assert!(
        upgrade
            .outcome
            .rework_reason
            .as_deref()
            .unwrap()
            .contains("需求变更")
    );
    assert_eq!(file.feedback.len(), 2);
    assert_eq!(upgrade.id, recorded.id);
    assert_eq!(upgrade.handling, FeedbackHandling::RequestRework);
    assert_eq!(upgrade.outcome.status, OutcomeStatus::ReworkPending);
    assert_eq!(upgrade.outcome.rework_requested_at_ms, None);
    assert!(upgrade.outcome.rework_reason.is_some());
    assert!(upgrade.outcome.follow_up_run_id.is_none());

    let duplicate = prepare_feedback_submission(
        &header,
        &file,
        feedback_request(
            RUN,
            "v1",
            UsageIssueKind::RequirementChange,
            "新增金额列并放在最后",
            "交付没有金额列",
            FeedbackHandling::RequestRework,
        ),
        400,
    )
    .unwrap();
    assert!(duplicate.is_duplicate());
    assert!(!duplicate.request_rework());
    let duplicate = commit_feedback_plan(&mut file, duplicate).unwrap();
    assert_eq!(duplicate.id, recorded.id);
    assert_eq!(file.feedback.len(), 2);

    persist_feedback_file(home.path(), OWNER, &uid, &file).unwrap();
    let loaded = load_feedback_file(home.path(), OWNER, &uid).unwrap();
    assert_eq!(loaded.feedback.len(), 2);
    assert_eq!(
        loaded.feedback[1].outcome.status,
        OutcomeStatus::ReworkPending
    );
}

#[test]
fn local_check_sample_previews_requires_consent_and_retests_column_order() {
    const SOURCE_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let home = tempfile::tempdir().unwrap();
    let uid = WorkUid::new(WORK).unwrap();
    let draft = CheckSampleDraft {
        name: "销售报表列顺序".into(),
        columns: vec!["id".into(), "name".into(), "amount".into()],
        expected_order: vec!["id".into(), "name".into(), "amount".into()],
        fictional_data: vec![BTreeMap::from([
            ("id".to_owned(), json!("A-001")),
            ("name".to_owned(), json!("虚构客户")),
            ("amount".to_owned(), json!(123.45)),
        ])],
        source_run_id: Some(RUN.into()),
        source_delivery_version: Some("v1".into()),
    };

    let preview = preview_check_sample_draft(draft.clone()).unwrap();
    assert!(preview.requires_consent);
    assert!(!preview.saved);
    assert!(preview.local_only);
    assert!(!preview.uploads_original_table);
    assert!(!preview.changes_long_term_rules);
    assert!(preview.text.contains("本地检查样例预览"));
    assert!(preview.text.contains("保存前需要你明确同意"));
    assert!(!samples_path(home.path(), OWNER).exists());

    let save = |root: &Path,
                session: &str,
                work: &WorkUid,
                clock: (u64, u64, u64),
                sample: CheckSampleDraft,
                preview_id: &str,
                consent: bool| {
        save_check_sample_file(
            root,
            session,
            SampleSaveContext {
                uid: work,
                owner_epoch: clock.0,
                work_revision: clock.1,
                source_run_digest: Some(SOURCE_DIGEST.into()),
                now_ms: clock.2,
            },
            CheckSampleSaveRequest {
                sample,
                preview_id: preview_id.to_owned(),
                consent,
            },
        )
    };
    let refused = save(
        home.path(),
        OWNER,
        &uid,
        (1, 7, 100),
        draft.clone(),
        "missing",
        false,
    );
    assert!(matches!(refused, Err(WorkEngineError::Refused(_))));
    assert!(!samples_path(home.path(), OWNER).exists());
    assert!(
        save(
            home.path(),
            OWNER,
            &uid,
            (1, 7, 100),
            draft.clone(),
            "missing",
            true
        )
        .is_err()
    );
    assert!(!samples_path(home.path(), OWNER).exists());

    let lock_path = samples_path(home.path(), OWNER).with_extension("lock");
    let busy = kiana_core::file_lock::FileLock::try_acquire_exclusive(&lock_path)
        .unwrap()
        .unwrap();
    assert!(
        preview_check_sample_file(
            home.path(),
            OWNER,
            SamplePreviewContext {
                uid: &uid,
                owner_epoch: 1,
                work_revision: 7,
                source_run_digest: Some(SOURCE_DIGEST),
                now_ms: 100,
            },
            &preview.draft
        )
        .is_err()
    );
    assert!(!samples_path(home.path(), OWNER).exists());
    drop(busy);
    let token = preview_check_sample_file(
        home.path(),
        OWNER,
        SamplePreviewContext {
            uid: &uid,
            owner_epoch: 1,
            work_revision: 7,
            source_run_digest: Some(SOURCE_DIGEST),
            now_ms: 100,
        },
        &preview.draft,
    )
    .unwrap();
    let pending = std::fs::read_to_string(samples_path(home.path(), OWNER)).unwrap();
    assert!(!pending.contains("虚构客户"));
    assert!(!pending.contains("销售报表列顺序"));
    let other = WorkUid::new("different-work").unwrap();
    assert!(
        save(
            home.path(),
            OWNER,
            &other,
            (1, 7, 101),
            draft.clone(),
            &token,
            true
        )
        .is_err()
    );
    assert!(
        save(
            home.path(),
            "another-session",
            &uid,
            (1, 7, 101),
            draft.clone(),
            &token,
            true
        )
        .is_err()
    );
    assert!(
        save(
            home.path(),
            OWNER,
            &uid,
            (2, 7, 101),
            draft.clone(),
            &token,
            true
        )
        .is_err()
    );
    assert!(
        save(
            home.path(),
            OWNER,
            &uid,
            (1, 8, 101),
            draft.clone(),
            &token,
            true
        )
        .is_err()
    );
    assert!(
        save_check_sample_file(
            home.path(),
            OWNER,
            SampleSaveContext {
                uid: &uid,
                owner_epoch: 1,
                work_revision: 7,
                source_run_digest: Some(OTHER_DIGEST.into()),
                now_ms: 101,
            },
            CheckSampleSaveRequest {
                sample: draft.clone(),
                preview_id: token.clone(),
                consent: true
            },
        )
        .is_err()
    );
    let mut changed = draft.clone();
    changed.expected_order.swap(0, 1);
    assert!(save(home.path(), OWNER, &uid, (1, 7, 101), changed, &token, true).is_err());
    assert!(
        save(
            home.path(),
            OWNER,
            &uid,
            (1, 7, 101),
            draft.clone(),
            &token,
            false
        )
        .is_err()
    );

    let sample = save(
        home.path(),
        OWNER,
        &uid,
        (1, 7, 101),
        draft.clone(),
        &token,
        true,
    )
    .unwrap();
    let retried = save(
        home.path(),
        OWNER,
        &uid,
        (1, 7, 102),
        draft.clone(),
        &token,
        true,
    )
    .unwrap();
    assert_eq!(retried.id, sample.id);
    let after_revision_change = save(
        home.path(),
        OWNER,
        &uid,
        (1, 8, 103),
        draft.clone(),
        &token,
        true,
    )
    .unwrap();
    assert_eq!(after_revision_change.id, sample.id);
    assert!(
        save(
            home.path(),
            OWNER,
            &uid,
            (2, 8, 103),
            draft.clone(),
            &token,
            true
        )
        .is_err()
    );
    let mut changed_after_save = draft.clone();
    changed_after_save.name.push('!');
    assert!(
        save(
            home.path(),
            OWNER,
            &uid,
            (1, 7, 103),
            changed_after_save,
            &token,
            true
        )
        .is_err()
    );
    assert!(
        save(
            home.path(),
            OWNER,
            &uid,
            (1, 7, 103),
            draft.clone(),
            &token,
            false
        )
        .is_err()
    );
    assert!(sample.shared_within_session);
    assert!(sample.source_run_known_at_save);
    assert_eq!(
        sample.source_run_result_digest_at_save.as_deref(),
        Some(SOURCE_DIGEST)
    );
    assert_eq!(sample.work_revision_at_save, Some(7));
    assert!(!sample.source_version_verified);
    let expired_home = tempfile::tempdir().unwrap();
    let expired = preview_check_sample_file(
        expired_home.path(),
        OWNER,
        SamplePreviewContext {
            uid: &uid,
            owner_epoch: 1,
            work_revision: 7,
            source_run_digest: Some(SOURCE_DIGEST),
            now_ms: 100,
        },
        &preview.draft,
    )
    .unwrap();
    assert!(
        save(
            expired_home.path(),
            OWNER,
            &uid,
            (1, 7, 100 + 24 * 60 * 60 * 1000 + 1),
            draft,
            &expired,
            true
        )
        .is_err()
    );
    assert!(sample.local_only);
    assert_eq!(sample.work_uid, WORK);
    assert_eq!(sample.source_run_id.as_deref(), Some(RUN));
    assert_eq!(sample.source_delivery_version.as_deref(), Some("v1"));
    assert_eq!(sample.created_at_ms, 101);
    assert_eq!(
        list_check_samples_file(home.path(), OWNER).unwrap().len(),
        1
    );

    // Existing version 1 samples remain readable and are not retroactively
    // presented as source-verified.
    let legacy_home = tempfile::tempdir().unwrap();
    let mut legacy: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(samples_path(home.path(), OWNER)).unwrap())
            .unwrap();
    legacy["version"] = json!(1);
    legacy.as_object_mut().unwrap().remove("previews");
    legacy.as_object_mut().unwrap().remove("completedPreviews");
    let old = legacy["samples"][0].as_object_mut().unwrap();
    old.remove("sourceRunKnownAtSave");
    old.remove("workRevisionAtSave");
    old.remove("sourceRunResultDigestAtSave");
    old.remove("sourceVersionVerified");
    old.remove("sharedWithinSession");
    let legacy_path = samples_path(legacy_home.path(), OWNER);
    let legacy_text = kiana_json::stringify_native(&legacy);
    std::fs::write(&legacy_path, &legacy_text).unwrap();
    let old = list_check_samples_file(legacy_home.path(), OWNER).unwrap();
    assert_eq!(old.len(), 1);
    assert!(!old[0].source_run_known_at_save);
    assert_eq!(old[0].work_revision_at_save, None);
    assert_eq!(old[0].source_run_result_digest_at_save, None);
    assert!(!old[0].source_version_verified);
    assert!(old[0].shared_within_session);
    assert_eq!(std::fs::read_to_string(&legacy_path).unwrap(), legacy_text);
    legacy["previews"] = json!([{
        "id":"00000000-0000-4000-8000-000000000001", "workUid":WORK,
        "ownerEpoch":1, "workRevision":7, "draftDigest":"forged", "createdAtMs":100
    }]);
    std::fs::write(&legacy_path, kiana_json::stringify_native(&legacy)).unwrap();
    assert!(list_check_samples_file(legacy_home.path(), OWNER).is_err());
    legacy.as_object_mut().unwrap().remove("previews");
    legacy["version"] = json!(2);
    legacy["samples"][0]["sourceVersionVerified"] = json!(true);
    std::fs::write(&legacy_path, kiana_json::stringify_native(&legacy)).unwrap();
    assert!(list_check_samples_file(legacy_home.path(), OWNER).is_err());

    let wrong = CheckSampleCandidate {
        columns: vec!["name".into(), "id".into(), "amount".into()],
        rows: vec![],
    };
    let saved = lookup_check_sample_file(home.path(), OWNER, &sample.id).unwrap();
    let failed = retest_check_sample_value(&saved, &wrong);
    assert!(!failed.passed);
    assert!(failed.text.contains("复测结果：失败"));
    assert!(!failed.mismatches.is_empty());
    assert_eq!(failed.actual_order, vec!["name", "id", "amount"]);

    let correct = CheckSampleCandidate {
        columns: sample.expected_order.clone(),
        rows: sample.fictional_data.clone(),
    };
    let passed = retest_check_sample_value(&saved, &correct);
    assert!(passed.passed);
    assert!(passed.mismatches.is_empty());
    assert!(passed.text.contains("复测结果：通过"));

    assert!(delete_check_sample_file(home.path(), OWNER, &sample.id).unwrap());
    assert!(
        list_check_samples_file(home.path(), OWNER)
            .unwrap()
            .is_empty()
    );
    let remaining = std::fs::read_to_string(samples_path(home.path(), OWNER)).unwrap();
    assert!(!remaining.contains("虚构客户"));
    assert!(!remaining.contains("销售报表列顺序"));
    assert!(matches!(
        lookup_check_sample_file(home.path(), OWNER, &sample.id),
        Err(WorkEngineError::NotFound(_))
    ));
    assert!(!delete_check_sample_file(home.path(), OWNER, &sample.id).unwrap());
}
