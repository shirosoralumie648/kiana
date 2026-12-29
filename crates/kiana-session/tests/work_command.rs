//! `/work` 产品命令（headless / print / TUI 共用 `execute_headless`）。
//!
//! 覆盖：空账本、列表、切换 active Work、非法 id、clear、无账本会话。

use crate::common;

use common::*;
use kiana_session::panel_commands::{
    RESTORE_COMMAND_USAGE, WORK_COMMAND_USAGE, execute_headless, execute_work,
};
use kiana_session::subagent::work::WorkTerminal;
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkId, WorkMode, WorkRecord,
    WorkRecovery, WorkRequest, WorkResult, WorkStore,
};

fn work_continuity(state_dir: &std::path::Path) -> kiana_session::continuity::ContinuityOptions {
    kiana_session::continuity::ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..kiana_session::continuity::ContinuityOptions::new(state_dir)
    }
}

fn request(work_id: i64, prompt: &str) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id: WorkId(work_id),
        run_id: RunId::new(format!("run-{work_id}")),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: prompt.to_string(),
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

#[tokio::test]
async fn work_command_lists_and_switches_the_active_scope() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session_id = harness.session.session_id();
        let store = harness.session.durable_work_store().expect("work store");

        let empty = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(empty, "No works.");
        let status = execute_headless(&harness.session, "/work")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(status, "Active work: (none)");

        for (id, prompt) in [(1, "ship the release"), (2, "fix the flaky test")] {
            let request = request(id, prompt);
            store
                .begin(WorkRecord::new(
                    request.clone(),
                    session_id.clone(),
                    None,
                    None,
                    id as u64,
                ))
                .await
                .expect("begin");
            let result = WorkResult::failure(&request, "boom", 1, 2);
            store.finish(&session_id, &result).await.expect("finish");
        }

        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(list.starts_with("Works (2):"), "{list}");
        assert!(list.contains("[1] submitted"), "{list}");
        assert!(list.contains("tip=failed"), "{list}");
        assert!(list.contains("ship the release"), "{list}");

        let used = execute_headless(&harness.session, "/work use 2")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(used, "Active work: 2");
        assert_eq!(harness.session.active_work(), Some(WorkId(2)));

        let status = execute_headless(&harness.session, "/work")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(status.contains("Work 2 [submitted] (active)"), "{status}");
        assert!(status.contains("fix the flaky test"), "{status}");

        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(list.contains("(active)"), "{list}");

        let missing = execute_headless(&harness.session, "/work use 99")
            .await
            .expect("panel command")
            .expect_err("missing work must be rejected");
        assert!(missing.contains("was not found"), "{missing}");

        execute_headless(&harness.session, "/work clear")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(harness.session.active_work(), None);

        let usage = execute_headless(&harness.session, "/work bogus")
            .await
            .expect("panel command")
            .expect_err("bad usage");
        assert_eq!(usage, WORK_COMMAND_USAGE);

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_command_reports_a_missing_ledger() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(list, "Work ledger is not enabled for this session.");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn restore_requires_checkpoints_and_an_explicit_confirmation() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let preview = execute_headless(&harness.session, "/restore")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(preview, "Checkpoints are not enabled for this session.");
        let confirmed = execute_headless(&harness.session, "/restore confirm")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(confirmed, "Checkpoints are not enabled for this session.");
        let usage = execute_headless(&harness.session, "/restore bogus")
            .await
            .expect("panel command")
            .expect_err("bad usage");
        assert_eq!(usage, RESTORE_COMMAND_USAGE);
        harness.cleanup();
    })
    .await;
}

