//! WP05-S4a：通过真实 shell 验证持久 cwd、目录重置和退出码。

use crate::search_shell_test_support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use kiana_agent_core::AgentToolResult;
use kiana_core::artifact_store::ArtifactStore;
use kiana_core::shell::{
    CommandTransport, ShellConfig, ShellCwdState, get_shell_config, shell_quote,
};
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_result::{BashExecOptions, BashExecResult, BashOperations};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_tools::bash::{
    BashToolOptions, create_bash_tool_definition, create_local_bash_operations,
    create_local_bash_operations_with_snapshot, create_local_shell_operations_with_snapshot,
};
use kiana_tools::definition::{OutputBudgetOptions, wrap_tool_definition_with_output_budget};
use serde_json::{Value, json};
use tempfile::TempDir;

use search_shell_test_support::{TestContext, execute, text_output};

const PWD_COMMAND: &str = if cfg!(windows) { "pwd -W" } else { "pwd -P" };

struct Fixture {
    temp: TempDir,
    project: PathBuf,
    captures: PathBuf,
    state: Arc<ShellCwdState>,
    ctx: Arc<dyn ExtensionToolContextApi>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_temp(TempDir::new().expect("temp dir"))
    }

    fn with_temp(temp: TempDir) -> Self {
        let project = temp.path().join("project");
        let captures = temp.path().join("captures");
        std::fs::create_dir(&project).expect("project dir");
        std::fs::create_dir(&captures).expect("capture dir");
        let state = Arc::new(ShellCwdState::new(&project));
        let ctx = TestContext::new(&project);
        Self {
            temp,
            project,
            captures,
            state,
            ctx,
        }
    }

    fn options(&self) -> BashToolOptions {
        BashToolOptions {
            operations: Some(create_local_bash_operations_with_snapshot(None, None)),
            shell_cwd: Some(Arc::clone(&self.state)),
            workspace_roots: vec![self.project.clone()],
            cwd_capture_temp_dir: Some(self.captures.clone()),
            settings_env: IndexMap::from([("LC_ALL".into(), "C".into())]),
            expose_session_environment: false,
            ..BashToolOptions::default()
        }
    }

    fn definition(&self) -> ToolDefinition {
        self.definition_with_options(self.options())
    }

    fn definition_with_options(&self, options: BashToolOptions) -> ToolDefinition {
        create_bash_tool_definition(self.project.to_str().expect("utf-8 cwd"), Some(options))
    }

    async fn run(&self, definition: &ToolDefinition, command: &str) -> AgentToolResult<Value> {
        self.run_with(definition, json!({ "command": command }))
            .await
    }

    async fn run_with(&self, definition: &ToolDefinition, args: Value) -> AgentToolResult<Value> {
        execute(definition, args, &self.ctx)
            .await
            .expect("shell returns a tool result")
    }

    fn reset_message(&self) -> String {
        format!("Shell cwd was reset to {}", self.project.display())
    }
}

fn assert_pwd(result: &AgentToolResult<Value>, path: &Path) {
    assert_eq!(result.is_error, None);
    assert_reported_path(&text_output(result), path);
}

fn strip_cwd_changed_notice(output: &str) -> &str {
    match output.find("\nShell cwd is now ") {
        Some(index) => &output[..index],
        None => output,
    }
}

fn assert_reported_path(output: &str, path: &Path) {
    let line = strip_cwd_changed_notice(output)
        .strip_suffix('\n')
        .expect("pwd ends with a newline");
    let reported = Path::new(line).canonicalize().expect("working directory");
    assert_eq!(reported, path.canonicalize().expect("expected directory"));
}

fn assert_exit_code(result: &AgentToolResult<Value>, code: i32) {
    assert_eq!(
        result
            .structured_content
            .as_ref()
            .expect("structured content")["exit_code"],
        code
    );
}

