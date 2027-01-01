//! A real project journal, signed local edit and independent desk session.
use super::*;
use crate::acceptance::{AcceptanceContext, evaluate_acceptance};
use crate::subagent::{WorkAcceptance, WorkVerdict};
use serde_json::json;

fn start_checkout(project: &Path) {
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .current_dir(project)
                .args([
                    "-c",
                    "user.name=Tester",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false"
                ])
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    std::fs::write(project.join("report.txt"), "before\n").unwrap();
    git(&["add", "report.txt"]);
    git(&["commit", "-qm", "baseline"]);
}

async fn submit(base: &Path, state: &Path, project: &Path) -> String {
    let (_home, session) = open(base, state, project).await;
    link(base, project, "fixture").unwrap();
    let prompt = "检查报告，别加无关功能";
    let mut proposal = plan::Proposal::parse(
        json!({
            "project":"fixture", "objective":"检查报告", "deliverable":"报告",
            "out_of_scope":["不提交代码"],"acceptanceCriteria":["file:report.txt exists"]
        }),
        prompt,
    )
    .unwrap();
    proposal
        .attach_quote(capture(1, "entry", prompt, "").unwrap())
        .unwrap();
    let id = proposal
        .queue(
            base,
            &DeskView {
                scope: projection::desk_scope(base, "fixture"),
                facts: false,
                topic: None,
                review: false,
            },
        )
        .unwrap();
    enqueue_after(
        base,
        "fixture",
        "后续检查",
        vec!["file:report.txt exists".into()],
        vec![id.clone()],
    )
    .unwrap();
    let claimed = update(base, |portfolio| {
        let ticket = &mut portfolio.tickets[0];
        begin_run(ticket);
        Ok(ticket.clone())
    })
    .unwrap();
    let (constraints, prohibitions) = ticket_contract(&claimed, None);
    assert_eq!(prohibitions, ["别加无关功能"]);
    let header = session
        .create_pm_work_with_contract(
            claimed.objective.clone(),
            claimed.acceptance_criteria.clone(),
            constraints,
            prohibitions,
        )
        .await
        .unwrap();
    let request = local_request(
        &claimed,
        header.work_id,
        project,
        WorkAcceptancePolicy::RequirePassed,
    );
    let store = session.durable_work_store().unwrap();
    let mut run = WorkRecord::new(request.clone(), session.session_id(), None, None, 1);
    run.worker_session_ids.push("worker".into());
    store.begin_run(run).await.unwrap();
    std::fs::write(project.join("report.txt"), "after\n").unwrap();
    let (evidence, receipt_scopes) = recorded_edit(&session, project, &header.work_uid, &request);
    let report = evaluate_acceptance(
        &request.acceptance_criteria,
        &AcceptanceContext::new(project, &[]),
    );
    let result = WorkResult {
        protocol: request.protocol,
        execution: Some(WorkExecutionEvidence::Completed),
        work_id: request.work_id,
        run_id: Some(request.run_id.clone()),
        terminal: WorkTerminal::Success {
            output: Some(json!("已检查报告")),
        },
        usage: WorkUsage {
            tool_calls: 1,
            ..Default::default()
        },
        acceptance: Some(WorkAcceptance {
            policy: request.acceptance_policy,
            report,
        }),
        evidence,
        receipt_scopes,
        session_file: None,
        isolation: None,
        review_gate: None,
        started_at_ms: 1,
        finished_at_ms: 2,
    };
    check_required_evidence(&result);
    store.finish(&session.session_id(), &result).await.unwrap();
    let decision = session
        .verify_work_run(header.work_id, &request.run_id)
        .await
        .unwrap();
    assert_eq!(decision.verdict, WorkVerdict::Unverified);
    assert_eq!(decision.evidence_verified, 1);
    let work = session.work_engine().status(header.work_id).await.unwrap();
    assert_eq!(work.state, WorkLifecycle::Submitted);
    let mut summary = receipt(&session, &work, &claimed, None);
    let progress = summary.progress.as_mut().unwrap();
    progress.workspace_revision = decision.workspace_revision;
    progress.prohibitions = decision.prohibitions;
    record(base, &claimed, State::NeedsReview, Some(summary)).unwrap();
    assert!(DeskConfirmation::review(&session, &id).await.is_err());
    session.dispose();
    id
}

