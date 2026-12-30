//! `panel_commands` 注册表、headless 文本与 `list_for_session` 的回归测试。
//!
//! 这些是 `tui-panels-design.md` §6.3/§9.1 新增的稳定面：面板命令与 28 个
//! 内置命令不重名，headless 文本的排序/清洗/空态必须与面板一致。

use kiana_core::slash_commands::BUILTIN_SLASH_COMMANDS;
use kiana_session::agent_session::sandbox_config::{SandboxStatus, SandboxStatusDegradation};
use kiana_session::background::journal::{BackgroundTaskJournal, MemoryTaskJournal};
use kiana_session::background::{BackgroundTaskRecord, BackgroundTaskStatus};
use kiana_session::panel_commands::{
    PANEL_COMMANDS, SANDBOX_COMMAND_USAGE, execute_headless, format_sandbox_status,
    format_task_records, is_panel_command, is_panel_command_text, panel_command_names,
};

fn record(
    task_id: &str,
    parent: &str,
    tool: &str,
    status: BackgroundTaskStatus,
    created: u64,
) -> BackgroundTaskRecord {
    BackgroundTaskRecord {
        version: 1,
        task_id: task_id.to_string(),
        parent_session_id: parent.to_string(),
        parent_turn_id: format!("tool:{task_id}"),
        tool: tool.to_string(),
        description: Some(format!("run {task_id}\nsecond line")),
        status,
        terminal_seq: if status.is_terminal() { 1 } else { 0 },
        terminal: None,
        output_path: format!("/tmp/{task_id}.output"),
        output_bytes: 0,
        output_truncated: false,
        notified: false,
        attempts: 1,
        created_at_ms: created,
        updated_at_ms: created,
        pid: None,
        process_start_token: None,
        work_backed: false,
        work_id: None,
        run_id: None,
        scope_work_id: None,
        scope_work_uid: None,
    }
}

#[test]
fn panel_commands_are_disjoint_from_builtins_and_extensions() {
    for command in PANEL_COMMANDS {
        assert!(
            BUILTIN_SLASH_COMMANDS
                .iter()
                .all(|builtin| builtin.name != command.name),
            "panel command {name} collides with a builtin",
            name = command.name
        );
        assert_ne!(command.name, "mcp");
        assert_ne!(command.name, "llama");
    }
    assert_eq!(
        panel_command_names().collect::<Vec<_>>(),
        vec![
            "permissions",
            "sandbox",
            "tasks",
            "work",
            "fleet",
            "workflow",
            "flow",
            "charter",
            "restore",
            "todos",
            "agents",
            "requirements",
            "context"
        ]
    );
    assert!(is_panel_command("permissions"));
    let sandbox = &PANEL_COMMANDS[1];
    assert_eq!(
        sandbox.description,
        "Inspect or override sandbox mode and backend for this session"
    );
    assert_eq!(
        sandbox.argument_hint,
        Some(
            "status | mode [auto|read-only|workspace-write|danger-full-access] | backend [auto|bubblewrap|landlock|seatbelt|none] | reset"
        )
    );
    assert!(sandbox.tui);
    assert!(is_panel_command("tasks"));
    assert!(is_panel_command("work"));
    assert!(is_panel_command("todos"));
    let flow = PANEL_COMMANDS
        .iter()
        .find(|command| command.name == "flow")
        .unwrap();
    assert_eq!(
        flow.description,
        "运行项目里的流程：列表、预览、运行、状态、继续、人工确认"
    );
    // 契约原文是 `run <name>`；两段式确认把 `--yes` 写进提示（已认可偏离）。
    assert_eq!(
        flow.argument_hint,
        Some(
            "list | preview <name> | run [--yes] <name> | status [run] | resume <run> | approve <run> | stop <run>"
        )
    );
    assert!(flow.tui);
    let todos = PANEL_COMMANDS
        .iter()
        .find(|command| command.name == "todos")
        .unwrap();
    assert_eq!(todos.description, "Show the session plan");
    assert_eq!(todos.argument_hint, None);
    assert!(todos.tui);
    let context = PANEL_COMMANDS.last().unwrap();
    assert_eq!(context.argument_hint, Some("all"));
    assert!(!context.tui);
    assert!(!is_panel_command("mcp"));
}