#[tokio::test]
async fn cwd_captured_and_reused_as_spawn_cwd() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let first = fixture
        .run(
            &definition,
            &format!("mkdir -p sub && cd sub && {PWD_COMMAND}"),
        )
        .await;
    let sub = fixture.project.join("sub").canonicalize().expect("sub");
    assert_pwd(&first, &sub);
    assert!(
        text_output(&first).contains(&format!("Shell cwd is now {}", sub.display())),
        "{:?}",
        text_output(&first)
    );
    assert_eq!(fixture.state.current(), sub);

    let second = fixture.run(&definition, PWD_COMMAND).await;
    assert_pwd(&second, &sub);
    assert!(!text_output(&second).contains("Shell cwd is now"));
    assert!(
        std::fs::read_dir(&fixture.captures)
            .expect("capture dir")
            .next()
            .is_none()
    );
}

#[tokio::test]
async fn failed_command_still_captures_cwd() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let failed = fixture
        .run(&definition, "mkdir -p sub && cd sub && false")
        .await;
    assert_eq!(failed.is_error, Some(true));
    assert_exit_code(&failed, 1);
    assert!(text_output(&failed).contains("Command exited with code 1"));
    let sub = fixture.project.join("sub").canonicalize().expect("sub");
    assert!(
        text_output(&failed).contains(&format!("Shell cwd is now {}", sub.display())),
        "{:?}",
        text_output(&failed)
    );
    assert_eq!(fixture.state.current(), sub);

    let after = fixture.run(&definition, PWD_COMMAND).await;
    assert_pwd(&after, &sub);
}

#[tokio::test]
async fn failed_command_resets_outside_cwd_before_returning() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let failed = fixture.run(&definition, "cd .. && false").await;
    assert_exit_code(&failed, 1);
    assert_eq!(fixture.state.current(), fixture.project);
    assert!(text_output(&failed).ends_with(&fixture.reset_message()));
    assert!(!text_output(&failed).contains("Shell cwd is now"));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn bubblewrap_cwd_capture_uses_writable_root_and_cleans_up() {
    assert_sandbox_cwd_capture(kiana_sandbox::SandboxType::LinuxBubblewrap).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn landlock_cwd_capture_uses_writable_root_and_cleans_up() {
    assert_sandbox_cwd_capture(kiana_sandbox::SandboxType::LinuxLandlock).await;
}

#[cfg(target_os = "linux")]
async fn assert_sandbox_cwd_capture(backend: kiana_sandbox::SandboxType) {
    use kiana_sandbox::{SandboxManager, SandboxPolicy};

    let test_dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(test_dir).expect("cargo target temp dir");
    let fixture = Fixture::with_temp(TempDir::new_in(test_dir).expect("temp dir"));
    let writable = fixture.temp.path().join("writable");
    let sub = writable.join("sub");
    std::fs::create_dir_all(&sub).expect("writable directory");
    std::fs::create_dir(writable.join(".git")).expect("protected git directory");
    std::fs::create_dir(writable.join(".kiana")).expect("protected kiana directory");
    // 保持文件系统隔离，兼容禁止创建网络命名空间的测试环境。
    let policy = SandboxPolicy::workspace_write(&writable).with_network_access(true);
    let Ok(sandbox) = SandboxManager::with_type(backend, policy, &fixture.project) else {
        eprintln!("skipping: sandbox backend {backend:?} is unavailable");
        return;
    };
    eprintln!("Testing cwd capture with {backend:?}");
    let definition = fixture.definition_with_options(BashToolOptions {
        operations: None,
        sandbox: Some(Arc::new(sandbox)),
        workspace_roots: vec![fixture.project.clone(), writable.clone()],
        cwd_capture_temp_dir: None,
        ..fixture.options()
    });
    let command = format!(
        "set -- {}/.kiana-cwd-*; test -d \"$1\" && cd \"$1/../sub\" && pwd -P",
        shell_quote(writable.to_str().expect("writable path")),
    );
    let first = fixture.run(&definition, &command).await;
    let sub = sub.canonicalize().expect("physical sandbox cwd");
    assert_pwd(&first, &sub);
    assert_eq!(fixture.state.current(), sub);
    assert_pwd(&fixture.run(&definition, "pwd -P").await, &sub);
    let mut remaining: Vec<_> = std::fs::read_dir(&writable)
        .expect("writable directory")
        .map(|entry| entry.expect("directory entry").file_name())
        .collect();
    remaining.sort();
    assert_eq!(remaining, [".git", ".kiana", "sub"]);
    assert_eq!(std::fs::read_dir(&fixture.project).unwrap().count(), 0);
}

#[tokio::test]
async fn stdin_transport_captures_cwd() {
    let fixture = Fixture::new();
    let resolve = Arc::new(|| {
        Ok(ShellConfig {
            shell: get_shell_config(None)?.shell,
            args: Vec::new(),
            command_transport: Some(CommandTransport::Stdin),
        })
    });
    let definition = fixture.definition_with_options(BashToolOptions {
        operations: Some(create_local_shell_operations_with_snapshot(
            "bash", resolve, None,
        )),
        ..fixture.options()
    });

    let first = fixture.run(&definition, "mkdir -p sub && cd sub").await;
    assert_eq!(first.is_error, None);
    let sub = fixture.project.join("sub").canonicalize().expect("sub");
    let second = fixture.run(&definition, PWD_COMMAND).await;
    assert_pwd(&second, &sub);
}

#[tokio::test]
async fn relative_paths_follow_persisted_cwd() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let first = fixture.run(&definition, "mkdir -p sub && cd sub").await;
    assert_eq!(first.is_error, None);
    let write = fixture.run(&definition, "printf x > after.txt").await;
    assert_eq!(write.is_error, None);
    assert_eq!(
        std::fs::read_to_string(fixture.project.join("sub/after.txt")).expect("file in sub"),
        "x"
    );
    assert!(!fixture.project.join("after.txt").exists());
}

