use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::faux_assistant_message;
use kiana_ai::types::{Message, Model, Usage, UsageCost};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_core::slash_commands::{
    HeadlessPolicy, WORK_WRITE_SUBCOMMANDS, builtin_slash_commands, lookup_command_metadata,
};
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_ext_api::{BoxFuture, LocalBoxFuture};
use kiana_server::{
    PrintErrorSink, PrintModeOptions, PrintOutputMode, PrintRuntimeHost, PrintSession, RawStdout,
    run_print_mode_with_host_and_error_sink,
};
use kiana_session::agent_session::goal::{GoalStatus, GoalStopReason, SessionGoalState};
use kiana_session::agent_session::{AgentSessionError, PromptOptions, SessionStats};
use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session::{AgentSession, panel_commands};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::task::LocalSet;

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("kiana-headless-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }

    async fn session(
        &self,
        settings: SettingsManager,
        continuity: Option<ContinuityOptions>,
    ) -> AgentSession {
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        create_agent_session(CreateAgentSessionOptions {
            continuity,
            cwd: Some(self.path().to_owned()),
            agent_dir: Some(self.path().to_owned()),
            settings_manager: Some(settings),
            model_runtime: Some(model_runtime),
            session_manager: Some(SessionManager::in_memory(self.path(), None, None).unwrap()),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .session
    }

    async fn empty_session(&self) -> AgentSession {
        self.session(SettingsManager::in_memory(Default::default()), None)
            .await
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Output {
    stdout: Mutex<String>,
    stderr: Mutex<String>,
}

impl RawStdout for Output {
    fn write_raw(&self, text: &str) {
        self.stdout.lock().unwrap().push_str(text);
    }

    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn take_over(&self) {}
}

impl PrintErrorSink for Output {
    fn write_line(&self, text: &str) {
        let mut stderr = self.stderr.lock().unwrap();
        stderr.push_str(text);
        stderr.push('\n');
    }
}

struct RecordingSession {
    session: AgentSession,
    prompts: Mutex<Vec<String>>,
}

#[async_trait(?Send)]
impl PrintSession for RecordingSession {
    fn agent_session(&self) -> AgentSession {
        self.session.clone()
    }

    fn session_id(&self) -> String {
        self.session.session_id()
    }

    fn session_stats(&self) -> SessionStats {
        self.session.get_session_stats()
    }

    fn messages(&self) -> Vec<AgentMessage> {
        // A handled command must never print the previous assistant response.
        let mut previous = faux_assistant_message("Assistant response", Default::default());
        previous.timestamp = 0;
        let mut messages = vec![AgentMessage::Standard(Message::Assistant(previous))];
        if !self.prompts.lock().unwrap().is_empty() {
            messages.push(AgentMessage::Standard(Message::Assistant(
                faux_assistant_message("Current response", Default::default()),
            )));
        }
        messages
    }

    async fn prompt(&self, text: String, _: PromptOptions) -> Result<(), AgentSessionError> {
        self.prompts.lock().unwrap().push(text);
        Ok(())
    }

    fn goal_state(&self) -> Option<SessionGoalState> {
        let state = self.session.goal_state();
        state.has_goal().then_some(state)
    }

    fn save_goal_state(&self, state: SessionGoalState) -> Result<SessionGoalState, String> {
        self.session
            .save_goal_state(state)
            .map_err(|error| error.to_string())
    }
}

type DoctorReport = Option<Result<(String, i32), String>>;

struct Host {
    session: Arc<RecordingSession>,
    report: DoctorReport,
    doctor_args: Mutex<Vec<String>>,
}

#[async_trait(?Send)]
impl PrintRuntimeHost for Host {
    fn session(&self) -> Arc<dyn PrintSession> {
        self.session.clone()
    }

    fn set_rebind_session(&self, _: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>) {}

    async fn new_session(
        &self,
        _: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        unreachable!()
    }

    async fn fork(&self, _: String, _: Option<ForkOptions>) -> Result<ForkSessionResult, String> {
        unreachable!()
    }

    async fn switch_session(
        &self,
        _: String,
        _: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        unreachable!()
    }

    async fn dispose(&self) {}

    async fn doctor_report(&self, args: &str) -> DoctorReport {
        self.doctor_args.lock().unwrap().push(args.to_owned());
        self.report.clone()
    }
}

#[derive(Debug)]
struct Invocation {
    exit: i32,
    stdout: String,
    stderr: String,
    prompts: Vec<String>,
    doctor_args: Vec<String>,
}

impl Invocation {
    fn assert_local_success(&self) {
        assert_eq!(self.exit, 0, "{self:?}");
        assert!(self.stderr.is_empty(), "{self:?}");
        assert!(!self.stdout.is_empty(), "{self:?}");
        assert!(!self.stdout.contains('\x1b'), "{self:?}");
        assert!(self.prompts.is_empty(), "{self:?}");
    }
}

async fn invoke(
    session: &AgentSession,
    mode: PrintOutputMode,
    text: &str,
    report: DoctorReport,
) -> Invocation {
    let host = Arc::new(Host {
        session: Arc::new(RecordingSession {
            session: session.clone(),
            prompts: Mutex::new(Vec::new()),
        }),
        report,
        doctor_args: Mutex::new(Vec::new()),
    });
    let output = Arc::new(Output::default());
    let exit = run_print_mode_with_host_and_error_sink(
        host.clone(),
        PrintModeOptions {
            mode,
            initial_message: Some(text.to_owned()),
            ..Default::default()
        },
        output.clone(),
        output.clone(),
    )
    .await;
    Invocation {
        exit,
        stdout: std::mem::take(&mut *output.stdout.lock().unwrap()),
        stderr: std::mem::take(&mut *output.stderr.lock().unwrap()),
        prompts: std::mem::take(&mut *host.session.prompts.lock().unwrap()),
        doctor_args: std::mem::take(&mut *host.doctor_args.lock().unwrap()),
    }
}

async fn text(session: &AgentSession, command: &str) -> Invocation {
    invoke(session, PrintOutputMode::Text, command, None).await
}

#[tokio::test]
async fn dispatch_matrix() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            let mut counts = [0; 4];
            for command in builtin_slash_commands() {
                let metadata = lookup_command_metadata(&command.name).unwrap();
                let input = match command.name.as_str() {
                    "ide" => "/ide status".to_owned(),
                    "worktree" => "/worktree list".to_owned(),
                    name => format!("/{name}"),
                };
                let outcome = text(&session, &input).await;
                match metadata.headless_policy {
                    HeadlessPolicy::Text => {
                        counts[0] += 1;
                        outcome.assert_local_success();
                    }
                    HeadlessPolicy::Host | HeadlessPolicy::Unsupported => {
                        let host = metadata.headless_policy == HeadlessPolicy::Host;
                        counts[if host { 1 } else { 2 }] += 1;
                        assert_eq!(outcome.exit, 2, "{input}: {outcome:?}");
                        assert!(outcome.stdout.is_empty(), "{input}: {outcome:?}");
                        assert_eq!(
                            outcome.stderr,
                            format!("{input} is not available in non-interactive mode\n")
                        );
                        assert!(outcome.prompts.is_empty(), "{input}: {outcome:?}");
                        assert_eq!(outcome.doctor_args.len(), usize::from(host));
                    }
                    HeadlessPolicy::Prompt => {
                        counts[3] += 1;
                        match command.name.as_str() {
                            // The preexisting integration layer runs after the WP15 policy gate.
                            "ide" => outcome.assert_local_success(),
                            "goal" => outcome.assert_local_success(),
                            "commit" | "pr" | "worktree" | "review" | "security-review" => {
                                assert_eq!(outcome.exit, 1, "{input}: {outcome:?}");
                                assert!(outcome.prompts.is_empty());
                                assert!(
                                    outcome.stderr.contains("Not a git repository"),
                                    "{outcome:?}"
                                );
                            }
                            "init" => {
                                assert_eq!(outcome.exit, 0, "{input}: {outcome:?}");
                                assert!(outcome.stderr.is_empty(), "{input}: {outcome:?}");
                                assert_eq!(outcome.prompts, [input]);
                            }
                            _ => {
                                assert_eq!(outcome.exit, 2, "{input}: {outcome:?}");
                                assert!(outcome.stdout.is_empty(), "{input}: {outcome:?}");
                                assert_eq!(
                                    outcome.stderr,
                                    format!("{input} is not available in non-interactive mode\n")
                                );
                                assert!(outcome.prompts.is_empty(), "{input}: {outcome:?}");
                            }
                        }
                    }
                }
            }
            assert_eq!(counts, [5, 1, 7, 36]);

            let queue = text(&session, "/queue").await;
            assert_eq!(queue.exit, 2);
            assert_eq!(
                queue.stderr,
                "/queue is not available in non-interactive mode\n"
            );
            assert!(queue.prompts.is_empty());
            let checkpoint = text(&session, "/checkpoint").await;
            assert_eq!(checkpoint.exit, 2);
            assert_eq!(
                checkpoint.stderr,
                "/rewind is not available in non-interactive mode\n"
            );
            assert!(checkpoint.prompts.is_empty());
        })
        .await;
}

#[tokio::test]
async fn init_with_leading_whitespace_reaches_prompt_with_arguments() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            let outcome = text(&session, "  /init focus on scripts").await;
            assert_eq!(outcome.exit, 0, "{outcome:?}");
            assert!(outcome.stderr.is_empty(), "{outcome:?}");
            assert_eq!(outcome.prompts, ["/init focus on scripts"]);
        })
        .await;
}

