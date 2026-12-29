use crate::ops_support;

use std::fs;
use std::path::Path;
use std::process::Output;

use kiana_config::trust::manager::ProjectTrustStore;
use kiana_json::js_object::stringify;
use kiana_session::receipt::{ReceiptContext, ReceiptSigner, WorkReceiptScope};
use kiana_session::subagent::result::{sha256_hex, sha256_json};
use kiana_session::subagent::work::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkEvidence, WorkMode,
    WorkRecovery, WorkRequest, WorkResult, WorkStore, WorkTerminal,
};
use kiana_session::subagent::work_store::{DurableWorkStore, WorkLifecycle, WorkRecord};
use kiana_session::work_ops::canonical_lexical_json;
use ops_support::{Workspace, code, json_output, run};
use serde_json::{Value, json};

const SESSION: &str = "slot-3-session";

async fn record(
    store: &DurableWorkStore,
    workspace: &Workspace,
    criterion: &str,
    evidence: bool,
    state: Option<WorkLifecycle>,
) -> i64 {
    let work_id = store.allocate_work_id(SESSION).await.unwrap();
    let request = WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id,
        run_id: RunId::new(format!("run-{}", work_id.0)),
        plan_id: None,
        profile: "general-purpose".to_owned(),
        prompt: "Write a report with token=fixture-secret-value".to_owned(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::ReportOnly,
        acceptance_criteria: vec![criterion.to_owned()],
        workdir: Some(workspace.cwd.display().to_string()),
        isolation: None,
        depth: 1,
        max_turns: None,
        token_budget: None,
        timeout_seconds: None,
        max_calls: None,
        read_only: false,
        resumable: false,
        profile_hash: None,
    };
    store
        .begin(WorkRecord::new(request.clone(), SESSION, None, None, 100))
        .await
        .unwrap();
    let mut result = WorkResult::failure(&request, "fixture", 100, 200);
    result.terminal = WorkTerminal::Success { output: None };
    if evidence {
        let arguments = json!({"command": "cargo test", "password": "raw-password-marker"});
        let output = json!("test result: ok. 1 passed; 0 failed; 0 ignored");
        result.evidence.push(WorkEvidence {
            seq: 1,
            tool: "bash".to_owned(),
            tool_call_id: Some("call-1".into()),
            args_sha256: sha256_json(&arguments),
            output_sha256: sha256_json(&output),
            arguments: Some(arguments),
            output: Some(output),
            args_artifact: None,
            output_artifact: None,
            status: "succeeded".to_owned(),
            failure_stage: None,
            host_builtin: Some(true),
            signed_receipt: None,
        });
        let signer = ReceiptSigner::load_or_create(&workspace.agent).unwrap();
        let context = receipt_context(store, &request, &workspace.cwd).await;
        sign_evidence(&mut result, &signer, context);
    }
    store.finish(SESSION, &result).await.unwrap();
    if let Some(state) = state {
        store
            .set_work_state(SESSION, work_id, &[], state)
            .await
            .unwrap();
    }
    work_id.0
}

async fn receipt_context(
    store: &DurableWorkStore,
    request: &WorkRequest,
    workdir: &Path,
) -> ReceiptContext {
    let uid = store.work_uid(SESSION, request.work_id).await.unwrap();
    let mut context = ReceiptContext::for_session(SESSION, "worker-session", workdir);
    context.bind_work(&uid, request.work_id.0, &request.run_id.0);
    context
}

fn sign_evidence(result: &mut WorkResult, signer: &ReceiptSigner, context: ReceiptContext) {
    let evidence = &mut result.evidence[0];
    evidence.signed_receipt = Some(signer.sign(&evidence.binding(&context)));
    result.receipt_scopes.push(WorkReceiptScope {
        first_seq: 1,
        last_seq: 1,
        context,
    });
}

fn invoke(workspace: &Workspace, args: &[&str]) -> Output {
    run(workspace
        .command()
        .env("KIANA_CONTINUITY_DIR", workspace.root().join("continuity"))
        .args(args))
}

fn ledger_files(root: &Path) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(ledger_files(&path));
        } else {
            files.push((
                path.display().to_string(),
                fs::read(&path).unwrap(),
                fs::metadata(path).unwrap().modified().unwrap(),
            ));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn signed_workspace() -> Workspace {
    let workspace = Workspace::new();
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "baseline",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&workspace.cwd)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    workspace
}

#[tokio::test]
async fn work_cli_projects_native_v3_and_verifies_adopted_receipts_offline() {
    use kiana_session::work_d0::ledger::{
        DurableWorkLedgerV3, LedgerChange, LedgerRequest, RunTerminalOutcome, RunTerminalProjection,
    };
    use kiana_session::work_d0::migration::adopt_v2_to_v3;
    use kiana_session::work_d0::{ConversationId, WorkRevision, WorkUid};

    let workspace = signed_workspace();
    let root = workspace.root().join("continuity/work");
    let store = DurableWorkStore::new(&root);
    fs::write(workspace.cwd.join("report.md"), "report").unwrap();
    let legacy = record(&store, &workspace, "file:report.md", true, None).await;
    let ledger = DurableWorkLedgerV3::new(&root, SESSION);
    adopt_v2_to_v3(
        &ledger,
        &workspace.root().join("backup"),
        "offline-adoption",
        |_| false,
    )
    .await
    .unwrap();
    let uid = WorkUid("native-v3-work".into());
    let owner = ConversationId(SESSION.into());
    let request = |revision| LedgerRequest {
        work_uid: uid.clone(),
        caller: owner.clone(),
        expected: WorkRevision(revision),
    };
    let run_id = RunId::new("native-v3-run");
    for (revision, change) in [
        (
            0,
            LedgerChange::CreateWork {
                request: request(0),
                owner: owner.clone(),
                detached: false,
            },
        ),
        (
            1,
            LedgerChange::BeginTopLevelRun {
                request: request(1),
                run_id: run_id.clone(),
            },
        ),
        (
            2,
            LedgerChange::FinishTopLevelRun {
                request: request(2),
                terminal: RunTerminalProjection {
                    run_id,
                    outcome: RunTerminalOutcome::Success,
                },
            },
        ),
    ] {
        ledger
            .commit_async(WorkRevision(revision), change)
            .await
            .unwrap();
    }
    drop(ledger);
    drop(store);
    let before = ledger_files(&root);
    let list = invoke(
        &workspace,
        &[
            "work",
            "list",
            "--session",
            SESSION,
            "--state",
            "submitted",
            "--json",
        ],
    );
    code(&list, 0);
    let works = json_output(&list);
    assert_eq!(works["works"].as_array().unwrap().len(), 2);
    assert_eq!(works["works"][0]["workId"], legacy);
    assert_eq!(works["works"][1]["workUid"], uid.0);
    let shown = invoke(
        &workspace,
        &["work", "show", &uid.0, "--session", SESSION, "--json"],
    );
    code(&shown, 0);
    let shown = json_output(&shown);
    assert!(shown["workId"].is_null());
    assert_eq!(shown["runs"][0]["runId"], "native-v3-run");
    assert_eq!(shown["runs"][0]["result"]["status"], "success");
    let check = |id| {
        invoke(
            &workspace,
            &["work", "check", id, "--session", SESSION, "--ci"],
        )
    };
    let legacy_id = legacy.to_string();
    let verified = check(&legacy_id);
    code(&verified, 0);
    assert_eq!(json_output(&verified)["verification"]["verified"], true);
    let unverified = check(&uid.0);
    code(&unverified, 2);
    assert_eq!(
        json_output(&unverified)["failures"][0]["code"],
        "no_evidence"
    );
    assert_eq!(ledger_files(&root), before);
}

