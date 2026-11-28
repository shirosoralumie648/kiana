//! `if` 条件的运行期匹配矩阵。

use std::path::Path;

use kiana_hooks::{
    HookConfigDiagnostic, HookEvent, HookInput, HookRegistry, HookRunner, HookRunnerConfig,
    HookSource, HooksConfig, IfCondition, IfConditionError,
};
use serde_json::{Value, json};
use tempfile::TempDir;

fn add_source(
    registry: &mut HookRegistry,
    source: HookSource,
    hooks: Value,
    trusted: bool,
) -> Vec<HookConfigDiagnostic> {
    registry.add_source(source, HooksConfig::from_value(&hooks), trusted)
}

fn user_runner(hooks: Value, project_root: &Path) -> HookRunner {
    let mut registry = HookRegistry::new();
    let diagnostics = add_source(&mut registry, HookSource::User, hooks, true);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
    HookRunner::new(registry, HookRunnerConfig::new(project_root)).expect("runner builds")
}

fn command_hook(command: &str) -> Value {
    json!({ "type": "command", "command": command })
}

fn pre_tool_input(root: &Path, tool: &str, input: Value) -> HookInput {
    HookInput::new(HookEvent::PreToolUse, "session-1", root.to_string_lossy())
        .with_tool_call(tool, input)
}

#[tokio::test]
async fn if_bash_git_commit_matches_only_commit() {
    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({
            "PreToolUse": [{"hooks": [
                {"type": "command", "command": "exit 0", "if": "Bash(git commit:*)"}
            ]}]
        }),
        temp.path(),
    );

    for (command, expected_runs) in [
        ("git commit -m x", 1),
        ("git commit", 1),
        ("git status", 0),
        ("git commitx", 0),
        ("git commit -m x && rm -rf /", 0),
    ] {
        let input = pre_tool_input(temp.path(), "bash", json!({"command": command}));
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(outcome.runs.len(), expected_runs, "command: {command}");
    }
}

#[tokio::test]
async fn if_and_matcher_are_anded() {
    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({
            "PreToolUse": [{"matcher": "Read", "hooks": [
                {"type": "command", "command": "exit 0", "if": "Bash(git commit:*)"}
            ]}]
        }),
        temp.path(),
    );

    for (tool, tool_input) in [
        ("Read", json!({"file_path": "a.rs"})),
        ("bash", json!({"command": "git commit -m x"})),
    ] {
        let input = pre_tool_input(temp.path(), tool, tool_input);
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert!(outcome.runs.is_empty(), "tool: {tool}");
    }
}

#[tokio::test]
async fn if_edit_path_glob() {
    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({
            "PreToolUse": [{"hooks": [
                {"type": "command", "command": "exit 0", "if": "Edit(**/src/**)"}
            ]}]
        }),
        temp.path(),
    );

    for (tool_input, expected_runs) in [
        (json!({"file_path": temp.path().join("src/a.rs")}), 1),
        (json!({"file_path": temp.path().join("deep/x/src/b.rs")}), 1),
        (json!({"file_path": temp.path().join("docs/a.md")}), 0),
        (json!({"file_path": "src/a.rs"}), 1),
        (json!({"path": temp.path().join("src/c.rs")}), 1),
        (json!({"content": "x"}), 0),
    ] {
        let input = pre_tool_input(temp.path(), "edit", tool_input);
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(
            outcome.runs.len(),
            expected_runs,
            "input: {:?}",
            input.tool_input
        );
    }
}

#[tokio::test]
async fn if_tool_name_only() {
    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({
            "PreToolUse": [{"hooks": [
                {"type": "command", "command": "exit 0", "if": "mcp__srv__tool"}
            ]}]
        }),
        temp.path(),
    );

    for (tool, tool_input, expected_runs) in [
        ("mcp__srv__tool", json!({}), 1),
        ("mcp__srv__other", json!({}), 0),
        ("bash", json!({"command": "ls"}), 0),
    ] {
        let input = pre_tool_input(temp.path(), tool, tool_input);
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(outcome.runs.len(), expected_runs, "tool: {tool}");
    }
}

#[tokio::test]
async fn if_absent_matches_all() {
    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({"PreToolUse": [{"hooks": [command_hook("exit 0")]}]}),
        temp.path(),
    );

    for tool in ["Read", "Write", "bash"] {
        let input = pre_tool_input(temp.path(), tool, json!({}));
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(outcome.runs.len(), 1, "tool: {tool}");
    }
}

#[tokio::test]
async fn unknown_tool_content_condition_is_false() {
    assert!(matches!(
        IfCondition::parse("Unknown(x)"),
        Err(IfConditionError::UnknownTool(_))
    ));
    let condition = IfCondition::parse("Edit(**/src/**)").expect("valid condition");
    assert!(!condition.matches("edit", &json!({})));
    assert!(!condition.matches("read", &json!({"file_path": "src/a.rs"})));

    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({
            "PreToolUse": [{"hooks": [
                {"type": "command", "command": "exit 0", "if": "Read(**/src/**)"}
            ]}]
        }),
        temp.path(),
    );
    let input = pre_tool_input(temp.path(), "read", json!({"file_path": "src/a.rs"}));
    let outcome = runner.run_event(&input).await.expect("hook run");
    assert!(outcome.runs.is_empty());
}
