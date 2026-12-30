//! `core/tools/powershell.ts` 的移植测试。
//!
//! TS 参考：`test/powershell-tool.test.ts`（`POWERSHELL_ARGS` 与 Windows 执行）、
//! `test/tool-system-prompt-contributions.test.ts`（prompt 元数据条件化）。
//! 非 Windows 上执行必然失败（TS 的 `getPowerShellConfig()` 抛
//! `The powershell tool is only available on Windows.`），因此执行成功路径只在
//! Windows 上断言；包装层（UTF-8 前缀、KIANA_* 注入）用脚本化操作跨平台覆盖。

use crate::search_shell_test_support;

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use kiana_agent_core::AgentToolError;
use kiana_ai::types::JsonValue;
use kiana_core::shell::POWERSHELL_ARGS;
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_result::{BashExecOptions, BashExecResult, BashOperations};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_tools::powershell::{
    PowerShellToolOptions, UTF8_OUTPUT_PREFIX, create_local_power_shell_operations,
    create_power_shell_tool_definition, powershell_tool_system_prompt_contribution,
};
use serde_json::json;
use tempfile::TempDir;

use search_shell_test_support::{TestContext, execute, golden, text_output};

#[derive(Debug, Default)]
struct RecordingOps {
    commands: Mutex<Vec<String>>,
    cwds: Mutex<Vec<String>>,
    env: Mutex<IndexMap<String, String>>,
}

impl BashOperations for RecordingOps {
    fn exec<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a str,
        options: BashExecOptions<'a>,
    ) -> BoxFuture<'a, Result<BashExecResult, Box<dyn std::error::Error + Send + Sync>>> {
        self.commands.lock().unwrap().push(command.to_string());
        self.cwds.lock().unwrap().push(cwd.to_string());
        *self.env.lock().unwrap() = options.env.unwrap_or_default();
        Box::pin(async move {
            Ok(BashExecResult {
                exit_code: Some(0),
                execution_status: None,
                diagnostics: Vec::new(),
            })
        })
    }
}

fn powershell_definition(temp: &TempDir, options: PowerShellToolOptions) -> ToolDefinition {
    create_power_shell_tool_definition(temp.path().to_string_lossy().into_owned(), Some(options))
}

#[test]
fn uses_process_local_execution_policy_bypass() {
    assert_eq!(
        POWERSHELL_ARGS,
        [
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
        ]
    );
}

#[tokio::test]
async fn local_operations_parse_to_the_execution_policy_args() {
    let operations = create_local_power_shell_operations();
    let output = Mutex::new(Vec::new());
    let on_data = |data: &[u8]| output.lock().unwrap().extend_from_slice(data);
    let result = operations
        .exec(
            "Write-Output hi",
            ".",
            BashExecOptions {
                on_data: &on_data,
                signal: None,
                timeout: None,
                env: None,
                login: false,
            },
        )
        .await;
    if cfg!(windows) {
        assert_eq!(
            result.expect("PowerShell runs on Windows").exit_code,
            Some(0)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.lock().unwrap()).trim(),
            "hi"
        );
    } else {
        assert_eq!(
            result
                .expect_err("non-Windows must report an error")
                .to_string(),
            "The powershell tool is only available on Windows."
        );
    }
}

#[tokio::test]
async fn powershell_custom_operations_receive_raw_command_and_configured_environment() {
    // TS: `createPowerShellToolDefinition` 只在默认的 `createLocalPowerShellOperations()`
    // 里包 UTF-8 前缀；调用方提供的 operations 原样使用。
    let temp = TempDir::new().expect("temp");
    let operations = Arc::new(RecordingOps::default());
    let definition = powershell_definition(
        &temp,
        PowerShellToolOptions {
            operations: Some(operations.clone()),
            expose_session_environment: false,
            settings_env: IndexMap::from([("PS_SETTINGS_TEST".into(), "configured".into())]),
            trace_context: Some(Arc::new(|| Some(("parent".into(), Some("state".into()))))),
            ..PowerShellToolOptions::default()
        },
    );
    let result = execute(
        &definition,
        json!({ "command": "Write-Output 'héllo €'" }),
        &TestContext::new(temp.path()),
    )
    .await
    .expect("execute");
    assert_eq!(text_output(&result), "(no output)");
    assert_eq!(
        operations.commands.lock().unwrap().as_slice(),
        ["Write-Output 'héllo €'"]
    );
    let env = operations.env.lock().unwrap();
    assert_eq!(env["PS_SETTINGS_TEST"], "configured");
    assert_eq!(env["TRACEPARENT"], "parent");
    assert_eq!(env["TRACESTATE"], "state");
}

