use std::collections::BTreeMap;

use super::check_sample::{
    CheckSampleCandidate, CheckSampleDraft, delete_check_sample_file, list_check_samples_file,
    preview_check_sample_draft, retest_check_sample_file, samples_path, save_check_sample_file,
};
use super::usage_feedback::{
    FeedbackHandling, OutcomeStatus, UsageFeedbackFile, UsageFeedbackRequest, UsageIssueKind,
    commit_feedback_plan, feedback_overview_value, load_feedback_file, persist_feedback_file,
    prepare_feedback_submission, preview_feedback_target,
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
    run.worker_session_ids = vec![WORKER.into()];
    let count = evidence.len() as u64;
    run.state = WorkState::Terminal {
        result: Box::new(WorkResult {
            protocol: 1,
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
    assert_eq!(defect.original_acceptance.lifecycle, "open");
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
    assert!(change.rework_reason().unwrap().contains("需求变更"));
    let change = commit_feedback_plan(&mut file, change).unwrap();
    assert_eq!(change.outcome.status, OutcomeStatus::ReworkRequested);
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
    assert_eq!(change.outcome.status, OutcomeStatus::ReworkCompleted);
    assert_eq!(change.outcome.follow_up_run_id.as_deref(), Some("run-3"));
    assert_eq!(
        change.outcome.follow_up_delivery_version.as_deref(),
        Some("run-3")
    );
    let correspondence = change.correspondence.as_ref().unwrap();
    assert_eq!(correspondence.original_run_id, "run-2");
    assert_eq!(correspondence.original_delivery_version, "v2");
    assert_eq!(correspondence.follow_up_run_id, "run-3");
    assert_eq!(correspondence.follow_up_delivery_version, "run-3");
    assert!(correspondence.text.contains("run-2@v2 → run-3@run-3"));
    assert!(change.text.contains("原问题对应新交付"));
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
    assert!(upgrade.rework_reason().unwrap().contains("需求变更"));
    let upgrade = commit_feedback_plan(&mut file, upgrade).unwrap();
    assert_eq!(file.feedback.len(), 2);
    assert_eq!(upgrade.id, recorded.id);
    assert_eq!(upgrade.handling, FeedbackHandling::RequestRework);
    assert_eq!(upgrade.outcome.status, OutcomeStatus::ReworkRequested);
    assert_eq!(upgrade.outcome.rework_requested_at_ms, Some(300));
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
        OutcomeStatus::ReworkRequested
    );
}

#[test]
fn local_check_sample_previews_requires_consent_and_retests_column_order() {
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

    let refused = save_check_sample_file(home.path(), OWNER, &uid, draft.clone(), false, 100);
    assert!(matches!(refused, Err(WorkEngineError::Refused(_))));
    assert!(!samples_path(home.path(), OWNER).exists());

    let sample = save_check_sample_file(home.path(), OWNER, &uid, draft, true, 100).unwrap();
    assert!(sample.local_only);
    assert_eq!(sample.work_uid, WORK);
    assert_eq!(sample.source_run_id.as_deref(), Some(RUN));
    assert_eq!(sample.source_delivery_version.as_deref(), Some("v1"));
    assert_eq!(sample.created_at_ms, 100);
    assert_eq!(
        list_check_samples_file(home.path(), OWNER).unwrap().len(),
        1
    );

    let wrong = CheckSampleCandidate {
        columns: vec!["name".into(), "id".into(), "amount".into()],
        rows: vec![],
    };
    let failed = retest_check_sample_file(home.path(), OWNER, &sample.id, &wrong).unwrap();
    assert!(!failed.passed);
    assert!(failed.text.contains("复测结果：失败"));
    assert!(!failed.mismatches.is_empty());
    assert_eq!(failed.actual_order, vec!["name", "id", "amount"]);

    let correct = CheckSampleCandidate {
        columns: sample.expected_order.clone(),
        rows: sample.fictional_data.clone(),
    };
    let passed = retest_check_sample_file(home.path(), OWNER, &sample.id, &correct).unwrap();
    assert!(passed.passed);
    assert!(passed.mismatches.is_empty());
    assert!(passed.text.contains("复测结果：通过"));

    assert!(delete_check_sample_file(home.path(), OWNER, &sample.id).unwrap());
    assert!(
        list_check_samples_file(home.path(), OWNER)
            .unwrap()
            .is_empty()
    );
    assert!(!samples_path(home.path(), OWNER).exists());
    assert!(matches!(
        retest_check_sample_file(home.path(), OWNER, &sample.id, &correct),
        Err(WorkEngineError::NotFound(_))
    ));
    assert!(!delete_check_sample_file(home.path(), OWNER, &sample.id).unwrap());
}
