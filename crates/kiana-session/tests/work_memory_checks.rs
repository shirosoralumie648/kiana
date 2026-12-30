//! #362：具体 Work 只引用与当前验收条件、逻辑工作目录和验收版本匹配的已审核检查。

use crate::common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use common::*;
use kiana_agent_core::types::AgentToolResult;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{TextContent, UserContentBlock};
use kiana_config::settings::{ConfigPaths, SettingsManager};
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryScope, MemoryService, MemoryStore, MemoryType,
    ScopePaths, WriteBatch, WriteSource,
};
use kiana_session::agent_session::PromptOptions;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::memory_wiring::MemoryWiringOptions;
use kiana_session::panel_commands::execute_work;
use kiana_session::receipt::{ReceiptContext, ReceiptSigner, WorkReceiptScope};
use kiana_session::subagent::WorkStore as _;
use kiana_session::subagent::isolation::IsolationBackend;
use kiana_session::subagent::result::{
    ReceiptAccumulator, ReceiptStatus, SubagentStreamChunk, sha256_json,
};
use kiana_session::subagent::work::WorkIsolation;
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkEvidence, WorkId,
    WorkMode, WorkRecord, WorkRecovery, WorkRequest, WorkResult, WorkTerminal, WorkUsage,
    WorkVerdict,
};
use serde_json::json;

fn work_continuity(state_dir: &Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn work_settings(state: &Path, cwd: &Path) -> SettingsManager {
    let agent_dir = state.join("agent");
    SettingsManager::create_with_config_paths(
        &cwd.to_string_lossy(),
        &agent_dir.to_string_lossy(),
        Default::default(),
        &ConfigPaths {
            system_dir: state.join("system"),
            managed_settings: state.join("managed.json"),
            enterprise_settings: state.join("enterprise.json"),
            user_settings: agent_dir.join("settings.json"),
        },
    )
}

fn request(work_id: WorkId, workdir: &Path) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id,
        run_id: RunId::new(format!("run-memory-{}", work_id.0)),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: "produce artifact".to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::RequirePassed,
        acceptance_criteria: vec!["file:artifact.txt exists".to_string()],
        workdir: Some(workdir.display().to_string()),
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

fn success_result(request: &WorkRequest, evidence: Vec<WorkEvidence>) -> WorkResult {
    WorkResult {
        protocol: request.protocol,
        execution: None,
        work_id: request.work_id,
        run_id: Some(request.run_id.clone()),
        terminal: WorkTerminal::Success { output: None },
        usage: WorkUsage::default(),
        acceptance: None,
        evidence,
        receipt_scopes: Vec::new(),
        session_file: None,
        isolation: None,
        review_gate: None,
        started_at_ms: 1,
        finished_at_ms: 2,
    }
}

fn verified_evidence(path: &str) -> WorkEvidence {
    let arguments = json!({ "path": path });
    let output = json!("file contents");
    WorkEvidence {
        seq: 1,
        tool: "read".to_string(),
        tool_call_id: Some("call-1".to_string()),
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

fn shell_evidence(command: &str, text: &str) -> Vec<WorkEvidence> {
    let mut receipts = ReceiptAccumulator::new();
    let result = AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            text: text.to_owned(),
            ..Default::default()
        })],
        details: serde_json::Value::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    };
    receipts.observe_tool_started_with_origin(
        "tests".into(),
        "bash".into(),
        &json!({ "command": command }),
        true,
    );
    receipts.observe(&SubagentStreamChunk::ToolCallFinished {
        tool_call_id: "tests".into(),
        output: json!(result),
        status: ReceiptStatus::Succeeded,
    });
    receipts.receipts().iter().map(WorkEvidence::from).collect()
}

fn sign_result(harness: &Harness, result: &mut WorkResult, uid: &str, workdir: &Path) {
    let Some(last_seq) = result.evidence.last().map(|receipt| receipt.seq) else {
        return;
    };
    let signer = ReceiptSigner::load_or_create(&harness.settings_manager.agent_dir())
        .expect("receipt signer");
    let mut context = ReceiptContext::for_session(&harness.session.session_id(), "child", workdir);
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
        last_seq,
        context,
    });
}