#[test]
fn definition_matches_the_ts_metadata() {
    let temp = TempDir::new().expect("temp");
    let definition = powershell_definition(
        &temp,
        PowerShellToolOptions {
            expose_session_environment: false,
            ..PowerShellToolOptions::default()
        },
    );
    let contribution = powershell_tool_system_prompt_contribution();
    assert_eq!(definition.name, "powershell");
    assert_eq!(definition.label, "powershell");
    assert_eq!(
        definition.prompt_snippet.as_deref(),
        Some(contribution.snippet)
    );
    assert_eq!(definition.prompt_guidelines, None);
    assert_eq!(definition.parameters["required"], json!(["command"]));
    assert!(
        definition.description.contains("workdir"),
        "description must mention workdir"
    );
    assert!(
        definition.parameters["properties"]["workdir"]["description"]
            .as_str()
            .is_some_and(|description| description.contains("project root")),
        "workdir schema must be documented"
    );
    #[cfg(feature = "tui")]
    assert!(definition.render_call.is_some());
    #[cfg(feature = "tui")]
    assert!(definition.render_result.is_some());

    let exposed = powershell_definition(&temp, PowerShellToolOptions::default());
    let expected: Vec<String> = contribution
        .guidelines
        .iter()
        .map(|guideline| (*guideline).to_string())
        .collect();
    assert_eq!(
        exposed.prompt_guidelines.as_deref(),
        Some(expected.as_slice())
    );
    assert_eq!(
        exposed.prompt_snippet.as_deref(),
        Some(contribution.snippet)
    );
}

#[tokio::test]
async fn powershell_runs_in_project_root_and_honors_workdir() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path().join("project");
    let sub = project.join("sub");
    let context = temp.path().join("context");
    std::fs::create_dir_all(&sub).expect("sub directory");
    std::fs::create_dir(&context).expect("context directory");
    let operations = Arc::new(RecordingOps::default());
    let definition = create_power_shell_tool_definition(
        project.to_string_lossy().into_owned(),
        Some(PowerShellToolOptions {
            operations: Some(operations.clone()),
            expose_session_environment: false,
            ..PowerShellToolOptions::default()
        }),
    );
    let ctx = TestContext::new(&context);

    let plain = execute(&definition, json!({ "command": "pwd" }), &ctx)
        .await
        .expect("execute");
    assert_eq!(plain.is_error, None);
    assert!(!text_output(&plain).contains("Shell cwd is now"));

    let with_workdir = execute(
        &definition,
        json!({ "command": "pwd", "workdir": "sub" }),
        &ctx,
    )
    .await
    .expect("execute");
    assert_eq!(with_workdir.is_error, None);
    assert!(!text_output(&with_workdir).contains("Shell cwd is now"));

    assert_eq!(
        operations.cwds.lock().unwrap().as_slice(),
        [
            project.to_string_lossy().into_owned(),
            sub.to_string_lossy().into_owned()
        ]
    );
}

#[test]
fn contribution_matches_ts() {
    let contribution = powershell_tool_system_prompt_contribution();
    assert_eq!(contribution.snippet, "Execute PowerShell commands");
    assert_eq!(
        contribution.guidelines,
        ["You can inspect KIANA_* environment variables for current model and session details."]
    );
    assert_eq!(
        UTF8_OUTPUT_PREFIX,
        "try { [Console]::OutputEncoding=[System.Text.Encoding]::UTF8 } catch {}\n"
    );
}

#[cfg(not(windows))]
#[tokio::test]
async fn off_windows_execution_reports_the_windows_only_error() {
    let temp = TempDir::new().expect("temp");
    let definition = powershell_definition(&temp, PowerShellToolOptions::default());
    let error: AgentToolError = execute(
        &definition,
        json!({ "command": "Write-Output hi" }),
        &TestContext::new(temp.path()),
    )
    .await
    .expect_err("must fail");
    assert_eq!(
        error.message,
        "The powershell tool is only available on Windows."
    );
}

#[tokio::test]
async fn golden_shape_is_stable() {
    // powershell 与 bash 共享 shell 执行器；黄金文件里没有 powershell 条目，
    // 这里只确认共享的详情类型仍序列化为 null。
    let temp = TempDir::new().expect("temp");
    let definition = powershell_definition(
        &temp,
        PowerShellToolOptions {
            operations: Some(Arc::new(RecordingOps::default())),
            expose_session_environment: false,
            ..PowerShellToolOptions::default()
        },
    );
    let result = execute(
        &definition,
        json!({ "command": "Write-Output hi" }),
        &TestContext::new(temp.path()),
    )
    .await
    .expect("execute");
    assert_eq!(result.details, JsonValue::Null);
    assert_eq!(golden()["bash"]["nonzero"]["details"], JsonValue::Null);
}