/// P1：用户直接创建 Work、追加 Run、独立验证、关闭/归档与 fork_copy。
#[tokio::test]
async fn work_command_creates_runs_verifies_closes_and_forks() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session_id = harness.session.session_id();
        let store = harness.session.durable_work_store().expect("work store");

        let created = execute_headless(
            &harness.session,
            "/work create ship the release --accept tests_passed:cargo test --accept file:README exists",
        )
        .await
        .expect("panel command")
        .expect("create");
        assert!(created.contains("Created work 1"), "{created}");
        assert!(created.contains("state: open"), "{created}");

        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(list.contains("[1] open"), "{list}");
        assert!(list.contains("runs=0"), "{list}");

        // 通过账本 API 追加 Run（模型路径由 task 工具/子代理写入同一 Work）。
        let request = request(1, "ship the release");
        store
            .begin_run(WorkRecord::new(
                request.clone(),
                session_id.clone(),
                None,
                None,
                1,
            ))
            .await
            .expect("begin run");
        let result = WorkResult::failure(&request, "boom", 1, 2);
        store.finish(&session_id, &result).await.expect("finish");

        let status = execute_headless(&harness.session, "/work status 1")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(status.contains("Work 1 [submitted]"), "{status}");
        assert!(status.contains("runs: 1"), "{status}");

        let runs = execute_headless(&harness.session, "/work runs 1")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(runs.contains("run-1"), "{runs}");
        assert!(runs.contains("failed"), "{runs}");
        assert!(runs.contains("1 ms") && runs.contains("evidence=0"), "{runs}");
        assert!(!runs.contains("ship the release") && !runs.contains("boom"), "{runs}");

        let refused = execute_headless(&harness.session, "/work accept 1")
            .await
            .expect("panel command")
            .expect_err("bare accept was removed");
        assert!(refused.contains("AcceptanceGate"), "{refused}");
        let verification = execute_headless(&harness.session, "/work verify 1")
            .await
            .expect("panel command")
            .expect("gate verdict");
        assert!(verification.contains("Work 1: rejected"), "{verification}");
        let overridden = harness
            .session
            .force_accept_work(WorkId(1), "manual review")
            .await
            .expect("audited user override via the legacy API");
        assert_eq!(overridden.state.as_str(), "user_accepted_unverified");

        let forked = execute_headless(&harness.session, "/work fork 1")
            .await
            .expect("panel command")
            .expect("fork");
        assert!(forked.contains("Forked work 1 -> 2"), "{forked}");
        let headers = harness.session.work_headers().await.expect("headers");
        let fork = headers
            .iter()
            .find(|header| header.work_id == WorkId(2))
            .expect("forked header");
        let original = headers
            .iter()
            .find(|header| header.work_id == WorkId(1))
            .expect("original header");
        assert_ne!(fork.work_uid, original.work_uid);
        assert_eq!(fork.forked_from.as_deref(), Some(original.work_uid.as_str()));
        assert_eq!(fork.runs.len(), 1, "fork copies the run snapshot");

        let closed = execute_headless(&harness.session, "/work close 1")
            .await
            .expect("panel command")
            .expect("close");
        assert_eq!(closed, "Work 1: closed");
        let archived = execute_headless(&harness.session, "/work archive 1")
            .await
            .expect("panel command")
            .expect("archive");
        assert_eq!(archived, "Work 1: archived");

        let usage = execute_headless(&harness.session, "/work create")
            .await
            .expect("panel command")
            .expect_err("missing objective must be a usage error");
        assert_eq!(usage, WORK_COMMAND_USAGE);

        harness.cleanup();
    })
    .await;
}