#[tokio::test]
async fn help_lists_builtin_and_panel_without_interactive_shortcuts_and_filters_query() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            let help = text(&session, "/help").await;
            help.assert_local_success();
            let actual: Vec<_> = help
                .stdout
                .lines()
                .map(|line| {
                    let (command, description) = line.split_once("  ").unwrap();
                    assert!(!description.is_empty());
                    command.strip_prefix('/').unwrap()
                })
                .collect();
            let mut expected: Vec<_> = builtin_slash_commands()
                .iter()
                .map(|entry| entry.name.as_str())
                .chain(
                    panel_commands::PANEL_COMMANDS
                        .iter()
                        .map(|entry| entry.name),
                )
                .collect();
            expected.sort_unstable();
            assert_eq!(actual, expected);
            assert!(actual.windows(2).all(|pair| pair[0] < pair[1]));
            assert!(!actual.contains(&"mcp"));
            assert!(!actual.contains(&"agent") && !actual.contains(&"queue"));
            let filtered = text(&session, "  /help  AUTOcompact ").await;
            filtered.assert_local_success();
            assert_eq!(
                filtered.stdout,
                "/autocompact  Show or toggle automatic context compaction\n"
            );
            let missing = text(&session, "/help very-unlikely-search").await;
            missing.assert_local_success();
            assert_eq!(
                missing.stdout,
                "No commands match \"very-unlikely-search\"\n"
            );
        })
        .await;
}

