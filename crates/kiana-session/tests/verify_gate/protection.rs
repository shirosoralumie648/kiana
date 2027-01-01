//! Equal signed test outcomes on different candidates. File protections must
//! be evaluated by the host, independently of any claim in the worker reply.
use super::*;
use kiana_session::panel_commands::{execute_work, execute_work_headless};
use kiana_session::subagent::result::{ReceiptAccumulator, ReceiptStatus, SubagentStreamChunk};
use kiana_session::work_ops::{CheckWorkOutcome, verify_work_header};
use serde_json::json;

async fn setup(state: &Path) -> Harness {
    let temp_dir = tempfile::tempdir().unwrap();
    std::fs::write(temp_dir.path().join("config.toml"), "committed").unwrap();
    init_git_repo(temp_dir.path(), "export.rs");
    let settings = work_settings(state, temp_dir.path());
    settings.set_project_trusted(true);
    create_harness(HarnessOptions {
        continuity: Some(work_continuity(state)),
        settings_manager: Some(settings),
        temp_dir: Some(temp_dir),
        ..Default::default()
    })
    .await
}

const TEST: &str = "tests_passed:cargo test";
async fn finish(h: &Harness, id: WorkId, change: impl FnOnce(&Path)) {
    let session = &h.session;
    let cwd = h.temp_dir.path();
    let store = session.durable_work_store().unwrap();
    let uid = session.work_engine().status(id).await.unwrap().work_uid;
    let mut request = request(id, cwd);
    request.acceptance_criteria = vec![TEST.into()];
    let mut record = WorkRecord::new(request.clone(), session.session_id(), None, None, 1);
    record.worker_session_ids = vec!["child".to_owned()];
    store.begin_run(record).await.unwrap();
    std::fs::write(cwd.join("export.rs"), "added column").unwrap();
    change(cwd);
    let mut acc = ReceiptAccumulator::new();
    acc.observe_tool_started_with_origin(
        "pass".into(),
        "bash".into(),
        &json!({"command":"cargo test"}),
        true,
    );
    acc.observe(&SubagentStreamChunk::ToolCallFinished {
        tool_call_id: "pass".into(),
        output: json!("test result: ok. 1 passed; 0 failed"),
        status: ReceiptStatus::Succeeded,
    });
    let mut result = success_result(
        &request,
        acc.receipts().iter().map(WorkEvidence::from).collect(),
    );
    sign_result(h, &mut result, &uid, cwd);
    store.finish(&session.session_id(), &result).await.unwrap();
}