#[tokio::test]
async fn outside_cwd_resets_with_message() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let outside = fixture.run(&definition, "cd .. && pwd").await;
    assert_eq!(outside.is_error, None);
    assert!(text_output(&outside).ends_with(&format!("\n{}", fixture.reset_message())));
    assert_eq!(fixture.state.current(), fixture.project);

    let file_name = format!("kiana-s4a-outside-{}.txt", std::process::id());
    let write = fixture
        .run(&definition, &format!("printf x > {file_name}"))
        .await;
    assert_eq!(write.is_error, None);
    assert!(!text_output(&write).contains("Shell cwd was reset"));
    assert_eq!(
        std::fs::read_to_string(fixture.project.join(&file_name)).expect("file in project"),
        "x"
    );
    assert!(!fixture.temp.path().join(file_name).exists());
}

#[tokio::test]
async fn inside_cwd_does_not_reset() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let first = fixture.run(&definition, "mkdir -p sub").await;
    assert_eq!(first.is_error, None);
    let sub = fixture.project.join("sub");
    let inside = fixture
        .run(
            &definition,
            &format!("cd {}", shell_quote(sub.to_str().expect("utf-8 sub"))),
        )
        .await;
    assert_eq!(inside.is_error, None);
    assert!(!text_output(&inside).contains("Shell cwd was reset"));
    assert!(
        text_output(&inside).contains(&format!(
            "Shell cwd is now {}",
            sub.canonicalize().expect("sub").display()
        )),
        "{:?}",
        text_output(&inside)
    );
    assert_eq!(fixture.state.current(), sub.canonicalize().expect("sub"));

    let outside = fixture.project.join("../..");
    let outside = fixture
        .run(
            &definition,
            &format!(
                "cd {}",
                shell_quote(outside.to_str().expect("utf-8 outside path"))
            ),
        )
        .await;
    assert_eq!(outside.is_error, None);
    assert!(text_output(&outside).ends_with(&format!("\n{}", fixture.reset_message())));
    assert_eq!(fixture.state.current(), fixture.project);
}

#[tokio::test]
async fn deleted_cwd_resets_without_error() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let mkdir = fixture.run(&definition, "mkdir -p sub").await;
    assert_eq!(mkdir.is_error, None);
    let cd = fixture.run(&definition, "cd sub").await;
    assert_eq!(cd.is_error, None);
    let sub = fixture.project.join("sub").canonicalize().expect("sub");
    assert!(
        text_output(&cd).contains(&format!("Shell cwd is now {}", sub.display())),
        "{:?}",
        text_output(&cd)
    );
    assert_eq!(fixture.state.current(), sub);

    #[cfg(windows)]
    std::fs::remove_dir(fixture.project.join("sub")).expect("remove the saved cwd");
    #[cfg(not(windows))]
    {
        let failed = fixture.run(&definition, "rm -rf ../sub && cd ../sub").await;
        assert_eq!(failed.is_error, Some(true));
        assert_exit_code(&failed, 1);
        let text = text_output(&failed);
        assert!(text.contains("Command exited with code 1"));
        assert!(!text.contains("Working directory does not exist"));
    }

    let after = fixture.run(&definition, PWD_COMMAND).await;
    assert_eq!(after.is_error, None);
    let output = text_output(&after);
    let pwd = output
        .strip_suffix(&format!("\n{}", fixture.reset_message()))
        .expect("cwd reset notice");
    assert_reported_path(pwd, &fixture.project);
}