#[tokio::test]
async fn unregistered_commands_do_not_start_turns_or_echo_arguments() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            for command in [
                "/unregistered ask",
                "/mcp",
                "  /mcp list  ",
                "/comapct private",
                "/clear",
                "/exit",
            ] {
                let outcome = text(&session, command).await;
                assert_eq!(outcome.exit, 2, "{outcome:?}");
                assert!(outcome.prompts.is_empty());
                assert!(outcome.stdout.is_empty());
                assert!(outcome.stderr.contains("Unknown command"));
                assert!(!outcome.stderr.contains("private"));
                if command.starts_with("/comapct") {
                    assert!(outcome.stderr.contains("/compact"));
                }
            }
            for literal in [
                "/tmp/project/source.rs",
                "Explain /unregistered",
                "Explain /init",
            ] {
                let outcome = text(&session, literal).await;
                assert_eq!(outcome.prompts, [literal]);
            }
        })
        .await;
}

#[tokio::test]
async fn panel_commands_unchanged() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            for command in [
                "/permissions",
                "/sandbox status",
                "/tasks",
                "/restore list",
                "/todos",
                "/work",
                "/work list",
                "/work bogus",
                "/requirements",
                "/requirements --json",
            ] {
                let expected = panel_commands::execute_headless(&session, command)
                    .await
                    .unwrap();
                let outcome = text(&session, command).await;
                assert!(outcome.prompts.is_empty(), "{outcome:?}");
                match expected {
                    Ok(stdout) => {
                        outcome.assert_local_success();
                        assert_eq!(outcome.stdout, format!("{stdout}\n"));
                    }
                    Err(stderr) => {
                        assert_eq!(outcome.exit, 1, "{outcome:?}");
                        assert_eq!(outcome.stderr, format!("{stderr}\n"));
                        assert!(outcome.stdout.is_empty());
                    }
                }
            }
        })
        .await;
}

