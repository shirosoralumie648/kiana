//! `verify_work`：持久化 Work 证据的独立复核（ADR-009 / R-10）。
//!
//! 覆盖：落盘回读后复核通过；篡改原始参数 → Mismatch；缺原始输出 → Unverifiable；
//! 空证据 → 不算通过；旧账本（无原始引用）→ Unverifiable。

use crate::common;

use common::*;
use kiana_ai::types::JsonValue;
use kiana_session::receipt::{ReceiptContext, ReceiptSigner, WorkReceiptScope};
use kiana_session::subagent::result::sha256_json;
use kiana_session::subagent::verify::verify_work_at_agent_dir;
use kiana_session::subagent::{
    DurableWorkStore, EvidenceVerdict, MemoryWorkStore, RunId, WORK_PROTOCOL_VERSION,
    WorkAcceptancePolicy, WorkApproval, WorkEvidence, WorkId, WorkMode, WorkRecovery, WorkRequest,
    WorkResult, WorkState, WorkStore, WorkTerminal, verify_work,
};
use serde_json::json;

fn request(work_id: i64, run_id: &str) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id: WorkId(work_id),
        run_id: RunId::new(run_id),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: "verify".to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::ReportOnly,
        acceptance_criteria: Vec::new(),
        workdir: None,
        isolation: None,
        depth: 1,
        max_turns: None,
        token_budget: None,
        timeout_seconds: None,
        max_calls: None,
        read_only: false,
        resumable: false,
        profile_hash: None,
    }
}

/// 运行时视角的证据：哈希由原始值计算。
fn evidence(seq: u64, arguments: JsonValue, output: JsonValue) -> WorkEvidence {
    WorkEvidence {
        seq,
        tool: "bash".to_string(),
        tool_call_id: Some(format!("call-{seq}")),
        args_sha256: sha256_json(&arguments),
        output_sha256: sha256_json(&output),
        arguments: Some(arguments),
        output: Some(output),
        args_artifact: None,
        output_artifact: None,
        status: "succeeded".to_string(),
        failure_stage: None,
        host_builtin: Some(true),
        signed_receipt: None,
    }
}

fn succeeded(request: &WorkRequest, evidence: Vec<WorkEvidence>) -> WorkResult {
    let mut result = WorkResult::failure(request, "unused", 1, 2);
    result.terminal = WorkTerminal::Success { output: None };
    result.evidence = evidence;
    result
}

fn sign(result: &mut WorkResult, uid: &str, agent_dir: &std::path::Path) {
    let signer = ReceiptSigner::load_or_create(agent_dir).expect("receipt signer");
    let mut context = ReceiptContext::for_session("session", "child", agent_dir);
    context.bind_work(
        uid,
        result.work_id.0,
        &result.run_id.as_ref().expect("run").0,
    );
    for evidence in &mut result.evidence {
        evidence.signed_receipt = Some(signer.sign(&evidence.binding(&context)));
    }
    result.receipt_scopes.push(WorkReceiptScope {
        first_seq: 1,
        last_seq: result.evidence.last().expect("evidence").seq,
        context,
    });
}

#[tokio::test]
async fn persisted_evidence_verifies_after_a_store_round_trip() {
    run(async {
        let store = MemoryWorkStore::new();
        let keys = tempfile::tempdir().expect("agent dir");
        let request = request(7, "run-7");
        let mut result = succeeded(
            &request,
            vec![evidence(
                1,
                json!({"command": "cargo test"}),
                json!({"content": [{"type": "text", "text": "ok"}]}),
            )],
        );
        store
            .begin(kiana_session::subagent::WorkRecord::new(
                request.clone(),
                "session",
                None,
                None,
                1,
            ))
            .await
            .expect("begin");
        let uid = store
            .work_uid("session", request.work_id)
            .await
            .expect("Work UID");
        sign(&mut result, &uid, keys.path());
        store.finish("session", &result).await.expect("finish");
        let record = store
            .load("session", WorkId(7))
            .await
            .expect("load")
            .expect("record");
        let WorkState::Terminal { result, .. } = record.state else {
            panic!("expected terminal state");
        };

        let verification = verify_work_at_agent_dir(&result, keys.path());
        assert!(verification.verified, "{verification:?}");
        assert_eq!(verification.work_id, WorkId(7));
        assert_eq!(verification.terminal, "success");
        assert_eq!(verification.evidence.len(), 1);
        assert_eq!(verification.evidence[0].verdict, EvidenceVerdict::Verified);
        assert_eq!(verification.mismatches, 0);
        assert_eq!(verification.unverifiable, 0);
    })
    .await;
}

#[tokio::test]
async fn tampered_arguments_are_a_mismatch() {
    run(async {
        let request = request(8, "run-8");
        let keys = tempfile::tempdir().expect("agent dir");
        let record = evidence(1, json!({"command": "cargo test"}), json!({"content": []}));
        let mut result = succeeded(&request, vec![record]);
        sign(&mut result, "work-8", keys.path());
        // 篡改原始参数但保留旧摘要（模拟账本被改写）。
        result.evidence[0].arguments = Some(json!({"command": "cargo test --all"}));

        let verification = verify_work_at_agent_dir(&result, keys.path());
        assert!(!verification.verified);
        assert_eq!(verification.mismatches, 1);
        assert_eq!(verification.evidence[0].verdict, EvidenceVerdict::Mismatch);
        assert!(
            verification.evidence[0].detail.contains("argument digest"),
            "{:?}",
            verification.evidence[0]
        );
    })
    .await;
}