#[tokio::test]
async fn workdir_runs_once_in_project_root_relative_directory() {
    let fixture = Fixture::new();
    std::fs::create_dir(fixture.project.join("sub")).expect("sub");
    std::fs::create_dir(fixture.project.join("other")).expect("other");
    let definition = fixture.definition();
    let sub = fixture.project.join("sub").canonicalize().expect("sub");
    let other = fixture.project.join("other").canonicalize().expect("other");

    let cd = fixture.run(&definition, "cd sub").await;
    assert_eq!(cd.is_error, None);
    assert_eq!(fixture.state.current(), sub);

    // workdir 按项目根解析，不叠加在持久 cwd（sub）上。
    let with_workdir = fixture
        .run_with(
            &definition,
            json!({ "command": PWD_COMMAND, "workdir": "other" }),
        )
        .await;
    assert_pwd(&with_workdir, &other);
    assert!(!text_output(&with_workdir).contains("Shell cwd is now"));
    assert_eq!(fixture.state.current(), sub);

    let next = fixture.run(&definition, PWD_COMMAND).await;
    assert_pwd(&next, &sub);
    assert!(!text_output(&next).contains("Shell cwd is now"));
}

#[tokio::test]
async fn workdir_accepts_absolute_path_and_does_not_update_persisted_cwd() {
    let fixture = Fixture::new();
    std::fs::create_dir(fixture.project.join("other")).expect("other");
    let definition = fixture.definition();
    let other = fixture.project.join("other").canonicalize().expect("other");
    let absolute = other.to_string_lossy().into_owned();

    let initial = fixture
        .run_with(
            &definition,
            json!({ "command": PWD_COMMAND, "workdir": absolute }),
        )
        .await;
    assert_pwd(&initial, &other);
    assert_eq!(fixture.state.current(), fixture.project);

    let with_workdir = fixture
        .run_with(
            &definition,
            json!({ "command": format!("cd .. && {PWD_COMMAND}"), "workdir": absolute }),
        )
        .await;
    assert_eq!(with_workdir.is_error, None);
    assert_reported_path(&text_output(&with_workdir), &fixture.project);
    assert!(!text_output(&with_workdir).contains("Shell cwd is now"));
    assert_eq!(fixture.state.current(), fixture.project);

    let next = fixture.run(&definition, PWD_COMMAND).await;
    assert_pwd(&next, &fixture.project);
}

#[tokio::test]
async fn workdir_on_first_command_keeps_persisted_cwd_at_project_root() {
    let fixture = Fixture::new();
    std::fs::create_dir(fixture.project.join("sub")).expect("sub");
    let definition = fixture.definition();
    let sub = fixture.project.join("sub").canonicalize().expect("sub");

    let with_workdir = fixture
        .run_with(
            &definition,
            json!({ "command": PWD_COMMAND, "workdir": "sub" }),
        )
        .await;
    assert_pwd(&with_workdir, &sub);
    assert!(!text_output(&with_workdir).contains("Shell cwd is now"));
    assert_eq!(fixture.state.current(), fixture.project);

    let next = fixture.run(&definition, PWD_COMMAND).await;
    assert_pwd(&next, &fixture.project);
    assert!(!text_output(&next).contains("Shell cwd is now"));
}

#[tokio::test]
async fn unchanged_cwd_has_no_notice() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let result = fixture.run(&definition, "true").await;
    assert_eq!(result.is_error, None);
    assert!(!text_output(&result).contains("Shell cwd is now"));
}

/// 记录实际送往执行器的脚本，再交给本地 shell 执行。
struct RecordingOps {
    inner: Arc<dyn BashOperations>,
    commands: Mutex<Vec<String>>,
}