#[tokio::test]
async fn doctor_via_host_hook() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            for (report, exit, stdout, stderr) in [
                (
                    None,
                    2,
                    "",
                    "/doctor is not available in non-interactive mode\n",
                ),
                (
                    Some(Ok(("{\"status\":\"ok\",\"checks\":[]}\n".to_owned(), 0))),
                    0,
                    "{\"status\":\"ok\",\"checks\":[]}\n",
                    "",
                ),
                (
                    Some(Ok(("{\"status\":\"fail\",\"checks\":[]}".to_owned(), 1))),
                    1,
                    "{\"status\":\"fail\",\"checks\":[]}",
                    "",
                ),
                (
                    Some(Err("Diagnostics failed".to_owned())),
                    1,
                    "",
                    "Diagnostics failed\n",
                ),
            ] {
                let outcome =
                    invoke(&session, PrintOutputMode::Text, "/doctor --json", report).await;
                assert_eq!(outcome.exit, exit, "{outcome:?}");
                assert_eq!(outcome.stdout, stdout);
                assert_eq!(outcome.stderr, stderr);
                assert_eq!(outcome.doctor_args, ["--json"]);
                assert!(outcome.prompts.is_empty());
            }
            for mode in [PrintOutputMode::Json, PrintOutputMode::JsonResult] {
                let report = "{\"checks\":[]}";
                let outcome = invoke(
                    &session,
                    mode,
                    "/doctor --json",
                    Some(Ok((report.to_owned(), 0))),
                )
                .await;
                outcome.assert_local_success();
                assert_eq!(outcome.doctor_args, ["--json"]);
                let rows = outcome
                    .stdout
                    .lines()
                    .map(|line| kiana_json::parse(line).unwrap())
                    .collect::<Vec<_>>();
                if mode == PrintOutputMode::Json {
                    assert_eq!(rows[0]["type"], "session");
                }
                let result = rows.last().unwrap();
                assert_eq!(result["type"], "result");
                assert_eq!(result["result"], report);
                assert_eq!(result["num_turns"], 0);
            }
            let bogus = text(&session, "/doctor --bogus").await;
            assert_eq!(bogus.exit, 1);
            assert_eq!(bogus.stderr, "Usage: /doctor [--json]\n");
            assert!(bogus.stdout.is_empty());
            assert!(bogus.doctor_args.is_empty());
            assert!(bogus.prompts.is_empty());
        })
        .await;
}

#[tokio::test]
async fn builtin_commands_except_init_never_reach_the_model_in_print_mode() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            for command in builtin_slash_commands() {
                let input = match command.name.as_str() {
                    "ide" => "/ide status".to_owned(),
                    "worktree" => "/worktree list".to_owned(),
                    name => format!("/{name}"),
                };
                let outcome = text(&session, &input).await;
                assert!(
                    outcome
                        .prompts
                        .iter()
                        .all(|prompt| command.name == "init" || !prompt.starts_with('/')),
                    "{input} sent a builtin slash command to the model: {outcome:?}"
                );
                if lookup_command_metadata(&command.name)
                    .unwrap()
                    .headless_policy
                    != HeadlessPolicy::Prompt
                    || !matches!(
                        command.name.as_str(),
                        "ide"
                            | "review"
                            | "commit"
                            | "pr"
                            | "worktree"
                            | "security-review"
                            | "init"
                    )
                {
                    assert!(
                        outcome.prompts.is_empty(),
                        "{input} unexpectedly prompted the model: {outcome:?}"
                    );
                }
            }
        })
        .await;
}

#[tokio::test]
async fn json_modes_do_not_intercept_wp15_builtin_commands() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            for mode in [PrintOutputMode::Json, PrintOutputMode::JsonResult] {
                for input in ["/help", "/status", "/queue", "/rewind"] {
                    let outcome = invoke(&session, mode, input, None).await;
                    assert_eq!(outcome.exit, 0, "{outcome:?}");
                    assert_eq!(outcome.prompts, [input]);
                    assert!(outcome.stdout.contains("Current response"), "{outcome:?}");
                    assert!(
                        !outcome.stdout.contains("Assistant response"),
                        "{outcome:?}"
                    );
                    assert!(outcome.doctor_args.is_empty());
                    assert!(outcome.stderr.is_empty());
                }
            }
        })
        .await;
}