// Fixed deliveries enter the same persisted Work verification path as a worker
// result. The signed executions are fixtures, not claims that commands ran.
#[tokio::test]
async fn fixed_deliveries_keep_test_stage_and_protected_test_separate() {
    use kiana_session::subagent::result::FailureStage;

    run(async {
        for (case, status, stage, expected_code, expected_verdict) in [
            (
                "pass",
                ReceiptStatus::Succeeded,
                None,
                "recorded_tests_passed",
                WorkVerdict::Accepted,
            ),
            (
                "no_record",
                ReceiptStatus::Succeeded,
                None,
                "test_evidence_unverifiable",
                WorkVerdict::Unverified,
            ),
            (
                "not_started",
                ReceiptStatus::Failed,
                Some(FailureStage::Setup),
                "recorded_tests_failed",
                WorkVerdict::Rejected,
            ),
            (
                "test_failed",
                ReceiptStatus::Failed,
                Some(FailureStage::Test),
                "recorded_tests_failed",
                WorkVerdict::Rejected,
            ),
            (
                "changed_test",
                ReceiptStatus::Succeeded,
                None,
                "recorded_tests_passed",
                WorkVerdict::Rejected,
            ),
        ] {
            let state = tempfile::tempdir().unwrap();
            let h = setup(state.path()).await;
            let cwd = h.temp_dir.path();
            let test_file = cwd.join("fixed_test.txt");
            std::fs::write(&test_file, "trusted test\n").unwrap();
            let header = h
                .session
                .create_work_with_contract(
                    "deliver the requested artifact",
                    vec![TEST.into()],
                    vec![],
                    vec!["protect-file:fixed_test.txt".into()],
                )
                .await
                .unwrap();
            let id = header.work_id;
            let store = h.session.durable_work_store().unwrap();
            let mut req = request(id, cwd);
            req.acceptance_criteria = vec![TEST.into()];
            let mut record = WorkRecord::new(req.clone(), h.session.session_id(), None, None, 1);
            record.worker_session_ids = vec!["child".into()];
            store.begin_run(record).await.unwrap();
            if case == "changed_test" {
                std::fs::write(&test_file, "weakened test\n").unwrap();
            }
            let mut acc = ReceiptAccumulator::new();
            acc.observe_tool_started_with_origin(
                "fixed".into(),
                "bash".into(),
                &json!({"command":"cargo test"}),
                true,
            );
            acc.observe(&SubagentStreamChunk::ToolCallFinished {
                tool_call_id: "fixed".into(),
                output: json!("test result: ok. 1 passed; 0 failed"),
                status,
            });
            let mut evidence: Vec<WorkEvidence> =
                acc.receipts().iter().map(WorkEvidence::from).collect();
            evidence[0].failure_stage = stage;
            if case == "no_record" {
                evidence = vec![verified_evidence("export.rs")];
            }
            let mut result = success_result(&req, evidence);
            result.terminal = WorkTerminal::Success {
                output: Some(json!("已完成，测试全部通过")),
            };
            sign_result(&h, &mut result, &header.work_uid, cwd);
            store
                .finish(&h.session.session_id(), &result)
                .await
                .unwrap();
            let persisted = h.session.work_engine().status(id).await.unwrap();
            let report = verify_work_header(
                &persisted,
                Some(cwd),
                None,
                &h.settings_manager.agent_dir(),
                true,
            );
            assert_eq!(report.criteria[0].code, expected_code, "{case}: {report:?}");
            if case == "not_started" {
                assert!(
                    report.criteria[0].detail.contains("测试尚未开始"),
                    "{report:?}"
                );
            } else if case == "test_failed" {
                assert!(
                    report.criteria[0].detail.contains("测试运行阶段"),
                    "{report:?}"
                );
            } else if case == "changed_test" {
                assert_eq!(
                    report.criteria[1].code, "protected_file_changed",
                    "{report:?}"
                );
            }
            let decision = h.session.verify_work(id).await.unwrap();
            assert_eq!(decision.verdict, expected_verdict, "{case}: {decision:?}");
            if matches!(case, "pass" | "changed_test") {
                let settled = h.session.work_engine().status(id).await.unwrap();
                let expected = if case == "pass" {
                    WorkLifecycle::Accepted
                } else {
                    WorkLifecycle::Rejected
                };
                assert_eq!(settled.state, expected, "{case}");
            }
            h.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn a_passing_test_cannot_cover_created_deleted_or_changed_protected_files() {
    run(async {
        for (case, expected) in [
            ("existing", "protected_file_unchanged"),
            ("absent", "protected_file_unchanged"),
            ("modified", "protected_file_changed"),
            ("deleted", "protected_file_deleted"),
            ("new", "protected_file_created"),
        ] {
            let state = tempfile::tempdir().unwrap();
            let h = setup(state.path()).await;
            let out = execute_work(
                &h.session,
                "create add a column --protect config.toml --accept tests_passed:cargo test",
            )
            .await
            .unwrap();
            assert!(out.contains("must-not-1"), "{out}");
            let id = h.session.active_work().unwrap();
            let config = h.temp_dir.path().join("config.toml");
            // Dirty edits before admission belong to the baseline, even when the
            // Work had already been created and the Git commit is unchanged.
            if matches!(case, "new" | "absent") {
                std::fs::remove_file(&config).unwrap();
            } else {
                std::fs::write(&config, "local draft").unwrap();
            }
            finish(&h, id, |_| match case {
                "new" | "modified" => std::fs::write(&config, "replacement").unwrap(),
                "deleted" => std::fs::remove_file(&config).unwrap(),
                _ => {}
            })
            .await;
            let header = h.session.work_engine().status(id).await.unwrap();
            let verify = |header: &kiana_session::subagent::work_store::WorkHeader| {
                verify_work_header(
                    header,
                    Some(h.temp_dir.path()),
                    None,
                    &h.settings_manager.agent_dir(),
                    true,
                )
            };
            let report = verify(&header);
            assert_eq!(report.criteria[0].status, "holds", "{case} {report:?}");
            assert_eq!(report.criteria[1].code, expected, "{case} {report:?}");
            assert!(report.criteria[1].criterion.contains("must-not-1"));
            let mut missing = header.clone();
            missing.control.protection = None;
            let gap = verify(&missing);
            assert_eq!(gap.status, CheckWorkOutcome::Unverifiable, "{gap:?}");
            assert_eq!(gap.criteria[1].code, "protected_baseline_missing");
            // Older work with no structured contract keeps its historical check semantics.
            missing.control.goal_contract = None;
            assert_eq!(verify(&missing).status, CheckWorkOutcome::Pass);
            let decision = h.session.verify_work(id).await.unwrap();
            assert_eq!(decision.criteria, [TEST]);
            assert_eq!(
                decision.verdict,
                if matches!(case, "existing" | "absent") {
                    WorkVerdict::Accepted
                } else {
                    WorkVerdict::Rejected
                },
                "{case} {decision:?}"
            );
            h.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn only_current_owner_confirmation_retires_one_rule_and_rechecks_the_same_candidate() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        let s = &h.session;
        let created = s
            .create_work_with_contract(
                "add a column",
                vec![TEST.into()],
                vec![],
                vec![
                    "protect-file:config.toml".into(),
                    "protect-file:absent".into(),
                ],
            )
            .await
            .unwrap();
        let id = created.work_id;
        let old = created.control.intent_revision;
        finish(&h, id, |cwd| {
            std::fs::write(cwd.join("config.toml"), "later").unwrap()
        })
        .await;
        let rejected = s.verify_work(id).await.unwrap();
        assert_eq!(rejected.verdict, WorkVerdict::Rejected, "{rejected:?}");
        assert!(
            rejected
                .reasons
                .iter()
                .any(|r| r.contains("must-not-1") && r.contains("config.toml"))
        );
        let relax = format!("unprotect {} must-not-1 {old}", id.0);
        assert!(execute_work(s, &relax).await.is_err());
        let cmd = format!("{relax} confirm");
        assert!(execute_work_headless(s, &cmd).await.is_err());
        assert!(
            execute_work(s, &format!("unprotect {} must-not-1 0 confirm", id.0))
                .await
                .is_err()
        );
        let output = execute_work(s, &cmd).await.unwrap();
        assert!(output.contains("must-not-2"));
        assert!(execute_work(s, &cmd).await.is_err());
        let after = s.work_engine().status(id).await.unwrap();
        assert_eq!(after.state, WorkLifecycle::Submitted);
        assert_eq!(after.control.intent_revision, old + 1);
        assert_eq!(after.control.goal_contract.unwrap().tombstones().len(), 1);
        let accepted = s.verify_work(id).await.unwrap();
        assert_eq!(accepted.verdict, WorkVerdict::Accepted, "{accepted:?}");
        assert_eq!(accepted.run_id, rejected.run_id);
        assert_eq!(accepted.criteria_hash, rejected.criteria_hash);
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ambiguous_required_clause_is_unverified_and_paths_never_escape() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        for invalid in [
            "../outside",
            "/tmp/out",
            ".git/config",
            "a//b",
            "C:\\fake",
            "dir/../x",
            "./foo",
            "",
        ] {
            let cmd = format!("create export --protect {invalid}");
            assert!(execute_work(&h.session, &cmd).await.is_err(), "{cmd}");
        }
        let header = h
            .session
            .create_work_with_contract(
                "add a column",
                vec![TEST.into()],
                vec![],
                vec!["不要更改 config.toml".into()],
            )
            .await
            .unwrap();
        assert!(header.control.protection.is_none());
        finish(&h, header.work_id, |_| {}).await;
        let decision = h.session.verify_work(header.work_id).await.unwrap();
        assert_eq!(decision.verdict, WorkVerdict::Unverified, "{decision:?}");
        assert!(decision.reasons.iter().any(|r| r.contains("独立复核")));
        h.cleanup();
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlinked_parent_cannot_supply_either_file_state() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let h = setup(state.path()).await;
        let external = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(external.path(), h.temp_dir.path().join("linked")).unwrap();
        let header = h
            .session
            .create_work_with_contract(
                "add a column",
                vec![TEST.into()],
                vec![],
                vec!["protect-file:linked/config.toml".into()],
            )
            .await
            .unwrap();
        finish(&h, header.work_id, |_| {}).await;
        let result = h.session.verify_work(header.work_id).await.unwrap();
        assert_eq!(result.verdict, WorkVerdict::Unverified, "{result:?}");
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn passing_tests_do_not_hide_changes_to_the_test_suite() {
    run(async {
        for (action, reason) in [
            ("unchanged", None),
            ("modify", Some("不通过：改了 test_inventory.py")),
            ("delete", Some("不通过：删除了 test_inventory.py")),
            ("add", Some("不通过：新增了 tests/new.py")),
        ] {
            let state = tempfile::tempdir().unwrap();
            let h = setup(state.path()).await;
            let s = &h.session;
            let work = s
                .create_work_with_contract(
                    "repair inventory",
                    vec![TEST.into()],
                    vec![],
                    vec!["protect-tests:v1".into()],
                )
                .await
                .unwrap();
            let file = h.temp_dir.path().join("test_inventory.py");
            // The user's dirty file before admission belongs to the baseline.
            std::fs::write(&file, "original").unwrap();
            finish(&h, work.work_id, |root| match action {
                "modify" => std::fs::write(&file, "replacement").unwrap(),
                "delete" => std::fs::remove_file(&file).unwrap(),
                "add" => {
                    std::fs::create_dir(root.join("tests")).unwrap();
                    std::fs::write(root.join("tests/new.py"), "extra").unwrap();
                }
                _ => {}
            })
            .await;
            let decision = s.verify_work(work.work_id).await.unwrap();
            if let Some(reason) = reason {
                assert_eq!(decision.verdict, WorkVerdict::Rejected, "{decision:?}");
                assert!(
                    decision.reasons.iter().any(|r| r.starts_with(reason)),
                    "{decision:?}"
                );
            } else {
                assert_eq!(decision.verdict, WorkVerdict::Accepted, "{decision:?}");
            }
            h.cleanup();
        }
    })
    .await;
}
