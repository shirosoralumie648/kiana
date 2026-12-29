use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_agent_core::AgentToolResult;
use kiana_ai::types::UserContentBlock;
use kiana_coding_agent::git_tools::git_tools_extension;
use kiana_core::event_bus::create_event_bus;
use kiana_ext_api::types::{Extension, InlineExtension};
use kiana_session::integrations::git::{GitError, GitOutput, GitRunner, SystemGitRunner};
use kiana_tools::definition::wrap_tool_definition;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

type DiffCall = (Vec<String>, usize);

#[derive(Default)]
struct FakeGit {
    diffs: Mutex<Vec<DiffCall>>,
    statuses: Mutex<Vec<Vec<String>>>,
}

#[async_trait]
impl GitRunner for FakeGit {
    async fn run(
        &self,
        _: &Path,
        args: &[&str],
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        assert!(!cancel.is_cancelled());
        let (exit_code, stdout) = match args {
            ["symbolic-ref", "--quiet", "HEAD"] => (0, "refs/heads/main\n"),
            ["symbolic-ref", ..] => (1, ""),
            ["show-ref", ..] => (0, ""),
            ["config", "--get", "user.name"] => (0, "Fixture User\n"),
            ["log", ..] => (0, "abc1234 Initial commit\n"),
            ["rev-parse", ..] => (0, "abc1234\n"),
            ["-c", _, "status", ..] => {
                self.statuses
                    .lock()
                    .unwrap()
                    .push(args.iter().map(|arg| (*arg).to_owned()).collect());
                (0, " M src/main.rs\n?? notes.txt\n")
            }
            ["-c", _, "--literal-pathspecs", "diff", ..] => {
                self.diffs.lock().unwrap().push((
                    args.iter().map(|arg| (*arg).to_owned()).collect(),
                    max_bytes,
                ));
                (
                    0,
                    "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n+change\n",
                )
            }
            _ => panic!("unexpected git arguments: {args:?}"),
        };
        let end = stdout.len().min(max_bytes);
        Ok(GitOutput {
            exit_code: Some(exit_code),
            stdout: stdout.as_bytes()[..end].to_vec(),
            truncated: end < stdout.len(),
            ..Default::default()
        })
    }
}

fn make_repository(cwd: &Path) {
    std::fs::create_dir(cwd.join(".git")).unwrap();
    std::fs::write(cwd.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
}

async fn load(
    cwd: &Path,
    runner: Arc<dyn GitRunner>,
    status_max_chars: usize,
    diff_max_bytes: usize,
) -> Extension {
    let InlineExtension::Named {
        name,
        factory,
        hidden,
        ..
    } = git_tools_extension(cwd.to_owned(), runner, status_max_chars, diff_max_bytes)
    else {
        panic!("expected a named Git extension");
    };
    assert_eq!(name, "git-tools");
    assert_eq!(hidden, Some(true));
    kiana_extensions::loader::load_extension_from_factory(
        factory,
        cwd.to_str().unwrap(),
        create_event_bus(),
        kiana_extensions::loader::create_extension_runtime(),
        Some("<inline:git-tools>"),
    )
    .await
    .unwrap()
}

async fn call(
    extension: &Extension,
    name: &str,
    params: Value,
    cancel: Option<&CancellationToken>,
) -> AgentToolResult {
    let tool = wrap_tool_definition(extension.tools[name].definition.clone(), None);
    tool.execute
        .execute("git-test", params, cancel, None)
        .await
        .unwrap()
}

fn text(result: &AgentToolResult) -> &str {
    let [UserContentBlock::Text(block)] = result.content.as_slice() else {
        panic!("expected one text block");
    };
    &block.text
}

#[tokio::test]
async fn status_is_registered_in_a_repository_and_only_status_is_truncated() {
    let dir = tempfile::tempdir().unwrap();
    make_repository(dir.path());
    let runner = Arc::new(FakeGit::default());
    let extension = load(dir.path(), runner.clone(), 9, 100).await;
    let status = &extension.tools["git_status"].definition;
    assert_eq!(status.parameters["properties"], json!({}));
    assert_eq!(status.parameters["additionalProperties"], false);
    let result = call(&extension, "git_status", json!({}), None).await;
    assert_eq!(result.is_error, None);
    assert_eq!(result.details["branch"], "main");
    assert_eq!(result.details["defaultBranch"], "main");
    assert_eq!(
        result.details["recentCommits"],
        json!(["abc1234 Initial commit"])
    );
    assert_eq!(result.details["truncated"], true);
    assert!(
        result.details["status"]
            .as_str()
            .unwrap()
            .starts_with(" M src/ma\n...")
    );
    assert!(text(&result).starts_with("This is the git status at the start of the conversation."));
    assert!(text(&result).contains("Git user: Fixture User"));
    assert!(text(&result).ends_with("Recent commits:\nabc1234 Initial commit"));
    let statuses = runner.statuses.lock().unwrap();
    let args = statuses.last().expect("status invocation");
    assert_eq!(
        args.iter().map(String::as_str).collect::<Vec<_>>(),
        vec![
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
            "--",
            ".",
        ]
    );
}

#[tokio::test]
async fn diff_is_available_outside_git_and_status_detects_removed_git_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let runner = Arc::new(FakeGit::default());
    let outside = load(dir.path(), runner.clone(), 100, 100).await;
    assert!(!outside.tools.contains_key("git_status"));
    let result = call(&outside, "git_diff", json!({}), None).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(text(&result), "Not a git repository");
    assert!(runner.diffs.lock().unwrap().is_empty());

    make_repository(dir.path());
    let inside = load(dir.path(), runner, 100, 100).await;
    std::fs::remove_dir_all(dir.path().join(".git")).unwrap();
    let result = call(&inside, "git_status", json!({}), None).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(text(&result), "Not a git repository");
}

