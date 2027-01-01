//! Diagnostic only: real local storage and session APIs, no model provider.
use super::*;
use crate::continuity::ContinuityOptions;
use crate::personal_home::portfolio::opinions;
use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
use crate::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkMode, WorkRecord,
    WorkRecovery, WorkRequest, WorkResult, WorkStore, WorkTerminal, WorkUsage,
};
use crate::workspace_home::WorkspaceHome;
use kiana_config::auth::storage::{AuthStorage, auth_data_from_value};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use std::path::Path;
use std::sync::Arc;

async fn open(base: &Path, state: &Path, cwd: &Path) -> (WorkspaceHome, AgentSession) {
    let home = WorkspaceHome::prepare(base, cwd).unwrap();
    let cwd_text = cwd.to_str().unwrap().to_owned();
    let manager = home.open(&cwd_text).unwrap();
    let auth = AuthStorage::in_memory(auth_data_from_value(serde_json::json!({})));
    let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(auth)),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_text),
        agent_dir: Some(state.join("agent").to_str().unwrap().to_owned()),
        session_manager: Some(manager),
        settings_manager: Some(
            SettingsManager::in_memory_isolated(cwd.to_path_buf(), state.join("agent")).unwrap(),
        ),
        model_runtime: Some(runtime),
        skip_default_model_discovery: true,
        continuity: Some(ContinuityOptions {
            execution: false,
            checkpoints: false,
            background: false,
            ..ContinuityOptions::new(state.join("continuity"))
        }),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    session.work_engine().open_pm_home().unwrap();
    (home, session)
}

fn recorded_edit(
    session: &AgentSession,
    project: &Path,
    uid: &str,
    request: &WorkRequest,
) -> (
    Vec<crate::subagent::WorkEvidence>,
    Vec<crate::receipt::WorkReceiptScope>,
) {
    use crate::subagent::result::{ReceiptAccumulator, ReceiptStatus};
    let signer =
        crate::receipt::ReceiptSigner::load_or_create(&session.settings_manager().agent_dir())
            .unwrap();
    let mut context =
        crate::receipt::ReceiptContext::for_session(&session.session_id(), "worker", project);
    context.bind_work(uid, request.work_id.0, &request.run_id.0);
    let mut calls = ReceiptAccumulator::new();
    calls.observe_tool_started_with_origin(
        "edit-1".into(),
        "edit".into(),
        &serde_json::json!({"path":"report.txt"}),
        true,
    );
    let patch = "--- report.txt\n+++ report.txt\n@@ -1,1 +1,1 @@\n-before\n+after\n";
    calls.finish_tool(
        "edit-1",
        &serde_json::json!({"details":{"patch":patch}}),
        ReceiptStatus::Succeeded,
        None,
        Some((&signer, &context)),
    );
    (
        calls
            .receipts()
            .iter()
            .map(crate::subagent::WorkEvidence::from)
            .collect(),
        calls.scopes,
    )
}

