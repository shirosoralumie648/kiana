//! The same local Personal PM can manage two isolated project journals.
use crate::ops_support;

use std::fs;
use std::path::Path;
use std::process::Output;

use kiana_core::config::ENV_SESSION_DIR;
use kiana_session::{personal_home, workspace_home};
use ops_support::{Workspace, code, json_output, run};

fn ask(workspace: &Workspace, cwd: &Path, prompt: &str, custom: Option<&Path>) -> Output {
    let mut command = workspace.command();
    if let Some(custom) = custom {
        command.env(ENV_SESSION_DIR, custom);
    }
    run(command
        .current_dir(cwd)
        .env("KIANA_CONTINUITY_DIR", workspace.root().join("continuity"))
        .args([
            "--offline",
            "--no-extensions",
            "--no-mcp",
            "--trust-project",
            "--app",
            "work",
            "-p",
            prompt,
        ]))
}

#[test]
fn queries_and_agent_startup_do_not_create_a_pm_profile() {
    let w = Workspace::new();
    let root = workspace_home::root(&w.agent, None);
    let initial = w.run(&["work", "home", "--json"]);
    code(&initial, 0);
    let status = json_output(&initial);
    assert_eq!(status["ready"], false);
    assert!(status["profileId"].is_null());
    assert_eq!(status["scope"], "local_profile");
    assert!(status.get("profileRoot").is_none());
    for args in [
        vec!["work", "home", "junk"],
        vec!["work", "home", "--session", "unrelated"],
    ] {
        assert!(!w.run(&args).status.success());
    }
    code(&w.run(&["--app", "work", "--help"]), 0);
    code(
        &w.run(&[
            "--offline",
            "--no-extensions",
            "--no-mcp",
            "--app",
            "agent",
            "-p",
            "/work profile",
        ]),
        0,
    );
    assert!(!personal_home::directory(&root).exists());
}

#[test]
fn stable_identity_independent_work_ledgers_and_custom_profile() {
    let w = Workspace::new();
    let other = w.root().join("unrelated");
    fs::create_dir(&other).unwrap();
    let custom = w.root().join("custom");
    let command = "/work create Review parser --accept file:parser.rs exists";
    code(&ask(&w, &w.cwd, command, None), 0);
    let status = w.run(&["work", "home", "--json"]);
    code(&status, 0);
    let home = json_output(&status);
    assert_eq!(home["ready"], true);
    let id = home["profileId"].as_str().unwrap();
    assert!(!String::from_utf8_lossy(&status.stdout).contains("Review parser"));
    for cwd in [&w.cwd, &other] {
        let response = ask(&w, cwd, "/work profile", None);
        code(&response, 0);
        assert!(String::from_utf8_lossy(&response.stdout).contains(id));
        let list = ask(&w, cwd, "/work list", None);
        code(&list, 0);
        assert_eq!(
            String::from_utf8_lossy(&list.stdout).contains("Review parser"),
            cwd == &w.cwd
        );
    }
    let profile = ask(&w, &w.cwd, "/work profile", Some(&custom));
    code(&profile, 0);
    let status = run(w
        .command()
        .env(ENV_SESSION_DIR, &custom)
        .args(["work", "home", "--json"]));
    code(&status, 0);
    let custom_home = json_output(&status);
    let other_id = custom_home["profileId"].as_str().unwrap();
    assert_ne!(id, other_id);
    assert!(String::from_utf8_lossy(&profile.stdout).contains(other_id));
}

fn desk(workspace: &Workspace, cwd: &Path, prompt: &str, custom: Option<&Path>) -> Output {
    let mut command = workspace.command();
    if let Some(dir) = custom {
        command.env(ENV_SESSION_DIR, dir);
    }
    run(command
        .current_dir(cwd)
        .env("KIANA_CONTINUITY_DIR", workspace.root().join("continuity"))
        .args(["--offline", "work", "desk", "-p", prompt]))
}

#[test]
fn desk_reopens_one_private_workspace_without_moving_project_focus() {
    let w = Workspace::new();
    let other = w.root().join("other");
    fs::create_dir(&other).unwrap();
    let root = workspace_home::root(&w.agent, None);
    code(&w.run(&["work", "desk", "--help"]), 0);
    assert!(!root.join("personal-workspace").exists());
    let create = desk(&w, &w.cwd, "/work create Personal errands", None);
    code(&create, 0);
    let desk_path = root.join("personal-workspace").canonicalize().unwrap();
    let journal = workspace_home::directory(&root, &desk_path)
        .unwrap()
        .join("session.jsonl");
    assert!(journal.is_file());
    let journal_text = fs::read_to_string(&journal).unwrap();
    assert!(!journal_text.contains(&w.cwd.to_string_lossy().to_string()));
    assert!(!workspace_home::directory(&root, &w.cwd).unwrap().exists());
    let list = desk(&w, &other, "/work list", None);
    code(&list, 0);
    assert!(String::from_utf8_lossy(&list.stdout).contains("Personal errands"));
    let project = ask(&w, &w.cwd, "/work list", None);
    code(&project, 0);
    assert!(!String::from_utf8_lossy(&project.stdout).contains("Personal errands"));
    let custom = w.root().join("other-profile");
    let separate = desk(&w, &w.cwd, "/work list", Some(&custom));
    code(&separate, 0);
    assert!(!String::from_utf8_lossy(&separate.stdout).contains("Personal errands"));
}