fn init_git_repo(path: &Path, file: &str) {
    std::fs::write(path.join(file), "artifact").expect("artifact");
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-q"]);
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "fixture"]);
}

fn seed_old_check(paths: &ScopePaths, hex: char, command: &str, source: &str) {
    let name = format!("work-memory-candidate:{}", hex.to_string().repeat(64));
    let body = format!(
        "Reviewed Work\n\nSummary reference: Previously verified project check · {command}\nSource references:\n{source}"
    );
    let mut draft = MemoryEntryDraft::new(&name, "Reviewed check", MemoryType::Reference, body);
    draft.source_key = Some(name);
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
        .apply(WriteBatch::new().add(draft), WriteSource::Approval)
        .unwrap();
}

async fn accept_work(
    harness: &Harness,
    criteria: Vec<String>,
    logical_workdir: &Path,
    result_workdir: &Path,
    isolation: Option<&Path>,
    evidence: Vec<WorkEvidence>,
) -> (WorkId, String) {
    let created = harness
        .session
        .create_work("produce artifact", criteria.clone())
        .await
        .unwrap();
    let mut request = request(created.work_id, logical_workdir);
    request.acceptance_criteria = criteria;
    let store = harness.session.durable_work_store().unwrap();
    let session_id = harness.session.session_id();
    let mut run = WorkRecord::new(request.clone(), session_id.clone(), None, None, 1);
    run.worker_session_ids = vec!["child".into()];
    store.begin_run(run).await.unwrap();
    let mut result = success_result(&request, evidence);
    if let Some(path) = isolation {
        result.isolation = Some(WorkIsolation {
            path: path.to_string_lossy().into_owned(),
            backend: IsolationBackend::GitWorktree,
            retained: true,
            retain_error: None,
            delta: None,
            delta_error: None,
        });
    }
    sign_result(harness, &mut result, &created.work_uid, result_workdir);
    store.finish(&session_id, &result).await.unwrap();
    let decision = harness.session.verify_work(created.work_id).await.unwrap();
    assert_eq!(decision.verdict, WorkVerdict::Accepted, "{decision:?}");
    (created.work_id, decision.workspace_revision.unwrap())
}

