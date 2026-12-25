//! 验证 shell 字符预算与 Bash 行截断的叠加，以及 grep 的独立预算。

use crate::search_shell_test_support;

use std::path::Path;
use std::sync::Arc;

use kiana_agent_core::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_ai::types::JsonValue;
use kiana_core::artifact_store::ArtifactStore;
use kiana_core::output_budget::ToolOutputPolicy;
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_sandbox::{SandboxManager, SandboxPolicy};
use kiana_tools::bash::{BashToolOptions, create_bash_tool_definition};
use kiana_tools::definition::{
    OutputBudgetOptions, create_tool_definition_from_agent_tool,
    wrap_tool_definition_with_output_budget,
};
use kiana_tools::grep::create_grep_tool_definition;
use serde_json::json;
use tempfile::{TempDir, TempPath};
use tokio_util::sync::CancellationToken;

use search_shell_test_support::{TestContext, execute, text_block, text_output};

fn bash_definition(project: &Path) -> ToolDefinition {
    create_bash_tool_definition(
        project.to_str().unwrap(),
        Some(BashToolOptions {
            sandbox: Some(Arc::new(SandboxManager::new(
                SandboxPolicy::danger_full_access(),
                project,
            ))),
            expose_session_environment: false,
            ..BashToolOptions::default()
        }),
    )
}

async fn execute_with_budget(
    definition: ToolDefinition,
    project: &Path,
    params: JsonValue,
    store: Arc<ArtifactStore>,
    shell_max_output_chars: usize,
) -> AgentToolResult<JsonValue> {
    let tool = wrap_tool_definition_with_output_budget(
        definition,
        None,
        OutputBudgetOptions {
            store,
            shell_max_output_chars: Some(shell_max_output_chars),
        },
    );
    let definition = create_tool_definition_from_agent_tool(tool);
    execute(&definition, params, &TestContext::new(project))
        .await
        .expect("tool result")
}

fn bash_full_output_path(details: &JsonValue) -> TempPath {
    let path = details["fullOutputPath"]
        .as_str()
        .expect("Bash full output path");
    TempPath::try_from_path(path).expect("Bash temporary output path")
}

#[tokio::test]
async fn bash_budget_above_default_keeps_multibyte_output_inline() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path();
    let store = Arc::new(ArtifactStore::new(project, "session").expect("artifact store"));
    let result = execute_with_budget(
        bash_definition(project),
        project,
        json!({"command": "printf '🙂%.0s' {1..120000}"}),
        store,
        150_000,
    )
    .await;

    assert_eq!(text_output(&result), "🙂".repeat(120_000));
    assert!(result.details.is_null());
}

#[tokio::test]
async fn bash_budget_spill_keeps_artifact_when_shell_details_are_null() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path();
    let store = Arc::new(ArtifactStore::new(project, "session").expect("artifact store"));
    let result = execute_with_budget(
        bash_definition(project),
        project,
        json!({"command": "printf 'a%.0s' {1..160000}"}),
        Arc::clone(&store),
        150_000,
    )
    .await;

    let preview = text_output(&result);
    assert!(preview.contains("<persisted-output>"));
    assert!((150_000..151_000).contains(&preview.chars().count()));
    let id = result.details["artifact"]["id"]
        .as_str()
        .expect("artifact ID");
    assert_eq!(
        store.read(id).expect("artifact content"),
        "a".repeat(160_000)
    );
}

#[tokio::test]
async fn override_truncates_real_bash_output() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path();
    let store = Arc::new(ArtifactStore::new(temp.path(), "session").expect("artifact store"));
    let result = execute_with_budget(
        bash_definition(project),
        project,
        json!({"command": "seq 1 5000"}),
        Arc::clone(&store),
        1_000,
    )
    .await;

    let full_output_path = bash_full_output_path(&result.details);
    let text = text_output(&result);
    assert!(text.contains("<persisted-output>"));
    let visible_chars = text.chars().count();
    assert!(visible_chars <= 1_000 + 512);
    let artifact = result.details["artifact"].as_object().expect("artifact");
    let id = artifact["id"].as_str().expect("artifact ID");
    let persisted = store.read(id).expect("artifact content");
    assert!(!persisted.is_empty());

    let truncation = &result.details["truncation"];
    assert_eq!(truncation["truncated"], true);
    let (body, footer) = persisted
        .split_once("\n\n")
        .expect("Bash output and truncation footer");
    // Bash 保留末尾 2000 行，因此正文从 3001 开始。
    assert_eq!(Some(body), truncation["content"].as_str());
    assert_eq!(body.lines().count(), 2_000);
    assert!(body.starts_with("3001\n"));
    assert!(body.ends_with("\n5000"));
    assert!(footer.starts_with("[Showing lines 3001-5000 of 5000."));

    let full_output = std::fs::read_to_string(&full_output_path).expect("Bash full output");
    let full_line_count = full_output.lines().count();
    assert_eq!(full_line_count, 5_000);
    assert!(full_output.starts_with("1\n"));
    assert!(full_output.lines().any(|line| line == "2000"));
    assert!(full_output.ends_with("5000\n"));
    assert_eq!(
        result.structured_content.expect("structured content")["exit_code"],
        0
    );
    eprintln!("Bash preview: {visible_chars} characters, full output: {full_line_count} lines");
}

#[tokio::test]
async fn large_override_still_respects_bash_line_truncation() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path();
    let store = Arc::new(ArtifactStore::new(temp.path(), "session").expect("artifact store"));
    let result = execute_with_budget(
        bash_definition(project),
        project,
        json!({"command": "seq 1 3000"}),
        store,
        120_000,
    )
    .await;

    let _full_output_path = bash_full_output_path(&result.details);
    let truncation = &result.details["truncation"];
    assert_eq!(truncation["truncated"], true);
    assert_eq!(truncation["truncatedBy"], "lines");
    assert_eq!(truncation["outputLines"], 2_000);
    let line_count = text_output(&result).lines().count();
    eprintln!("Bash output including footer: {line_count} lines");
    assert!(line_count <= 2_000 + 2, "visible lines: {line_count}");
    assert!(result.details.get("artifact").is_none());
    assert_eq!(
        result.structured_content.expect("structured content")["exit_code"],
        0
    );
}

struct FixedTextExecute {
    text: String,
}

impl ToolDefinitionExecute for FixedTextExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            Ok(AgentToolResult {
                content: vec![text_block(&self.text)],
                details: json!({}),
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

#[tokio::test]
async fn grep_is_not_affected_by_shell_override() {
    let temp = TempDir::new().expect("temp");
    let project = temp.path();
    let store = Arc::new(ArtifactStore::new(temp.path(), "session").expect("artifact store"));
    let text = "x".repeat(20_000);
    let mut definition = create_grep_tool_definition(project.to_str().unwrap(), None);
    definition.execute = Arc::new(FixedTextExecute { text: text.clone() });
    let result = execute_with_budget(definition, project, json!({}), store, 1_000).await;

    assert_eq!(text_output(&result), text);
    assert!(result.details.get("artifact").is_none());
    assert_eq!(ToolOutputPolicy::for_tool("grep").max_chars, 30_000);
}