#[tokio::test]
async fn diff_forwards_scopes_literal_path_arguments_and_caps() {
    let dir = tempfile::tempdir().unwrap();
    make_repository(dir.path());
    let runner = Arc::new(FakeGit::default());
    let tool_cap = 100;
    let extension = load(dir.path(), runner.clone(), 100, tool_cap).await;
    for (params, scope, limit, tail) in [
        (json!({}), "working", tool_cap, vec!["--"]),
        (
            json!({"scope":"staged"}),
            "staged",
            tool_cap,
            vec!["--cached", "--"],
        ),
        (
            json!({"scope":"all","path":"src/main.rs","maxBytes":12}),
            "all",
            12,
            vec!["HEAD", "--", "src/main.rs"],
        ),
        (
            json!({"scope":"working","path":"--stat","maxBytes":1000}),
            "working",
            tool_cap,
            vec!["--", "--stat"],
        ),
        (
            json!({"path":"./src/main.rs"}),
            "working",
            tool_cap,
            vec!["--", "src/main.rs"],
        ),
        (
            json!({"path":"@src/main.rs"}),
            "working",
            tool_cap,
            vec!["--", "src/main.rs"],
        ),
        (json!({"path":"."}), "working", tool_cap, vec!["--", "."]),
        (json!({"path":"./"}), "working", tool_cap, vec!["--", "."]),
    ] {
        let result = call(&extension, "git_diff", params, None).await;
        assert_eq!(result.is_error, None);
        assert_eq!(result.details["scope"], scope);
        let truncated = limit < tool_cap;
        assert_eq!(result.details["truncated"], truncated);
        if truncated {
            assert_eq!(text(&result).len(), limit);
        } else {
            assert!(text(&result).contains("\n+++ b/src/main.rs\n"));
        }
        let calls = runner.diffs.lock().unwrap();
        let (args, cap) = calls.last().unwrap();
        assert_eq!(*cap, limit);
        assert_eq!(args[8], "--relative");
        assert_eq!(args[11..], tail);
    }
}

#[tokio::test]
async fn diff_rejects_invalid_arguments_and_honors_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    make_repository(dir.path());
    let runner = Arc::new(FakeGit::default());
    let extension = load(dir.path(), runner.clone(), 100, 100).await;
    let absolute = dir
        .path()
        .join("src/main.rs")
        .to_string_lossy()
        .into_owned();
    for (params, error) in [
        (json!({"scope":"bogus"}), "scope must be one of"),
        (json!({"path":""}), "path must be"),
        (json!({"path":"a\0b"}), "path must be"),
        (json!({"path":"../outside"}), "path must be"),
        (json!({"path":":(top)"}), "path must be"),
        (json!({"path":":/etc/passwd"}), "path must be"),
        (json!({"path":"src/../outside"}), "path must be"),
        (json!({"path":"src/*.rs"}), "path must be"),
        (json!({"path":"src/main?.rs"}), "path must be"),
        (json!({"path":"src/[m]ain.rs"}), "path must be"),
        (json!({"path":"src\\main.rs"}), "path must be"),
        (json!({"path": absolute}), "path must be"),
        (json!({"path": 42}), "path must be"),
        (json!({"maxBytes":-1}), "maxBytes must be"),
    ] {
        let result = call(&extension, "git_diff", params, None).await;
        assert_eq!(result.is_error, Some(true));
        assert!(text(&result).contains(error), "{}", text(&result));
    }
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = call(&extension, "git_diff", json!({}), Some(&cancel)).await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(text(&result), "git command cancelled");
    assert!(runner.diffs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn system_git_reports_a_clean_repository_and_an_empty_staged_diff() {
    let dir = tempfile::tempdir().unwrap();
    make_repository(dir.path());
    std::fs::create_dir(dir.path().join(".git/objects")).unwrap();
    std::fs::create_dir(dir.path().join(".git/refs")).unwrap();
    let extension = load(dir.path(), Arc::new(SystemGitRunner::default()), 100, 100).await;
    let status = call(&extension, "git_status", json!({}), None).await;
    assert_eq!(status.is_error, None, "{}", text(&status));
    assert!(text(&status).contains("Status:\n(clean)"));
    let diff = call(&extension, "git_diff", json!({"scope":"staged"}), None).await;
    assert_eq!(diff.is_error, None, "{}", text(&diff));
    assert_eq!(text(&diff), "");
    assert_eq!(diff.details["truncated"], false);
}

fn assert_parameter_descriptions(tool: &str, schema: &Value, path: &str) {
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            let child = format!("{path}.{name}");
            let description = property
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                !description.trim().is_empty(),
                "{tool}: parameter {child} is missing a non-empty description"
            );
            assert_parameter_descriptions(tool, property, &child);
        }
    }
    if let Some(items) = schema.get("items") {
        let child = format!("{path}[]");
        let description = items
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !description.trim().is_empty(),
            "{tool}: array items {child} are missing a non-empty description"
        );
        assert_parameter_descriptions(tool, items, &child);
    }
}

#[tokio::test]
async fn git_tool_parameters_have_non_empty_descriptions() {
    let dir = tempfile::tempdir().unwrap();
    make_repository(dir.path());
    let extension = load(dir.path(), Arc::new(FakeGit::default()), 100, 100).await;
    for name in ["git_status", "git_diff"] {
        let definition = &extension.tools[name].definition;
        assert_parameter_descriptions(name, &definition.parameters, name);
    }
    let diff = &extension.tools["git_diff"].definition.parameters;
    for field in ["scope", "maxBytes"] {
        assert!(
            diff["properties"][field]["description"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "git_diff.{field} is missing a description"
        );
    }
}