// All receipts here are constructed locally. No model is invoked.
#[tokio::test]
async fn usage_feedback_command_records_once_and_does_not_overwrite_another_request() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let session_id = session.session_id();
        let store = session.durable_work_store().unwrap();
        let request = request(1, "make a table");
        store
            .begin(WorkRecord::new(
                request.clone(),
                session_id.clone(),
                None,
                None,
                1,
            ))
            .await
            .unwrap();
        let mut result = WorkResult::failure(&request, "unused", 1, 2);
        result.terminal = WorkTerminal::Success { output: None };
        store.finish(&session_id, &result).await.unwrap();

        let preview = execute_work(session, "rework-brief 1 usage run-1")
            .await
            .unwrap();
        let preview: serde_json::Value = serde_json::from_str(&preview).unwrap();
        assert_eq!(preview["runId"], "run-1");
        let make_command = |handling: &str, actual: &str| {
            let payload = serde_json::json!({
                "runId":"run-1", "kind":"delivery_defect", "expected":"id,name",
                "actual":actual, "handling":handling
            });
            format!(
                "run-annotate 1 usage {}",
                kiana_json::stringify_native(&payload)
            )
        };
        let recorded = execute_work(session, &make_command("record_only", "name,id"))
            .await
            .unwrap();
        let recorded: serde_json::Value = serde_json::from_str(&recorded).unwrap();
        assert_eq!(recorded["feedback"]["outcome"]["status"], "recorded");
        assert!(
            session
                .work_engine()
                .status(WorkId(1))
                .await
                .unwrap()
                .control
                .review
                .reason
                .is_none()
        );

        let upgraded = execute_work(session, &make_command("request_rework", "name,id"))
            .await
            .unwrap();
        let upgraded: serde_json::Value = serde_json::from_str(&upgraded).unwrap();
        assert_eq!(upgraded["feedback"]["id"], recorded["feedback"]["id"]);
        assert_eq!(
            upgraded["feedback"]["outcome"]["status"],
            "rework_requested"
        );
        let first = session.work_engine().status(WorkId(1)).await.unwrap();
        let operation = first
            .control
            .last_change
            .as_ref()
            .unwrap()
            .command_id
            .clone();
        assert!(operation.starts_with("usage-feedback:"));
        let duplicate = execute_work(session, &make_command("request_rework", "name,id"))
            .await
            .unwrap();
        let duplicate: serde_json::Value = serde_json::from_str(&duplicate).unwrap();
        assert_eq!(duplicate["duplicate"], true);
        assert_eq!(
            session
                .work_engine()
                .status(WorkId(1))
                .await
                .unwrap()
                .control
                .last_change
                .unwrap()
                .command_id,
            operation
        );
        assert!(
            execute_work(session, &make_command("request_rework", "id,amount"))
                .await
                .is_err()
        );
        let after = session.work_engine().status(WorkId(1)).await.unwrap();
        assert_eq!(after.control.review.reason, first.control.review.reason);
        assert_eq!(after.control.last_change.unwrap().command_id, operation);

        let feedback_id = upgraded["feedback"]["id"].as_str().unwrap();
        let mut later = self::request(1, "make a revised table");
        later.run_id = RunId::new("run-followup");
        store.begin_run(WorkRecord::new(later.clone(), session_id.clone(), None, None, 3)).await.unwrap();
        let mut later_result = WorkResult::failure(&later, "unused", 3, 4);
        later_result.terminal = WorkTerminal::Success { output: None };
        store.finish(&session_id, &later_result).await.unwrap();
        assert!(execute_work(session, &format!("run-annotate 1 followup preview {{\"feedbackId\":\"{feedback_id}\",\"runId\":\"run-1\"}}")).await.is_err());
        let preview = execute_work(session, &format!("run-annotate 1 followup preview {{\"feedbackId\":\"{feedback_id}\",\"runId\":\"run-followup\"}}")).await.unwrap();
        let preview: serde_json::Value = serde_json::from_str(&preview).unwrap();
        assert_eq!(preview["evidence"]["userConfirmed"], false);
        let preview_id = preview["previewId"].as_str().unwrap();
        let preview_digest = preview["previewDigest"].as_str().unwrap();
        let confirm = |digest: &str, consent: bool| {
            let request = serde_json::json!({"feedbackId":feedback_id,"runId":"run-followup","previewId":preview_id,"previewDigest":digest,"confirm":consent});
            format!("run-annotate 1 followup confirm {}", kiana_json::stringify_native(&request))
        };
        assert!(execute_work(session, &confirm(preview_digest, false)).await.is_err());
        let forged = serde_json::json!({"feedbackId":feedback_id,"runId":"run-followup","previewId":"unregistered","previewDigest":preview_digest,"confirm":true});
        assert!(execute_work(session, &format!("run-annotate 1 followup confirm {}", kiana_json::stringify_native(&forged))).await.is_err());
        assert!(execute_work(session, &confirm("changed", true)).await.is_err());
        let saved = execute_work(session, &confirm(preview_digest, true)).await.unwrap();
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved["evidence"]["runId"], "run-followup");
        assert_eq!(saved["evidence"]["userConfirmed"], true);
        let mut later_again = self::request(1, "another run");
        later_again.run_id = RunId::new("run-later");
        store.begin_run(WorkRecord::new(later_again.clone(), session_id.clone(), None, None, 5)).await.unwrap();
        let later_again_result = WorkResult::failure(&later_again, "unused", 5, 6);
        store.finish(&session_id, &later_again_result).await.unwrap();
        let retried = execute_work(session, &confirm(preview_digest, true)).await.unwrap();
        let retried: serde_json::Value = serde_json::from_str(&retried).unwrap();
        assert_eq!(retried["historical"], true);
        assert_eq!(retried["evidence"]["runId"], "run-followup");
        let overview = execute_work(session, "rework-brief 1 usage").await.unwrap();
        assert!(overview.contains("run-followup"));
        assert!(!overview.contains("rework_completed"));
        harness.cleanup();
    })
    .await;
}