#[test]
fn desk_refuses_conflicting_session_flags_before_allocating_storage() {
    let w = Workspace::new();
    for extra in [
        vec!["--no-session"],
        vec!["--app", "agent"],
        vec!["--app", "work"],
        vec!["--ephemeral"],
        vec!["--session", "foreign"],
        vec!["--continue"],
        vec!["--resume"],
        vec!["--remote", "user@example.org"],
        vec!["--worktree=scratch"],
        vec!["--web"],
        vec!["--web", "--serve"],
    ] {
        let response = run(w
            .command()
            .args(["work", "desk"])
            .args(&extra)
            .args(["-p", "/work list"]));
        assert!(!response.status.success(), "{extra:?}");
    }
    let root = workspace_home::root(&w.agent, None);
    assert!(!root.join("personal-workspace").exists());
    assert!(!personal_home::directory(&root).exists());
}

#[cfg(unix)]
#[test]
fn desk_rejects_redirected_workspace() {
    let w = Workspace::new();
    let root = workspace_home::root(&w.agent, None);
    fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(&w.cwd, root.join("personal-workspace")).unwrap();
    let response = desk(&w, &w.cwd, "/work list", None);
    assert!(!response.status.success());
    assert!(!personal_home::directory(&root).exists());
}

#[test]
fn local_handoff_requires_a_registered_target_and_deduplicates_pending_requests() {
    let w = Workspace::new();
    let other = w.root().join("elsewhere");
    fs::create_dir(&other).unwrap();
    let objective = "Review the parser";
    let dispatch = [
        "work",
        "dispatch",
        "parser",
        objective,
        "--accept",
        "file:parser.rs exists",
    ];
    assert!(!w.run(&dispatch).status.success());
    code(&w.run(&["work", "link", "parser"]), 0);
    code(&w.run(&["work", "link", "parser"]), 0);
    assert!(
        !run(w
            .command()
            .current_dir(&other)
            .args(["work", "link", "parser"]))
        .status
        .success()
    );
    code(&w.run(&dispatch), 0);
    code(&run(w.command().current_dir(&other).args(dispatch)), 0);
    let response = w.run(&["work", "portfolio", "--json"]);
    code(&response, 0);
    let tickets = json_output(&response);
    assert_eq!(tickets["projects"], serde_json::json!(["parser"]));
    assert_eq!(tickets["tickets"].as_array().unwrap().len(), 1);
    let row = &tickets["tickets"][0];
    assert_eq!(row["state"], "queued");
    assert_eq!(row["objective"], objective);
    assert!(row.get("binding").is_none());
    assert!(row["receipt"].is_null());
    let id = row["id"].as_str().unwrap();
    assert!(!w.run(&["work", "unlink", "parser"]).status.success());
    assert!(
        !run(w.command().current_dir(&other).args(["work", "take", id]))
            .status
            .success()
    );
    code(&w.run(&["work", "cancel", id]), 0);
    assert!(!w.run(&["work", "cancel", id]).status.success());
    code(&w.run(&["work", "unlink", "parser"]), 0);
    let last = json_output(&w.run(&["work", "portfolio", "--json"]));
    assert_eq!(last["tickets"][0]["state"], "cancelled");
    assert_eq!(last["projects"], serde_json::json!([]));
}

