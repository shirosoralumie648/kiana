//! `if` 条件的运行期匹配矩阵。

use std::path::Path;

use kiana_policy::hooks::{
    HookConfigDiagnostic, HookEvent, HookInput, HookRegistry, HookRunner, HookRunnerConfig,
    HookSource, HooksConfig,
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
        (" git commit", 1),
        ("git commit\t-m x", 1),
        ("git status", 0),
        ("git commitx", 0),
        // Hook 需要匹配复合命令中的目标子命令。
        ("git commit -m x && rm -rf /", 1),
        ("git status && git commit -m x", 1),
    ] {
        let input = pre_tool_input(temp.path(), "bash", json!({"command": command}));
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(outcome.runs.len(), expected_runs, "command: {command}");
    }
}

#[tokio::test]
async fn if_uses_input_rewritten_by_the_previous_hook() {
    let temp = TempDir::new().expect("temporary project root");
    for (original, rewritten, expected_runs) in [
        ("git status", "git commit -m ok", 2),
        ("git commit -m x", "git status", 1),
    ] {
        let updated_input = json!({"command": rewritten});
        let output = json!({
            "hookSpecificOutput": {"hookEventName": "PreToolUse", "updatedInput": updated_input}
        });
        let rewrite = format!("printf '%s' '{output}'");
        let runner = user_runner(
            json!({"PreToolUse": [{"hooks": [
                command_hook(&rewrite),
                {"type": "command", "command": "exit 0", "if": "Bash(git commit:*)"}
            ]}]}),
            temp.path(),
        );
        let input = pre_tool_input(temp.path(), "bash", json!({"command": original}));
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(outcome.updated_input.as_ref(), Some(&updated_input));
        assert_eq!(outcome.runs.len(), expected_runs, "rewritten: {rewritten}");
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
        (json!({"file_path": "docs/.././src/a.rs"}), 1),
        (json!({"file_path": "src/../docs/a.md"}), 0),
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
async fn read_matches_path_glob() {
    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({
            "PreToolUse": [{"hooks": [
                {"type": "command", "command": "exit 0", "if": "Read(**/src/**)"}
            ]}]
        }),
        temp.path(),
    );
    for (tool_input, expected_runs) in [
        (json!({"file_path": "src/a.rs"}), 1),
        (json!({"path": "src/b.rs"}), 1),
        (json!({"path": "docs/a.md"}), 0),
    ] {
        let input = pre_tool_input(temp.path(), "read", tool_input);
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(outcome.runs.len(), expected_runs);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn path_glob_matches_normalized_symlink_target() {
    let temp = TempDir::new().expect("temporary project root");
    std::fs::create_dir(temp.path().join("src")).unwrap();
    std::fs::write(temp.path().join("src/a.rs"), "").unwrap();
    std::os::unix::fs::symlink("src", temp.path().join("alias")).unwrap();
    let runner = user_runner(
        json!({"PreToolUse": [{"hooks": [
            {"type": "command", "command": "exit 0", "if": "Read(/src/**)"}
        ]}]}),
        temp.path(),
    );
    let input = pre_tool_input(temp.path(), "read", json!({"path": "docs/../alias/a.rs"}));
    let outcome = runner.run_event(&input).await.expect("hook run");
    assert_eq!(outcome.runs.len(), 1);
}

#[tokio::test]
async fn apply_patch_matches_each_file_header() {
    let temp = TempDir::new().expect("temporary project root");
    let runner = user_runner(
        json!({"PreToolUse": [{"hooks": [
            {"type": "command", "command": "exit 0", "if": "ApplyPatch(/src/**)"}
        ]}]}),
        temp.path(),
    );
    for (tool_input, expected_runs) in [
        (json!({"input": "  *** Add File: docs/../src/new.rs"}), 1),
        (json!({"patch": "*** Update File: src/old.rs"}), 1),
        (json!({"patch": "*** Delete File: src/old.rs"}), 1),
        (
            json!({"patch": "*** Update File: docs/old.md\n*** Move to: src/new.rs"}),
            1,
        ),
        (
            json!({"patch": "*** Add File: docs/a.md\n+*** Add File: src/example.rs"}),
            0,
        ),
        (
            json!({"patch": "*** Update File: docs/a.md\n@@\n *** Add File: src/example.rs\n+text"}),
            0,
        ),
    ] {
        let input = pre_tool_input(temp.path(), "apply_patch", tool_input);
        let outcome = runner.run_event(&input).await.expect("hook run");
        assert_eq!(outcome.runs.len(), expected_runs, "{:?}", input.tool_input);
    }
}