#[test]
fn only_legacy_or_explicitly_shared_requests_can_confirm_in_the_original_project() {
    use crate::subagent::IsolationMode::{CowClone, Shared, Worktree};
    use confirmation::original_checkout;

    let project = Path::new("gallery");
    assert!(original_checkout(None, None, project));
    for mode in [None, Some(Shared)] {
        assert!(original_checkout(mode, Some("gallery"), project));
        assert!(!original_checkout(mode, Some("elsewhere"), project));
    }
    assert!(!original_checkout(Some(Shared), None, project));
    for mode in [Worktree, CowClone] {
        assert!(!original_checkout(Some(mode), Some("gallery"), project));
        assert!(!original_checkout(Some(mode), None, project));
    }
}

fn check_required_evidence(result: &WorkResult) {
    use crate::subagent::ReviewGateSummary;
    assert!(confirmation::complete_evidence(result));
    let mut altered = result.clone();
    altered.usage.tool_calls += 1;
    assert!(!confirmation::complete_evidence(&altered));
    for gate in [
        ReviewGateSummary {
            warnings: vec!["需复核".into()],
            ..Default::default()
        },
        ReviewGateSummary {
            errors: vec!["不通过".into()],
            ..Default::default()
        },
        ReviewGateSummary {
            requires_confirmation: true,
            ..Default::default()
        },
    ] {
        let mut altered = result.clone();
        altered.review_gate = Some(gate);
        assert!(!confirmation::complete_evidence(&altered));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_confirmation_is_bound_to_the_review_and_never_unlocks_dependents() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let project_dir = tempfile::tempdir().unwrap();
            let base = crate::workspace_home::root(state.path(), None);
            let project = project_dir.path().canonicalize().unwrap();
            start_checkout(&project);
            let id = submit(&base, state.path(), &project).await;
            let desk = crate::personal_home::prepare_desk(&base).unwrap();
            let (_home, personal) = open(&base, state.path(), &desk).await;
            let journal = crate::workspace_home::directory(&base, &project)
                .unwrap()
                .join("session.jsonl");
            let previous = std::fs::read(&journal).unwrap();
            let follower = watch_before_confirmation(&base, &id);
            let preview = DeskConfirmation::review(&personal, &id).await.unwrap();
            assert!(
                preview.text().contains("别加无关功能") && preview.text().contains("项目仍未验收")
            );
            assert!(!preview.text().contains("不提交代码"));
            for field in [
                "检查报告，别加无关功能",
                "1. 通过 · file:report.txt exists",
                "文件改动\nreport.txt",
            ] {
                assert!(preview.text().contains(field), "{field}");
            }
            let file = project.join("report.txt");
            std::fs::write(&file, "unrelated change\n").unwrap();
            assert!(preview.confirm(&personal).await.is_err());
            std::fs::write(&file, "after\n").unwrap();
            let preview = DeskConfirmation::review(&personal, &id).await.unwrap();
            update(&base, |portfolio| {
                portfolio.tickets[0].updated_at_ms += 1;
                Ok(())
            })
            .unwrap();
            assert!(preview.confirm(&personal).await.is_err());
            let mut original = projection::snapshot(&base).unwrap();
            assert_eq!(original.tickets[0].state, State::NeedsReview);
            assert!(activity::can_review(&original, &original.tickets[0]));
            original
                .consumed_offers
                .as_mut()
                .unwrap()
                .insert(id.clone());
            assert!(!activity::can_review(&original, &original.tickets[0]));
            original.consumed_offers.as_mut().unwrap().remove(&id);
            original.tickets[0].origin[0].excerpt = Some("部分原文".into());
            assert!(!activity::can_review(&original, &original.tickets[0]));
            original.tickets[0].origin[0].excerpt = None;
            original.tickets[0].objective = (0..33).map(|n| format!("要求{n}。")).collect();
            assert!(!activity::can_review(&original, &original.tickets[0]));
            let preview = DeskConfirmation::review(&personal, &id).await.unwrap();
            preview.clone().confirm(&personal).await.unwrap();
            assert!(preview.confirm(&personal).await.is_err());
            let mut saved = projection::snapshot(&base).unwrap();
            let ticket = &saved.tickets[0];
            assert_eq!(saved.version, plan::SCOPE_VERSION);
            assert_eq!(ticket.state, State::AcceptedManual);
            assert!(
                ticket.delivery(&saved).contains("由你确认")
                    && !ticket.delivery(&saved).contains("待核对")
            );
            assert_eq!(ticket.receipt, original.tickets[0].receipt);
            assert_eq!(
                dependencies::waiting_for(&saved, &saved.tickets[1]),
                vec![id.clone()]
            );
            assert_waiting_after_refresh(&base, &id, &follower);
            let rows = json!(coverage::for_ticket(&saved, ticket));
            assert!(
                rows.as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["status"] == "user_confirmed")
            );
            assert!(
                !rows
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["status"] == "verified" || row["status"] == "manual")
            );
            let history = json!(saved.activity.get(&id).unwrap());
            assert_eq!(
                history["deskConfirmation"]["reason"],
                "user_reviewed_exclusions"
            );
            assert!(
                history["reports"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|r| r["read"] == true)
            );
            let result = terminal_handoff(&personal, &id).await.unwrap();
            assert_eq!(result.state, State::AcceptedManual);
            assert_eq!(result.lifecycle, WorkLifecycle::Submitted);
            assert_eq!(std::fs::read(journal).unwrap(), previous);
            assert!(project_reply(&personal, &id).await.is_err());
            saved.version = 12;
            assert!(!activity::valid(&saved));
            saved.version = plan::SCOPE_VERSION;
            saved.tickets[0].receipt.as_mut().unwrap().run_id = Some("different-run".into());
            assert!(!activity::valid(&saved));
            personal.dispose();
        })
        .await;
}