#[tokio::test]
async fn work_pm_checks_match_current_criteria_workdir_and_revision() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let checkout = state.path().join("checkout");
        let worktree = state.path().join("isolated");
        std::fs::create_dir(&checkout).unwrap();
        init_git_repo(&checkout, "original.txt");
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(&checkout)
                .args(["worktree", "add", "-q", "--detach"])
                .arg(&worktree)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(worktree.join("isolated.txt"), "written in worktree").unwrap();

        let memory = ScopePaths::at_root(MemoryScope::Project, state.path().join("project-memory"));
        seed_old_check(&memory, 'b', "cargo test", "old-source");
        seed_old_check(&memory, 'c', "pytest -q", "old-pytest");
        let harness = create_harness(HarnessOptions {
            memory: Some(MemoryWiringOptions {
                enabled: true,
                root: Some(memory.root.clone()),
                ..Default::default()
            }),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            settings_manager: Some(work_settings(state.path(), &checkout)),
            ..Default::default()
        })
        .await;
        harness.session.settings_manager().set_project_trusted(true);
        let criteria = vec![
            "file:isolated.txt exists".to_owned(),
            "tests_passed:cargo test".to_owned(),
        ];
        let passing = "running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        let (work_id, revision) = accept_work(
            &harness,
            criteria,
            &checkout,
            &worktree,
            Some(&worktree),
            shell_evidence("cargo test", passing),
        )
        .await;
        assert!(revision.contains("+dirty:"));

        let engine = harness.session.work_engine();
        engine.focus(work_id).await.unwrap();
        let header = engine.status(work_id).await.unwrap();
        let candidate = header.control.candidates.values().next().unwrap();
        let id = candidate.candidate_id.clone();
        execute_work(&harness.session, &format!("memory approve {id} confirm"))
            .await
            .unwrap();
        let store = MemoryStore::open(memory, MemoryConfig::default()).unwrap();
        let learned = store.list_entries().unwrap();
        let contextual: Vec<_> = learned
            .iter()
            .filter(|entry| entry.body.contains("Work context:"))
            .collect();
        assert_eq!(contextual.len(), 1);
        let body = &contextual[0].body;
        let logical = std::fs::canonicalize(&checkout).unwrap();
        assert!(
            body.contains(&format!(
                "Work context:\nworkdir: {}\nworkspace revision: {revision}",
                logical.display()
            )),
            "{body}"
        );
        assert!(!body.contains(&worktree.display().to_string()), "{body}");
        assert!(!body.contains("metadata"), "{body}");

        let seen = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(
            (0..32)
                .map(|_| {
                    let seen = seen.clone();
                    FauxResponseStep::message_factory(move |input| {
                        let seen = seen.clone();
                        async move {
                            let request = common::json_text(&input.context).unwrap_or_default();
                            seen.lock().unwrap().push(request);
                            faux_assistant_message("ok", Default::default())
                        }
                    })
                })
                .collect(),
        );
        let request_for = |prompt: &str| -> String {
            let requests = seen.lock().unwrap();
            requests
                .iter()
                .rev()
                .find(|request| {
                    request.contains(prompt) && request.contains("Work Mode (Master PM)")
                })
                .cloned()
                .unwrap_or_else(|| panic!("missing PM request for {prompt}"))
        };
        let reviewed_block = |request: &str| -> String {
            let start = request
                .find("<reviewed_project_checks")
                .unwrap_or_else(|| panic!("missing reviewed checks in {request}"));
            let tail = &request[start..];
            let end = tail
                .find("</reviewed_project_checks>")
                .unwrap_or_else(|| panic!("missing reviewed checks end in {request}"));
            tail[..end + "</reviewed_project_checks>".len()].to_owned()
        };

        engine.focus(work_id).await.unwrap();
        harness
            .session
            .prompt("check current work".into(), PromptOptions::default())
            .await
            .unwrap();
        let current = request_for("check current work");
        let current_block = reviewed_block(&current);
        assert!(current_block.contains("cargo test"), "{current_block}");
        assert!(current_block.contains("Sources:"), "{current_block}");
        assert!(current_block.contains("source_refs"), "{current_block}");
        assert!(!current_block.contains("old-source"), "{current_block}");
        assert!(!current_block.contains("pytest -q"), "{current_block}");

        engine.open_pm_home().unwrap();
        harness
            .session
            .prompt("check home".into(), PromptOptions::default())
            .await
            .unwrap();
        let home = request_for("check home");
        let home_block = reviewed_block(&home);
        assert!(home_block.contains("cargo test"), "{home_block}");
        assert!(home_block.contains("pytest -q"), "{home_block}");

        let (manual_work, manual_revision) = accept_work(
            &harness,
            vec!["file:isolated.txt exists".to_owned()],
            &checkout,
            &worktree,
            Some(&worktree),
            vec![verified_evidence("isolated.txt")],
        )
        .await;
        assert_eq!(manual_revision, revision);
        engine.focus(manual_work).await.unwrap();
        harness
            .session
            .prompt("check manual work".into(), PromptOptions::default())
            .await
            .unwrap();
        let manual = request_for("check manual work");
        assert!(!manual.contains("reviewed_project_checks"), "{manual}");

        std::fs::write(worktree.join("isolated.txt"), "changed after acceptance").unwrap();
        let (changed_work, changed_revision) = accept_work(
            &harness,
            vec!["tests_passed:cargo test".to_owned()],
            &checkout,
            &worktree,
            Some(&worktree),
            shell_evidence("cargo test", passing),
        )
        .await;
        assert_ne!(changed_revision, revision);
        engine.focus(changed_work).await.unwrap();
        harness
            .session
            .prompt("check changed revision".into(), PromptOptions::default())
            .await
            .unwrap();
        let changed = request_for("check changed revision");
        assert!(!changed.contains("reviewed_project_checks"), "{changed}");

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_pm_checks_isolate_seven_works_and_skip_manual_review() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let checkout = state.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        init_git_repo(&checkout, "artifact.txt");
        let memory = ScopePaths::at_root(MemoryScope::Project, state.path().join("project-memory"));
        let harness = create_harness(HarnessOptions {
            memory: Some(MemoryWiringOptions {
                enabled: true,
                root: Some(memory.root.clone()),
                ..Default::default()
            }),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            settings_manager: Some(work_settings(state.path(), &checkout)),
            ..Default::default()
        })
        .await;
        harness.session.settings_manager().set_project_trusted(true);
        let passing = "running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        let commands: Vec<String> = (0..7).map(|i| format!("cargo test --bin b{i}")).collect();
        let mut works = Vec::new();
        // Approve in a shuffled order; rendered checks must follow each Work's criteria.
        for index in [3usize, 0, 6, 1, 5, 2, 4] {
            let command = &commands[index];
            let (work_id, _) = accept_work(
                &harness,
                vec![format!("tests_passed:{command}")],
                &checkout,
                &checkout,
                None,
                shell_evidence(command, passing),
            )
            .await;
            let engine = harness.session.work_engine();
            engine.focus(work_id).await.unwrap();
            let header = engine.status(work_id).await.unwrap();
            let candidate = header.control.candidates.values().next().unwrap();
            let id = candidate.candidate_id.clone();
            execute_work(&harness.session, &format!("memory approve {id} confirm"))
                .await
                .unwrap();
            works.push((index, work_id));
        }
        let (manual_work, _) = accept_work(
            &harness,
            vec!["file:artifact.txt exists".to_owned()],
            &checkout,
            &checkout,
            None,
            vec![verified_evidence("artifact.txt")],
        )
        .await;

        let seen = Arc::new(Mutex::new(Vec::new()));
        harness.set_responses(
            (0..64)
                .map(|_| {
                    let seen = seen.clone();
                    FauxResponseStep::message_factory(move |input| {
                        let seen = seen.clone();
                        async move {
                            let request = common::json_text(&input.context).unwrap_or_default();
                            seen.lock().unwrap().push(request);
                            faux_assistant_message("ok", Default::default())
                        }
                    })
                })
                .collect(),
        );
        let request_for = |prompt: &str| -> String {
            let requests = seen.lock().unwrap();
            requests
                .iter()
                .rev()
                .find(|request| {
                    request.contains(prompt) && request.contains("Work Mode (Master PM)")
                })
                .cloned()
                .unwrap_or_else(|| panic!("missing PM request for {prompt}"))
        };
        let engine = harness.session.work_engine();
        for (index, work_id) in works {
            engine.focus(work_id).await.unwrap();
            let prompt = format!("check work {index}");
            harness
                .session
                .prompt(prompt.clone().into(), PromptOptions::default())
                .await
                .unwrap();
            let request = request_for(&prompt);
            let start = request.find("<reviewed_project_checks").unwrap();
            let tail = &request[start..];
            let end = tail.find("</reviewed_project_checks>").unwrap();
            let block = &tail[..end];
            assert!(
                block.contains(commands[index].as_str()),
                "{index}: {block}"
            );
            for (other, command) in commands.iter().enumerate() {
                assert!(
                    other == index || !block.contains(command.as_str()),
                    "{index} leaked {other}: {block}"
                );
            }
        }
        engine.focus(manual_work).await.unwrap();
        harness
            .session
            .prompt("check manual seven".into(), PromptOptions::default())
            .await
            .unwrap();
        let manual = request_for("check manual seven");
        assert!(!manual.contains("reviewed_project_checks"), "{manual}");
        harness.cleanup();
    })
    .await;
}