#[test]
fn command_text_matching_is_exact_and_ignores_surrounding_space() {
    assert!(is_panel_command_text("/tasks"));
    assert!(is_panel_command_text("  /tasks   "));
    assert!(is_panel_command_text("/tasks all"));
    assert!(is_panel_command_text("/work use 3"));
    assert!(is_panel_command_text("/flow"));
    assert!(is_panel_command_text("/flow list"));
    assert!(is_panel_command_text("/workflow list"));
    assert!(is_panel_command_text("/todos extra"));
    assert!(is_panel_command_text("/context"));
    assert!(is_panel_command_text(" /context\tall "));
    assert!(is_panel_command_text("/context foo"));
    assert!(!is_panel_command_text("/contextual"));
    assert!(is_panel_command_text("/requirements"));
    assert!(is_panel_command_text("/requirements --json"));
    assert!(!is_panel_command_text("/requirementsx"));
    assert!(!is_panel_command_text("/todos-extra"));
    assert!(!is_panel_command_text("/tasksfoo"));
    assert!(!is_panel_command_text("/mcp"));
    assert!(!is_panel_command_text("hello /tasks"));
}

#[test]
fn empty_task_list_reports_the_empty_state() {
    assert_eq!(format_task_records(&[]), "No background tasks.");
}

#[test]
fn task_records_are_sorted_sanitized_and_filtered_by_kind() {
    let records = vec![
        record(
            "task_b",
            "session_1",
            "bash",
            BackgroundTaskStatus::Completed,
            200,
        ),
        record(
            "task_a",
            "session_1",
            "agent",
            BackgroundTaskStatus::Running,
            100,
        ),
        record(
            "task_c",
            "session_1",
            "custom",
            BackgroundTaskStatus::Failed,
            300,
        ),
    ];
    let text = format_task_records(&records);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "Background tasks (3):");
    assert!(lines[1].starts_with("  [running] agent"), "{}", lines[1]);
    assert!(lines[1].contains("task_a"));
    assert!(lines[1].contains("output: /tmp/task_a.output"));
    assert!(lines[2].starts_with("  [completed] shell"), "{}", lines[2]);
    assert!(lines[2].contains("output: /tmp/task_b.output"));
    assert!(lines[3].starts_with("  [failed] custom"), "{}", lines[3]);
    assert!(
        !lines[3].contains("output:"),
        "unknown kinds do not expose output paths"
    );
    // 描述里的换行被折叠成单个空格。
    for line in &lines[1..] {
        assert!(!line.contains('\n'));
        assert!(!line.contains("second  line"));
    }
    assert!(text.contains("\"run task_a second line\""));
}

#[tokio::test]
async fn memory_journal_lists_only_the_requested_session_in_time_order() {
    let journal = MemoryTaskJournal::new();
    journal
        .save(record(
            "task_1",
            "session_1",
            "bash",
            BackgroundTaskStatus::Running,
            100,
        ))
        .await
        .unwrap();
    journal
        .save(record(
            "task_2",
            "session_2",
            "bash",
            BackgroundTaskStatus::Completed,
            50,
        ))
        .await
        .unwrap();
    journal
        .save(record(
            "task_3",
            "session_1",
            "agent",
            BackgroundTaskStatus::Failed,
            50,
        ))
        .await
        .unwrap();

    let listed = journal.list_for_session("session_1").await.unwrap();
    let ids: Vec<&str> = listed
        .iter()
        .map(|record| record.task_id.as_str())
        .collect();
    // 同 created_at_ms 时按 task id 稳定排序。
    assert_eq!(ids, vec!["task_3", "task_1"]);
    assert!(
        journal
            .list_for_session("session_3")
            .await
            .unwrap()
            .is_empty()
    );
}

use crate::session_support;

use std::sync::Arc;

use kiana_config::settings::{SandboxModeSetting, SandboxSettings, Settings, SettingsManager};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_resources::loader::{
    DefaultResourceLoader, DefaultResourceLoaderOptions, ResourceLoader,
};
use kiana_session::agent_session::AgentSession;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;

/// 最小会话夹具：in-memory settings/session，无扩展、无工具。
async fn session_fixture() -> AgentSession {
    session_fixture_with_settings(Settings::default()).await
}

async fn session_fixture_with_settings(settings: Settings) -> AgentSession {
    let temp = tempfile::tempdir().expect("temp");
    let cwd = temp.path().to_string_lossy().into_owned();
    let agent_dir = temp.path().join("agent").to_string_lossy().into_owned();
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    let settings_manager = SettingsManager::in_memory(settings);
    // `ResourceLoader` 在单线程 LocalSet 上运行（trait 不带 Send/Sync），与 SDK 一样用 Arc。
    #[allow(clippy::arc_with_non_send_sync)]
    let loader: Arc<dyn ResourceLoader> =
        Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: cwd.clone(),
            agent_dir: agent_dir.clone(),
            settings_manager: Some(settings_manager.clone()),
            no_skills: true,
            no_prompt_templates: true,
            no_themes: true,
            no_context_files: true,
            ..Default::default()
        }));
    loader.reload(None).await.expect("reload");
    let created = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.clone()),
        agent_dir: Some(agent_dir),
        model: kiana_ai::compat::get_model("anthropic", "claude-sonnet-4-5"),
        settings_manager: Some(settings_manager),
        session_manager: Some(SessionManager::in_memory(&cwd, None, None).expect("session")),
        resource_loader: Some(loader),
        no_tools: Some(NoTools::Builtin),
        ..Default::default()
    })
    .await
    .expect("create session");
    created.session
}