#[test]
fn missing_raw_arguments_cannot_hide_an_output_digest_mismatch() {
    let request = request(14, "run-14");
    let keys = tempfile::tempdir().expect("agent dir");
    let record = evidence(1, json!({"command": "cargo test"}), json!({"text": "pass"}));
    let mut result = succeeded(&request, vec![record]);
    sign(&mut result, "work-14", keys.path());
    result.evidence[0].arguments = None;
    result.evidence[0].output = Some(json!({"text": "modified"}));
    let verification = verify_work_at_agent_dir(&result, keys.path());
    assert_eq!(verification.mismatches, 1);
    assert_eq!(verification.evidence[0].verdict, EvidenceVerdict::Mismatch);
}

#[tokio::test]
async fn a_digest_without_raw_output_is_unverifiable() {
    run(async {
        let request = request(9, "run-9");
        let mut record = evidence(1, json!({"command": "cargo test"}), json!({"content": []}));
        // 输出超过保留上限时运行时只写 hash；复核必须明确报告“无法复核”。
        record.output = None;
        record.output_sha256 = "b".repeat(64);
        let keys = tempfile::tempdir().expect("agent dir");
        let mut result = succeeded(&request, vec![record]);
        sign(&mut result, "work-9", keys.path());

        let verification = verify_work_at_agent_dir(&result, keys.path());
        assert!(!verification.verified);
        assert_eq!(verification.unverifiable, 1);
        assert_eq!(verification.mismatches, 0);
        assert_eq!(
            verification.evidence[0].verdict,
            EvidenceVerdict::Unverifiable
        );
        assert!(
            verification.evidence[0].detail.contains("raw output"),
            "{:?}",
            verification.evidence[0]
        );
    })
    .await;
}

#[tokio::test]
async fn empty_evidence_is_not_verified() {
    run(async {
        let request = request(10, "run-10");
        let verification = verify_work(&succeeded(&request, Vec::new()));
        assert!(!verification.verified);
        assert!(verification.evidence.is_empty());
    })
    .await;
}

#[tokio::test]
async fn legacy_evidence_without_raw_references_is_unverifiable() {
    run(async {
        let request = request(11, "run-11");
        let legacy: WorkEvidence = serde_json::from_value(json!({
            "seq": 1,
            "tool": "bash",
            "argsSha256": "a".repeat(64),
            "outputSha256": "b".repeat(64),
            "status": "succeeded"
        }))
        .expect("legacy evidence");
        let verification = verify_work(&succeeded(&request, vec![legacy]));
        assert!(!verification.verified);
        assert_eq!(verification.unverifiable, 1);
    })
    .await;
}

#[test]
fn stripping_a_signature_never_promotes_a_host_builtin_receipt() {
    let request = request(13, "run-13");
    let keys = tempfile::tempdir().expect("agent dir");
    let record = evidence(1, json!({"command": "cargo test"}), json!({"text": "ok"}));
    let mut result = succeeded(&request, vec![record]);
    sign(&mut result, "work-13", keys.path());
    assert!(verify_work_at_agent_dir(&result, keys.path()).verified);
    result.evidence[0].signed_receipt = None;
    let verification = verify_work_at_agent_dir(&result, keys.path());
    assert!(!verification.verified);
    assert_eq!(verification.unverifiable, 1);
    assert_eq!(
        verification.evidence[0].detail,
        "receipt lacks cryptographic signature"
    );
    result.evidence[0].args_sha256.clear();
    assert_eq!(
        verify_work_at_agent_dir(&result, keys.path()).evidence[0].verdict,
        EvidenceVerdict::Unverifiable
    );
}

#[tokio::test]
async fn durable_ledger_round_trip_preserves_verifiable_evidence() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let store = DurableWorkStore::new(state.path().join("work"));
        let request = request(12, "run-12");
        let mut result = succeeded(
            &request,
            vec![evidence(
                1,
                json!({"command": "cargo test"}),
                json!({"text": "515 passed"}),
            )],
        );
        store
            .begin(kiana_session::subagent::WorkRecord::new(
                request.clone(),
                "session",
                None,
                None,
                1,
            ))
            .await
            .expect("begin");
        let uid = store
            .work_uid("session", request.work_id)
            .await
            .expect("Work UID");
        let keys = state.path().join("agent");
        sign(&mut result, &uid, &keys);
        store.finish("session", &result).await.expect("finish");

        // 新实例 = 进程重启：必须从磁盘读回原始证据并复核通过。
        let reopened = DurableWorkStore::new(state.path().join("work"));
        let record = reopened
            .load("session", WorkId(12))
            .await
            .expect("load")
            .expect("record");
        let WorkState::Terminal { result, .. } = record.state else {
            panic!("expected terminal state");
        };
        let offline = state.path().join("offline");
        std::fs::create_dir_all(offline.join("keys")).expect("offline keys directory");
        let without_key = verify_work_at_agent_dir(&result, &offline);
        assert_eq!(
            without_key.evidence[0].verdict,
            EvidenceVerdict::Unverifiable
        );
        assert_eq!(
            without_key.evidence[0].detail,
            "Work receipt verifying key is unavailable"
        );
        let pubfile = "keys/work-receipt.pub";
        assert_eq!(std::fs::metadata(keys.join(pubfile)).unwrap().len(), 32);
        std::fs::copy(keys.join(pubfile), offline.join(pubfile)).expect("copy only the public key");
        let verification = verify_work_at_agent_dir(&result, &offline);
        assert!(verification.verified, "{verification:?}");
        assert_eq!(verification.evidence[0].verdict, EvidenceVerdict::Verified);
        assert!(ReceiptSigner::load_or_create(&offline).is_err());
        assert!(!offline.join("keys/work-receipt.key").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(keys.join(pubfile))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o644
            );
            assert_eq!(
                std::fs::metadata(keys.join("keys/work-receipt.key"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    })
    .await;
}