#[test]
fn portfolio_filters_local_receipts_with_no_model_or_cross_project_default() {
    let w = Workspace::new();
    let other = w.root().join("elsewhere");
    fs::create_dir(&other).unwrap();
    code(&w.run(&["work", "link", "api"]), 0);
    let elsewhere = |args: &[&str]| run(w.command().current_dir(&other).args(args));
    code(&elsewhere(&["work", "link", "api-v2"]), 0);
    code(
        &elsewhere(&[
            "work",
            "charter",
            "api-v2",
            "--revision",
            "0",
            "--goal",
            "OTHER_CHARTER",
        ]),
        0,
    );
    code(
        &w.run(&[
            "work",
            "dispatch",
            "api-v2",
            "OTHER_OBJECTIVE",
            "--accept",
            "file:OTHER_FILE exists",
        ]),
        0,
    );
    let upstream = json_output(&w.run(&["work", "portfolio", "api-v2", "--json"]));
    let prerequisite = upstream["tickets"][0]["id"].as_str().unwrap();
    code(
        &w.run(&[
            "work",
            "dispatch",
            "api",
            "Review the parser",
            "--accept",
            "file:x exists",
            "--after",
            prerequisite,
        ]),
        0,
    );
    code(
        &w.run(&[
            "work",
            "dispatch",
            "api",
            "Second task",
            "--accept",
            "file:y exists",
        ]),
        0,
    );
    let view = json_output(&w.run(&["work", "portfolio", "api", "--json"]));
    assert_eq!(view["projects"], serde_json::json!(["api"]));
    assert_eq!(view["charters"], serde_json::json!({}));
    let rows = view["tickets"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let ticket = rows
        .iter()
        .find(|r| r["objective"] == "Review the parser")
        .unwrap();
    let id = ticket["id"].as_str().unwrap();
    let exact = json_output(&w.run(&["work", "portfolio", id, "--json"]));
    assert_eq!(exact["tickets"], serde_json::json!([ticket]));
    assert_eq!(ticket["waitingFor"], serde_json::json!([prerequisite]));
    assert!(ticket["takeHint"].is_null());
    assert!(!exact.to_string().contains("OTHER_"));
    let command = format!("/work portfolio {id}");
    for args in [
        vec!["work", "portfolio", id],
        vec!["--offline", "work", "-p", command.as_str()],
    ] {
        let output = w.run(&args);
        code(&output, 0);
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("Review the parser") && text.contains(prerequisite),
            "{text}"
        );
        assert!(!text.contains("OTHER_") && !text.contains("Second task"));
    }
    for invalid in ["API", "ap", "api api-v2", "api/", "", &id[..8]] {
        let output = w.run(&["work", "portfolio", invalid, "--json"]);
        code(&output, 2);
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn scoped_receipts_never_follow_an_alias_into_another_directory() {
    let w = Workspace::new();
    code(&w.run(&["work", "link", "api"]), 0);
    code(
        &w.run(&[
            "work",
            "dispatch",
            "api",
            "RETIRED",
            "--accept",
            "file:x exists",
        ]),
        0,
    );
    let first = json_output(&w.run(&["work", "portfolio", "api", "--json"]));
    let id = first["tickets"][0]["id"].as_str().unwrap();
    code(&w.run(&["work", "cancel", id]), 0);
    code(&w.run(&["work", "unlink", "api"]), 0);
    let other = w.root().join("new project");
    fs::create_dir(&other).unwrap();
    code(
        &run(w
            .command()
            .current_dir(&other)
            .args(["work", "link", "api"])),
        0,
    );
    let current = json_output(&w.run(&["work", "portfolio", "api", "--json"]));
    assert_eq!(current["projects"], serde_json::json!(["api"]));
    assert_eq!(current["tickets"], serde_json::json!([]));
    code(&w.run(&["work", "portfolio", id]), 2);
    let all = json_output(&w.run(&["work", "portfolio", "--json"]));
    assert_eq!(all["tickets"][0]["objective"], "RETIRED");
}

#[test]
fn run_receipts_store_export_and_verify_costs_and_unknown_usage() {
    use kiana_session::acceptance::{AcceptanceFamily, AcceptanceLeaf};
    use kiana_session::personal_home::portfolio::{
        AcceptanceRecord, AttemptRecord, Conclusion, DeliveryRecord, EventRecord, EvidenceRef,
        FinalReport, InterruptionRecord, RunReceiptRecorder, SelectionRecord, TicketChange,
        TicketRecord, Totals, UsageRecord, UsageStatus,
    };

    let w = Workspace::new();
    let root = workspace_home::root(&w.agent, None);
    let mut recorder =
        RunReceiptRecorder::new("run-483-lib", "交付两份报告并处理一次退回").unwrap();
    for (id, after) in [("T-1", Vec::new()), ("T-2", vec!["T-1".to_owned()])] {
        recorder.add_ticket(TicketRecord {
            id: id.to_owned(),
            objective: format!("完成 {id}"),
            acceptance_criteria: vec![format!("file:{id}.md exists")],
            after,
            delivery: Some(DeliveryRecord {
                deliverable: format!("{id}.md"),
                out_of_scope: Vec::new(),
                sources: vec!["spec.md".to_owned()],
            }),
            changes: Vec::new(),
        });
    }
    recorder
        .change(
            "T-1",
            TicketChange {
                at_ms: 1_100,
                summary: "补充报告标题".to_owned(),
            },
        )
        .unwrap();
    assert!(
        recorder
            .change(
                "missing",
                TicketChange {
                    at_ms: 1_100,
                    summary: "不应写入".to_owned(),
                },
            )
            .is_err()
    );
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
    let attempt =
        |ticket: &str, number: u32, work_id: i64, model: &str, usage: UsageRecord| AttemptRecord {
            ticket_id: ticket.to_owned(),
            attempt: number,
            work_id: Some(work_id),
            run_id: Some(format!("work-run-{work_id}")),
            executor: "model".to_owned(),
            model: model.to_owned(),
            strength: Some("high".to_owned()),
            started_at_ms: 1_000 + u64::from(number) * 100,
            finished_at_ms: 1_050 + u64::from(number) * 100,
            terminal: "success".to_owned(),
            stop_reason: None,
            usage,
            usage_status: UsageStatus::Unknown,
        };
    recorder.attempt(attempt("T-1", 1, 21, "model-a", usage(100, 20, 0.01, 1)));
    recorder.attempt(attempt("T-1", 2, 22, "model-b", usage(120, 25, 0.02, 2)));
    recorder.attempt(attempt("T-2", 1, 23, "model-a", usage(80, 15, 0.03, 1)));
    recorder.selection(SelectionRecord {
        ticket_id: "T-1".to_owned(),
        candidates: vec!["model-a".to_owned(), "model-b".to_owned()],
        chosen: "model-a".to_owned(),
        reason: "首选执行者".to_owned(),
    });
    let failed = AcceptanceLeaf {
        criterion: "file:T-1.md exists".to_owned(),
        family: AcceptanceFamily::FileExists,
        checked: true,
        holds: false,
        detail: "file:T-1.md 缺失".to_owned(),
    };
    let mut first = AcceptanceRecord::from_leaf("T-1", 1, &failed);
    first.evidence = vec![EvidenceRef {
        seq: Some(1),
        sha256: None,
        artifact: None,
    }];
    first.returned = true;
    first.return_reason = Some("返工补齐报告标题".to_owned());
    recorder.acceptance(first);
    let passed = AcceptanceLeaf {
        criterion: "file:T-1.md exists".to_owned(),
        family: AcceptanceFamily::FileExists,
        checked: true,
        holds: true,
        detail: "file:T-1.md 存在".to_owned(),
    };
    let mut second = AcceptanceRecord::from_leaf("T-1", 2, &passed);
    second.evidence = vec![EvidenceRef {
        seq: Some(1),
        sha256: None,
        artifact: None,
    }];
    recorder.acceptance(second);
    let mut third = AcceptanceRecord::from_leaf("T-2", 1, &passed);
    third.criterion = "file:T-2.md exists".to_owned();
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
        question: "是否确认返工？".to_owned(),
    });
    recorder.final_report(FinalReport {
        text: "两份报告已交付；第一份退回返工后通过验收。".to_owned(),
        conclusions: vec![
            Conclusion {
                sentence: "T-1 经一次退回后通过验收。".to_owned(),
                evidence_ids: vec!["seq:1".to_owned()],
            },
            Conclusion {
                sentence: "T-2 通过验收。".to_owned(),
                evidence_ids: vec!["seq:2".to_owned()],
            },
        ],
    });

    let stored = recorder.write(&root).unwrap();
    assert_eq!(
        stored,
        root.join("personal-pm/work-runs")
            .join("run-483-lib")
            .join("work-run.json")
    );
    let read = RunReceiptRecorder::read(&root, "run-483-lib").unwrap();
    assert_eq!(read.run_id, "run-483-lib");
    assert_eq!(read.attempts.len(), 3);
    assert_eq!(read.attempts[0].usage_status, UsageStatus::Complete);
    assert_eq!(read.attempts[1].model, "model-b");
    assert_eq!(read.totals.usage_status, UsageStatus::Complete);
    let cost = read.totals.cost_usd.unwrap();
    assert!((cost - 0.06).abs() <= 1e-9, "{cost}");
    assert_eq!(read.totals.input_tokens, Some(300));
    assert_eq!(read.totals.output_tokens, Some(60));
    assert_eq!(read.totals.total_tokens, Some(360));
    assert_eq!(read.totals.tool_calls, Some(3));
    assert_eq!(read.totals.turns, Some(4));

    let exported = RunReceiptRecorder::export(&root, "run-483-lib").unwrap();
    RunReceiptRecorder::verify(&exported).unwrap();
    let value: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(value["receiptVersion"], 1);
    assert_eq!(value["payload"]["attempts"][2]["usageStatus"], "complete");
    assert_eq!(
        value["digest"],
        kiana_session::subagent::result::sha256_hex(
            kiana_session::work_ops::canonical_lexical_json(&value["payload"]).as_bytes()
        )
    );
    let mut tampered = value.clone();
    tampered["payload"]["totals"]["costUsd"] = serde_json::json!(0.07);
    assert!(
        RunReceiptRecorder::verify(&kiana_session::work_ops::canonical_lexical_json(&tampered))
            .is_err()
    );
    let mut invalid = value;
    invalid["payload"]["acceptance"][0]["holds"] = serde_json::json!(true);
    invalid["digest"] = serde_json::json!(kiana_session::subagent::result::sha256_hex(
        kiana_session::work_ops::canonical_lexical_json(&invalid["payload"]).as_bytes()
    ));
    assert!(
        RunReceiptRecorder::verify(&kiana_session::work_ops::canonical_lexical_json(&invalid))
            .is_err()
    );

    let mut unknown = RunReceiptRecorder::new("run-483-unknown", "外部命令行没有用量").unwrap();
    unknown.add_ticket(TicketRecord {
        id: "T-1".to_owned(),
        objective: "执行一次外部命令".to_owned(),
        acceptance_criteria: vec!["file:out.txt exists".to_owned()],
        after: Vec::new(),
        delivery: None,
        changes: Vec::new(),
    });
    unknown.attempt(AttemptRecord {
        ticket_id: "T-1".to_owned(),
        attempt: 1,
        work_id: None,
        run_id: None,
        executor: "shell".to_owned(),
        model: "unknown".to_owned(),
        strength: None,
        started_at_ms: 10,
        finished_at_ms: 20,
        terminal: "success".to_owned(),
        stop_reason: None,
        usage: UsageRecord::default(),
        usage_status: UsageStatus::Complete,
    });
    unknown.write(&root).unwrap();
    let read = RunReceiptRecorder::read(&root, "run-483-unknown").unwrap();
    assert_eq!(read.attempts[0].usage_status, UsageStatus::Unknown);
    assert_eq!(read.attempts[0].usage.input_tokens, None);
    assert_eq!(read.attempts[0].usage.cost_usd, None);
    assert_eq!(
        read.totals,
        Totals {
            usage_status: UsageStatus::Incomplete,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            total_tokens: None,
            cost_usd: None,
            tool_calls: None,
            turns: None,
        }
    );

    let mut partial = RunReceiptRecorder::new("run-483-partial", "只有部分用量").unwrap();
    partial.add_ticket(TicketRecord {
        id: "T-1".to_owned(),
        objective: "只报告总 token".to_owned(),
        acceptance_criteria: vec!["file:out.txt exists".to_owned()],
        after: Vec::new(),
        delivery: None,
        changes: Vec::new(),
    });
    partial.attempt(AttemptRecord {
        ticket_id: "T-1".to_owned(),
        attempt: 1,
        work_id: Some(31),
        run_id: None,
        executor: "model".to_owned(),
        model: "model-a".to_owned(),
        strength: None,
        started_at_ms: 10,
        finished_at_ms: 20,
        terminal: "success".to_owned(),
        stop_reason: None,
        usage: UsageRecord {
            total_tokens: Some(5),
            ..UsageRecord::default()
        },
        usage_status: UsageStatus::Unknown,
    });
    partial.write(&root).unwrap();
    let read = RunReceiptRecorder::read(&root, "run-483-partial").unwrap();
    assert_eq!(read.attempts[0].usage_status, UsageStatus::Incomplete);
    assert_eq!(read.totals.usage_status, UsageStatus::Incomplete);
    assert_eq!(read.totals.total_tokens, None);

    for bad in ["", ".", "..", "../escape", "a/b", "a\\b"] {
        assert!(RunReceiptRecorder::new(bad, "目标").is_err(), "{bad}");
        assert!(RunReceiptRecorder::read(&root, bad).is_err(), "{bad}");
        assert!(RunReceiptRecorder::export(&root, bad).is_err(), "{bad}");
    }
    assert!(RunReceiptRecorder::new("run-empty", "  ").is_err());
    assert!(RunReceiptRecorder::read(&root, "absent").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batch_reviews_every_target_then_runs_independent_workers_once() {
    use serde_json::{Value, json};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::method};

    let w = Workspace::new();
    let server = MockServer::start().await;
    Mock::given(method("POST")).respond_with(|request: &Request| {
        let input: Value = serde_json::from_slice(&request.body).unwrap();
        let used_tool = input["messages"].as_array().unwrap().iter().any(|m| m["role"] == "tool");
        let (delta, reason) = if used_tool {
            (json!({"role":"assistant","content":"PRIVATE_WORKER_RESPONSE"}), "stop")
        } else {
            (json!({"tool_calls":[{"index":0,"id":"call_read","type":"function",
                "function":{"name":"read","arguments":"{\"path\":\"fixture.txt\"}"}}]}), "tool_calls")
        };
        let chunk = json!({"id":"chatcmpl-pm","object":"chat.completion.chunk","created":0,"model":"pm-test",
            "choices":[{"index":0,"delta":delta,"finish_reason":reason}],
            "usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}});
        ResponseTemplate::new(200).set_body_raw(format!("data: {}\n\ndata: [DONE]\n\n",kiana_json::stringify(&chunk)), "text/event-stream")
    }).mount(&server).await;
    fs::write(w.agent.join("models.json"),kiana_json::stringify(&json!({"providers":{"fixture":{
        "api":"openai-completions","baseUrl":format!("{}/v1",server.uri()),"apiKey":"fixture-key",
        "models":[{"id":"pm-test","name":"PM test","contextWindow":64000,"maxTokens":2048,"input":["text"]}]
    }}}))).unwrap();
    fs::write(
        w.agent.join("settings.json"),
        r#"{"defaultProvider":"fixture","defaultModel":"pm-test"}"#,
    )
    .unwrap();
    let other = w.root().join("second project");
    fs::create_dir(&other).unwrap();
    for (alias, dir) in [("first", &w.cwd), ("second", &other)] {
        fs::write(dir.join("fixture.txt"), format!("PRIVATE_{alias}_CONTENT")).unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["add", "fixture.txt"],
            vec![
                "-c",
                "user.email=test@example.org",
                "-c",
                "user.name=Test",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(dir)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        code(
            &run(w.command().current_dir(dir).args(["work", "link", alias])),
            0,
        );
        code(
            &w.run(&[
                "work",
                "dispatch",
                alias,
                &format!("Read fixture.txt for {alias}"),
                "--accept",
                "file:fixture.txt exists",
            ]),
            0,
        );
    }
    let snapshot = || json_output(&w.run(&["work", "portfolio", "--json"]));
    let before = snapshot();
    let ticket = |alias: &str| {
        before["tickets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["project"] == alias)
            .unwrap()["id"]
            .as_str()
            .unwrap()
    };
    let a = ticket("first");
    let b = ticket("second");
    let path = other.to_str().unwrap();
    code(&w.run(&["work", "run", a, ".", b, "."]), 2);
    code(&w.run(&["work", "run", a, path, b, "."]), 2);
    code(
        &w.run(&["work", "run", "--preview", "--json", a, ".", b, path]),
        0,
    );
    assert_eq!(snapshot(), before);
    code(
        &w.run(&[
            "work",
            "dispatch",
            "first",
            "Read fixture.txt for integration",
            "--after",
            b,
            "--accept",
            "file:fixture.txt exists",
            "--after",
            a,
        ]),
        0,
    );
    let joined = snapshot();
    let downstream = joined["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["after"].as_array().unwrap().len() == 2)
        .unwrap();
    assert_eq!(downstream["waitingFor"].as_array().unwrap().len(), 2);
    let c = downstream["id"].as_str().unwrap();
    // Claim and preflight both enforce prerequisites. Supplying jobs in reverse
    // order must preserve caller row order but run dependent jobs last.
    assert!(!w.run(&["work", "take", c]).status.success());
    code(&w.run(&["work", "run", "--preview", c, ".", a, "."]), 2);
    let staged = w.run(&[
        "work",
        "run",
        "--preview",
        "--json",
        c,
        ".",
        a,
        ".",
        b,
        path,
    ]);
    code(&staged, 0);
    let preview = json_output(&staged);
    assert_eq!(preview["jobs"][0]["wave"], 2);
    assert_eq!(preview["jobs"][1]["wave"], 1);
    assert_eq!(preview["jobs"][2]["wave"], 1);
    assert_eq!(snapshot(), joined);
    assert!(server.received_requests().await.unwrap().is_empty());
    let batch = ["work", "run", "--json", c, ".", a, ".", b, path];
    let out = w.run(&batch);
    code(&out, 0);
    let report = json_output(&out);
    assert_eq!(report["jobs"].as_array().unwrap().len(), 3);
    assert_eq!(report["jobs"][0]["wave"], 2);
    for job in report["jobs"].as_array().unwrap() {
        assert_eq!(job["result"], "verified");
        assert_eq!(job["state"], "accepted");
        assert!(job["receipt"]["runId"].is_string());
        assert!(
            job["receipt"]["progress"]["workspaceRevision"]
                .as_str()
                .unwrap()
                .starts_with("git:")
        );
    }
    assert_ne!(
        report["jobs"][0]["receipt"]["workUid"],
        report["jobs"][1]["receipt"]["workUid"]
    );
    assert!(!report.to_string().contains("PRIVATE_"));
    assert!(!report.to_string().contains(path));
    code(&w.run(&batch), 2);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 6);
    for req in requests {
        let body = String::from_utf8_lossy(&req.body);
        assert!(
            !(body.contains("PRIVATE_first_CONTENT") && body.contains("PRIVATE_second_CONTENT"))
        );
    }

    // A worker's successful response with a missing required file cannot
    // authorize a later task. The dependent stays queued across restarts.
    code(
        &w.run(&[
            "work",
            "dispatch",
            "first",
            "Read fixture and check missing",
            "--accept",
            "file:does-not-exist.txt exists",
        ]),
        0,
    );
    let queued = snapshot();
    let failed = queued["tickets"][0]["id"].as_str().unwrap();
    code(
        &w.run(&[
            "work",
            "dispatch",
            "second",
            "Read fixture after missing",
            "--after",
            failed,
            "--accept",
            "file:fixture.txt exists",
        ]),
        0,
    );
    let new = snapshot();
    let follow = new["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["waitingFor"] == json!([failed]))
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let blocked = w.run(&["work", "run", "--json", failed, ".", follow, path]);
    code(&blocked, 1);
    let mut report_bytes = &blocked.stdout[..];
    let blocked: Value = serde_json::from_reader(&mut report_bytes).unwrap();
    assert_eq!(blocked["jobs"][0]["result"], "check_project");
    assert_eq!(blocked["jobs"][1]["result"], "blocked");
    assert_eq!(blocked["jobs"][1]["state"], "queued");
    assert!(blocked["jobs"][1]["receipt"].is_null());
    assert_eq!(server.received_requests().await.unwrap().len(), 8);
    code(&w.run(&["work", "run", "--preview", follow, path]), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desk_channels_require_profile_opt_in_and_share_only_an_explicit_note() {
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::method};
    let server = MockServer::start().await;
    let history = Arc::new(Mutex::new(Vec::new()));
    let writes = history.clone();
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let event = json!({"type":"home_message","at_ms":123,"seq":writes.lock().unwrap().len()+1,
            "device_capsule":body["device_capsule"],"data":{"text":body["text"]}});
            writes.lock().unwrap().push(event.clone());
            ResponseTemplate::new(200).set_body_json(json!({"event":event}))
        })
        .mount(&server)
        .await;
    let reads = history.clone();
    Mock::given(method("GET"))
        .respond_with(move |_: &Request| {
            ResponseTemplate::new(200).set_body_json(json!({"events":*reads.lock().unwrap()}))
        })
        .mount(&server)
        .await;
    let first = Workspace::new();
    let second = Workspace::new();
    let configure = |w: &Workspace, device: &str, channel: &str, valid: bool| {
        code(&desk(w, &w.cwd, "/work profile", None), 0);
        let status = json_output(&w.run(&["work", "home", "--json"]));
        let id = if valid {
            status["profileId"].as_str().unwrap()
        } else {
            "wrong-profile"
        };
        let data = json!({"enabled":true,"endpoint":server.uri(),"token":"local-test-only",
            "device_id":device,"label":device,"desk":{"profile_id":id,"channel":channel}});
        let file = w.agent.join("pm-sync.json");
        fs::write(&file, kiana_json::stringify(&data)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        }
    };
    let channel = uuid::Uuid::new_v4().to_string();
    configure(&first, "laptop", &channel, false);
    let read = |w: &Workspace| {
        let response = desk(w, &w.cwd, "/work timeline", None);
        code(&response, 0);
        String::from_utf8(response.stdout).unwrap()
    };
    assert!(read(&first).contains("Disabled"));
    assert!(server.received_requests().await.unwrap().is_empty());
    configure(&first, "laptop", &channel, true);
    code(
        &desk(
            &first,
            &first.cwd,
            "/work personal set 旅行 PRIVATE_NOTE",
            None,
        ),
        0,
    );
    code(
        &desk(
            &first,
            &first.cwd,
            "/work share next milestone  Tuesday",
            None,
        ),
        0,
    );
    configure(&second, "phone", &uuid::Uuid::new_v4().to_string(), true);
    assert!(!read(&second).contains("milestone"));
    configure(&second, "phone", &channel, true);
    let remote = read(&second);
    assert!(
        remote.contains("laptop") && remote.contains("next milestone Tuesday"),
        "{remote}"
    );
    code(&second.run(&["work", "link", "gallery"]), 0);
    let offer = desk(
        &first,
        &first.cwd,
        "/work offer phone gallery Review remote fixture --accept file:fixture.txt exists",
        None,
    );
    code(&offer, 0);
    let pending = desk(&second, &second.cwd, "/work incoming", None);
    code(&pending, 0);
    let message = String::from_utf8(pending.stdout).unwrap();
    assert!(
        message.contains("Review remote fixture") && message.contains("file:fixture.txt exists"),
        "{message}"
    );
    let id = message.split_whitespace().next().unwrap();
    assert!(String::from_utf8_lossy(&offer.stdout).contains(id));
    assert!(!read(&second).contains("Review remote fixture"));
    assert!(
        json_output(&second.run(&["work", "portfolio", "--json"]))["tickets"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let receive = format!("/work receive {id}");
    assert!(!desk(&first, &first.cwd, &receive, None).status.success());
    code(&desk(&second, &second.cwd, &receive, None), 0);
    let received = json_output(&second.run(&["work", "portfolio", "--json"]));
    assert_eq!(received["tickets"][0]["id"], id);
    assert_eq!(received["tickets"][0]["state"], "queued");
    assert!(received["tickets"][0]["receipt"].is_null());
    code(&second.run(&["work", "cancel", id]), 0);
    assert!(!desk(&second, &second.cwd, &receive, None).status.success());
    code(
        &desk(
            &second,
            &second.cwd,
            &format!("/work share-result {id}"),
            None,
        ),
        0,
    );
    let report = read(&first);
    assert!(
        report.contains("cancelled") && report.contains(id),
        "{report}"
    );
    assert!(!report.contains("Review remote fixture"));
    let events = history.lock().unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["data"]["text"], "next milestone  Tuesday");
    assert!(!events[0].to_string().contains("PRIVATE_NOTE"));
    assert!(!events[0].to_string().contains(&channel));
}

#[test]
fn charter_edits_require_the_project_and_current_revision() {
    let w = Workspace::new();
    code(&w.run(&["work", "link", "catalog"]), 0);
    let other = w.root().join("elsewhere");
    fs::create_dir(&other).unwrap();
    let edit = [
        "work",
        "charter",
        "catalog",
        "--revision",
        "0",
        "--goal",
        "保留离线目录",
        "--constraint",
        "保持升级兼容",
        "--must-not",
        "禁止上传用户数据",
    ];
    code(&run(w.command().current_dir(&other).args(edit)), 2);
    code(&w.run(&edit), 0);
    code(&w.run(&edit), 2);
    let show = || json_output(&w.run(&["work", "charter", "catalog", "--json"]));
    let first = show();
    assert_eq!(first["goal"], "保留离线目录");
    assert_eq!(first["revision"], 1);
    assert_eq!(first["constraints"][0], "保持升级兼容");
    assert_eq!(first["mustNot"][0], "禁止上传用户数据");
    code(
        &w.run(&[
            "work",
            "dispatch",
            "catalog",
            "read",
            "--accept",
            "file:foo exists",
        ]),
        0,
    );
    let view = || json_output(&w.run(&["work", "portfolio", "--json"]));
    let before = view();
    let id = before["tickets"][0]["id"].as_str().unwrap();
    assert_eq!(before["tickets"][0]["charter"]["revision"], 1);
    assert_eq!(before["tickets"][0]["outdated"], false);
    code(
        &w.run(&["work", "charter", "catalog", "--revision", "1", "--clear"]),
        0,
    );
    let after = show();
    assert_eq!(after["projectId"], first["projectId"]);
    assert_eq!(after["revision"], 2);
    assert!(after["goal"].is_null());
    assert!(after["mustNot"].as_array().unwrap().is_empty());
    assert_eq!(view()["tickets"][0]["outdated"], true);
    code(&w.run(&["work", "run", "--preview", id, "."]), 2);
    code(&w.run(&["work", "cancel", id]), 0);
}

#[test]
fn misplaced_model_options_never_turn_local_commands_into_prompts() {
    let w = Workspace::new();
    let root = workspace_home::root(&w.agent, None);
    for args in [
        &["--offline", "--max-turns", "5", "work", "link", "gallery"][..],
        &["--model", "example", "work", "portfolio", "--json"],
        &["work", "--max-turns", "5", "dispatch", "gallery", "private"],
        &["work", "--mode=text", "link", "gallery"],
    ] {
        let result = w.run(args);
        code(&result, 2);
        assert!(String::from_utf8_lossy(&result.stderr).contains("kiana work <command>"));
    }
    assert!(!root.join("personal-workspace").exists());
    code(&w.run(&["work", "link", "gallery"]), 0);
    let list = ["-p", "/work agenda"];
    let initial = w.run(&["--offline", "work", "desk", list[0], list[1]]);
    code(&initial, 0);
    for args in [
        ["--max-turns", "5", "work"],
        ["work", "--max-turns", "5"],
        ["--max-wall-clock-ms", "10000", "work"],
        ["work", "--max-tokens", "10000"],
        ["work", "--max-cost-usd", "0.2"],
    ] {
        let result = w.run(&[&["--offline"][..], &args, &list].concat());
        code(&result, 0);
        assert_eq!(result.stdout, initial.stdout);
    }
}

#[test]
fn work_is_the_personal_desk_while_named_commands_still_address_the_project() {
    let w = Workspace::new();
    let root = workspace_home::root(&w.agent, None);
    let help = w.run(&["work", "--help"]);
    code(&help, 0);
    assert!(String::from_utf8_lossy(&help.stdout).contains("Personal PM"));
    code(&w.run(&["work", "--offline", "--help"]), 0);
    code(&w.run(&["work", "--invalid-work-option"]), 5);
    assert!(!root.join("personal-workspace").exists());
    let setup = w.run(&[
        "--offline",
        "work",
        "-p",
        "/work personal set 周五 清点旅行相册",
    ]);
    code(&setup, 0);
    assert!(root.join("personal-workspace").is_dir());
    let explicit = w.run(&["--offline", "work", "desk", "-p", "/work personal"]);
    code(&explicit, 0);
    let short = w.run(&["--offline", "work", "--print", "/work personal"]);
    code(&short, 0);
    assert_eq!(explicit.stdout, short.stdout);
    assert!(String::from_utf8_lossy(&short.stdout).contains("清点旅行相册"));
    let mode = w.run(&[
        "work",
        "--offline",
        "--mode",
        "text",
        "-p",
        "/work personal",
    ]);
    code(&mode, 0);
    assert_eq!(mode.stdout, short.stdout);
    let project = ask(&w, &w.cwd, "/work personal", None);
    assert!(!project.status.success());
    assert!(!String::from_utf8_lossy(&project.stdout).contains("清点旅行相册"));
    code(&w.run(&["work", "link", "gallery"]), 0);
    assert_eq!(
        json_output(&w.run(&["work", "--offline", "portfolio", "--json"]))["projects"],
        serde_json::json!(["gallery"])
    );
}
