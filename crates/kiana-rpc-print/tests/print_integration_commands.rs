use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::faux_assistant_message;
use kiana_ai::types::Message;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_ext_api::{BoxFuture, LocalBoxFuture};
use kiana_rpc_print::{
    PrintErrorSink, PrintModeOptions, PrintOutputMode, PrintRuntimeHost, PrintSession, RawStdout,
    run_print_mode_with_host_and_error_sink,
};
use kiana_session::AgentSession;
use kiana_session::agent_session::{AgentSessionError, PromptOptions};
use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        let cwd = std::env::temp_dir().join(format!("kiana-print-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&cwd).unwrap();
        Self(cwd)
    }

    fn create_repository(&self) {
        fs::create_dir_all(self.0.join(".git/objects")).unwrap();
        fs::create_dir_all(self.0.join(".git/refs")).unwrap();
        fs::write(self.0.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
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

    fn messages(&self) -> Vec<AgentMessage> {
        if self.prompts.lock().unwrap().is_empty() {
            return Vec::new();
        }
        vec![AgentMessage::Standard(Message::Assistant(
            faux_assistant_message("Received generated prompt", Default::default()),
        ))]
    }

    async fn prompt(&self, text: String, _: PromptOptions) -> Result<(), AgentSessionError> {
        self.prompts.lock().unwrap().push(text);
        Ok(())
    }
}

struct Host(Arc<RecordingSession>);

#[async_trait(?Send)]
impl PrintRuntimeHost for Host {
    fn session(&self) -> Arc<dyn PrintSession> {
        self.0.clone()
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

    async fn dispose(&self) {
        self.0.session.dispose();
    }
}

async fn invoke(
    project: &Project,
    mode: PrintOutputMode,
    text: &str,
) -> (i32, Arc<Output>, Vec<String>) {
    let cwd = project.0.to_str().unwrap();
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.to_owned()),
        agent_dir: Some(cwd.to_owned()),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    let session = Arc::new(RecordingSession {
        session,
        prompts: Mutex::new(Vec::new()),
    });
    let output = Arc::new(Output::default());
    let exit = run_print_mode_with_host_and_error_sink(
        Arc::new(Host(session.clone())),
        PrintModeOptions {
            mode,
            initial_message: Some(text.to_owned()),
            ..Default::default()
        },
        output.clone(),
        output.clone(),
    )
    .await;
    let prompts = std::mem::take(&mut *session.prompts.lock().unwrap());
    (exit, output, prompts)
}

fn read_result(output: &Output) -> Value {
    let stdout = output.stdout.lock().unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(&stdout).unwrap()
}

#[tokio::test]
async fn ide_text_and_nested_json_return_without_a_prompt() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let (exit, output, prompts) =
                invoke(&project, PrintOutputMode::Text, "/ide status").await;
            assert_eq!(exit, 0);
            assert_eq!(
                *output.stdout.lock().unwrap(),
                "IDE: not connected\nAvailable IDEs: none\n"
            );
            assert!(prompts.is_empty());

            let (exit, output, prompts) = invoke(
                &project,
                PrintOutputMode::JsonResult,
                "  /ide status --json  ",
            )
            .await;
            assert_eq!(exit, 0);
            assert!(prompts.is_empty());
            let result = read_result(&output);
            assert_eq!(result["subtype"], "success");
            assert_eq!(result["num_turns"], 0);
            let status: Value = serde_json::from_str(result["result"].as_str().unwrap()).unwrap();
            assert_eq!(
                status,
                json!({"connected":false,"autoConnect":true,"ide":null,"discovered":[]})
            );

            let (exit, _, prompts) = invoke(&project, PrintOutputMode::Json, "/ide status").await;
            assert_eq!(exit, 0);
            assert_eq!(prompts, ["/ide status"]);
        })
        .await;
}

#[tokio::test]
async fn clean_commit_is_local_and_dirty_commit_dispatches_generated_prompt() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = Project::new();
            project.create_repository();
            let (exit, output, prompts) = invoke(&project, PrintOutputMode::Text, "/commit").await;
            assert_eq!(exit, 0);
            assert_eq!(*output.stdout.lock().unwrap(), "Nothing to commit\n");
            assert!(prompts.is_empty());

            fs::write(project.0.join("change.txt"), "user change\n").unwrap();
            for mode in [PrintOutputMode::Text, PrintOutputMode::JsonResult] {
                let (exit, output, prompts) = invoke(&project, mode, "/commit").await;
                assert_eq!(exit, 0);
                let [prompt] = prompts.as_slice() else {
                    panic!("expected one generated prompt: {prompts:?}")
                };
                assert!(prompt.starts_with("Create a Git commit for the requested changes."));
                assert!(prompt.contains("?? change.txt"));
                if mode == PrintOutputMode::Text {
                    assert_eq!(
                        *output.stdout.lock().unwrap(),
                        "Received generated prompt\n"
                    );
                } else {
                    let result = read_result(&output);
                    assert_eq!(result["subtype"], "success");
                    assert_eq!(result["result"], "Received generated prompt");
                }
            }
        })
        .await;
}

#[tokio::test]
async fn worktree_outside_a_repository_reports_errors_in_both_modes() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = Project::new();
            let (exit, output, prompts) =
                invoke(&project, PrintOutputMode::Text, "/worktree list").await;
            assert_eq!(exit, 1);
            assert!(prompts.is_empty());
            assert!(output.stdout.lock().unwrap().is_empty());
            assert_eq!(*output.stderr.lock().unwrap(), "Not a git repository\n");

            let (exit, output, prompts) =
                invoke(&project, PrintOutputMode::JsonResult, "/worktree list").await;
            assert_eq!(exit, 1);
            assert!(prompts.is_empty());
            assert!(output.stderr.lock().unwrap().is_empty());
            let result = read_result(&output);
            assert_eq!(result["subtype"], "error_during_execution");
            assert_eq!(result["num_turns"], 0);
            assert_eq!(result["result"], "Not a git repository");
        })
        .await;
}