#[tokio::test]
async fn work_reads_checks_and_audits_an_actual_ledger() {
    let workspace = signed_workspace();
    let help = invoke(&workspace, &["work", "--help"]);
    code(&help, 0);
    assert!(String::from_utf8_lossy(&help.stdout).contains("check <id-or-uid>"));
    let directory = workspace.root().join("continuity/work");
    let store = DurableWorkStore::new(&directory);
    fs::write(workspace.cwd.join("report.md"), "report").unwrap();
    let ids = [
        record(&store, &workspace, "file:report.md", true, None).await,
        record(&store, &workspace, "file:report.md", false, None).await,
        record(&store, &workspace, "file:missing.md", true, None).await,
        record(&store, &workspace, "file:../escape", true, None).await,
        record(
            &store,
            &workspace,
            "file:report.md",
            true,
            Some(WorkLifecycle::NeedsManualReconciliation),
        )
        .await,
        record(&store, &workspace, "tests_passed:cargo test", true, None).await,
    ];
    drop(store);
    let before = ledger_files(&directory);
    let transcript = workspace.root().join("main.jsonl");
    let entries = [
        json!({"type":"session","id":SESSION,"cwd":workspace.cwd}),
        json!({"type":"custom","customType":"kiana.approval.request","data":{
            "approvalId":"approval-one","workId":ids[0],"tool":"bash",
            "reason":"token=fixture-secret-value"
        }}),
        json!({"type":"custom","customType":"kiana.approval.decision","data":{
            "approvalId":"approval-one","decision":"approved","decidedAtMs":201
        }}),
        json!({"type":"custom","customType":"kiana.work.verification","data":{
            "workId":ids[0],"verdict":"accepted","decidedAtMs":203,
        }}),
    ];
    let mut data = entries
        .iter()
        .map(stringify)
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes();
    data.extend_from_slice(b"\nmalformed entry\n");
    data.resize(9 * 1024 * 1024, b'x');
    fs::write(&transcript, data).unwrap();

    let list = || {
        invoke(
            &workspace,
            &["work", "list", "--session", SESSION, "--json"],
        )
    };
    let first = list();
    code(&first, 0);
    assert_eq!(first.stdout, list().stdout);
    let listing = json_output(&first);
    assert_eq!(listing["schemaVersion"], 1);
    assert_eq!(listing["works"].as_array().unwrap().len(), ids.len());
    assert_eq!(listing["works"][0]["workId"], ids[0]);
    let uid = listing["works"][0]["workUid"].as_str().unwrap();
    let shown = invoke(
        &workspace,
        &["work", "show", uid, "--session", SESSION, "--json"],
    );
    code(&shown, 0);
    assert_eq!(json_output(&shown)["runs"][0]["terminal"], true);

    for (id, expected) in ids.into_iter().zip([0, 2, 1, 2, 2, 0]).chain([(999, 4)]) {
        let checked = invoke(
            &workspace,
            &[
                "work",
                "check",
                &id.to_string(),
                "--session",
                SESSION,
                "--ci",
            ],
        );
        code(&checked, expected);
        assert!(checked.stderr.is_empty());
        assert_eq!(
            checked.stdout.iter().filter(|&&byte| byte == b'\n').count(),
            1
        );
        let checked = json_output(&checked);
        assert_eq!(checked["exitCode"], expected);
        assert_eq!(checked["ok"], expected == 0);
    }
    code(
        &invoke(&workspace, &["work", "check", uid, "--ci", "--json"]),
        5,
    );
    code(
        &invoke(&workspace, &["work", "list", "--session", "missing"]),
        4,
    );
    code(
        &run(workspace
            .command()
            .env("KIANA_CONTINUITY", "0")
            .args(["work", "list"])),
        6,
    );

    let output_path = workspace.root().join("bundle.json");
    let selector = transcript.to_str().unwrap();
    let persisted = invoke(
        &workspace,
        &[
            "work",
            "audit",
            uid,
            "--session",
            selector,
            "--out",
            output_path.to_str().unwrap(),
            "--json",
        ],
    );
    code(&persisted, 0);
    let stdout = invoke(
        &workspace,
        &["work", "audit", uid, "--session", selector, "--json"],
    );
    code(&stdout, 0);
    assert_eq!(persisted.stdout, stdout.stdout);
    assert_eq!(fs::read(&output_path).unwrap(), stdout.stdout);
    let bundle = json_output(&stdout);
    assert_eq!(bundle["bundleVersion"], 1);
    assert_eq!(bundle["payload"]["transcript"]["truncated"], true);
    assert_eq!(
        bundle["payload"]["transcript"]["scannedBytes"],
        8 * 1024 * 1024
    );
    assert_eq!(bundle["payload"]["transcript"]["skippedLines"], 1);
    assert_eq!(bundle["payload"]["approvals"][0]["decision"], "approved");
    assert_eq!(bundle["payload"]["verification"][0]["verdict"], "accepted");
    assert_eq!(
        bundle["digest"],
        sha256_hex(canonical_lexical_json(&bundle["payload"]).as_bytes())
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check_work_audit.py");
    let verifier = std::process::Command::new("python3")
        .arg(&script)
        .arg(&output_path)
        .output()
        .unwrap();
    assert!(
        verifier.status.success(),
        "check_work_audit.py failed: stdout={} stderr={}",
        String::from_utf8_lossy(&verifier.stdout),
        String::from_utf8_lossy(&verifier.stderr),
    );
    let text = String::from_utf8(stdout.stdout).unwrap();
    for private in [
        "fixture-secret-value",
        "raw-password-marker",
        workspace.root().to_str().unwrap(),
    ] {
        assert!(!text.contains(private), "{text}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        assert_eq!(
            fs::metadata(&output_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let link = workspace.cwd.join("link.json");
        symlink(&output_path, &link).unwrap();
        let refused = invoke(
            &workspace,
            &[
                "work",
                "audit",
                uid,
                "--session",
                selector,
                "--out",
                link.to_str().unwrap(),
                "--force",
            ],
        );
        assert!(!refused.status.success());
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&output_path).unwrap(), text);
    }
    assert_eq!(ledger_files(&directory), before);
    #[cfg(unix)]
    {
        let lock_path = fs::read_dir(&directory)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("owner.lock");
        let lease = fs::File::open(lock_path).unwrap();
        lease.try_lock().unwrap();
        code(&list(), 3);
        let all = invoke(&workspace, &["work", "list", "--all", "--json"]);
        code(&all, 0);
        assert_eq!(json_output(&all)["skipped"][0]["reason"], "live");
        drop(lease);
        code(&list(), 0);
        assert_eq!(ledger_files(&directory), before);
    }
}

#[test]
fn work_exports_and_verifies_a_redacted_run_receipt() {
    use kiana_session::acceptance::{AcceptanceFamily, AcceptanceLeaf};
    use kiana_session::personal_home::portfolio::{
        AcceptanceRecord, AttemptRecord, Conclusion, DeliveryRecord, EventRecord, EvidenceRef,
        FinalReport, InterruptionRecord, RunReceiptRecorder, SelectionRecord, TicketChange,
        TicketRecord, UsageRecord, UsageStatus,
    };

    let workspace = Workspace::new();
    let root = kiana_session::workspace_home::root(&workspace.agent, None);
    let run_id = "run-483-export";
    let user_term = "fixtureperson483";
    let home_term = workspace
        .root()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let env_secret = "envmarker-483-abcdef";
    let help = invoke(&workspace, &["work", "--help"]);
    code(&help, 0);
    assert!(String::from_utf8_lossy(&help.stdout).contains("export <runId>"));

    let mut recorder = RunReceiptRecorder::new(run_id, "交付两份报告并处理一次退回").unwrap();
    for (id, objective, criterion, after) in [
        ("T-1", "生成第一份报告", "file:report-a.md", Vec::new()),
        (
            "T-2",
            "生成第二份报告",
            "file:report-b.md",
            vec!["T-1".to_owned()],
        ),
    ] {
        recorder.add_ticket(TicketRecord {
            id: id.to_owned(),
            objective: objective.to_owned(),
            acceptance_criteria: vec![criterion.to_owned()],
            after,
            delivery: Some(DeliveryRecord {
                deliverable: format!("{id}.md"),
                out_of_scope: vec!["发布".to_owned()],
                sources: vec!["spec.md".to_owned()],
            }),
            changes: Vec::new(),
        });
    }
    recorder
        .change(
            "T-1",
            TicketChange {
                at_ms: 1_200,
                summary: "补充报告标题并重新提交".to_owned(),
            },
        )
        .unwrap();
    let usage = |input: u64, output: u64, cost: f64, turns: u64| UsageRecord {
        input_tokens: Some(input),
        output_tokens: Some(output),
        cache_read_tokens: Some(0),
        cache_write_tokens: Some(0),
        total_tokens: Some(input + output),
        cost_usd: Some(cost),
        tool_calls: Some(1),
        turns: Some(turns),
    };
    let attempt = |ticket: &str,
                   number: u32,
                   work_id: i64,
                   model: &str,
                   terminal: &str,
                   stop_reason: Option<&str>,
                   usage: UsageRecord| AttemptRecord {
        ticket_id: ticket.to_owned(),
        attempt: number,
        work_id: Some(work_id),
        run_id: Some(format!("work-run-{work_id}")),
        executor: "model".to_owned(),
        model: model.to_owned(),
        strength: Some("high".to_owned()),
        started_at_ms: 1_000 + u64::from(number) * 100,
        finished_at_ms: 1_050 + u64::from(number) * 100,
        terminal: terminal.to_owned(),
        stop_reason: stop_reason.map(str::to_owned),
        usage,
        usage_status: UsageStatus::Unknown,
    };
    recorder.attempt(attempt(
        "T-1",
        1,
        11,
        "model-a",
        "failed",
        Some("acceptance_failed"),
        usage(10, 5, 0.01, 1),
    ));
    recorder.attempt(attempt(
        "T-1",
        2,
        12,
        "model-b",
        "success",
        None,
        usage(12, 5, 0.02, 2),
    ));
    recorder.attempt(attempt(
        "T-2",
        1,
        13,
        "model-a",
        "success",
        None,
        usage(20, 5, 0.03, 1),
    ));
    recorder.selection(SelectionRecord {
        ticket_id: "T-1".to_owned(),
        candidates: vec!["model-a".to_owned(), "model-b".to_owned()],
        chosen: "model-a".to_owned(),
        reason: "首选执行者".to_owned(),
    });
    recorder.selection(SelectionRecord {
        ticket_id: "T-2".to_owned(),
        candidates: vec!["model-a".to_owned()],
        chosen: "model-a".to_owned(),
        reason: "沿用已通过验收的执行者".to_owned(),
    });
    let failed = AcceptanceLeaf {
        criterion: "file:report-a.md".to_owned(),
        family: AcceptanceFamily::FileExists,
        checked: true,
        holds: false,
        detail: "file:report-a.md 缺失；api_key=fixture-secret-value".to_owned(),
    };
    let mut first = AcceptanceRecord::from_leaf("T-1", 1, &failed);
    first.evidence = vec![EvidenceRef {
        seq: Some(1),
        sha256: None,
        artifact: None,
    }];
    first.returned = true;
    first.return_reason = Some(format!(
        "返工重做；目录 {home_term}，用户 {user_term}，标记 {env_secret}"
    ));
    recorder.acceptance(first);
    let passed_a = AcceptanceLeaf {
        criterion: "file:report-a.md".to_owned(),
        family: AcceptanceFamily::FileExists,
        checked: true,
        holds: true,
        detail: "file:report-a.md 存在".to_owned(),
    };
    let mut second = AcceptanceRecord::from_leaf("T-1", 2, &passed_a);
    second.evidence = vec![EvidenceRef {
        seq: Some(1),
        sha256: None,
        artifact: None,
    }];
    recorder.acceptance(second);
    let passed_b = AcceptanceLeaf {
        criterion: "file:report-b.md".to_owned(),
        family: AcceptanceFamily::FileExists,
        checked: true,
        holds: true,
        detail: "file:report-b.md 存在".to_owned(),
    };
    let mut third = AcceptanceRecord::from_leaf("T-2", 1, &passed_b);
    third.evidence = vec![EvidenceRef {
        seq: Some(2),
        sha256: None,
        artifact: None,
    }];
    recorder.acceptance(third);
    recorder.event(EventRecord {
        at_ms: 1_300,
        kind: "rework_requested".to_owned(),
        affected_tickets: vec!["T-1".to_owned()],
    });
    recorder.question(InterruptionRecord {
        at_ms: 1_400,
        question: "是否确认返工并继续第二张工单？".to_owned(),
    });
    recorder.final_report(FinalReport {
        text: "两份报告已交付；第一份退回返工后通过验收。".to_owned(),
        conclusions: vec![
            Conclusion {
                sentence: "T-1 经一次退回后通过 file:report-a.md 验收。".to_owned(),
                evidence_ids: vec!["seq:1".to_owned()],
            },
            Conclusion {
                sentence: "T-2 通过 file:report-b.md 验收。".to_owned(),
                evidence_ids: vec!["seq:2".to_owned()],
            },
        ],
    });

    let stored = recorder.write(&root).unwrap();
    assert_eq!(
        stored,
        root.join("personal-pm/work-runs")
            .join(run_id)
            .join("work-run.json")
    );
    let stored_text = fs::read_to_string(&stored).unwrap();
    assert!(
        !stored_text.contains("fixture-secret-value"),
        "{stored_text}"
    );
    for expected in [user_term, home_term.as_str(), env_secret] {
        assert!(
            stored_text.contains(expected),
            "stored receipt should keep {expected}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&stored).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(stored.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    let before = fs::read(&stored).unwrap();

    let exported = run(workspace
        .command()
        .env("USER", user_term)
        .env("USERNAME", user_term)
        .env("KIANA_TEST_API_KEY", env_secret)
        .env("KIANA_CONTINUITY_DIR", workspace.root().join("continuity"))
        .args(["work", "export", run_id]));
    code(&exported, 0);
    let stdout = String::from_utf8(exported.stdout.clone()).unwrap();
    for private in [
        "fixture-secret-value",
        env_secret,
        user_term,
        home_term.as_str(),
        workspace.root().to_str().unwrap(),
    ] {
        assert!(!stdout.contains(private), "{stdout}");
    }
    let bundle = json_output(&exported);
    assert_eq!(bundle["receiptVersion"], 1);
    assert_eq!(
        bundle["digest"],
        sha256_hex(canonical_lexical_json(&bundle["payload"]).as_bytes())
    );
    assert_eq!(bundle["payload"]["runId"], run_id);
    let attempts = bundle["payload"]["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 3);
    assert_eq!(attempts[0]["model"], "model-a");
    assert_eq!(attempts[0]["usage"]["totalTokens"], 15);
    assert_eq!(attempts[0]["usage"]["costUsd"], 0.01);
    assert_eq!(attempts[0]["usageStatus"], "complete");
    assert_eq!(attempts[1]["model"], "model-b");
    assert_eq!(attempts[1]["usage"]["costUsd"], 0.02);
    assert_eq!(attempts[2]["model"], "model-a");
    assert_eq!(attempts[2]["usage"]["costUsd"], 0.03);
    let totals = &bundle["payload"]["totals"];
    assert_eq!(totals["usageStatus"], "complete");
    assert_eq!(totals["totalTokens"], 57);
    assert_eq!(totals["toolCalls"], 3);
    assert_eq!(totals["turns"], 4);
    let cost = totals["costUsd"].as_f64().unwrap();
    assert!((cost - 0.06).abs() <= 1e-9, "{cost}");
    let acceptance = bundle["payload"]["acceptance"].as_array().unwrap();
    assert_eq!(acceptance.len(), 3);
    assert_eq!(acceptance[0]["verdict"], "failed");
    assert_eq!(acceptance[0]["returned"], true);
    assert_eq!(acceptance[1]["verdict"], "passed");
    assert_eq!(
        bundle["payload"]["finalReport"]["conclusions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(stdout.trim_end(), canonical_lexical_json(&bundle));
    assert_eq!(fs::read(&stored).unwrap(), before);

    let out_path = workspace.root().join("receipt-483.json");
    let persisted = run(workspace
        .command()
        .env("USER", user_term)
        .env("USERNAME", user_term)
        .env("KIANA_TEST_API_KEY", env_secret)
        .env("KIANA_CONTINUITY_DIR", workspace.root().join("continuity"))
        .args([
            "work",
            "export",
            run_id,
            "--out",
            out_path.to_str().unwrap(),
        ]));
    code(&persisted, 0);
    assert_eq!(persisted.stdout, exported.stdout);
    assert_eq!(
        fs::read_to_string(&out_path).unwrap(),
        format!("{}\n", stdout.trim_end())
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&out_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let verify = |path: &Path| {
        run(workspace
            .command()
            .args(["work", "export", "--verify", path.to_str().unwrap()]))
    };
    let valid = verify(&out_path);
    code(&valid, 0);
    assert_eq!(json_output(&valid), json!({"valid": true}));
    code(&verify(&workspace.root().join("missing-receipt.json")), 2);

    let tampered_path = workspace.root().join("tampered-483.json");
    let mut tampered = bundle.clone();
    tampered["payload"]["acceptance"][0]["holds"] = json!(true);
    fs::write(&tampered_path, canonical_lexical_json(&tampered)).unwrap();
    let stale = verify(&tampered_path);
    code(&stale, 2);
    assert!(String::from_utf8_lossy(&stale.stderr).contains("摘要"));
    tampered["digest"] = json!(sha256_hex(
        canonical_lexical_json(&tampered["payload"]).as_bytes()
    ));
    fs::write(&tampered_path, canonical_lexical_json(&tampered)).unwrap();
    let verdict = verify(&tampered_path);
    code(&verdict, 2);
    assert!(String::from_utf8_lossy(&verdict.stderr).contains("verdict"));

    let mut totals_tampered = bundle.clone();
    totals_tampered["payload"]["totals"]["costUsd"] = json!(0.07);
    totals_tampered["digest"] = json!(sha256_hex(
        canonical_lexical_json(&totals_tampered["payload"]).as_bytes()
    ));
    fs::write(&tampered_path, canonical_lexical_json(&totals_tampered)).unwrap();
    let totals = verify(&tampered_path);
    code(&totals, 2);
    assert!(String::from_utf8_lossy(&totals.stderr).contains("totals"));

    code(&invoke(&workspace, &["work", "export", "../escape"]), 2);
    code(&invoke(&workspace, &["work", "export", "missing-run"]), 2);
    code(&invoke(&workspace, &["work", "export", run_id, "--out"]), 2);
    assert_eq!(fs::read(&stored).unwrap(), before);
}

#[test]
fn doctor_strict_preserves_report_shape_and_detects_warnings() {
    let workspace = Workspace::new();
    fs::write(
        workspace.agent.join("auth.json"),
        r#"{"anthropic":{"type":"api_key","key":"fixture-auth"}}"#,
    )
    .unwrap();
    kiana_config::settings::watch::write_heartbeat(
        &workspace.agent,
        "2099-01-01T00:00:00Z",
        "2099-01-01T00:00:00Z",
    )
    .unwrap();
    let clean = run(workspace
        .command()
        .env_remove("KIANA_OFFLINE")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .args(["doctor", "--strict", "--json"]));
    code(&clean, 0);
    // An explicitly empty credential file is actionable. Merely choosing
    // offline operation is a supported clean configuration.
    fs::write(workspace.agent.join("auth.json"), "{}").unwrap();
    let warning = workspace.run(&["doctor", "--offline", "--json"]);
    let strict = workspace.run(&["doctor", "--offline", "--strict", "--json"]);
    code(&warning, 0);
    code(&strict, 1);
    let mut warning = json_output(&warning);
    let mut strict = json_output(&strict);
    for report in [&mut warning, &mut strict] {
        for check in report["checks"].as_array_mut().unwrap() {
            if check["name"] == "disk" {
                check["detail"] = Value::Null;
            }
        }
    }
    assert_eq!(warning, strict);
}

fn seed_git_fixture(workspace: &Workspace) {
    // 固定的 Git 对象和索引只用于测试，准备夹具无需执行 Git 写命令。
    let decode = |hex: &str| {
        (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect::<Vec<_>>()
    };
    let git = workspace.cwd.join(".git");
    fs::create_dir_all(git.join("refs/heads")).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        git.join("config"),
        "[core]\nrepositoryformatversion=0\nbare=false\nfilemode=false\n",
    )
    .unwrap();
    fs::write(
        git.join("refs/heads/main"),
        "42599c4d646db755ab6465be7fbbe9a7da11cdf9\n",
    )
    .unwrap();
    fs::write(
        git.join("index"),
        decode(concat!(
            "4449524300000002000000020000000000000000000000000000000000000000000000000000",
            "81a4000000000000000000000020cfe814ad12df55cd85b8546189450ac6eb97141100142e6b",
            "69616e612f73657474696e67732e6a736f6e0000000000000000000000000000000000000000",
            "00000000000000000000000081a400000000000000000000000894f3610c08588440112ed977",
            "376f26a8fba169b0000b747261636b65642e7478740000000000000048f894d41c4587eded27",
            "63fb13fc5b78e800596f",
        )),
    )
    .unwrap();
    for (id, raw) in [
        (
            "cfe814ad12df55cd85b8546189450ac6eb971411",
            concat!(
                "789c4bcac94f52303662a8564acecf2d484c2ec9cccf53b2aa564acd4b4cca494d51b24a4bcc",
                "294eadad0500135e0e14",
            ),
        ),
        (
            "94f3610c08588440112ed977376f26a8fba169b0",
            "789c4bcac94f52b060c82fca4ccfcc4bcc010028ab054d",
        ),
        (
            "a4f2e54aee6375a10d1698279b9283b383d1dfbe",
            concat!(
                "789c2b294a4d5530316430343030333151284e2d29c9cc4b2fd6cb2acecf6338ff4264add0fd",
                "d0b3ad3b42123b5db98ebd9e2e2208009fb912a0",
            ),
        ),
        (
            "5be236d450ce92d30697700c2239c6eb9dd9dd7c",
            concat!(
                "789c2b294a4d553037623031000205bdecccc4bc4486259f9e7abd4b2e5dc82b36437df6a4e6",
                "cdcd17efef3334303033315128294a4cce4e4dd12ba9286198f239918723a2c54150ef66b979",
                "beda8adf0b33370000b13b1f6d",
            ),
        ),
        (
            "42599c4d646db755ab6465be7fbbe9a7da11cdf9",
            concat!(
                "789c4bcecfcdcd2c513034376128294a4d55304d4a3532364b313135484eb5344a313630b334",
                "37373048363232b64c364b4db24c490122f364aec4d2928cfc2205b7cc8a92d2a254059b3408",
                "c321b52231b72027552f33af2c312733c50e68b4011428688348ae64b09525a96469e6822ae5",
                "0200fc0439a8",
            ),
        ),
    ] {
        let directory = git.join("objects").join(&id[..2]);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(&id[2..]), decode(raw)).unwrap();
    }
    fs::create_dir(workspace.cwd.join(".kiana")).unwrap();
    fs::write(
        workspace.cwd.join(".kiana/settings.json"),
        r#"{"compaction":{"enabled":false}}"#,
    )
    .unwrap();
    fs::write(workspace.cwd.join("tracked.txt"), "original").unwrap();
}

#[test]
fn worktree_lifecycle_carries_dirty_and_inherits_only_parent_trust() {
    let workspace = Workspace::new();
    seed_git_fixture(&workspace);
    fs::write(workspace.cwd.join("tracked.txt"), "dirty").unwrap();
    fs::write(workspace.cwd.join("untracked.txt"), "untracked").unwrap();
    fs::create_dir_all(workspace.cwd.join(".git/info")).unwrap();
    fs::write(workspace.cwd.join(".git/info/exclude"), "ignored.txt\n").unwrap();
    fs::write(workspace.cwd.join("ignored.txt"), "ignored").unwrap();

    let help = workspace.run(&["worktree", "--help"]);
    code(&help, 0);
    let created = workspace.run(&["worktree", "create", "Bad Name!", "--carry-dirty", "--json"]);
    code(&created, 0);
    let created = json_output(&created);
    assert_eq!(created["branch"], "kiana-worktree-bad-name");
    assert_eq!(created["created"], true);
    let reused = workspace.run(&["worktree", "create", "bad-name", "--json"]);
    code(&reused, 0);
    assert_eq!(json_output(&reused)["created"], false);
    let path = workspace.cwd.join(created["path"].as_str().unwrap());
    let git = kiana_session::integrations::git::detect_repository_identity(&path)
        .unwrap()
        .unwrap();
    let metadata: Value =
        serde_json::from_slice(&fs::read(git.git_dir.join(".kiana-worktree.json")).unwrap())
            .unwrap();
    assert_eq!(metadata["version"], 1);
    assert!(!path.join("ignored.txt").exists());
    assert_eq!(
        fs::read_to_string(path.join("tracked.txt")).unwrap(),
        "dirty"
    );
    assert_eq!(
        fs::read_to_string(path.join("untracked.txt")).unwrap(),
        "untracked"
    );
    assert_eq!(
        fs::read_to_string(workspace.cwd.join("tracked.txt")).unwrap(),
        "dirty"
    );
    let list = workspace.run(&["worktree", "list", "--json"]);
    code(&list, 0);
    assert_eq!(json_output(&list)["worktrees"][0]["dirty"], true);
    code(&workspace.run(&["worktree", "remove", "bad-name"]), 1);
    let sweep_preview = workspace.run(&["worktree", "sweep", "--dry-run", "--force", "--json"]);
    code(&sweep_preview, 0);
    assert_eq!(json_output(&sweep_preview)["kept"][0]["reason"], "recent");

    fs::write(
        workspace.cwd.join(".kiana/settings.json"),
        r#"{"compaction":{"enabled":true}}"#,
    )
    .unwrap();

    let command = |trusted: bool, trust_flag: Option<&str>| {
        let input = workspace.root().join("requests.jsonl");
        fs::write(&input, "{\"id\":\"state\",\"type\":\"get_state\"}\n").unwrap();
        let output = run(workspace
            .command()
            .args(["--worktree=bad-name", "--mode", "rpc", "--no-mcp"])
            .args(trust_flag)
            .stdin(fs::File::open(input).unwrap()));
        code(&output, 0);
        let response = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|line| line["id"] == "state")
            .unwrap();
        assert_eq!(
            response["data"]["autoCompactionEnabled"], !trusted,
            "{response}"
        );
    };
    command(false, Some("--trust-project"));
    let store = ProjectTrustStore::new(workspace.agent.to_str().unwrap());
    store
        .set(workspace.cwd.to_str().unwrap(), Some(true))
        .unwrap();
    let prior = fs::read(store.trust_path()).unwrap();
    command(true, None);
    command(false, Some("--no-trust-project"));
    assert_eq!(fs::read(store.trust_path()).unwrap(), prior);
    assert_eq!(
        store
            .get_entry(path.to_str().unwrap())
            .unwrap()
            .unwrap()
            .path,
        workspace.cwd.to_str().unwrap()
    );
    store.set(path.to_str().unwrap(), Some(false)).unwrap();
    let prior = fs::read(store.trust_path()).unwrap();
    command(false, Some("--trust-project"));
    assert_eq!(fs::read(store.trust_path()).unwrap(), prior);
    code(&workspace.run(&["--worktree=forbidden", "--resume"]), 5);
    assert!(!workspace.cwd.join(".kiana/worktrees/forbidden").exists());
    code(&workspace.run(&["--worktree=help-only", "--help"]), 0);
    assert!(!workspace.cwd.join(".kiana/worktrees/help-only").exists());

    code(
        &workspace.run(&["worktree", "remove", "bad-name", "--force"]),
        0,
    );
    assert!(!path.exists());
    let orphan = workspace.run(&["worktree", "create", "orphan", "--json"]);
    code(&orphan, 0);
    fs::remove_dir_all(
        workspace
            .cwd
            .join(json_output(&orphan)["path"].as_str().unwrap()),
    )
    .unwrap();
    let preview = workspace.run(&["worktree", "sweep", "--dry-run", "--json"]);
    code(&preview, 0);
    assert_eq!(json_output(&preview)["wouldRemove"][0]["name"], "orphan");
    assert_eq!(json_output(&preview)["removed"], json!([]));
    let sweep = workspace.run(&["worktree", "sweep", "--json"]);
    code(&sweep, 0);
    assert_eq!(json_output(&sweep)["removed"][0]["name"], "orphan");
    let empty = workspace.run(&["worktree", "list", "--json"]);
    code(&empty, 0);
    assert_eq!(json_output(&empty)["worktrees"], json!([]));
}

#[tokio::test]
async fn offline_work_check_requires_host_builtin_provenance_for_tests_passed() {
    let workspace = signed_workspace();
    let directory = workspace.root().join("continuity/work");
    let store = DurableWorkStore::new(&directory);
    let signer = ReceiptSigner::load_or_create(&workspace.agent).unwrap();
    let mut ids = Vec::new();
    for (host_builtin, keep_signature) in [
        (Some(true), true),
        (Some(true), false),
        (Some(false), true),
        (None, false),
    ] {
        let work_id = store.allocate_work_id(SESSION).await.unwrap();
        let request = WorkRequest {
            protocol: WORK_PROTOCOL_VERSION,
            work_id,
            run_id: RunId::new(format!("run-prov-{}", work_id.0)),
            plan_id: None,
            profile: "general-purpose".to_owned(),
            prompt: "Run cargo test".to_owned(),
            mode: WorkMode::Task,
            approval: WorkApproval::Headless,
            recovery: WorkRecovery::Fail,
            acceptance_policy: WorkAcceptancePolicy::ReportOnly,
            acceptance_criteria: vec!["tests_passed:cargo test".to_owned()],
            workdir: Some(workspace.cwd.display().to_string()),
            isolation: None,
            depth: 1,
            max_turns: None,
            token_budget: None,
            timeout_seconds: None,
            max_calls: None,
            read_only: false,
            resumable: false,
            profile_hash: None,
        };
        store
            .begin(WorkRecord::new(request.clone(), SESSION, None, None, 100))
            .await
            .unwrap();
        let mut result = WorkResult::failure(&request, "fixture", 100, 200);
        result.terminal = WorkTerminal::Success { output: None };
        let arguments = json!({"command": "cargo test"});
        let output = json!("test result: ok. 1 passed; 0 failed; 0 ignored");
        use kiana_session::acceptance::{AcceptanceContext, ExecutionRecord, evaluate_acceptance};
        let mut execution = ExecutionRecord::record(
            "bash",
            arguments.clone(),
            output.as_str().unwrap(),
            kiana_session::subagent::result::ReceiptStatus::Succeeded,
            1,
            None,
        );
        execution.receipt.host_builtin = host_builtin;
        let context = receipt_context(&store, &request, &workspace.cwd).await;
        if keep_signature {
            execution.sign(&signer, &context, "call-1");
        }
        let live = evaluate_acceptance(
            &request.acceptance_criteria,
            &AcceptanceContext::new(&workspace.cwd, &[execution]),
        );
        result.evidence.push(WorkEvidence {
            seq: 1,
            tool: "bash".to_owned(),
            tool_call_id: Some("call-1".to_owned()),
            args_sha256: sha256_json(&arguments),
            output_sha256: sha256_json(&output),
            arguments: Some(arguments),
            output: Some(output),
            args_artifact: None,
            output_artifact: None,
            status: "succeeded".to_owned(),
            failure_stage: None,
            host_builtin,
            signed_receipt: None,
        });
        sign_evidence(&mut result, &signer, context);
        if !keep_signature {
            result.evidence[0].signed_receipt = None;
        }
        let should_pass = host_builtin == Some(true) && keep_signature;
        assert_eq!(live.all_hold(), should_pass);
        store.finish(SESSION, &result).await.unwrap();
        ids.push((work_id, host_builtin, should_pass));
    }
    drop(store);
    fs::remove_file(workspace.agent.join("keys/work-receipt.key")).unwrap();

    let reader = DurableWorkStore::new(&directory);
    let headers = reader.list_work_headers(SESSION).await.unwrap();
    drop(reader);
    for (work_id, host_builtin, live_passed) in ids {
        let id = work_id.0;
        let expected_exit = if live_passed { 0 } else { 2 };
        let header = headers
            .iter()
            .find(|header| header.work_id == work_id)
            .unwrap();
        let ops_report = kiana_session::work_ops::verify_work_header(
            header,
            Some(&workspace.cwd),
            None,
            &workspace.agent,
            true,
        );
        assert_eq!(
            ops_report.exit_code as i32,
            expected_exit,
            "work_ops check mismatch for host_builtin={host_builtin:?}: {}",
            ops_report.to_json()
        );

        let cli = invoke(
            &workspace,
            &[
                "work",
                "check",
                &id.to_string(),
                "--session",
                SESSION,
                "--ci",
            ],
        );
        code(&cli, expected_exit);
        let parsed = json_output(&cli);
        assert_eq!(parsed["exitCode"], expected_exit);
        assert_eq!(parsed["ok"], live_passed);
        if expected_exit == 2 {
            assert_eq!(parsed["status"], "unverifiable");
        }
    }
}

#[tokio::test]
async fn legacy_alias_conflicts_disable_work_without_blocking_chat() {
    use std::io::Write;
    use std::process::Stdio;

    let w = Workspace::new();
    let other = w.root().join("other");
    fs::create_dir_all(&other).unwrap();
    let local = w.project_sessions().join("local.jsonl");
    let foreign = w.agent.join("sessions/--other--/other.jsonl");
    let date = "2026-11-01T10:00:00.000Z";
    ops_support::session_for_cwd(&local, SESSION, date, 3, &w.cwd);
    ops_support::session_for_cwd(&foreign, SESSION, date, 3, &other);
    let directory = w.root().join("continuity/work");
    let store = DurableWorkStore::new(&directory);
    record(&store, &w, "file:report.md", false, None).await;
    drop(store);
    let before = ledger_files(&directory);
    for target in [SESSION, local.to_str().unwrap(), foreign.to_str().unwrap()] {
        let output = invoke(&w, &["work", "list", "--session", target, "--json"]);
        code(&output, 6);
        assert!(String::from_utf8_lossy(&output.stderr).contains("Ambiguous legacy Work owner"));
    }
    let all = invoke(&w, &["work", "list", "--all", "--json"]);
    code(&all, 0);
    let all = json_output(&all);
    assert_eq!(all["sessions"], json!([]));
    assert_eq!(all["skipped"][0]["reason"], "ambiguous_legacy_owner");

    let (mut child, stdout, stderr) = ops_support::launch(
        w.command()
            .env("KIANA_CONTINUITY_WORK", "1")
            .env("KIANA_CONTINUITY_DIR", w.root().join("continuity"))
            .args(["--continue", "--mode", "rpc"])
            .stdin(Stdio::piped()),
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"type\":\"get_state\",\"id\":\"state\"}\n")
        .unwrap();
    let output = ops_support::finish(child, stdout, stderr);
    code(&output, 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains(SESSION));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Ambiguous legacy Work owner"));
    assert_eq!(ledger_files(&directory), before);

    // A transcript with a dedicated storage ID no longer claims the legacy ledger.
    let original = fs::read_to_string(&foreign).unwrap();
    let (header, rest) = original.split_once('\n').unwrap();
    let mut header: Value = serde_json::from_str(header).unwrap();
    header["workStorageId"] = json!("independent");
    fs::write(&foreign, format!("{header}\n{rest}")).unwrap();
    let local = invoke(&w, &["work", "list", "--session", SESSION, "--json"]);
    code(&local, 0);
    assert_eq!(json_output(&local)["works"].as_array().unwrap().len(), 1);
    let other = invoke(
        &w,
        &[
            "work",
            "list",
            "--session",
            foreign.to_str().unwrap(),
            "--json",
        ],
    );
    code(&other, 0);
    assert_eq!(json_output(&other)["works"], json!([]));
}

#[test]
fn default_work_home_reopens_the_same_workspace_without_a_session_selector() {
    use kiana_session::workspace_home::{directory, root};
    let workspace = Workspace::new();
    let home = directory(&root(&workspace.agent, None), &workspace.cwd).unwrap();
    code(&invoke(&workspace, &["--app", "work", "--help"]), 0);
    assert!(!home.exists());
    let in_home = |prompt| {
        invoke(
            &workspace,
            &[
                "--offline",
                "--no-extensions",
                "--no-mcp",
                "--trust-project",
                "--app",
                "work",
                "-p",
                prompt,
            ],
        )
    };
    code(
        &in_home("/work create Review parser --accept file:parser.rs exists"),
        0,
    );
    let id = fs::read_to_string(home.join("session-id")).unwrap();
    let active = in_home("/work focus");
    code(&active, 0);
    assert_eq!(
        String::from_utf8_lossy(&active.stdout).trim(),
        "Active work: 1"
    );
    let devices = in_home("/work timeline");
    code(&devices, 0);
    assert_eq!(
        String::from_utf8_lossy(&devices.stdout).trim(),
        "PM Home · Disabled"
    );
    code(&in_home("/work home"), 0);
    let unfocused = in_home("/work focus");
    code(&unfocused, 0);
    assert_eq!(
        String::from_utf8_lossy(&unfocused.stdout).trim(),
        "Active work: (none)"
    );
    let reopened = in_home("/work list");
    code(&reopened, 0);
    assert!(String::from_utf8_lossy(&reopened.stdout).contains("Review parser"));
    assert_eq!(fs::read_to_string(home.join("session-id")).unwrap(), id);
    let listing = invoke(&workspace, &["work", "list", "--json"]);
    code(&listing, 0);
    let listing = json_output(&listing);
    assert_eq!(listing["works"].as_array().unwrap().len(), 1);
    assert_eq!(listing["works"][0]["objective"], "Review parser");
    let explicit = invoke(
        &workspace,
        &[
            "--no-extensions",
            "--no-mcp",
            "--trust-project",
            "--app",
            "work",
            "--session-id",
            "d019ec66-ae0a-49d7-aadb-8016de575b28",
            "-p",
            "/work list",
        ],
    );
    code(&explicit, 0);
    assert!(!String::from_utf8_lossy(&explicit.stdout).contains("Review parser"));
    let same = in_home("/work list");
    code(&same, 0);
    assert!(String::from_utf8_lossy(&same.stdout).contains("Review parser"));
    #[cfg(windows)]
    assert_windows_work_list_lease(&workspace, &home, id.trim(), &listing);
}

#[cfg(windows)]
fn assert_windows_work_list_lease(workspace: &Workspace, home: &Path, id: &str, expected: &Value) {
    let transcript = fs::read_to_string(home.join("session.jsonl")).unwrap();
    let header = serde_json::from_str(transcript.lines().next().unwrap()).unwrap();
    let root = kiana_session::continuity::work_root_for_header(
        &workspace.root().join("continuity/work"),
        &header,
    );
    let directory = fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
    let lock_path = directory.join("owner.lock");
    let marker_path = directory.join("owner.json");
    let list = || invoke(workspace, &["work", "list", "--session", id, "--json"]);

    assert!(lock_path.is_file());
    assert!(!marker_path.exists());
    let before = ledger_files(&root);
    let output = list();
    code(&output, 0);
    assert_eq!(&json_output(&output), expected);
    assert_eq!(ledger_files(&root), before);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let writer = DurableWorkStore::new(&root);
    assert_eq!(
        runtime
            .block_on(writer.list_work_headers(id))
            .unwrap()
            .len(),
        1
    );
    assert!(marker_path.is_file());
    code(&list(), 3);
    drop(writer);

    assert!(!marker_path.exists());
    let lease = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    lease.try_lock().unwrap();
    code(&list(), 3);
    drop(lease);

    fs::remove_file(&lock_path).unwrap();
    let before = ledger_files(&root);
    let output = list();
    code(&output, 0);
    assert_eq!(&json_output(&output), expected);
    assert!(!lock_path.exists());
    assert_eq!(ledger_files(&root), before);
}

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.test")
        .env("GIT_COMMITTER_NAME", "Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.test")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn worktree_create_carry_dirty_reports_uncarried_submodule_changes_in_cli_and_json() {
    let workspace = Workspace::new();
    let root = &workspace.cwd;
    run_git(root, &["init", "-q"]);
    fs::write(root.join("ordinary.txt"), "base\n").unwrap();
    run_git(root, &["add", "ordinary.txt"]);
    run_git(root, &["commit", "-qm", "base"]);
    let sub_origin = workspace.root().join("sub-origin");
    fs::create_dir(&sub_origin).unwrap();
    run_git(&sub_origin, &["init", "-q"]);
    fs::write(sub_origin.join("tracked.txt"), "sub base\n").unwrap();
    run_git(&sub_origin, &["add", "tracked.txt"]);
    run_git(&sub_origin, &["commit", "-qm", "sub base"]);
    run_git(
        root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub_origin.to_str().unwrap(),
            "sub",
        ],
    );
    fs::write(root.join("ordinary.txt"), "parent dirty\n").unwrap();

    // Dirty tracked file in submodule -> CLI and JSON both report not carried and non-zero exit.
    fs::write(root.join("sub/tracked.txt"), "sub dirty\n").unwrap();
    let failed = workspace.run(&["worktree", "create", "dirtysub", "--carry-dirty", "--json"]);
    code(&failed, 1);
    let body = json_output(&failed);
    assert_eq!(body["created"], false);
    assert_eq!(body["carriedDirty"], false);
    assert!(
        body["error"].as_str().unwrap_or_default().contains("sub"),
        "json error should name submodule path: {body}"
    );
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("sub"),
        "stderr should name submodule path"
    );
    assert!(root.join("sub/tracked.txt").is_file());
    assert_eq!(
        fs::read_to_string(root.join("sub/tracked.txt")).unwrap(),
        "sub dirty\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("ordinary.txt")).unwrap(),
        "parent dirty\n"
    );
    assert!(!root.join(".kiana/worktrees/dirtysub").exists());

    // Plain text CLI also fails clearly.
    let failed_text = workspace.run(&["worktree", "create", "dirtysub", "--carry-dirty"]);
    code(&failed_text, 1);
    assert!(String::from_utf8_lossy(&failed_text.stderr).contains("sub"));
    assert!(!root.join(".kiana/worktrees/dirtysub").exists());

    // Clean the submodule -> full carry succeeds and JSON reports carriedDirty: true.
    fs::write(root.join("sub/tracked.txt"), "sub base\n").unwrap();
    let ok = workspace.run(&["worktree", "create", "cleansub", "--carry-dirty", "--json"]);
    code(&ok, 0);
    let created = json_output(&ok);
    assert_eq!(created["created"], true);
    assert_eq!(created["carriedDirty"], true);
    let target = root.join(created["path"].as_str().unwrap());
    assert_eq!(
        fs::read_to_string(target.join("ordinary.txt")).unwrap(),
        "parent dirty\n"
    );
    // carry_dirty 只携带 gitlink 索引指针，不初始化子模块工作树。
    let source_gitlink = run_git(root, &["ls-files", "-s", "--", "sub"]);
    let target_gitlink = run_git(&target, &["ls-files", "-s", "--", "sub"]);
    assert!(
        source_gitlink.starts_with("160000 "),
        "source index should stage sub as gitlink: {source_gitlink}"
    );
    assert_eq!(target_gitlink, source_gitlink);
    assert_eq!(
        run_git(&target, &["rev-parse", "--verify", ":sub"]),
        run_git(root, &["rev-parse", "--verify", ":sub"])
    );
    assert!(
        !target.join("sub/tracked.txt").exists(),
        "carry_dirty must not initialize submodule working tree in the new worktree"
    );
}
