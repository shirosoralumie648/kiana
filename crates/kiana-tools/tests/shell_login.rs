//! WP05-S3：验证 login shell、快照失败回退和旧 WSL stdin 的诊断通道。

use crate::search_shell_test_support;

use std::path::PathBuf;
use std::sync::Arc;

use kiana_agent_core::AgentToolResult;
use kiana_config::settings::ShellSnapshotSettings;
use kiana_core::shell::{CommandTransport, ShellConfig, get_shell_config};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_tools::bash::{
    BashOperations, BashToolOptions, create_bash_tool_definition,
    create_local_bash_operations_with_snapshot, create_local_shell_operations_with_snapshot,
};
use kiana_tools::shell_snapshot::ShellSnapshot;
use serde_json::{Value, json};
use tempfile::TempDir;

use search_shell_test_support::{TestContext, execute, text_output};

const LOGIN_PROBE: &str = "shopt -q login_shell && echo LOGIN || echo NOLOGIN";
const SNAPSHOT_UNAVAILABLE: &str = "shell snapshot unavailable; falling back to login shell";
const LEGACY_WSL_LOGIN: &str = "shell.login is not supported on the legacy WSL stdin transport";

struct LoginFixture {
    temp: TempDir,
    cwd: PathBuf,
    home: PathBuf,
}

impl LoginFixture {
    fn new() -> Self {
        let temp = TempDir::new().expect("temp dir");
        let cwd = temp.path().join("project");
        let home = temp.path().join("home");
        std::fs::create_dir(&cwd).expect("project dir");
        std::fs::create_dir(&home).expect("home dir");
        Self { temp, cwd, home }
    }

    fn definition(&self, login: bool, operations: Arc<dyn BashOperations>) -> ToolDefinition {
        create_bash_tool_definition(
            self.cwd.to_str().expect("utf-8 cwd"),
            Some(BashToolOptions {
                operations: Some(operations),
                expose_session_environment: false,
                spawn_hook: Some(Arc::new({
                    let home = self.home.to_str().expect("utf-8 HOME").to_string();
                    move |mut context| {
                        context.env.insert("HOME".into(), home.clone());
                        context
                    }
                })),
                login,
                ..BashToolOptions::default()
            }),
        )
    }

    async fn execute(&self, definition: &ToolDefinition, command: &str) -> AgentToolResult<Value> {
        execute(
            definition,
            json!({ "command": command }),
            &TestContext::with_trust(&self.cwd, true),
        )
        .await
        .expect("shell returns a tool result")
    }
}

fn assert_warning(result: &AgentToolResult<Value>, message: &str) {
    let diagnostics = result.details["shellDiagnostics"]
        .as_array()
        .expect("shell diagnostics");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0]["type"], "warning");
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .expect("diagnostic message")
            .contains(message)
    );
    assert!(!text_output(result).contains(message));
}

#[tokio::test]
async fn login_shell_behavior() {
    let fixture = LoginFixture::new();
    for (login, expected) in [(true, "LOGIN\n"), (false, "NOLOGIN\n")] {
        let definition = fixture.definition(
            login,
            create_local_bash_operations_with_snapshot(None, None),
        );
        let result = fixture.execute(&definition, LOGIN_PROBE).await;
        assert_eq!(text_output(&result), expected);
        assert!(result.details.is_null());
    }
}

#[tokio::test]
async fn snapshot_failure_falls_back_to_login() {
    let fixture = LoginFixture::new();
    let snapshot = ShellSnapshot::from_settings(&ShellSnapshotSettings {
        enabled: true,
        dir: fixture.temp.path().join("snapshots"),
        timeout_ms: 10_000,
    })
    .expect("enabled snapshot")
    .with_command_runner(|_| Box::pin(async { Err("boom".into()) }));
    let operations = create_local_bash_operations_with_snapshot(None, Some(Arc::new(snapshot)));
    let definition = fixture.definition(false, operations);
    let result = fixture.execute(&definition, LOGIN_PROBE).await;
    assert_eq!(text_output(&result), "LOGIN\n");
    assert_warning(&result, SNAPSHOT_UNAVAILABLE);
}

#[tokio::test]
async fn wsl_login_diagnostic() {
    let fixture = LoginFixture::new();
    let resolve = Arc::new(|| {
        Ok(ShellConfig {
            shell: get_shell_config(None)?.shell,
            args: vec!["-s".to_string()],
            command_transport: Some(CommandTransport::Stdin),
        })
    });
    let operations = create_local_shell_operations_with_snapshot("bash", resolve, None);
    let definition = fixture.definition(true, operations);
    let result = fixture
        .execute(
            &definition,
            r#"if shopt -q login_shell; then exit 9; fi
case "$-" in *s*) echo hi;; *) exit 8;; esac"#,
        )
        .await;
    assert_eq!(result.is_error, None);
    assert_eq!(text_output(&result), "hi\n");
    assert_warning(&result, LEGACY_WSL_LOGIN);

    // 非零退出也保留诊断，模型可见文本仍只包含命令输出和退出状态。
    let failure = fixture.execute(&definition, "echo failed; exit 7").await;
    assert_eq!(failure.is_error, Some(true));
    assert!(text_output(&failure).contains("Command exited with code 7"));
    assert_warning(&failure, LEGACY_WSL_LOGIN);
}