#[tokio::test]
async fn readonly_json_keys_and_values_are_stable() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            let agent = session.agent();
            agent.set_model(Model {
                id: "snapshot-model".to_owned(),
                provider: "snapshot-provider".to_owned(),
                context_window: Some(0),
                ..agent.model()
            });
            for (provider, model, input, output, cache_read, cache_write, cost) in [
                ("test", "alpha", 10, 20, 30, 40, 0.25),
                ("test", "beta", 10, 30, 50, 0, 0.75),
            ] {
                session
                    .with_session_manager_mut(|manager| {
                        manager.append_usage(
                            "test",
                            provider,
                            model,
                            Usage {
                                input,
                                output,
                                cache_read,
                                cache_write,
                                total_tokens: input + output + cache_read + cache_write,
                                cost: UsageCost {
                                    total: cost,
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                            None,
                        )
                    })
                    .unwrap();
            }
            for (command, keys) in [
                (
                    "/status --json",
                    &[
                        "version",
                        "model",
                        "provider",
                        "sessionId",
                        "cwd",
                        "permissionMode",
                        "configFiles",
                        "backgroundUsage",
                    ][..],
                ),
                ("/cost --json", &["totalCostUsd", "breakdown"][..]),
                (
                    "/usage --json",
                    &[
                        "input",
                        "output",
                        "cacheRead",
                        "cacheWrite",
                        "total",
                        "cacheHitRate",
                        "cacheReadEvidence",
                        "contextPercent",
                    ][..],
                ),
                (
                    "/context --json",
                    &[
                        "tokens",
                        "contextWindow",
                        "percent",
                        "remaining",
                        "messageCount",
                        "toolResultCount",
                    ][..],
                ),
            ] {
                let outcome = text(&session, command).await;
                outcome.assert_local_success();
                assert_eq!(outcome.stdout.lines().count(), 1);
                let value: Value = kiana_json::parse(&outcome.stdout).unwrap();
                let actual: Vec<_> = value
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect();
                assert_eq!(actual, keys);
                match command {
                    "/status --json" => {
                        assert_eq!(value["sessionId"], session.session_id());
                        assert_eq!(value["cwd"], project.path());
                        let config_files = value["configFiles"].as_object().unwrap();
                        assert!(config_files.contains_key("global"));
                        assert!(config_files.contains_key("project"));
                        assert!(!config_files.contains_key("sessionFile"));
                        assert_eq!(value["model"], "snapshot-model");
                        assert_eq!(value["provider"], "snapshot-provider");
                        assert_eq!(text(&session, command).await.stdout, outcome.stdout);
                    }
                    "/cost --json" => {
                        assert!(
                            outcome
                                .stdout
                                .starts_with("{\"totalCostUsd\":1,\"breakdown\":[")
                        );
                        let breakdown = value["breakdown"].as_array().unwrap();
                        assert_eq!(breakdown.len(), 2);
                        for row in breakdown {
                            let keys: Vec<_> = row
                                .as_object()
                                .unwrap()
                                .keys()
                                .map(String::as_str)
                                .collect();
                            assert_eq!(keys, ["key", "cost", "tokens"]);
                        }
                    }
                    "/usage --json" => assert_eq!(
                        value,
                        json!({
                            "input": 20, "output": 50, "cacheRead": 80, "cacheWrite": 40,
                            "total": 190, "cacheHitRate": "n/a",
                            "cacheReadEvidence": {"reportedRead": 0, "reportedPrompt": 0,
                                "reportedRequests": 0, "unreportedRequests": 0, "legacyUnknown": true},
                            "contextPercent": null
                        })
                    ),
                    "/context --json" => assert_eq!(
                        value,
                        json!({
                            "tokens": null, "contextWindow": 0, "percent": null, "remaining": null,
                            "messageCount": 0, "toolResultCount": 0
                        })
                    ),
                    _ => unreachable!(),
                }
            }
        })
        .await;
}