impl BashOperations for RecordingOps {
    fn exec<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a str,
        options: BashExecOptions<'a>,
    ) -> BoxFuture<'a, Result<BashExecResult, Box<dyn std::error::Error + Send + Sync>>> {
        self.commands
            .lock()
            .expect("recorded commands")
            .push(command.to_string());
        self.inner.exec(command, cwd, options)
    }
}

#[tokio::test]
async fn persist_cwd_disabled_has_no_footer() {
    let fixture = Fixture::new();
    let recorded = Arc::new(RecordingOps {
        inner: create_local_bash_operations(None),
        commands: Mutex::new(Vec::new()),
    });
    let definition = fixture.definition_with_options(BashToolOptions {
        operations: Some(recorded.clone()),
        shell_cwd: None,
        ..fixture.options()
    });

    let first = fixture.run(&definition, "mkdir -p sub && cd sub").await;
    assert_eq!(first.is_error, None);
    assert!(!text_output(&first).contains("Shell cwd was reset"));
    assert!(!text_output(&first).contains("Shell cwd is now"));
    let second = fixture.run(&definition, PWD_COMMAND).await;
    assert_pwd(&second, &fixture.project.canonicalize().expect("project"));
    assert_eq!(
        *recorded.commands.lock().expect("recorded commands"),
        ["mkdir -p sub && cd sub", PWD_COMMAND]
    );
}

#[tokio::test]
async fn exit_code_preserved_with_capture() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let result = fixture.run(&definition, "exit 3").await;
    assert_exit_code(&result, 3);
    assert_eq!(result.is_error, Some(true));
    let text = text_output(&result);
    assert!(text.contains("Command exited with code 3"));
    assert!(!text.contains(fixture.project.to_str().expect("utf-8 cwd")));
    assert!(result.details.is_null());
    assert_eq!(fixture.state.current(), fixture.project);
}

#[tokio::test]
async fn stdout_stderr_order_preserved() {
    let fixture = Fixture::new();
    let definition = fixture.definition();
    let result = fixture
        .run(&definition, "echo out; echo err >&2; exit 7")
        .await;
    assert_exit_code(&result, 7);
    assert_eq!(result.is_error, Some(true));
    let text = text_output(&result);
    assert!(text.starts_with("out\nerr\n"), "{text:?}");
    assert!(!text.contains("kiana-cwd"));
}

#[tokio::test]
async fn capture_failure_is_nonfatal() {
    let fixture = Fixture::new();
    let definition = fixture.definition_with_options(BashToolOptions {
        cwd_capture_temp_dir: Some(fixture.project.join("missing")),
        ..fixture.options()
    });
    let result = fixture.run(&definition, "true").await;
    assert_exit_code(&result, 0);
    assert_eq!(result.is_error, None);
    let diagnostics = result.details["shellDiagnostics"]
        .as_array()
        .expect("shell diagnostics");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["type"], "warning");
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .expect("diagnostic message")
            .contains("shell cwd capture unavailable")
    );
    assert_eq!(fixture.state.current(), fixture.project);
    assert!(!text_output(&result).contains("shell cwd capture unavailable"));
}

#[tokio::test]
async fn output_cap_does_not_change_exit_code() {
    let fixture = Fixture::new();
    let store =
        Arc::new(ArtifactStore::new(fixture.temp.path(), "session").expect("artifact store"));
    let tool = wrap_tool_definition_with_output_budget(
        fixture.definition(),
        None,
        OutputBudgetOptions {
            store,
            shell_max_output_chars: None,
        },
    );
    // 单行 60000 字节先触发 bash 截断，剩余文本再触发输出预算落盘。
    let result = tool
        .execute
        .execute(
            "test-call",
            json!({ "command": "printf '%060000d' 0 | tr 0 x" }),
            None,
            None,
        )
        .await
        .expect("shell returns a tool result");

    let text = text_output(&result);
    assert!(text.contains("<persisted-output>"));
    assert!(result.details["artifact"].is_object());
    assert_exit_code(&result, 0);
    assert_eq!(result.is_error, None);
    assert!(!text.contains("kiana-cwd"));
}