#[tokio::test(flavor = "current_thread")]
async fn sandbox_panel_status_and_bare_command_match() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        let status = session.sandbox_status();
        let bare = execute_headless(&session, "/sandbox")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            execute_headless(&session, " /sandbox\tstatus ").await,
            Some(Ok(bare.clone()))
        );
        let fields = [
            "Sandbox".to_string(),
            format!("  mode: {}", status.mode),
            format!("  requestedMode: {}", status.requested_mode),
            format!("  backend: {}", status.backend),
            format!("  requestedBackend: {}", status.requested_backend),
            format!("  platform: {}", status.platform),
            format!("  available: {}", status.available),
        ];
        assert!(bare.starts_with(&fields.join("\n")), "{bare}");

        let degraded = format_sandbox_status(&SandboxStatus {
            available: false,
            reason: Some("backend is unavailable".into()),
            degradation: Some(SandboxStatusDegradation {
                expected: "linux-bubblewrap",
                actual: "linux-landlock",
                unprotected_subpaths: vec!["/workspace/.git".into(), "/workspace/.kiana".into()],
            }),
            ..status
        });
        assert!(
            degraded.ends_with(concat!(
                "  available: false\n",
                "  reason: backend is unavailable\n",
                "  degradation: linux-bubblewrap -> linux-landlock\n",
                "    unprotected subpath: /workspace/.git\n",
                "    unprotected subpath: /workspace/.kiana",
            )),
            "{degraded}"
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn sandbox_panel_mode_and_reset_roundtrip() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture_with_settings(Settings {
            sandbox: Some(SandboxSettings {
                mode: SandboxModeSetting::WorkspaceWrite,
                ..Default::default()
            }),
            ..Default::default()
        })
        .await;
        session.set_permission_mode(PermissionMode::Workspace);
        let configured = session.sandbox_status();
        assert_eq!(configured.mode, "workspace-write");

        let changed = execute_headless(&session, "/sandbox mode read-only").await;
        let read_only = session.sandbox_status();
        assert_eq!(read_only.mode, "read-only");
        assert_eq!(read_only.requested_mode, "read-only");
        assert_eq!(changed, Some(Ok(format_sandbox_status(&read_only))));
        assert_eq!(
            execute_headless(&session, "/sandbox reset").await,
            Some(Ok(format_sandbox_status(&configured)))
        );
        assert_eq!(session.sandbox_status(), configured);

        session.set_permission_mode(PermissionMode::ReadOnly);
        let capped = session.sandbox_status();
        let rejected = execute_headless(&session, "/sandbox mode workspace-write")
            .await
            .unwrap()
            .unwrap();
        assert!(rejected.starts_with("rejected: "), "{rejected}");
        assert!(rejected.contains("permission mode read-only caps the sandbox"));
        assert!(rejected.ends_with(&format_sandbox_status(&capped)));
        assert_eq!(capped.mode, "read-only");
        assert_eq!(session.sandbox_status(), capped);
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "current_thread")]
async fn sandbox_panel_backend_unavailable_returns_exact_error() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        let before = session.sandbox_status();
        assert_eq!(
            execute_headless(&session, "/sandbox backend seatbelt").await,
            Some(Err(
                "sandbox backend 'seatbelt' is not available on linux".into()
            ))
        );
        assert_eq!(session.sandbox_status(), before);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn sandbox_panel_invalid_usage_returns_exact_constant() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        let before = session.sandbox_status();
        for input in [
            "/sandbox bogus",
            "/sandbox status extra",
            "/sandbox mode bogus",
            "/sandbox mode",
            "/sandbox mode read-only extra",
            "/sandbox backend bogus",
            "/sandbox backend",
            "/sandbox backend auto extra",
            "/sandbox reset extra",
        ] {
            assert_eq!(
                execute_headless(&session, input).await,
                Some(Err(SANDBOX_COMMAND_USAGE.to_string())),
                "{input}"
            );
        }
        assert_eq!(session.sandbox_status(), before);
    })
    .await;
}