#[tokio::test]
async fn autocompact_updates_settings_and_rejects_invalid_arguments() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let file = project.0.join("settings.json");
            fs::write(&file, "{\"theme\":\"dark\",\"settingsVersion\":1}\n").unwrap();
            let settings = SettingsManager::create(project.path(), project.path());
            let session = project.session(settings, None).await;
            assert_eq!(
                text(&session, "/autocompact").await.stdout,
                "auto-compact: on\n"
            );
            let off = text(&session, "/autocompact off").await;
            off.assert_local_success();
            assert_eq!(off.stdout, "auto-compact: off\n");
            assert!(!session.auto_compaction_enabled());
            let after_off = fs::read_to_string(&file).unwrap();
            assert_eq!(
                kiana_json::parse(&after_off).unwrap(),
                json!({"theme": "dark", "settingsVersion": 1, "compaction": {"enabled": false}})
            );
            let invalid = text(&session, "/autocompact bogus").await;
            assert_eq!(invalid.exit, 1);
            assert_eq!(invalid.stderr, "Usage: /autocompact [on|off]\n");
            assert!(invalid.prompts.is_empty());
            assert_eq!(fs::read_to_string(&file).unwrap(), after_off);

            fs::write(&file, "{\"compaction\":").unwrap();
            let broken = text(&session, "/autocompact on").await;
            assert_eq!(broken.exit, 1, "{broken:?}");
            assert!(broken.prompts.is_empty());
            assert_eq!(fs::read_to_string(&file).unwrap(), "{\"compaction\":");
            assert!(!session.auto_compaction_enabled());

            fs::write(&file, after_off).unwrap();
            let on = text(&session, "/autocompact on").await;
            on.assert_local_success();
            assert_eq!(on.stdout, "auto-compact: on\n");
            assert!(session.auto_compaction_enabled());
        })
        .await;
}

#[tokio::test]
async fn work_writes_are_rejected_before_legacy_dispatch() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            for enabled in [false, true] {
                let file = project.0.join("settings.json");
                let config =
                    format!("{{\"settingsVersion\":1,\"workbench\":{{\"enabled\":{enabled}}}}}\n");
                fs::write(&file, &config).unwrap();
                let settings = SettingsManager::create(project.path(), project.path());
                let continuity = enabled.then(|| ContinuityOptions {
                    checkpoints: false,
                    work: true,
                    ..ContinuityOptions::checkpoints_only(project.0.join("state"))
                });
                let session = project.session(settings, continuity).await;
                let work = if enabled {
                    let header = session
                        .create_work("Preserve this Work", Vec::new())
                        .await
                        .unwrap();
                    session.set_active_work(Some(header.work_id));
                    Some(header)
                } else {
                    None
                };
                let before = session.session_manager().get_entries();
                let listed = text(&session, "/work list").await;
                listed.assert_local_success();
                if let Some(header) = &work {
                    let snapshot = kiana_json::parse(&listed.stdout).unwrap();
                    assert_eq!(snapshot.as_array().unwrap().len(), 1);
                    assert_eq!(snapshot[0]["work_uid"], header.work_uid);
                    let status = text(
                        &session,
                        &format!("/work status {} --json", header.work_uid),
                    )
                    .await;
                    status.assert_local_success();
                    assert_eq!(
                        kiana_json::parse(&status.stdout).unwrap()["work_uid"],
                        header.work_uid
                    );
                    let unknown_work = text(&session, "/work budget missing").await;
                    assert_eq!(unknown_work.exit, 1);
                    assert_eq!(
                        kiana_json::parse(unknown_work.stderr.trim()).unwrap()["code"],
                        "E_NOT_FOUND"
                    );
                    assert!(unknown_work.prompts.is_empty());
                } else {
                    assert_eq!(
                        listed.stdout,
                        "Work ledger is not enabled for this session.\n"
                    );
                }
                let blocked_writes: Vec<&str> = if enabled {
                    WORK_WRITE_SUBCOMMANDS
                        .iter()
                        .copied()
                        .chain(["archive", "clear", "legacy", "reject"])
                        .collect()
                } else {
                    vec!["approve", "deny", "accept", "reject"]
                };
                for subcommand in blocked_writes {
                    let outcome = text(&session, &format!("/work {subcommand} 1")).await;
                    assert_eq!(outcome.exit, 2, "{outcome:?}");
                    assert!(outcome.stdout.is_empty());
                    assert!(outcome.stderr.contains(&format!("/work {subcommand} ")));
                    assert!(outcome.stderr.contains("TUI or Desktop"));
                    assert!(outcome.prompts.is_empty());
                }
                if enabled {
                    let result =
                        invoke(&session, PrintOutputMode::JsonResult, "/work clear", None).await;
                    assert_eq!(result.exit, 2, "{result:?}");
                    assert_eq!(
                        kiana_json::parse(&result.stdout).unwrap()["subtype"],
                        "error_during_execution"
                    );
                    assert!(result.prompts.is_empty());
                }
                assert_eq!(session.session_manager().get_entries(), before);
                assert_eq!(
                    session.active_work(),
                    work.as_ref().map(|header| header.work_id)
                );
                if let Some(header) = work {
                    assert_eq!(session.work_headers().await.unwrap(), [header]);
                }
                assert_eq!(fs::read_to_string(&file).unwrap(), config);
            }
        })
        .await;
}

