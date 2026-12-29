//! A host-checked subjective delivery can be approved from the interactive Work entry.

use super::*;
use kiana_session::acceptance::{AcceptanceContext, AcceptanceStatus, evaluate_acceptance};
use kiana_session::panel_commands::execute_work;
use kiana_session::subagent::work::WorkAcceptance;

#[tokio::test]
async fn confirmation_refuses_a_changed_candidate_then_records_the_reviewed_text() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let cwd = workspace.path();
        init_git_repo(cwd, "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        execute_work(session, "create Draft the greeting --accept run_answered:non_empty --accept manual_review:use a warm tone")
            .await.unwrap();
        let id = WorkId(1);
        let run_id = submit_text(session, id, cwd, &["run_answered:non_empty"]).await;
        let store = session.durable_work_store().unwrap();
        let owner = session.session_id();

        let preview = execute_work(session, "review-delivery 1").await.unwrap();
        assert!(preview.contains("Welcome home. We missed you."), "{preview}");
        assert!(preview.contains("Requires human judgment: manual_review:use a warm tone"), "{preview}");
        let load = || store.load_work(&owner, id);
        let reviewed = load().await.unwrap().unwrap();
        assert_eq!(reviewed.state, WorkLifecycle::Submitted);
        let command = |revision| format!("accept-reviewed 1 {revision} Warm and concise");
        std::fs::write(cwd.join("new-draft.txt"), "new candidate").unwrap();
        assert!(execute_work(session, &command(reviewed.revision))
            .await.unwrap_err().contains("candidate changed"));
        let unchanged = load().await.unwrap().unwrap();
        assert_eq!(unchanged.revision, reviewed.revision);
        assert!(unchanged.control.manual_acceptance_audit.is_none());

        execute_work(session, "review-delivery 1").await.unwrap();
        let updated = load().await.unwrap().unwrap();
        assert!(execute_work(session, &command(reviewed.revision)).await.is_err());
        let decision = execute_work(session, &command(updated.revision)).await.unwrap();
        assert!(decision.contains("accepted by you"));
        let accepted = load().await.unwrap().unwrap();
        assert_eq!(accepted.state, WorkLifecycle::UserAcceptedUnverified);
        assert_eq!(
            accepted.control.acceptance.proof.as_ref().unwrap().verdict,
            WorkVerdict::Unverified,
        );
        let audit = accepted.control.manual_acceptance_audit.unwrap();
        assert_eq!(audit.reason, "Warm and concise");
        assert_eq!(audit.operator, "local-user");
        assert_eq!(audit.key.run_id, run_id.0);
        assert_eq!(audit.unchecked, ["manual_review:use a warm tone"]);
        assert!(!audit.decision_id.is_empty());
        assert!(execute_work(session, &command(updated.revision)).await.is_err());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn legacy_unrecognized_text_does_not_authorize_review() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let cwd = workspace.path();
        init_git_repo(cwd, "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        execute_work(
            session,
            "create Draft --accept run_answered:non_empty --accept manual_review:use a warm tone",
        )
        .await
        .unwrap();
        let store = session.durable_work_store().unwrap();
        let mut historical = session.work_engine().status(WorkId(1)).await.unwrap();
        historical.work_id = store.allocate_work_id(&session.session_id()).await.unwrap();
        historical.work_uid = kiana_session::subagent::work_store::new_work_uid();
        historical.control.manual_review_contract = None;
        let id = historical.work_id;
        store.create_work(historical).await.unwrap();
        submit_text(session, id, cwd, &["run_answered:non_empty"]).await;

        let preview = execute_work(session, &format!("review-delivery {}", id.0))
            .await
            .unwrap();
        assert!(!preview.contains("accept-reviewed"), "{preview}");
        let header = session.work_engine().status(id).await.unwrap();
        assert_eq!(header.state, WorkLifecycle::Submitted);
        assert!(header.control.manual_review_key().is_none());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ignored_file_is_never_a_candidate_for_text_review() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let cwd = workspace.path();
        std::fs::write(cwd.join(".gitignore"), "ignored-draft.txt\n").unwrap();
        init_git_repo(cwd, "artifact.txt");
        let draft = cwd.join("ignored-draft.txt");
        std::fs::write(&draft, "outside the Git fingerprint").unwrap();
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        }).await;
        let session = &harness.session;
        execute_work(
            session,
            "create Draft the greeting --accept run_answered:non_empty --accept file:ignored-draft.txt exists --accept manual_review:use a warm tone",
        ).await.unwrap();
        let id = WorkId(1);
        submit_text(session, id, cwd, &["run_answered:non_empty", "file:ignored-draft.txt exists"]).await;
        let preview = execute_work(session, "review-delivery 1").await.unwrap();
        assert!(!preview.contains("accept-reviewed"), "{preview}");

        let fingerprint = kiana_session::receipt::workspace_fingerprint(cwd).unwrap();
        std::fs::remove_file(draft).unwrap();
        assert_eq!(kiana_session::receipt::workspace_fingerprint(cwd), Some(fingerprint));
        let header = session.work_engine().status(id).await.unwrap();
        let decision = format!("accept-reviewed 1 {} Warm and concise", header.revision);
        assert!(execute_work(session, &decision).await.is_err());
        assert_eq!(session.work_engine().status(id).await.unwrap().state, WorkLifecycle::Submitted);
        harness.cleanup();
    })
    .await;
}

async fn submit_text(
    session: &kiana_session::AgentSession,
    id: WorkId,
    cwd: &Path,
    machine_criteria: &[&str],
) -> RunId {
    let mut request = request(id, cwd);
    request.acceptance_criteria = machine_criteria
        .iter()
        .map(|criterion| (*criterion).into())
        .collect();
    let store = session.durable_work_store().unwrap();
    let owner = session.session_id();
    let answer = serde_json::json!("Welcome home. We missed you.");
    let report = evaluate_acceptance(
        &request.acceptance_criteria,
        &AcceptanceContext::new(cwd, &[]).with_answer(Some(&answer)),
    );
    assert_eq!(report.status, AcceptanceStatus::Passed);
    let run = WorkRecord::new(request.clone(), owner.clone(), None, None, 1);
    store.begin_run(run).await.unwrap();
    let mut result = success_result(&request, vec![]);
    result.terminal = WorkTerminal::Success {
        output: Some(answer),
    };
    result.acceptance = Some(WorkAcceptance {
        policy: WorkAcceptancePolicy::RequirePassed,
        report,
    });
    store.finish(&owner, &result).await.unwrap();
    request.run_id
}