// Replays the persisted state left by a crash after the control commit, without a model.
#[tokio::test]
async fn usage_feedback_retry_finishes_committed_request_without_reapplying_it() {
    use kiana_session::subagent::result::sha256_json;
    use kiana_session::work_d0::WorkUid;
    use kiana_session::work_d0::control::WorkControlChange;
    use kiana_session_core::work_protocol::commands::WorkCommand;

    run(async {
        for migrated in [false, true] {
            for committed in [false, true] {
                let state = tempfile::tempdir().unwrap();
                let harness = create_harness(HarnessOptions {
                    continuity: Some(work_continuity(&state.path().join("continuity"))),
                    ..Default::default()
                }).await;
                let session = &harness.session;
                let session_id = session.session_id();
                let store = session.durable_work_store().unwrap();
                let request = request(1, "make a table");
                store.begin(WorkRecord::new(request.clone(), session_id.clone(), None, None, 1)).await.unwrap();
                let mut result = WorkResult::failure(&request, "unused", 1, 2);
                result.terminal = WorkTerminal::Success { output: None };
                store.finish(&session_id, &result).await.unwrap();
                if migrated {
                    let ledger = kiana_session::work_d0::ledger::DurableWorkLedgerV3::new(store.root(), session_id.clone());
                    let backup = tempfile::tempdir().unwrap();
                    kiana_session::work_d0::migration::adopt_v2_to_v3(
                        &ledger, backup.path(), "usage-feedback-outbox", |_| false,
                    ).await.unwrap();
                }
                let command = |handling: &str| {
                    let payload = serde_json::json!({
                        "runId":"run-1", "kind":"delivery_defect", "expected":"id,name",
                        "actual":"name,id", "handling":handling
                    });
                    format!("run-annotate 1 usage {}", kiana_json::stringify_native(&payload))
                };
                execute_work(session, &command("record_only")).await.unwrap();
                let header = session.work_engine().status(WorkId(1)).await.unwrap();
                let uid = WorkUid::new(header.work_uid.clone()).unwrap();
                let key = sha256_json(&serde_json::json!([session_id, header.work_uid]));
                let path = store.root().join(format!("rework-feedback-{key}.json"));
                let mut file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                let id = file["feedback"][0]["id"].as_str().unwrap().to_owned();
                let operation = format!("usage-feedback:{id}");
                let reason = "实际使用遇到问题（交付缺陷）：预期：id,name；实际：name,id";
                file["feedback"][0]["handling"] = serde_json::json!("request_rework");
                file["feedback"][0]["outcome"]["status"] = serde_json::json!("rework_pending");
                file["feedback"][0]["outcome"]["reworkReason"] = serde_json::json!(reason);
                file["feedback"][0]["pendingRework"] = serde_json::json!({
                    "commandId":operation, "expectedRevision":header.revision, "ownerEpoch":header.owner_epoch
                });
                std::fs::write(&path, kiana_json::stringify_native(&file)).unwrap();
                let engine = session.work_engine();
                let observed = engine.status_uid(&uid).await.unwrap();
                let view = execute_work(session, &command("record_only")).await.unwrap();
                let view: serde_json::Value = serde_json::from_str(&view).unwrap();
                assert_eq!(view["feedback"]["outcome"]["status"], "rework_pending");
                assert_eq!(view["reworkRequested"], false);
                assert_eq!(engine.status(WorkId(1)).await.unwrap().revision, header.revision);
                if committed {
                    engine.apply_control_record(&observed, WorkControlChange {
                        command: WorkCommand::ReviewRequestChange,
                        payload: serde_json::json!({"reason":reason}),
                        actor:"user".into(), at_ms:123, command_id:operation.clone(), submission:None,
                    }).await.unwrap();
                }
                let before = engine.status(WorkId(1)).await.unwrap();
                let reply = execute_work(session, &command("request_rework")).await.unwrap();
                let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
                assert_eq!(reply["duplicate"], true);
                assert_eq!(reply["feedback"]["outcome"]["status"], "rework_requested");
                let after = engine.status(WorkId(1)).await.unwrap();
                if committed {
                    assert_eq!(reply["feedback"]["outcome"]["reworkRequestedAtMs"], 123);
                    assert_eq!(after.revision, before.revision);
                } else {
                    assert!(after.revision > before.revision);
                }
                assert_eq!(after.control.last_change.unwrap().command_id, operation);

                // Recreate the cut after history was written but before the pending
                // feedback file was acknowledged. A second retry must not append twice.
                std::fs::write(&path, kiana_json::stringify_native(&file)).unwrap();
                execute_work(session, &command("request_rework")).await.unwrap();
                let count = session.session_manager().get_branch(None).into_iter().filter(|entry| {
                    matches!(entry, kiana_session_core::session_manager::SessionEntry::Custom(custom)
                        if custom.custom_type == "kiana.work.rework_requested"
                            && custom.data.as_ref().and_then(|value| value["commandId"].as_str()) == Some(operation.as_str()))
                }).count();
                assert_eq!(count, 1);

                // A sibling branch must not create a second history entry or
                // import the other branch's entry into the active branch.
                std::fs::write(&path, kiana_json::stringify_native(&file)).unwrap();
                session.with_session_manager_mut(|manager| manager.reset_leaf());
                execute_work(session, &command("request_rework")).await.unwrap();
                let entries = session.session_manager().get_entries();
                let total = entries.iter().filter(|entry| {
                    matches!(entry, kiana_session_core::session_manager::SessionEntry::Custom(custom)
                        if custom.custom_type == "kiana.work.rework_requested"
                            && custom.data.as_ref().and_then(|value| value["commandId"].as_str()) == Some(operation.as_str()))
                }).count();
                assert_eq!(total, 1);
                assert!(session.session_manager().get_branch(None).is_empty());

                // If another control action superseded the pending request, retry must
                // stop instead of overwriting the newer reason.
                std::fs::write(&path, kiana_json::stringify_native(&file)).unwrap();
                engine.rework(WorkId(1), Some("新的人工意见".into())).await.unwrap();
                let newer = engine.status(WorkId(1)).await.unwrap();
                assert!(execute_work(session, &command("request_rework")).await.is_err());
                let after_retry = engine.status(WorkId(1)).await.unwrap();
                assert_eq!(after_retry.revision, newer.revision);
                assert_eq!(after_retry.control.review.reason.as_deref(), Some("新的人工意见"));
                harness.cleanup();
            }
        }
    }).await;
}