fn local_request(
    ticket: &Ticket,
    work_id: WorkId,
    project: &Path,
    policy: WorkAcceptancePolicy,
) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id,
        run_id: RunId::new(ticket.reserved_run_id.clone().unwrap()),
        plan_id: None,
        profile: "general-purpose".into(),
        prompt: ticket.objective.clone(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: policy,
        acceptance_criteria: ticket.acceptance_criteria.clone(),
        workdir: Some(project.to_string_lossy().into_owned()),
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

#[tokio::test(flavor = "current_thread")]
async fn real_work_reply_survives_reopen_and_rejects_wrong_receipt() {
    tokio::task::LocalSet::new().run_until(async {
        let state = tempfile::tempdir().unwrap();
        let project_dir = tempfile::tempdir().unwrap();
        let base = crate::workspace_home::root(state.path(), None);
        let project = project_dir.path().canonicalize().unwrap();
        let (home, session) = open(&base, state.path(), &project).await;
        link(&base, &project, "fixture").unwrap();
        let checks = vec!["file:report.txt exists".to_owned()];
        let id = enqueue(&base, "fixture", "复用现有字段", checks.clone()).unwrap();
        let opinion_id = uuid::Uuid::new_v4().to_string();
        let claimed = update(&base, |portfolio| {
            let ticket = portfolio.tickets.iter_mut().find(|ticket| ticket.id == id).unwrap();
            let goal_id = uuid::Uuid::new_v4().to_string();
            ticket.objective_item = Some(opinions::Item { id: goal_id.clone(), text: ticket.objective.clone() });
            ticket.check_items = opinions::items(&ticket.acceptance_criteria);
            ticket.opinions.push(opinions::Opinion { id: opinion_id.clone(), item_id: goal_id,
                before: "添加迁移".into(), after: Some(ticket.objective.clone()), note: "不要创建迁移".into() });
            begin_run(ticket);
            let claimed = ticket.clone();
            portfolio.version = opinions::VERSION;
            Ok(claimed)
        }).unwrap();
        let header = session.work_engine().create("复用现有字段", checks.clone()).await.unwrap();
        let request = local_request(&claimed,header.work_id,project_dir.path(),WorkAcceptancePolicy::ReportOnly);
        let store = session.durable_work_store().unwrap();
        store.begin_run(WorkRecord::new(request.clone(), session.session_id(), None, None, 1)).await.unwrap();
        let raw = format!("固定合成答复：尚未决定。\nopinion-report: [{{\"id\":\"{opinion_id}\",\"decision\":\"pending\"}}]");
        let (evidence, receipt_scopes) = recorded_edit(&session, project_dir.path(), &header.work_uid, &request);
        let result = WorkResult { protocol: request.protocol, execution: None, work_id: request.work_id,
            run_id: Some(request.run_id.clone()), terminal: WorkTerminal::Success { output: Some(serde_json::json!(raw)) },
            usage: WorkUsage::default(), acceptance: None, evidence, receipt_scopes,
            session_file: None, isolation: None, review_gate: None, started_at_ms: 1, finished_at_ms: 2 };
        store.finish(&session.session_id(), &result).await.unwrap();
        let work = session.work_engine().status(header.work_id).await.unwrap();
        assert_eq!(work.state, WorkLifecycle::Submitted);
        check_signed_changes(&session,&base,&project,&work);
        let summary = receipt(&session, &work, &claimed, None);
        check_migrated_run(&session,&work,&summary);
        #[cfg(unix)]
        check_write_history(&session,&base,&project,&work);
        record(&base, &claimed, State::NeedsReview, Some(summary)).unwrap();
        save(&session, &claimed, &work, &raw);
        drop(store);
        session.dispose();
        drop(session);
        drop(home);

        let (reopened_home, reopened) = open(&base, state.path(), &project).await;
        let reply = project_handoff_reply(&reopened, &id).await.unwrap();
        assert_eq!(reply.text, raw);
        let (ticket_state,lifecycle,answer) = ProjectReply::for_result(&reopened,&id).await.unwrap();
        assert_eq!(ticket_state, State::NeedsReview);
        assert_eq!(lifecycle,WorkLifecycle::Submitted);
        assert_eq!(answer.text,raw);
        let reloaded = projection::snapshot(&base).unwrap();
        assert_eq!(reloaded.version, opinions::VERSION);
        assert_eq!(reloaded.tickets[0].opinions[0].id, opinion_id);
        assert!(project_reply(&reopened, &id).await.is_err());
        reject_mismatches(&base,&reopened,&id).await;
        let other = tempfile::tempdir().unwrap();
        let (_other_home, other_session) = open(&base, state.path(), other.path()).await;
        assert!(project_handoff_reply(&other_session, &id).await.is_err());
        assert!(terminal_handoff(&other_session,&id).await.is_err());
        other_session.dispose();
        reopened.dispose();
        drop(reopened);
        drop(reopened_home);
        check_independent_desk(&base,state.path(),&project,&id,&raw).await;
    }).await;
}

async fn check_independent_desk(base: &Path, state: &Path, project: &Path, id: &str, raw: &str) {
    let desk = crate::personal_home::prepare_desk(base).unwrap();
    let (_desk_home, personal) = open(base, state, &desk).await;
    let journal = crate::workspace_home::directory(base, project)
        .unwrap()
        .join("session.jsonl");
    let previous = std::fs::read(&journal).unwrap();
    std::fs::write(project.join("report.txt"), "later change").unwrap();
    assert!(DeskConfirmation::review(&personal, id).await.is_err());
    let handoff = terminal_handoff(&personal, id).await.unwrap();
    assert_eq!(handoff.state, State::NeedsReview);
    assert_eq!(handoff.reply.unwrap().text, raw);
    assert_eq!(handoff.changes.len(), 1);
    assert_eq!(handoff.changes[0].lines, Some((1, 1)));
    assert!(
        handoff.changes[0]
            .patch
            .as_ref()
            .unwrap()
            .contains("-before\n+after")
    );
    assert_eq!(std::fs::read(&journal).unwrap(), previous);
    assert!(project_handoff_reply(&personal, id).await.is_err());
    assert!(ProjectReply::for_result(&personal, id).await.is_err());
    update(base, |portfolio| {
        portfolio.tickets[0].receipt.as_mut().unwrap().run_id = Some("other-run".into());
        Ok(())
    })
    .unwrap();
    assert!(terminal_handoff(&personal, id).await.is_err());
    personal.dispose();
}

async fn reject_mismatches(base: &Path, reopened: &AgentSession, id: &str) {
    let original_ticket = projection::snapshot(base).unwrap().tickets[0].clone();
    let original = original_ticket.receipt.clone().unwrap();
    for field in ["workId", "workUid", "runId", "revision"] {
        update(base, |portfolio| {
            let current = portfolio.tickets[0].receipt.as_mut().unwrap();
            *current = original.clone();
            match field {
                "workId" => current.work_id += 1,
                "workUid" => current.work_uid = "other-work".into(),
                "runId" => current.run_id = Some("other-run".into()),
                "revision" => current.progress.as_mut().unwrap().revision += 1,
                _ => unreachable!(),
            }
            Ok(())
        })
        .unwrap();
        assert!(
            project_handoff_reply(reopened, id).await.is_err(),
            "{field}"
        );
    }
    for field in ["objective", "criteria", "binding"] {
        update(base, |portfolio| {
            let ticket = &mut portfolio.tickets[0];
            *ticket = original_ticket.clone();
            match field {
                "objective" => {
                    ticket.objective = "其他目标".into();
                    ticket.objective_item.as_mut().unwrap().text = ticket.objective.clone();
                }
                "criteria" => {
                    ticket.acceptance_criteria[0] = "file:other.txt exists".into();
                    ticket.check_items[0].text = ticket.acceptance_criteria[0].clone();
                }
                "binding" => ticket.binding = "other-binding".into(),
                _ => unreachable!(),
            }
            Ok(())
        })
        .unwrap();
        assert!(
            project_handoff_reply(reopened, id).await.is_err(),
            "{field}"
        );
    }
    update(base, |portfolio| {
        portfolio.tickets[0] = original_ticket.clone();
        Ok(())
    })
    .unwrap();
}

fn check_signed_changes(session: &AgentSession, base: &Path, project: &Path, work: &WorkHeader) {
    let run = work.tip_run().unwrap();
    let original = run.terminal_result().unwrap();
    let changes = |result: &WorkResult| changes::collect(session, base, project, work, run, result);
    assert_eq!(changes(original).len(), 1);
    for field in ["signature", "run", "origin"] {
        let mut altered = original.clone();
        match field {
            "signature" => {
                altered.evidence[0]
                    .signed_receipt
                    .as_mut()
                    .unwrap()
                    .signature_hex = "00".repeat(64)
            }
            "run" => altered.receipt_scopes[0].context.run_id = Some("other-run".into()),
            "origin" => altered.evidence[0].host_builtin = Some(false),
            _ => unreachable!(),
        }
        assert!(changes(&altered).is_empty(), "{field}");
    }
}

fn check_migrated_run(session: &AgentSession, work: &WorkHeader, receipt: &Receipt) {
    use crate::work_d0::ledger::{
        RunTerminalOutcome, RunTerminalProjection, WorkLedgerV3, WorkLifecycleV3,
    };
    use crate::work_d0::types::{ConversationId, JournalSeq, WorkRevision, WorkUid};
    let owner = session.session_id();
    let uid = WorkUid(work.work_uid.clone());
    let current = WorkLedgerV3 {
        work_uid: uid.clone(),
        owner: ConversationId(owner.clone()),
        detached: false,
        revision: WorkRevision(work.revision),
        lifecycle: WorkLifecycleV3::Submitted,
        active_run: None,
        run_terminal: Some(RunTerminalProjection {
            run_id: work.tip_run().unwrap().run_id.clone(),
            outcome: RunTerminalOutcome::Success,
        }),
        journal_cursor: JournalSeq(1),
        control: work.control.clone(),
    };
    let mut record = WorkEngineRecord {
        uid,
        current: Some(current),
        legacy: Some(work.clone()),
    };
    assert!(projected(&record, &owner, receipt).is_some());
    assert!(confirmation::same_submission(&record));
    record
        .current
        .as_mut()
        .unwrap()
        .run_terminal
        .as_mut()
        .unwrap()
        .outcome = RunTerminalOutcome::Failed;
    assert!(!confirmation::same_submission(&record));
    record
        .current
        .as_mut()
        .unwrap()
        .run_terminal
        .as_mut()
        .unwrap()
        .run_id = RunId::new("newer-run");
    assert!(record.projected_header().is_some());
    assert!(projected(&record, &owner, receipt).is_none());
    record.current.as_mut().unwrap().run_terminal = None;
    assert!(projected(&record, &owner, receipt).is_none());
}

#[cfg(unix)]
fn check_write_history(session: &AgentSession, base: &Path, project: &Path, work: &WorkHeader) {
    use crate::subagent::{
        ReceiptAccumulator, ReceiptStatus, WorkEvidence, write_proof::WriteProof,
    };
    use kiana_tools::write_evidence::WriteEvidence;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    let signer =
        crate::receipt::ReceiptSigner::load_or_create(&session.settings_manager().agent_dir())
            .unwrap();
    let run = work.tip_run().unwrap();
    let mut context =
        crate::receipt::ReceiptContext::for_session(&session.session_id(), "worker", project);
    context.bind_work(&work.work_uid, work.work_id.0, &run.run_id.0);
    let mut accumulator = ReceiptAccumulator::new();
    for (tool, path, output) in [
        (
            "read",
            "inventory.py",
            json!({"content":[{"type":"text","text":"1\tbefore"}],"details":null}),
        ),
        (
            "read",
            "inventory.py",
            json!({"content":[{"type":"text","text":kiana_tools::read::FILE_UNCHANGED_STUB}],"details":null}),
        ),
        ("write", "inventory.py", json!({"details":null})),
        ("write", "new.py", json!({"details":null})),
    ] {
        let call = format!("{tool}-{path}-{}", accumulator.receipts().len());
        let mut args = json!({"path":path});
        if tool == "write" {
            args["content"] = json!("after\n");
        }
        accumulator.observe_tool_started_with_origin(call.clone(), tool.into(), &args, true);
        accumulator.finish_tool(
            &call,
            &output,
            ReceiptStatus::Succeeded,
            None,
            Some((&signer, &context)),
        );
    }
    let mut result = run.terminal_result().unwrap().clone();
    result.evidence = accumulator
        .receipts()
        .iter()
        .map(WorkEvidence::from)
        .collect();
    result.receipt_scopes = accumulator.scopes.clone();
    let changes = |result: &WorkResult| changes::collect(session, base, project, work, run, result);
    assert!(changes(&result).iter().all(|item| item.lines.is_none()));
    let proofs = accumulator
        .receipts()
        .iter()
        .filter(|item| item.tool == "write")
        .enumerate()
        .map(|(index, original)| {
            let effect = WriteEvidence {
                before_sha: (index == 0).then(|| sha256_hex(b"before\n")),
                after_sha: sha256_hex(b"after\n"),
            };
            WriteProof::capture(&signer, &context, original, &effect).unwrap()
        })
        .collect();
    session
        .with_session_manager_mut(|manager| writes::append(base, manager, proofs))
        .unwrap();
    let rows = changes(&result);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].lines, Some((1, 1)));
    assert!(rows[0].patch.as_ref().unwrap().contains("-before\n+after"));
    assert_eq!(rows[1].lines, Some((1, 0)));
    let mut altered = result.clone();
    altered.evidence.remove(0);
    assert!(changes(&altered)[0].lines.is_none());
    let mut path_mismatch = result.clone();
    path_mismatch.evidence[0].arguments = Some(json!({"path":"other.py"}));
    assert!(changes(&path_mismatch)[0].patch.is_none());
    let local = crate::workspace_home::directory(base, project)
        .unwrap()
        .join("handoff-writes.v1.json");
    let bytes = std::fs::read_to_string(&local).unwrap();
    assert!(
        !bytes.contains("inventory.py") && !bytes.contains("before") && !bytes.contains("after")
    );
    let original: serde_json::Value = serde_json::from_str(&bytes).unwrap();
    for key in ["version", "signature", "create", "session"] {
        let mut value = original.clone();
        match key {
            "version" => value["version"] = json!(2),
            "signature" => value["proofs"][0]["receipt"]["signature_hex"] = json!("00".repeat(64)),
            "create" => value["proofs"][0]["created"] = json!(true),
            "session" => value["session"] = json!("another"),
            _ => unreachable!(),
        }
        std::fs::write(&local, kiana_json::stringify_native(&value)).unwrap();
        assert!(changes(&result)[0].patch.is_none(), "{key}");
    }
    std::fs::write(&local, bytes).unwrap();
    std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(changes(&result)[0].lines.is_none());
    std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o600)).unwrap();
    writes::retire(local.parent().unwrap()).unwrap();
    assert!(!local.exists());
}

mod confirmation_tests;
