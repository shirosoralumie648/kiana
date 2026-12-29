//! Integration checks for the actual permissioned shell, checkpoint replay,
//! terminal publication and the independent Work verification gate.

use super::{common, pm, recorded_fleet};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::{WorkVerdict, work_store::WorkLifecycle};
use kiana_session::work_d0::WorkUid;
use kiana_session::workflow::{GateDecision, Outcome, WorkflowDefinition, WorkflowStatus};
use serde_json::json;

const DEFINITION: &str = r#"
schema_version: 1
id: verify
entry: mandatory
nodes:
  - id: mandatory
    type: loop
    max_iterations: 1
    body:
      - {id: required, type: command, argv: [python3, -B, -m, unittest, check]}
    until: state.exit_code == 0
    on_exhausted: failed
    next: approve
  - {id: approve, type: human_gate, end: passed}
"#;

async fn scenario(case: &str, expected: WorkVerdict) {
    let state = tempfile::tempdir().unwrap();
    let harness = common::create_harness(common::HarnessOptions {
        continuity: Some(ContinuityOptions::new(state.path())),
        ..Default::default()
    })
    .await;
    let root = harness.temp_dir.path();
    let make_check = |pass: bool| {
        std::fs::write(root.join("check.py"),format!(
            "import unittest\nclass Check(unittest.TestCase):\n    def test_discount(self):\n        self.assertEqual(9, {})\n",
            if pass { 9 } else { 10 }
        )).unwrap();
    };
    let failed_check = matches!(case, "failure" | "failure_auto");
    make_check(!failed_check);
    if case != "no_git" {
        for args in [
            vec!["init", "-q"],
            vec!["add", "check.py"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            let output = std::process::Command::new("git")
                .current_dir(root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output.stderr);
        }
    }
    let session = &harness.session;
    session.set_permission_mode(PermissionMode::Workspace);
    // This isolated headless harness accepts the prompt for its own Python fixture.
    session.set_auto_approve_ask(true);
    session.set_permission_rules(vec![PermissionRule::tool("bash", RuleDecision::Allow)]);
    let engine = session.work_engine();
    let (fleet, _) = recorded_fleet(&engine, &harness);
    engine.open_pm_home().unwrap();
    let work = engine
        .create(
            "Check the release",
            vec!["tests_passed:python3 -B -m unittest check".into()],
        )
        .await
        .unwrap();
    let uid = WorkUid(work.work_uid.clone());
    engine.focus(work.work_id).await.unwrap();
    if failed_check {
        pm::ask(&harness, "record a testable assumption", vec![pm::call("edit_workbench", json!({
            "op":"upsert_item","kind":"hypothesis","id":"H1","summary":"we expect green",
            "falsification":"required regression fails", "refute_on_failure":"python3 -B -m unittest check",
        }))]).await;
        let (_, notes) = session.pm_workbench().await.unwrap();
        assert!(notes.contains("we expect green"), "{notes}");
    }
    let definition = if case == "masked" {
        DEFINITION.replace(
            "      - {id: required,",
            "      - {id: precondition, type: command, argv: [python3, -B, -c, 'raise SystemExit(1)'], next: required}\n      - {id: required,",
        )
    } else {
        DEFINITION.to_string()
    };
    let id = "verify-1";
    let start = engine
        .start_interactive_workflow(
            &fleet,
            WorkflowDefinition::from_yaml(&definition).unwrap(),
            id,
            json!({}),
            Some(1.0),
        )
        .await
        .unwrap();
    let status = engine.advance_workflow(&start).await.unwrap();
    if failed_check {
        assert!(
            matches!(
                status,
                WorkflowStatus::Finished {
                    outcome: Outcome::Failed,
                    ..
                }
            ),
            "{status:?}"
        );
    } else {
        assert!(
            matches!(status, WorkflowStatus::AwaitingHuman(_)),
            "{status:?}"
        );
        assert!(
            engine
                .status_uid(&uid)
                .await
                .unwrap()
                .legacy
                .unwrap()
                .runs
                .is_empty()
        );
        drop(start);
        let resumed = engine.attach_workflow(&fleet, id).unwrap();
        if case == "rewind" {
            resumed
                .decide_gate_async(GateDecision::ReturnTo {
                    node_id: "mandatory".into(),
                    comment: "Run on the corrected tree".into(),
                })
                .await
                .unwrap();
            make_check(false);
            let status = engine.advance_workflow(&resumed).await.unwrap();
            assert!(
                matches!(
                    status,
                    WorkflowStatus::Finished {
                        outcome: Outcome::Failed,
                        ..
                    }
                ),
                "{status:?}"
            );
        } else {
            resumed
                .decide_gate_async(GateDecision::Approve { output: None })
                .await
                .unwrap();
            engine.open_pm_home().unwrap();
            let status = engine.advance_workflow(&resumed).await.unwrap();
            assert!(
                matches!(
                    status,
                    WorkflowStatus::Finished {
                        outcome: Outcome::Passed,
                        ..
                    }
                ),
                "{status:?}"
            );
            engine.focus(work.work_id).await.unwrap();
        }
    }
    let before = engine.status_uid(&uid).await.unwrap().legacy.unwrap();
    assert_eq!(before.state, WorkLifecycle::Open);
    assert_eq!(before.runs.len(), 1);
    let run = before.tip_run().unwrap();
    assert_eq!(run.run_id.0, id);
    let result = run.terminal_result().unwrap();
    if case == "masked" {
        assert_eq!(result.evidence.len(), 2);
        assert_eq!(result.evidence[0].status, "failed");
        assert_eq!(result.terminal.status(), "failed");
    } else {
        assert_eq!(result.evidence.len(), 1);
    }
    let check = result.evidence.last().unwrap();
    assert!(check.signed_receipt.is_some());
    assert_eq!(
        check.status,
        if failed_check || case == "rewind" {
            "failed"
        } else {
            "succeeded"
        }
    );
    let reopened = engine.attach_workflow(&fleet, id).unwrap();
    engine.advance_workflow(&reopened).await.unwrap();
    assert_eq!(
        engine
            .status_uid(&uid)
            .await
            .unwrap()
            .legacy
            .unwrap()
            .revision,
        before.revision
    );
    if matches!(case, "stale" | "success" | "no_git") {
        let receipt = kiana_session::work_ops::work_evidence_id(id, check.seq);
        let (_, board) = session.pm_workbench().await.unwrap();
        assert!(board.contains(&receipt));
        pm::ask(
            &harness,
            "link this result",
            vec![
                pm::call(
                    "peek_artifact",
                    json!({"receipt_id":receipt,"offset":0,"limit":220}),
                ),
                pm::call(
                    "edit_workbench",
                    json!({"op":"link_pointer","id":"F1","receipt_id":receipt}),
                ),
            ],
        )
        .await;
        let peeks = pm::results(&harness, "peek_artifact");
        let updates = pm::results(&harness, "edit_workbench");
        assert_eq!(updates[0].0, case == "no_git", "{updates:?}");
        assert_eq!(peeks[0].0, case == "no_git", "{peeks:?}");
        let (_, board) = session.pm_workbench().await.unwrap();
        assert_eq!(board.contains("[OBSERVED]"), case != "no_git", "{board}");
        if case != "no_git" {
            assert!(peeks[0].1.contains("Ran 1 test"), "{peeks:?}");
        }
    }
    if case == "stale" {
        make_check(false);
        let (_, board) = session.pm_workbench().await.unwrap();
        assert!(
            board.contains("[EVICTED_STALE]") && !board.contains("[OBSERVED]"),
            "{board}"
        );
        pm::ask(
            &harness,
            "delegate based on old test",
            vec![pm::call(
                "task",
                json!({
                    "description":"review","acceptance_criteria":["tests_passed:python3 -B -m unittest check"],"prompt":"rely on [[F1]]"
                }),
            )],
        )
        .await;
        assert!(
            pm::results(&harness, "task")[0]
                .1
                .contains("missing, stale or refuted")
        );
    }
    session.submit_work(work.work_id).await.unwrap();
    if case == "check_existing" {
        engine.open_pm_home().unwrap();
        pm::ask(
            &harness,
            "Verify the existing submission without running it again.",
            vec![
                pm::call(
                    "verify_submission",
                    json!({"work_id":work.work_id.0,"run_id":"obsolete"}),
                ),
                pm::call(
                    "verify_submission",
                    json!({"work_id":work.work_id.0,"run_id":id}),
                ),
            ],
        )
        .await;
        let checks = pm::results(&harness, "verify_submission");
        assert_eq!(checks.len(), 2, "{checks:?}");
        assert!(checks[0].0 && !checks[1].0, "{checks:?}");
        let verified = engine.status_uid(&uid).await.unwrap().legacy.unwrap();
        assert_eq!(verified.state, WorkLifecycle::Accepted);
        assert_eq!(verified.runs.len(), 1);
        assert!(engine.on_pm_home());
    } else if case == "failure_auto" {
        let decision = session
            .verify_work_run(work.work_id, &run.run_id)
            .await
            .unwrap();
        assert_eq!(decision.verdict, expected, "{decision:?}");
    } else {
        let observed = engine.status_uid(&uid).await.unwrap();
        let proof = engine.verify_record(&observed, &[], 10000).await.unwrap();
        assert_eq!(proof.verdict, expected, "{proof:?}, {check:?}");
    }
    if failed_check {
        let (_, board) = session.pm_workbench().await.unwrap();
        assert!(
            board.contains("[VERIFIER_REFUTATION]") && !board.contains("we expect green"),
            "{board}"
        );
    }
    harness.cleanup();
}

#[tokio::test]
async fn pm_verifies_an_existing_submission_without_rerunning_it() {
    common::run(scenario("check_existing", WorkVerdict::Accepted)).await;
}

#[tokio::test]
async fn a_successful_workflow_must_prove_tests_on_the_same_checkout() {
    common::run(async {
        Box::pin(scenario("success", WorkVerdict::Accepted)).await;
        Box::pin(scenario("stale", WorkVerdict::Rejected)).await;
        Box::pin(scenario("no_git", WorkVerdict::Unverified)).await;
    })
    .await;
}

#[tokio::test]
async fn failed_or_rewound_loop_commands_cannot_reuse_the_prior_pass() {
    common::run(async {
        scenario("failure", WorkVerdict::Rejected).await;
        scenario("rewind", WorkVerdict::Rejected).await;
    })
    .await;
}

#[tokio::test]
async fn a_later_unrelated_command_cannot_mask_a_failed_workflow_precondition() {
    common::run(scenario("masked", WorkVerdict::Rejected)).await;
}

#[tokio::test]
async fn automatic_submission_also_retires_a_falsified_assumption() {
    common::run(scenario("failure_auto", WorkVerdict::Rejected)).await;
}
