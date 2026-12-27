//! 内置工具定义的黄金测试（最初八项由 TS 参考实现 `createAllToolDefinitions("/workspace")`
//! 的 `JSON.stringify(defs, null, 2)` 直接产出，见 `docs/wiki/reference/spec/ca-tools-compaction-export.md` §8.4：
//! 「8 个工具的 schema 与黄金 fixture 逐字节一致」「description/promptSnippet/promptGuidelines 逐字一致」）。
//!
//! 比较是**字节级**的：Rust 侧按 TS 的对象字面量键序重建同样的 JSON，再用
//! `kiana_json::stringify_pretty`（与 `JSON.stringify(value, null, 2)` 同格式）输出，
//! 因此键顺序、`undefined` 字段的缺省、数组顺序都被固定。
//! 自 WP05（ADR-016）起，bash 和 PowerShell 的工具描述与 schema 中共有四处超时文案
//! 按生效策略生成。WP16-S5 在末尾追加 NotebookEdit 和 LSP。

use kiana_tools::index::{ToolName, create_all_tool_definitions};
use serde_json::{Map, Value, json};

const GOLDEN: &str = include_str!("fixtures/tool-definitions.golden.json");

fn definition_json(definition: &kiana_ext_api::tool_types::ToolDefinition) -> Value {
    let mut object = Map::new();
    object.insert("name".to_string(), Value::String(definition.name.clone()));
    object.insert("label".to_string(), Value::String(definition.label.clone()));
    object.insert(
        "description".to_string(),
        Value::String(definition.description.clone()),
    );
    if let Some(snippet) = &definition.prompt_snippet {
        object.insert("promptSnippet".to_string(), Value::String(snippet.clone()));
    }
    if let Some(guidelines) = &definition.prompt_guidelines {
        object.insert(
            "promptGuidelines".to_string(),
            Value::Array(guidelines.iter().cloned().map(Value::String).collect()),
        );
    }
    object.insert("parameters".to_string(), definition.parameters.clone());
    if let Some(output_schema) = &definition.output_schema {
        object.insert("outputSchema".to_string(), output_schema.clone());
    }
    if let Some(constrained_sampling) = &definition.constrained_sampling {
        object.insert(
            "constrainedSampling".to_string(),
            serde_json::to_value(constrained_sampling).expect("constrained sampling serializes"),
        );
    }
    if let Some(default_active) = definition.default_active {
        object.insert("defaultActive".to_string(), Value::Bool(default_active));
    }
    Value::Object(object)
}

#[test]
fn all_tool_definitions_match_the_ts_golden_byte_for_byte() {
    let definitions = create_all_tool_definitions("/workspace", None);
    let mut actual = Map::new();
    for name in ToolName::ALL {
        let definition = definitions.get(&name).expect("every tool name is defined");
        actual.insert(name.as_str().to_string(), definition_json(definition));
    }
    let actual = kiana_json::stringify_pretty(&Value::Object(actual), 2);
    assert_eq!(
        actual,
        GOLDEN.trim_end(),
        "tool definitions drifted from the tool definition golden"
    );
}

