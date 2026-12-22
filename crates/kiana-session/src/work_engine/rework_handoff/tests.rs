use super::*;
use crate::acceptance::{AcceptanceFamily, AcceptanceLeaf, AcceptanceReport, AcceptanceStatus};
use crate::receipt::{ReceiptSigner, WorkReceiptScope};
use crate::subagent::result::{ReceiptStatus, ToolReceipt, sha256_json, spill_evidence_value};
use crate::subagent::work::{WorkAcceptance, WorkRequest, WorkTerminal};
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