#[test]
fn old_reserved_status_survives_upgrade_without_fabricating_a_confirmation() {
    let state = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let base = state.path();
    link(base, project.path(), "fixture").unwrap();
    let id = enqueue(
        base,
        "fixture",
        "历史检查",
        vec!["file:known.txt exists".to_owned()],
    )
    .unwrap();
    update(base, |state| {
        state.version = 12;
        state.tickets[0].state = State::AcceptedManual;
        Ok(())
    })
    .unwrap();
    update(base, |state| {
        state.version = plan::SCOPE_VERSION;
        Ok(())
    })
    .unwrap();
    let saved = projection::snapshot(base).unwrap();
    assert_eq!(saved.tickets[0].state, State::AcceptedManual);
    assert!(
        saved.tickets[0]
            .delivery(&saved)
            .contains("旧的人工收下记录")
    );
    assert!(!saved.tickets[0].desk_confirmed(&saved));
    let reason = waiting::explain(
        &saved,
        std::slice::from_ref(&id),
        false,
        waiting::View::List,
    );
    assert!(reason.contains("人工记录无法核实") && !reason.contains("由你"));
    let activity = json!(saved.activity.get(&id).unwrap());
    assert_eq!(activity["legacyManual"], true);
    assert!(activity["deskConfirmation"].is_null());
}

fn assert_waiting_after_refresh(base: &Path, id: &str, follower: &str) {
    for (english, expected) in [
        (false, "由你在个人工作台收下，项目尚未验收"),
        (
            true,
            "You accepted this on your desk. Project acceptance is still pending.",
        ),
    ] {
        let snapshot = projection::overview(base, english).unwrap();
        let row = snapshot["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == follower)
            .unwrap();
        assert_eq!(row["waitingFor"], json!([id]));
        assert!(row["takeHint"].is_null());
        let text = row["waitingDetails"].as_str().unwrap();
        assert!(text.contains(expected) && !text.contains(id));
        let brief = desk_summary(base, Some(follower), english).unwrap();
        let watches = watch_command(base, &["watches"], english).unwrap();
        for report in [brief, watches] {
            assert!(report.contains(&format!("{id} · {expected}")));
            assert!(report.contains("/work portfolio") && !report.contains("kiana work take"));
        }
    }
    assert!(poll_ticket_unlocks(base, None).unwrap().is_empty());
    assert!(DispatchCard::existing(base, follower, None).is_err());
    assert!(review_ticket_unlock(base, follower, "stale").is_err());
}

fn watch_before_confirmation(base: &Path, id: &str) -> String {
    let follower = projection::snapshot(base).unwrap().tickets[1].id.clone();
    watch_ticket(base, &follower, true).unwrap();
    let before = projection::overview(base, false).unwrap();
    assert!(
        !ticket_watch_command(base, &["watches"])
            .unwrap()
            .contains("由你")
    );
    assert_eq!(
        before["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap()["canReviewDelivery"],
        true
    );
    follower
}