// Local command flow uses constructed Work results and invokes no model.
#[tokio::test]
async fn sample_save_requires_matching_preview_and_exposes_shared_unverified_source() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let session_id = session.session_id();
        let store = session.durable_work_store().unwrap();
        for id in [1, 2] {
            let request = request(id, "make a table");
            store
                .begin(WorkRecord::new(
                    request.clone(),
                    session_id.clone(),
                    None,
                    None,
                    id as u64,
                ))
                .await
                .unwrap();
            let mut result = WorkResult::failure(&request, "unused", 1, 2);
            result.terminal = WorkTerminal::Success { output: None };
            store.finish(&session_id, &result).await.unwrap();
        }
        let draft = serde_json::json!({
            "name":"例表", "columns":["id","name"], "expectedOrder":["id","name"],
            "fictionalData":[{"id":"虚构1","name":"虚构客户"}],
            "sourceRunId":"run-1", "sourceDeliveryVersion":"用户标签"
        });
        let preview_command = |work: i64, value: &serde_json::Value| {
            format!(
                "run-annotate {work} sample preview {}",
                kiana_json::stringify_native(value)
            )
        };
        let mut foreign = draft.clone();
        foreign["sourceRunId"] = serde_json::json!("run-2");
        assert!(
            execute_work(session, &preview_command(1, &foreign))
                .await
                .is_err()
        );
        let preview = execute_work(session, &preview_command(1, &draft))
            .await
            .unwrap();
        let preview: serde_json::Value = serde_json::from_str(&preview).unwrap();
        assert_eq!(preview["draft"], draft);
        assert_eq!(preview["sourceRunKnownAtPreview"], true);
        assert_eq!(preview["sourceVersionVerified"], false);
        assert_eq!(preview["sharedWithinSession"], true);
        let preview_id = preview["previewId"].as_str().unwrap().to_owned();
        let save_command = |work: i64, value: &serde_json::Value, consent: bool, id: &str| {
            let request = serde_json::json!({"sample":value, "consent":consent, "previewId":id});
            format!(
                "run-annotate {work} sample save {}",
                kiana_json::stringify_native(&request)
            )
        };
        let mut changed = draft.clone();
        changed["expectedOrder"] = serde_json::json!(["name", "id"]);
        assert!(
            execute_work(session, &save_command(1, &changed, true, &preview_id))
                .await
                .is_err()
        );
        assert!(
            execute_work(session, &save_command(1, &draft, false, &preview_id))
                .await
                .is_err()
        );
        assert!(
            execute_work(session, &save_command(2, &draft, true, &preview_id))
                .await
                .is_err()
        );
        assert!(
            execute_work(session, &save_command(1, &draft, true, "missing"))
                .await
                .is_err()
        );
        let saved = execute_work(session, &save_command(1, &draft, true, &preview_id))
            .await
            .unwrap();
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved["sourceRunKnownAtSave"], true);
        assert!(
            preview["sourceRunResultDigest"]
                .as_str()
                .is_some_and(|value| value.len() == 64)
        );
        assert_eq!(
            saved["sourceRunResultDigestAtSave"],
            preview["sourceRunResultDigest"]
        );
        assert_eq!(
            saved["workRevisionAtSave"],
            preview["workRevisionAtPreview"]
        );
        assert_eq!(saved["sourceVersionVerified"], false);
        assert_eq!(saved["sharedWithinSession"], true);
        let retry = execute_work(session, &save_command(1, &draft, true, &preview_id))
            .await
            .unwrap();
        let retry: serde_json::Value = serde_json::from_str(&retry).unwrap();
        assert_eq!(retry["id"], saved["id"]);
        let stale_preview = execute_work(session, &preview_command(1, &draft))
            .await
            .unwrap();
        let stale_preview: serde_json::Value = serde_json::from_str(&stale_preview).unwrap();
        let stale_id = stale_preview["previewId"].as_str().unwrap();
        session
            .work_engine()
            .rework(WorkId(1), Some("新要求".into()))
            .await
            .unwrap();
        assert!(
            execute_work(session, &save_command(1, &draft, true, stale_id))
                .await
                .is_err()
        );
        let shared = execute_work(session, "rework-brief 2 samples")
            .await
            .unwrap();
        let shared: serde_json::Value = serde_json::from_str(&shared).unwrap();
        assert_eq!(shared["samples"].as_array().unwrap().len(), 1);
        assert_eq!(shared["samples"][0]["id"], saved["id"]);
        let id = saved["id"].as_str().unwrap();
        let candidate = serde_json::json!({"columns":["id","name"], "rows":[]});
        let retest = format!(
            "run-annotate 2 sample retest {id} {}",
            kiana_json::stringify_native(&candidate)
        );
        let retest = execute_work(session, &retest).await.unwrap();
        let retest: serde_json::Value = serde_json::from_str(&retest).unwrap();
        assert_eq!(retest["passed"], true);
        harness.cleanup();
    })
    .await;
}