#[test]
fn sandbox_panel_prefix_matching() {
    assert!(is_panel_command_text("/sandbox"));
    assert!(is_panel_command_text("/sandbox status"));
    assert!(is_panel_command_text(" /sandbox\tmode read-only "));
    assert!(!is_panel_command_text("/sandboxx"));
    assert!(!is_panel_command_text("hello /sandbox"));
}

#[tokio::test(flavor = "current_thread")]
async fn context_headless_accepts_only_the_all_argument() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        let summary = execute_headless(&session, "/context")
            .await
            .unwrap()
            .unwrap();
        assert!(summary.starts_with("Context Usage\n"));
        assert!(!summary.contains("Instruction Files"));
        let all = execute_headless(&session, " /context\tall ")
            .await
            .unwrap()
            .unwrap();
        assert!(all.starts_with(&summary));
        assert!(all.contains("\nSegments\n"));
        assert!(!all.contains("Instruction diagnostics"));
        assert_eq!(
            execute_headless(&session, "/context foo").await,
            Some(Err("Usage: /context [all | peek | undo [id]]".into()))
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn execute_headless_outputs_permissions_and_tasks_text_without_a_model() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        let permissions = execute_headless(&session, "/permissions")
            .await
            .expect("panel command")
            .expect("text");
        assert!(
            permissions.starts_with("Permissions\n  mode:"),
            "{permissions}"
        );
        assert!(permissions.contains("  workspace roots: "), "{permissions}");
        assert!(permissions.contains("  allow:\n"), "{permissions}");
        assert!(permissions.contains("  ask:\n"), "{permissions}");
        assert!(permissions.contains("  deny:\n"), "{permissions}");
        assert!(
            permissions.contains("  session approvals: "),
            "{permissions}"
        );

        let tasks = execute_headless(&session, "/tasks")
            .await
            .expect("panel command")
            .expect("text");
        assert!(tasks.contains("Background tasks are not enabled for this session."));
        assert!(tasks.contains("当前 Work"));

        match execute_headless(&session, "/tasks all").await {
            Some(Err(message)) => assert_eq!(message, "Usage: /tasks"),
            other => panic!("unexpected result: {other:?}"),
        }
        assert!(execute_headless(&session, "/settings").await.is_none());
        assert!(execute_headless(&session, "hello there").await.is_none());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn permissions_text_sanitizes_repository_controlled_rule_text() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        session.set_permission_rules(vec![PermissionRule::Tool {
            pattern: "rule\u{1b}]0;spoof\u{7}".to_string(),
            decision: RuleDecision::Deny,
            reason: None,
        }]);
        let text = execute_headless(&session, "/permissions")
            .await
            .expect("panel command")
            .expect("text");
        assert!(text.contains("rule"), "{text}");
        assert!(
            !text.contains('\u{1b}'),
            "escape sequence leaked into /permissions: {text:?}"
        );
        assert!(
            !text.contains('\u{7}'),
            "control character leaked into /permissions: {text:?}"
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn todos_headless_formats_plan_steps_safely() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        use kiana_session::agent_session::{PlanStep, PlanStepStatus, SessionPlanState};

        let session = session_fixture().await;
        session.set_plan_state(SessionPlanState {
            steps: [
                ("\x1b[31mA\x1b[0m", PlanStepStatus::Completed),
                ("B\x00", PlanStepStatus::InProgress),
                ("C\nmore", PlanStepStatus::Pending),
            ]
            .into_iter()
            .map(|(step, status)| PlanStep {
                step: step.into(),
                status,
                active_form: None,
            })
            .collect(),
            ..Default::default()
        });
        assert_eq!(
            execute_headless(&session, "/todos").await,
            Some(Ok(
                "Plan (1/3)\n  [completed] A\n  [in_progress] B\n  [pending] C more".into()
            ))
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn todos_headless_reports_empty_plan_and_rejects_arguments() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        assert_eq!(
            execute_headless(&session, " /todos ").await,
            Some(Ok("No plan for this session.".into()))
        );
        assert_eq!(
            execute_headless(&session, "/todos extra").await,
            Some(Err("Usage: /todos".into()))
        );
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn headless_dispatch_rejects_invalid_plan_subcommands() {
    session_support::run(async {
        let _engine = session_support::install_engine();
        let session = session_fixture().await;
        for text in ["/plan foo", "/plan unknown"] {
            assert!(is_panel_command_text(text));
            assert_eq!(
                execute_headless(&session, text).await,
                Some(Err("Usage: /plan [prompt|status|edit|approve|off]".into()))
            );
        }
        assert!(!is_panel_command_text("/plan edit the design"));
        assert!(!is_panel_command_text("/plan status"));
    })
    .await;
}