#[test]
fn descriptions_match_the_expected_texts() {
    let definitions = create_all_tool_definitions("/workspace", None);
    let expected = [
        (
            ToolName::Read,
            "Read the contents of a file. Supports text files and images (jpg, png, gif, webp, bmp). Images are sent as attachments. Word (.docx), Excel (.xlsx) and PowerPoint (.pptx) files are read as structured text with position markers. For text files, output is truncated to 2000 lines or 50KB (whichever is hit first). Use offset/limit for large files. When you need the full file, continue with offset until complete.",
        ),
        (
            ToolName::Bash,
            "Execute a bash command. Commands run in the shell's current directory, which starts at the project root; if a command changes it, the new directory is reported. Use workdir to run one command in another directory without changing the shell's current directory; prefer workdir over cd. Returns stdout and stderr. Output is truncated to last 2000 lines or 50KB (whichever is hit first). If truncated, full output is saved to a temp file. Optionally provide a timeout in seconds (default 120, maximum 600).",
        ),
        (
            ToolName::PowerShell,
            "Execute a PowerShell command in the project root. Use workdir to run one command in another directory. Returns stdout and stderr. Output is truncated to last 2000 lines or 50KB (whichever is hit first). If truncated, full output is saved to a temp file. Optionally provide a timeout in seconds (default 120, maximum 600).",
        ),
        (
            ToolName::Edit,
            "Edit a single file using exact text replacement. Every edits[].oldText must match a unique, non-overlapping region of the original file. If two changes affect the same block or nearby lines, merge them into one edit instead of emitting overlapping edits. Do not include large unchanged regions just to connect distant changes.",
        ),
        (
            ToolName::Write,
            "Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories.",
        ),
        (
            ToolName::Grep,
            "Search file contents for a pattern. Returns matching lines with file paths and line numbers. Respects .gitignore. Output is truncated to 100 matches or 50KB (whichever is hit first). Long lines are truncated to 500 chars.",
        ),
        (
            ToolName::Find,
            "Search for files by glob pattern. Returns matching file paths relative to the search directory. Respects .gitignore. Output is truncated to 1000 results or 50KB (whichever is hit first).",
        ),
        (
            ToolName::Ls,
            "List directory contents. Returns entries sorted alphabetically, with '/' suffix for directories. Includes dotfiles. Output is truncated to 500 entries or 50KB (whichever is hit first).",
        ),
        (
            ToolName::NotebookEdit,
            "Replace, insert, or delete a cell in a Jupyter notebook (.ipynb). Read the notebook before editing it.",
        ),
        (
            ToolName::Lsp,
            "Query language servers for code intelligence. Requires a configured language server.",
        ),
    ];
    for (name, description) in expected {
        assert_eq!(
            definitions.get(&name).expect("defined").description,
            description,
            "{name}"
        );
    }
}

#[test]
fn shell_description_reflects_timeout_settings() {
    let policy = kiana_tools::bash::TimeoutPolicy {
        default_ms: 300_000,
        max_ms: 600_000,
    };
    let definitions = create_all_tool_definitions(
        "/workspace",
        Some(kiana_tools::index::ToolsOptions {
            bash: Some(kiana_tools::bash::BashToolOptions {
                timeout_policy: Some(policy),
                ..Default::default()
            }),
            powershell: Some(kiana_tools::powershell::PowerShellToolOptions {
                timeout_policy: Some(policy),
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    for name in [ToolName::Bash, ToolName::PowerShell] {
        let definition = definitions.get(&name).expect("defined");
        assert!(
            definition
                .description
                .contains("Optionally provide a timeout in seconds (default 300, maximum 600)."),
            "{name}: {}",
            definition.description
        );
        assert!(!definition.description.contains("300.0"), "{name}");
        assert!(!definition.description.contains("3e2"), "{name}");
        assert_eq!(
            definition.parameters["properties"]["timeout"]["description"],
            "Timeout in seconds (optional, default 300, maximum 600)"
        );
    }
}

#[test]
fn every_definition_has_an_object_parameter_schema_with_expected_strictness() {
    // TypeBox `Type.Object` 不写 `additionalProperties`（strict 由 provider 侧转换），
    // 这与 `builtin-tool-strict-mode.test.ts` 的「执行 schema 不变」一致。
    for (name, definition) in create_all_tool_definitions("/workspace", None) {
        assert_eq!(
            definition.parameters.get("type").and_then(Value::as_str),
            Some("object"),
            "{name}"
        );
        let strict = Value::Bool(false);
        let expected = matches!(name, ToolName::NotebookEdit | ToolName::Lsp).then_some(&strict);
        assert_eq!(
            definition.parameters.get("additionalProperties"),
            expected,
            "{name}"
        );
    }
}

#[tokio::test]
async fn unconfigured_lsp_returns_configuration_error() {
    let tool = kiana_tools::create_tool("lsp", "/workspace", None).unwrap();
    let error = tool
        .execute
        .execute(
            "lsp-call",
            json!({"operation": "workspaceSymbol", "query": ""}),
            None,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("LspServerNotFound"));
    assert_eq!(
        error.message,
        "LSP server not found: configure tools.lsp.servers"
    );
}