#[tokio::test]
async fn goal_status_and_control_commands_are_local() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;

            let empty = text(&session, "/goal").await;
            empty.assert_local_success();
            assert!(empty.stdout.contains("还没有长期目标"), "{empty:?}");
            let empty_status = text(&session, "/goal status").await;
            empty_status.assert_local_success();
            assert_eq!(empty_status.stdout, empty.stdout);

            let now = kiana_config::cloud::now_ms() as i64;
            let mut state = SessionGoalState::new("让所有测试通过", now);
            state.status = GoalStatus::Active;
            session.save_goal_state(state).unwrap();

            let status = text(&session, "/goal status").await;
            status.assert_local_success();
            assert!(status.stdout.contains("让所有测试通过"), "{status:?}");
            assert!(status.stdout.contains("进行中"), "{status:?}");

            let pause = text(&session, "/goal pause").await;
            pause.assert_local_success();
            assert!(pause.stdout.contains("目标已暂停"), "{pause:?}");
            assert_eq!(session.goal_state().status, GoalStatus::Paused);

            let cancel = text(&session, "/goal cancel").await;
            cancel.assert_local_success();
            assert_eq!(session.goal_state().status, GoalStatus::Cancelled);
            assert!(cancel.stdout.contains("已取消"), "{cancel:?}");

            let other = project.empty_session().await;
            let no_goal = text(&other, "/goal pause").await;
            assert_eq!(no_goal.exit, 2, "{no_goal:?}");
            assert!(no_goal.stdout.is_empty());
            assert!(no_goal.stderr.contains("还没有长期目标"), "{no_goal:?}");
        })
        .await;
}

#[tokio::test]
async fn goal_objective_runs_rounds_until_stalled() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            let outcome = text(&session, "/goal 让所有测试通过").await;
            assert_eq!(outcome.exit, 1, "{outcome:?}");
            assert_eq!(outcome.prompts.len(), 3, "{outcome:?}");
            assert!(outcome.stdout.contains("长期目标已设定"), "{outcome:?}");
            assert!(outcome.stdout.contains("连续几轮没有进展"), "{outcome:?}");
            let state = session.goal_state();
            assert_eq!(state.status, GoalStatus::Stopped);
            assert_eq!(state.stop_reason, Some(GoalStopReason::NoProgress));
            assert_eq!(state.round, 3);
            assert!(state.final_report.is_some());

            // 普通 prompt 不会自动接上停下的目标。
            let plain = text(&session, "继续").await;
            assert_eq!(plain.prompts, ["继续"]);
        })
        .await;
}

#[tokio::test]
async fn goal_resume_and_edit_restart_the_rounds() {
    LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let session = project.empty_session().await;
            let now = kiana_config::cloud::now_ms() as i64;
            let mut state = SessionGoalState::new("让所有测试通过", now);
            state.status = GoalStatus::Paused;
            session.save_goal_state(state).unwrap();

            let resumed = text(&session, "/goal resume").await;
            assert_eq!(resumed.exit, 1, "{resumed:?}");
            assert_eq!(resumed.prompts.len(), 3, "{resumed:?}");
            assert!(resumed.stdout.contains("继续目标"), "{resumed:?}");
            assert_eq!(session.goal_state().status, GoalStatus::Stopped);

            let edited = text(&session, "/goal edit 修好构建").await;
            assert_eq!(edited.exit, 1, "{edited:?}");
            assert_eq!(edited.prompts.len(), 3, "{edited:?}");
            assert!(edited.stdout.contains("目标已改为"), "{edited:?}");
            assert_eq!(session.goal_state().objective, "修好构建");
        })
        .await;
}
