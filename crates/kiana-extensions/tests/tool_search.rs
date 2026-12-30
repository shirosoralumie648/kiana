//! 移植 `packages/coding-agent/test/tool-search.test.ts`（9 个 `it`）。

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use kiana_agent_core::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
};
use kiana_ai::types::JsonValue;
use kiana_ext_api::tool_types::ToolNamespace;
use kiana_extensions::builtins::codemode::tool::{
    CodemodeDescriptionOptions, create_codemode_description,
};
use kiana_extensions::builtins::tool_search::tool::{
    Bm25Ranker, ToolRanker, ToolSearchDocument, create_tool_search_document, tokenize,
};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

struct NoopExecute;

impl AgentToolExecute for NoopExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> kiana_ext_api::BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async {
            Ok(AgentToolResult {
                content: Vec::new(),
                details: JsonValue::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn tool(name: &str, description: &str, properties: Value) -> AgentTool {
    let mut parameters = Map::new();
    parameters.insert("type".to_string(), Value::String("object".to_string()));
    parameters.insert("properties".to_string(), properties);
    AgentTool {
        name: name.to_string(),
        label: name.to_string(),
        description: description.to_string(),
        parameters: Value::Object(parameters),
        constrained_sampling: None,
        output_schema: None,
        prepare_arguments: None,
        execution_mode: None,
        replay: None,
        execute: Arc::new(NoopExecute),
    }
}

fn empty_properties() -> Value {
    Value::Object(Map::new())
}

#[test]
fn splits_camel_case_and_snake_case_drops_stop_words_and_folds_plurals() {
    assert_eq!(
        tokenize("listIssues for the GitHub_repo"),
        vec!["list", "issue", "git", "hub", "repo"]
    );
    assert_eq!(
        tokenize("searches queries HTTPServer"),
        vec!["search", "query", "http", "server"]
    );
}

fn ranker_tools() -> Vec<AgentTool> {
    vec![
        tool(
            "mcp__github__list_issues",
            "List issues in a repository.",
            json!({"state": {"type": "string", "description": "open or closed"}}),
        ),
        tool(
            "mcp__github__create_pull_request",
            "Open a pull request.",
            empty_properties(),
        ),
        tool(
            "mcp__linear__search_issues",
            "Search Linear issues by text.",
            empty_properties(),
        ),
        tool(
            "mcp__docs__search",
            "Search the documentation.",
            empty_properties(),
        ),
    ]
}

fn documents() -> Vec<ToolSearchDocument> {
    ranker_tools()
        .iter()
        .map(|tool| create_tool_search_document(tool, None))
        .collect()
}

#[test]
fn ranks_by_term_relevance_and_respects_the_limit() {
    let ranker = Bm25Ranker::new();
    let documents = documents();
    assert_eq!(
        ranker
            .rank("issue", &documents, 8.0)
            .iter()
            .map(|matched| matched.name.as_str())
            .collect::<Vec<_>>(),
        vec!["mcp__linear__search_issues", "mcp__github__list_issues"]
    );
    assert_eq!(
        ranker.rank("pull requests", &documents, 8.0)[0].name,
        "mcp__github__create_pull_request"
    );
    assert_eq!(ranker.rank("search", &documents, 1.0).len(), 1);
    // 属性名与描述都可搜索。
    assert_eq!(
        ranker
            .rank("closed", &documents, 8.0)
            .iter()
            .map(|matched| matched.name.as_str())
            .collect::<Vec<_>>(),
        vec!["mcp__github__list_issues"]
    );
}

#[test]
fn returns_nothing_for_unknown_or_empty_queries() {
    let ranker = Bm25Ranker::new();
    let documents = documents();
    assert!(ranker.rank("kubernetes", &documents, 8.0).is_empty());
    assert!(ranker.rank("the", &documents, 8.0).is_empty());
    // 已知的 v1 限制：没有同义词，因此 "tickets" 找不到 "issues"。
    assert!(ranker.rank("tickets", &documents, 8.0).is_empty());
}

#[test]
fn includes_the_namespace_in_the_search_text() {
    let document = create_tool_search_document(
        &tool("mcp__x__run", "Run it.", empty_properties()),
        Some(&ToolNamespace {
            name: "mcp__x".to_string(),
            description: Some("Kubernetes cluster tools".to_string()),
            ..ToolNamespace::default()
        }),
    );
    let matches = Bm25Ranker::new().rank("kubernetes", &[document], 8.0);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].name, "mcp__x__run");
    assert!(matches[0].score > 0.0);
}

fn catalog_tools() -> Vec<AgentTool> {
    let plain = tool("read_notes", "Read notes.", empty_properties());
    let github: Vec<AgentTool> = ["a", "b", "c"]
        .iter()
        .map(|suffix| {
            tool(
                &format!("mcp__github__{suffix}"),
                &format!("GitHub {suffix}."),
                empty_properties(),
            )
        })
        .collect();
    let docs = vec![
        tool("mcp__docs__search", "Search docs.", empty_properties()),
        tool("mcp__docs__long", &"Long ".repeat(200), empty_properties()),
    ];
    let mut all = vec![plain];
    all.extend(github);
    all.extend(docs);
    all
}

fn catalog_namespaces(tools: &[AgentTool]) -> IndexMap<String, ToolNamespace> {
    let mut namespaces = IndexMap::new();
    for tool in tools {
        if tool.name.starts_with("mcp__github") {
            namespaces.insert(
                tool.name.clone(),
                ToolNamespace {
                    name: "mcp__github".to_string(),
                    description: Some("GitHub server".to_string()),
                    ..ToolNamespace::default()
                },
            );
        } else if tool.name.starts_with("mcp__docs") {
            namespaces.insert(
                tool.name.clone(),
                ToolNamespace {
                    name: "mcp__docs".to_string(),
                    ..ToolNamespace::default()
                },
            );
        }
    }
    namespaces
}

#[test]
fn lists_everything_without_a_budget() {
    let all = catalog_tools();
    let description = create_codemode_description(
        &all,
        &CodemodeDescriptionOptions {
            namespaces: Some(catalog_namespaces(&all)),
            ..CodemodeDescriptionOptions::default()
        },
    );
    assert!(description.contains("Nested tools:"));
    assert!(description.contains("## mcp__github\nGitHub server"));
    assert!(description.contains("## mcp__docs\n\n### `mcp__docs"));
    // 搜索提示始终在，因此后来出现的工具不会改变它。
    assert!(description.contains("find unlisted tools, such as MCP tools"));
    // #10555：查找 helper 是异步的；没有 `await` 时脚本会把 promise 序列化成 {}。
    assert!(description.contains("`await searchTools(query, { limit?, namespace? })`"));
    assert!(description.contains("`await describeTool(name)`"));
    assert!(description.contains("`await describeNamespace(name)`"));
}

#[test]
fn fills_the_budget_round_robin_cheapest_first_and_says_what_is_missing() {
    // 每个小 section 约 42 token：每组先一个，然后再一个。
    let all = catalog_tools();
    let description = create_codemode_description(
        &all,
        &CodemodeDescriptionOptions {
            namespaces: Some(catalog_namespaces(&all)),
            inline_budget: Some(170.0),
            ..CodemodeDescriptionOptions::default()
        },
    );
    assert!(description.contains("### `read_notes`"));
    assert!(description.contains("## mcp__docs (some tools not listed)"));
    assert!(description.contains("### `mcp__docs__search`"));
    assert!(!description.contains("### `mcp__docs__long`"));
    assert!(description.contains("## mcp__github (some tools not listed)"));
    assert!(description.contains("find unlisted tools, such as MCP tools"));
    // 确定性：同样输入得到同样描述。
    assert_eq!(
        create_codemode_description(
            &all,
            &CodemodeDescriptionOptions {
                namespaces: Some(catalog_namespaces(&all)),
                inline_budget: Some(170.0),
                ..CodemodeDescriptionOptions::default()
            },
        ),
        description
    );
}

#[test]
fn leaves_deferred_tools_and_their_namespaces_out_entirely() {
    let all = catalog_tools();
    let deferred: std::collections::HashSet<String> = all
        .iter()
        .filter(|tool| tool.name.starts_with("mcp__github"))
        .map(|tool| tool.name.clone())
        .collect();
    let description = create_codemode_description(
        &all,
        &CodemodeDescriptionOptions {
            namespaces: Some(catalog_namespaces(&all)),
            deferred: Some(deferred),
            ..CodemodeDescriptionOptions::default()
        },
    );
    assert!(!description.contains("mcp__github"));
    let without_github: Vec<AgentTool> = all
        .iter()
        .filter(|tool| !tool.name.starts_with("mcp__github"))
        .cloned()
        .collect();
    // deferred 工具（例如之后连接的服务器）不改变描述。
    assert_eq!(
        description,
        create_codemode_description(
            &without_github,
            &CodemodeDescriptionOptions {
                namespaces: Some(catalog_namespaces(&without_github)),
                ..CodemodeDescriptionOptions::default()
            },
        )
    );
}

#[test]
fn leaves_namespace_instructions_out() {
    let github: Vec<AgentTool> = ["a", "b", "c"]
        .iter()
        .map(|suffix| {
            tool(
                &format!("mcp__github__{suffix}"),
                &format!("GitHub {suffix}."),
                empty_properties(),
            )
        })
        .collect();
    let mut namespaces = IndexMap::new();
    for tool in &github {
        namespaces.insert(
            tool.name.clone(),
            ToolNamespace {
                name: "mcp__github".to_string(),
                instructions: Some("Long usage guide.".to_string()),
                ..ToolNamespace::default()
            },
        );
    }
    let description = create_codemode_description(
        &github,
        &CodemodeDescriptionOptions {
            namespaces: Some(namespaces),
            ..CodemodeDescriptionOptions::default()
        },
    );
    assert!(description.contains("## mcp__github\n\n### `mcp__github__a`"));
    assert!(!description.contains("Long usage guide."));
}

#[test]
fn lists_only_namespaces_with_a_zero_budget() {
    let all = catalog_tools();
    let description = create_codemode_description(
        &all,
        &CodemodeDescriptionOptions {
            namespaces: Some(catalog_namespaces(&all)),
            inline_budget: Some(0.0),
            ..CodemodeDescriptionOptions::default()
        },
    );
    assert!(description.contains("## mcp__docs (tools not listed)"));
    assert!(!description.contains("codemode tool declaration:"));
}

fn normalize_docs_path(text: &str) -> String {
    static DOCS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(^|[\s(])(?:[A-Za-z]:[\\/]|[\\/]+)(?:[^\\/\n]+[\\/]+)*docs[\\/]codemode\.md",
        )
        .expect("valid docs regex")
    });
    DOCS.replace_all(text, "${1}<docs>").into_owned()
}

/// `tests/fixtures/codemode_descriptions.json` 使用 TS 参考测试的输入，另有输出 schema 和指引样例。
/// 工具签名遵循当前声明生成器的可选参数规则。比较前将安装相关的文档路径替换为 `<docs>`。
#[test]
fn matches_the_typescript_golden_codemode_descriptions() {
    let golden: Value = serde_json::from_str(include_str!("fixtures/codemode_descriptions.json"))
        .expect("valid golden fixture");
    assert_eq!(
        normalize_docs_path("Read /opt/my tools/docs/codemode.md first."),
        "Read <docs> first."
    );
    assert_eq!(
        normalize_docs_path(r"Read C:\Program Files\kiana\docs\codemode.md first."),
        "Read <docs> first."
    );

    assert_eq!(
        normalize_docs_path(&create_codemode_description(
            &[],
            &CodemodeDescriptionOptions::default()
        )),
        normalize_docs_path(golden["empty"].as_str().unwrap())
    );

    let all = catalog_tools();
    let namespaces = catalog_namespaces(&all);
    assert_eq!(
        normalize_docs_path(&create_codemode_description(
            &all,
            &CodemodeDescriptionOptions {
                namespaces: Some(namespaces.clone()),
                ..CodemodeDescriptionOptions::default()
            },
        )),
        normalize_docs_path(golden["all"].as_str().unwrap())
    );
    assert_eq!(
        normalize_docs_path(&create_codemode_description(
            &all,
            &CodemodeDescriptionOptions {
                namespaces: Some(namespaces.clone()),
                inline_budget: Some(170.0),
                ..CodemodeDescriptionOptions::default()
            },
        )),
        normalize_docs_path(golden["budget170"].as_str().unwrap())
    );
    assert_eq!(
        normalize_docs_path(&create_codemode_description(
            &all,
            &CodemodeDescriptionOptions {
                namespaces: Some(namespaces),
                inline_budget: Some(0.0),
                ..CodemodeDescriptionOptions::default()
            },
        )),
        normalize_docs_path(golden["budget0"].as_str().unwrap())
    );

    let echo = tool(
        "echo",
        "Echo text back.\n\nSecond paragraph.",
        json!({"text": {"type": "string", "description": "Text to echo"}}),
    );
    let stats = {
        let mut tool = tool("stats", "Return structured stats", empty_properties());
        tool.output_schema = Some(json!({
            "type": "object",
            "required": ["files", "names"],
            "properties": {
                "files": {"type": "number"},
                "names": {"type": "array", "items": {"type": "string"}}
            }
        }));
        tool
    };
    let mut guidelines = IndexMap::new();
    guidelines.insert("echo".to_string(), vec!["Use it.".to_string()]);
    assert_eq!(
        normalize_docs_path(&create_codemode_description(
            &[echo, stats],
            &CodemodeDescriptionOptions {
                guidelines: Some(guidelines),
                models: true,
                ..CodemodeDescriptionOptions::default()
            },
        )),
        normalize_docs_path(golden["withDeclaration"].as_str().unwrap())
    );
}

/// `tests/fixtures/codemode_loadout.json` 由 TS 参考实现生成。
#[derive(Clone)]
struct FakeLoadout {
    declared: Vec<AgentTool>,
    callable: Vec<AgentTool>,
    namespaces: IndexMap<String, ToolNamespace>,
    guidelines: IndexMap<String, Vec<String>>,
}

impl FakeLoadout {
    fn exposure(&self, name: &str) -> kiana_ext_api::tool_types::ToolExposure {
        if name == "codemode" {
            kiana_ext_api::tool_types::ToolExposure::ModelOnly
        } else if name.starts_with("mcp__docs") {
            kiana_ext_api::tool_types::ToolExposure::Deferred
        } else {
            kiana_ext_api::tool_types::ToolExposure::Direct
        }
    }
}

impl kiana_ext_api::tool_types::ToolLoadout for FakeLoadout {
    fn declared(&self) -> &[AgentTool] {
        &self.declared
    }

    fn callable(&self) -> &[AgentTool] {
        &self.callable
    }

    fn registered(&self) -> &[AgentTool] {
        &self.callable
    }

    fn get_exposure(&self, name: &str) -> kiana_ext_api::tool_types::ToolExposure {
        self.exposure(name)
    }

    fn get_namespace(&self, name: &str) -> Option<&ToolNamespace> {
        self.namespaces.get(name)
    }

    fn get_prompt_guidelines(&self, name: &str) -> &[String] {
        self.guidelines.get(name).map_or(&[], Vec::as_slice)
    }
}

#[test]
fn matches_the_typescript_golden_codemode_loadout() {
    use kiana_config::settings::CodemodeMode;
    use kiana_extensions::builtins::codemode::tool::{
        CodemodeToolOptions, prepare_codemode_loadout,
    };

    let mut golden: Value = serde_json::from_str(include_str!("fixtures/codemode_loadout.json"))
        .expect("valid golden fixture");
    for mode in ["on", "only", "noBudget"] {
        golden[mode]["descriptions"]
            .as_object_mut()
            .unwrap()
            .shift_remove("codemode");
    }

    let read = tool("read", "Read a file.", json!({"path": {"type": "string"}}));
    let echo = tool(
        "echo",
        "Echo text back.\n\nSecond paragraph.",
        json!({"text": {"type": "string", "description": "Text to echo"}}),
    );
    let mut stats = tool("stats", "Return structured stats", empty_properties());
    stats.output_schema = Some(json!({
        "type": "object",
        "required": ["files", "names"],
        "properties": {
            "files": {"type": "number"},
            "names": {"type": "array", "items": {"type": "string"}}
        }
    }));
    let codemode = tool(
        "codemode",
        "old description",
        json!({"code": {"type": "string"}}),
    );
    let docs = tool("mcp__docs__search", "Search docs.", empty_properties());
    let mut namespaces = IndexMap::new();
    namespaces.insert(
        "mcp__docs__search".to_string(),
        ToolNamespace {
            name: "mcp__docs".to_string(),
            description: Some("Docs server".to_string()),
            ..ToolNamespace::default()
        },
    );
    let mut guidelines = IndexMap::new();
    guidelines.insert("echo".to_string(), vec!["Use it.".to_string()]);
    let loadout = FakeLoadout {
        declared: vec![read.clone(), echo.clone(), stats.clone(), codemode.clone()],
        callable: vec![read, echo, stats, codemode, docs],
        namespaces,
        guidelines,
    };

    let on = prepare_codemode_loadout(
        &loadout,
        &CodemodeToolOptions {
            models: Some(true),
            ..CodemodeToolOptions::default()
        },
    );
    assert_eq!(serde_json::to_value(&on).unwrap(), golden["on"], "on mode");

    let only = prepare_codemode_loadout(
        &loadout,
        &CodemodeToolOptions {
            models: Some(true),
            get_mode: Some(std::sync::Arc::new(|| CodemodeMode::Only)),
            ..CodemodeToolOptions::default()
        },
    );
    assert_eq!(
        serde_json::to_value(&only).unwrap(),
        golden["only"],
        "only mode"
    );

    let default_budget = prepare_codemode_loadout(&loadout, &CodemodeToolOptions::default());
    // `noBudget` 来自未设置 `models`、`getInlineBudget: () => undefined`，即回落到默认预算。
    assert_eq!(
        serde_json::to_value(&default_budget).unwrap(),
        golden["noBudget"],
        "default inline budget"
    );
}

#[test]
fn codemode_description_is_stable_as_the_catalog_changes() {
    use kiana_config::settings::CodemodeMode;
    use kiana_extensions::builtins::codemode::tool::{
        CodemodeToolOptions, create_codemode_tool, create_codemode_tool_definition,
    };

    let empty = FakeLoadout {
        callable: Vec::new(),
        declared: Vec::new(),
        namespaces: Default::default(),
        guidelines: Default::default(),
    };
    let new_mcp = FakeLoadout {
        callable: vec![tool("mcp__docs__find", "Find docs.", empty_properties())],
        ..empty.clone()
    };
    for mode in [CodemodeMode::On, CodemodeMode::Only] {
        let options = CodemodeToolOptions {
            get_mode: Some(Arc::new(move || mode)),
            ..Default::default()
        };
        let definition = create_codemode_tool_definition(options.clone());
        let hook = definition.prepare_loadout.as_ref().unwrap();
        for loadout in [&empty, &new_mcp] {
            let changes = hook(loadout).unwrap().descriptions.unwrap();
            assert!(!changes.contains_key("codemode"));
            assert_eq!(
                create_codemode_tool(&loadout.callable, options.clone()).description,
                definition.description
            );
        }
        assert!(definition.description.contains("searchTools"));
        assert!(!definition.description.contains("mcp__docs__find"));
        // 系统提示里不一定有 `codemode` 段（MCP 默认 deferred 暴露时没有），不能留下悬空引用。
        assert!(!definition.description.contains("`codemode` section"));
    }
}

struct SchemaGate {
    first: std::sync::atomic::AtomicBool,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

struct FakeTools {
    all: Mutex<Vec<kiana_ext_api::types::ToolInfo>>,
    trial: Mutex<Option<kiana_extensions::builtins::tool_search::tool::ReviewedExampleTrial>>,
    schema: Mutex<Option<Value>>,
    schema_gate: Mutex<Option<Arc<SchemaGate>>>,
    lookups: Mutex<Vec<String>>,
    active: Mutex<Vec<String>>,
    active_barrier: Mutex<Option<Arc<tokio::sync::Barrier>>>,
    set_calls: Mutex<Vec<Vec<String>>>,
    trusted: Mutex<Option<kiana_extensions::builtins::tool_search::tool::TrustedSearchContext>>,
}

impl FakeTools {
    fn new(all: Vec<kiana_ext_api::types::ToolInfo>, active: Vec<String>) -> Self {
        FakeTools {
            all: Mutex::new(all),
            trial: Mutex::new(None),
            schema: Mutex::new(None),
            schema_gate: Mutex::new(None),
            lookups: Mutex::new(Vec::new()),
            active: Mutex::new(active),
            active_barrier: Mutex::new(None),
            set_calls: Mutex::new(Vec::new()),
            trusted: Mutex::new(None),
        }
    }
}

#[async_trait::async_trait]
impl kiana_extensions::builtins::tool_search::tool::ToolSearchTools for FakeTools {
    async fn get_all_tools(&self) -> Vec<kiana_ext_api::types::ToolInfo> {
        self.all.lock().unwrap().clone()
    }

    async fn get_active_tools(&self) -> Vec<String> {
        let barrier = self.active_barrier.lock().unwrap().clone();
        if let Some(barrier) = barrier {
            barrier.wait().await;
        }
        self.active.lock().unwrap().clone()
    }

    fn reviewed_example_trial(
        &self,
    ) -> Option<kiana_extensions::builtins::tool_search::tool::ReviewedExampleTrial> {
        *self.trial.lock().unwrap()
    }

    async fn output_schema(&self, name: &str) -> Option<Value> {
        self.lookups.lock().unwrap().push(name.to_owned());
        let gate = self.schema_gate.lock().unwrap().clone();
        if let Some(gate) = gate
            && !gate.first.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        self.schema.lock().unwrap().clone()
    }

    async fn trusted_search_context(
        &self,
    ) -> Option<kiana_extensions::builtins::tool_search::tool::TrustedSearchContext> {
        self.trusted.lock().unwrap().clone()
    }

    async fn set_active_tools(&self, tool_names: Vec<String>) {
        self.set_calls.lock().unwrap().push(tool_names.clone());
        *self.active.lock().unwrap() = tool_names;
    }
}

fn tool_info(
    name: &str,
    description: &str,
    exposure: kiana_ext_api::tool_types::ToolExposure,
) -> kiana_ext_api::types::ToolInfo {
    kiana_ext_api::types::ToolInfo {
        name: name.to_string(),
        description: description.to_string(),
        parameters: json!({"type": "object", "properties": {}}),
        prompt_guidelines: None,
        reaches_tools: None,
        exposure,
        namespace: None,
        annotations: None,
        source_info: kiana_core::source_info::create_synthetic_source_info(
            "builtin:test",
            kiana_core::source_info::SyntheticSourceInfoOptions {
                source: "builtin".to_string(),
                ..Default::default()
            },
        ),
    }
}

#[tokio::test]
async fn does_not_show_untrusted_schema_metadata_on_first_discovery() {
    use kiana_ext_api::tool_types::ToolExposure;
    use kiana_extensions::builtins::tool_search::tool::{
        ToolSearchToolOptions, create_tool_search_tool_definition,
    };

    let valid = tool_info(
        "mcp__ci__builds",
        "List recent builds.",
        ToolExposure::Deferred,
    );
    let wrong_tool = tool_info(
        "mcp__ci__hidden",
        "Hidden build tool.",
        ToolExposure::Hidden,
    );
    let stale = tool_info(
        "mcp__ci__changed",
        "Changed schema.",
        ToolExposure::Deferred,
    );

    let tools = Arc::new(FakeTools::new(vec![valid, wrong_tool, stale], Vec::new()));
    let definition =
        create_tool_search_tool_definition(ToolSearchToolOptions { tools: Some(tools) });
    let result = execute_search(&definition, json!({"query":"recent builds"}))
        .await
        .unwrap();
    let kiana_ai::types::UserContentBlock::Text(text) = &result.content[0] else {
        panic!("expected text")
    };
    assert!(!text.text.contains("Reviewed output example"));
    assert!(!text.text.contains("x-kiana-discovery-example"));

    let second = execute_search(&definition, json!({"query":"recent builds"}))
        .await
        .unwrap();
    let kiana_ai::types::UserContentBlock::Text(text) = &second.content[0] else {
        panic!("expected text")
    };
    assert_eq!(text.text, "No matching tools found.");
}

async fn execute_search(
    definition: &kiana_ext_api::tool_types::ToolDefinition,
    params: Value,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    definition
        .execute
        .execute(
            "call",
            params,
            None,
            None,
            kiana_tools::definition::missing_tool_context(),
        )
        .await
}

#[tokio::test]
async fn loads_a_deferred_tool_by_a_chinese_substring() {
    use kiana_ext_api::tool_types::ToolExposure::Deferred;
    use kiana_extensions::builtins::tool_search::tool::{
        ToolSearchToolOptions, create_tool_search_tool_definition,
    };

    assert_eq!(
        tokenize("Café中文文档"),
        ["café", "中", "文", "中文", "文", "文文", "档", "文档"]
    );
    let tools = Arc::new(FakeTools::new(
        vec![
            tool_info("mcp__docs__find", "搜索项目中文文档", Deferred),
            tool_info("mcp__calendar__list", "列出当前日程", Deferred),
        ],
        Vec::new(),
    ));
    let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
        tools: Some(tools.clone()),
    });
    let result = execute_search(&definition, json!({"query": "文档"}))
        .await
        .unwrap();
    assert_eq!(result.details["loaded"], json!(["mcp__docs__find"]));
    assert_eq!(*tools.active.lock().unwrap(), ["mcp__docs__find"]);
}

#[tokio::test]
async fn keeps_mcp_declarations_in_name_order_when_search_loads_a_tool() {
    use kiana_ext_api::tool_types::ToolExposure::{Deferred, Direct};
    use kiana_extensions::builtins::tool_search::tool::{
        ToolSearchToolOptions, create_tool_search_tool_definition,
    };

    let tools = Arc::new(FakeTools::new(
        vec![
            tool_info("mcp__z__list", "List items.", Direct),
            tool_info("read", "Read a file.", Direct),
            tool_info("mcp__a__list", "List events.", Deferred),
        ],
        vec!["mcp__z__list".to_owned(), "read".to_owned()],
    ));
    let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
        tools: Some(tools.clone()),
    });
    let result = execute_search(&definition, json!({"query": "events"}))
        .await
        .unwrap();
    assert_eq!(result.details["loaded"], json!(["mcp__a__list"]));
    assert_eq!(
        *tools.active.lock().unwrap(),
        ["mcp__a__list", "read", "mcp__z__list"]
    );
}

#[tokio::test]
async fn reports_invalid_argument_types() {
    use kiana_extensions::builtins::tool_search::tool::{
        ToolSearchToolOptions, create_tool_search_tool_definition,
    };

    let definition = create_tool_search_tool_definition(ToolSearchToolOptions::default());

    // `limit ?? 8` 之后是 `Number.isInteger(max) || max <= 0`：字符串/布尔/数组都失败。
    for limit in [json!("2"), json!(true), json!([2]), json!({"value": 2})] {
        let error = execute_search(&definition, json!({"query": "docs", "limit": limit}))
            .await
            .expect_err("non-number limit must fail");
        assert_eq!(error.message, "limit must be a positive integer");
        assert_eq!(error.name, None);
    }

    let error = execute_search(&definition, json!({}))
        .await
        .expect_err("missing query must fail");
    assert_eq!(error.message, "query is required");
    assert_eq!(error.name.as_deref(), Some("TypeError"));

    for query in [
        Value::Null,
        json!(5),
        json!(false),
        json!(["docs"]),
        json!({"trim": "x"}),
    ] {
        let error = execute_search(&definition, json!({"query": query}))
            .await
            .expect_err("non-string query must fail");
        assert_eq!(error.message, "query must be a string");
        assert_eq!(error.name.as_deref(), Some("TypeError"));
    }

    for params in [Value::Null, json!("docs"), json!(5), json!(["docs"])] {
        let error = execute_search(&definition, params)
            .await
            .expect_err("non-object params must fail");
        assert_eq!(error.message, "tool_search arguments must be a JSON object");
        assert_eq!(error.name.as_deref(), Some("TypeError"));
    }

    // query 校验先于 limit 校验（TS 的顺序）。
    let error = execute_search(&definition, json!({"query": "  ", "limit": "2"}))
        .await
        .expect_err("empty query must fail before the limit");
    assert_eq!(error.message, "query must not be empty");

    // `limit: null` 是 nullish，回落到默认值 8（与缺省一致），不是 0。
    let result = execute_search(&definition, json!({"query": "docs", "limit": null}))
        .await
        .unwrap();
    match &result.content[0] {
        kiana_ai::types::UserContentBlock::Text(text) => {
            assert_eq!(text.text, "No matching tools found.")
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn negative_queries_diversify_duplicate_contracts_without_hiding_tools() {
    use kiana_ext_api::tool_types::ToolExposure;
    use kiana_extensions::builtins::tool_search::tool::{
        ToolSearchToolOptions, create_tool_search_tool_definition,
    };

    for reverse in [false, true] {
        for query in [
            "查询未归档记录",
            "查询没有归档的记录",
            "search not archived records",
        ] {
            let mut catalog = (0..12)
                .map(|year| {
                    tool_info(
                        &format!("archive_search_{year}"),
                        "Search archived records. 查询归档记录。",
                        ToolExposure::Deferred,
                    )
                })
                .collect::<Vec<_>>();
            catalog.push(tool_info(
                "active_search",
                "Search active records. 查询当前记录。",
                ToolExposure::Deferred,
            ));
            catalog.push(tool_info(
                "combined_search",
                "Search active and archived records. 查询当前和归档记录。",
                ToolExposure::Deferred,
            ));
            for (name, kind, required) in [
                ("contract_text", "string", json!([])),
                ("contract_flag", "boolean", json!(["scope"])),
            ] {
                let mut variant = tool_info(
                    name,
                    "Search archived records. 查询归档记录。",
                    ToolExposure::Deferred,
                );
                variant.parameters = json!({"type": "object", "properties": {"scope": {"type": kind}}, "required": required});
                catalog.push(variant);
            }
            catalog.push(tool_info(
                "hidden_search",
                "Search active records. 查询当前记录。",
                ToolExposure::Hidden,
            ));
            if reverse {
                catalog.reverse();
            }
            let tools = Arc::new(FakeTools::new(catalog, Vec::new()));
            let definition =
                create_tool_search_tool_definition(ToolSearchToolOptions { tools: Some(tools) });
            let result = execute_search(&definition, json!({"query": query}))
                .await
                .unwrap();
            let loaded: Vec<String> =
                serde_json::from_value(result.details["loaded"].clone()).unwrap();
            assert_eq!(loaded.len(), 8, "{query}, reverse={reverse}");
            assert!(
                loaded.contains(&"active_search".to_string()),
                "{query}, reverse={reverse}: {loaded:?}"
            );
            assert!(
                loaded.contains(&"combined_search".to_string()),
                "{query}, reverse={reverse}: {loaded:?}"
            );
            assert!(
                loaded.contains(&"contract_text".to_string()),
                "{query}: {loaded:?}"
            );
            assert!(
                loaded.contains(&"contract_flag".to_string()),
                "{query}: {loaded:?}"
            );
            assert!(!loaded.contains(&"hidden_search".to_string()));
            assert!(
                loaded
                    .iter()
                    .any(|name| name.starts_with("archive_search_"))
            );
        }
        for query in ["查询归档记录", "search archived records"] {
            let mut catalog = (0..12)
                .map(|year| {
                    tool_info(
                        &format!("archive_search_{year}"),
                        "Search archived records. 查询归档记录。",
                        ToolExposure::Deferred,
                    )
                })
                .collect::<Vec<_>>();
            catalog.push(tool_info(
                "active_search",
                "Search active records. 查询当前记录。",
                ToolExposure::Deferred,
            ));
            if reverse {
                catalog.reverse();
            }
            let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
                tools: Some(Arc::new(FakeTools::new(catalog, Vec::new()))),
            });
            let result = execute_search(&definition, json!({"query": query}))
                .await
                .unwrap();
            let loaded: Vec<String> =
                serde_json::from_value(result.details["loaded"].clone()).unwrap();
            assert_eq!(loaded.len(), 8);
            assert!(
                loaded
                    .iter()
                    .all(|name| name.starts_with("archive_search_")),
                "{query}: {loaded:?}"
            );
        }
    }
}

#[tokio::test]
async fn validates_tool_search_arguments_and_loads_matches() {
    use kiana_ext_api::tool_types::ToolExposure;
    use kiana_extensions::builtins::tool_search::tool::{
        ToolSearchToolOptions, create_tool_search_tool_definition,
    };

    let empty_definition = create_tool_search_tool_definition(ToolSearchToolOptions::default());
    let error = execute_search(&empty_definition, json!({"query": "  "}))
        .await
        .expect_err("empty query must fail");
    assert_eq!(error.message, "query must not be empty");
    let error = execute_search(&empty_definition, json!({"query": "docs", "limit": 0}))
        .await
        .expect_err("zero limit must fail");
    assert_eq!(error.message, "limit must be a positive integer");
    let error = execute_search(&empty_definition, json!({"query": "docs", "limit": 1.5}))
        .await
        .expect_err("fractional limit must fail");
    assert_eq!(error.message, "limit must be a positive integer");
    let result = execute_search(&empty_definition, json!({"query": "docs"}))
        .await
        .unwrap();
    assert_eq!(result.content.len(), 1);
    match &result.content[0] {
        kiana_ai::types::UserContentBlock::Text(text) => {
            assert_eq!(text.text, "No matching tools found.")
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(result.details["loaded"], json!([]));

    let tools = Arc::new(FakeTools::new(
        vec![
            tool_info("read", "Read a file.", ToolExposure::Direct),
            tool_info(
                "mcp__docs__search",
                "Search the docs.\nSecond line.",
                ToolExposure::Deferred,
            ),
            tool_info(
                "mcp__docs__read",
                "Read a doc page.",
                ToolExposure::Deferred,
            ),
        ],
        vec!["read".to_string()],
    ));
    let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
        tools: Some(tools.clone()),
    });
    let result = execute_search(&definition, json!({"query": "docs"}))
        .await
        .unwrap();
    match &result.content[0] {
        kiana_ai::types::UserContentBlock::Text(text) => assert_eq!(
            text.text,
            "Loaded 2 tools. They are available from your next call:\n- mcp__docs__read: Read a doc page.\n- mcp__docs__search: Search the docs."
        ),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        result.details["loaded"],
        json!(["mcp__docs__read", "mcp__docs__search"])
    );
    assert_eq!(
        *tools.set_calls.lock().unwrap(),
        vec![vec![
            "read".to_string(),
            "mcp__docs__read".to_string(),
            "mcp__docs__search".to_string()
        ]]
    );

    // 单数形式与描述的第一行。
    let tools = Arc::new(FakeTools::new(
        vec![tool_info(
            "mcp__docs__read",
            "Read a doc page.\nIgnored second line.",
            ToolExposure::Deferred,
        )],
        Vec::new(),
    ));
    let definition =
        create_tool_search_tool_definition(ToolSearchToolOptions { tools: Some(tools) });
    let result = execute_search(&definition, json!({"query": "page"}))
        .await
        .unwrap();
    match &result.content[0] {
        kiana_ai::types::UserContentBlock::Text(text) => assert_eq!(
            text.text,
            "Loaded 1 tool. They are available from your next call:\n- mcp__docs__read: Read a doc page."
        ),
        other => panic!("unexpected {other:?}"),
    }
}

// A host-provided contract is separate from search documents and descriptions.
fn contract(
    name: &str,
    namespace: &str,
    inputs: &[(&str, &str)],
    outputs: &[(&str, &str)],
) -> kiana_extensions::builtins::tool_search::tool::TrustedToolFields {
    use kiana_extensions::builtins::tool_search::tool::{TrustedField, TrustedToolFields};
    let fields = |items: &[(&str, &str)]| {
        items
            .iter()
            .map(|(name, field_type)| TrustedField {
                name: (*name).into(),
                field_type: (*field_type).into(),
            })
            .collect()
    };
    TrustedToolFields {
        name: name.into(),
        namespace: namespace.into(),
        inputs: fields(inputs),
        outputs: fields(outputs),
    }
}

fn named_tool(
    name: &str,
    namespace: &str,
    description: &str,
    exposure: kiana_ext_api::tool_types::ToolExposure,
) -> kiana_ext_api::types::ToolInfo {
    let mut info = tool_info(name, description, exposure);
    info.namespace = Some(ToolNamespace {
        name: namespace.into(),
        ..Default::default()
    });
    info
}

fn discovery_fixture() -> (
    Vec<kiana_ext_api::types::ToolInfo>,
    kiana_extensions::builtins::tool_search::tool::TrustedSearchContext,
) {
    use kiana_ext_api::tool_types::ToolExposure::Deferred;
    use kiana_extensions::builtins::tool_search::tool::TrustedSearchContext;
    let all = vec![
        named_tool("build_log", "ci", "build logs logs logs", Deferred),
        named_tool("build_list", "ci", "build", Deferred),
    ];
    let context = TrustedSearchContext {
        known_fields: vec!["project".into()],
        tools: vec![
            contract("build_log", "ci", &[("run_id", "run")], &[]),
            contract(
                "build_list",
                "ci",
                &[("project", "project")],
                &[("run_id", "run")],
            ),
        ],
    };
    (all, context)
}

async fn discover(
    all: Vec<kiana_ext_api::types::ToolInfo>,
    active: Vec<String>,
    context: Option<kiana_extensions::builtins::tool_search::tool::TrustedSearchContext>,
    limit: usize,
) -> Vec<String> {
    use kiana_extensions::builtins::tool_search::tool::{
        ToolSearchToolOptions, create_tool_search_tool_definition,
    };
    let tools = Arc::new(FakeTools::new(all, active));
    *tools.trusted.lock().unwrap() = context;
    let definition =
        create_tool_search_tool_definition(ToolSearchToolOptions { tools: Some(tools) });
    let result = execute_search(&definition, json!({"query": "build logs", "limit": limit}))
        .await
        .unwrap();
    serde_json::from_value(result.details["loaded"].clone()).unwrap()
}

#[tokio::test]
async fn trusted_fields_enable_direct_or_two_step_discovery_with_same_limit() {
    let (all, mut context) = discovery_fixture();
    assert_eq!(discover(all.clone(), vec![], None, 1).await, ["build_log"]);
    assert_eq!(
        discover(all.clone(), vec![], Some(context.clone()), 1).await,
        ["build_list"]
    );
    context.known_fields.push("run_id".into());
    assert_eq!(
        discover(all.clone(), vec![], Some(context), 1).await,
        ["build_log"]
    );
    let (_, context) = discovery_fixture();
    assert_eq!(
        discover(all, vec![], Some(context), 2).await,
        ["build_log", "build_list"]
    );
}

#[tokio::test]
async fn available_alternative_is_visible_and_deterministic() {
    use kiana_ext_api::tool_types::ToolExposure::Deferred;
    let (mut all, mut context) = discovery_fixture();
    all.push(named_tool("build_list_other", "ci", "build", Deferred));
    context.tools.push(contract(
        "build_list_other",
        "ci",
        &[("project", "project")],
        &[("run_id", "run")],
    ));
    let selected = discover(all, vec![], Some(context), 1).await;
    assert_eq!(selected.len(), 1);
    assert!(selected[0] == "build_list" || selected[0] == "build_list_other");
    let (mut all, mut context) = discovery_fixture();
    all.push(named_tool("build_list_other", "ci", "build", Deferred));
    context.tools.push(contract(
        "build_list_other",
        "ci",
        &[("project", "project")],
        &[("run_id", "run")],
    ));
    assert_eq!(
        discover(all, vec!["build_list".into()], Some(context), 1).await,
        ["build_log"]
    );
}

#[tokio::test]
async fn unrelated_label_cycle_does_not_evict_build_list_producer() {
    use kiana_ext_api::tool_types::ToolExposure::Deferred;
    use kiana_extensions::builtins::tool_search::tool::TrustedField;
    for reverse in [false, true] {
        for cyclic in [false, true] {
            let (mut all, mut context) = discovery_fixture();
            all.push(named_tool("label_owner", "ci", "label", Deferred));
            all.push(named_tool("owner_label", "ci", "label owner", Deferred));
            context.tools.push(contract(
                "label_owner",
                "ci",
                &[("label", "label")],
                &[("owner", "owner")],
            ));
            let owner_inputs: &[(&str, &str)] = if cyclic { &[("owner", "owner")] } else { &[] };
            context.tools.push(contract(
                "owner_label",
                "ci",
                owner_inputs,
                &[("label", "label")],
            ));
            if reverse {
                all.reverse();
                context.tools.reverse();
            }
            assert_eq!(
                discover(all.clone(), vec![], Some(context.clone()), 1).await,
                ["build_list"],
                "limit=1 reverse={reverse} cyclic={cyclic}"
            );
            let mut two = discover(all.clone(), vec![], Some(context.clone()), 2).await;
            two.sort();
            assert_eq!(
                two,
                ["build_list", "build_log"],
                "limit=2 reverse={reverse} cyclic={cyclic}"
            );
            context.known_fields.push("run_id".into());
            assert_eq!(
                discover(all, vec![], Some(context), 1).await,
                ["build_log"],
                "with run_id reverse={reverse} cyclic={cyclic}"
            );
        }
    }

    // Cycle on the target's own dependency chain still falls back to BM25.
    let (all, mut context) = discovery_fixture();
    context.tools[0].outputs.push(TrustedField {
        name: "project".into(),
        field_type: "project".into(),
    });
    assert_eq!(discover(all, vec![], Some(context), 1).await, ["build_log"]);
}

#[tokio::test]
async fn unsafe_or_insufficient_metadata_keeps_bm25_order() {
    use kiana_ext_api::tool_types::ToolExposure::{Deferred, Hidden};
    let (all, context) = discovery_fixture();
    let original = vec!["build_log"];
    let mut cases = Vec::new();
    let mut missing = context.clone();
    missing.tools.pop();
    cases.push((all.clone(), vec![], missing));
    let mut wrong_type = context.clone();
    wrong_type.tools[1].outputs[0].field_type = "other".into();
    cases.push((all.clone(), vec![], wrong_type));
    let mut cycle = context.clone();
    cycle.tools[0].outputs.push(
        kiana_extensions::builtins::tool_search::tool::TrustedField {
            name: "project".into(),
            field_type: "project".into(),
        },
    );
    cases.push((all.clone(), vec![], cycle));
    let mut no_inputs = context.clone();
    no_inputs.known_fields.clear();
    cases.push((all.clone(), vec![], no_inputs));
    cases.push((all.clone(), vec!["build_list".into()], context.clone()));
    let mut hidden = all.clone();
    hidden[1].exposure = Hidden;
    cases.push((hidden, vec![], context.clone()));
    let mut foreign = all.clone();
    foreign[1].namespace.as_mut().unwrap().name = "other".into();
    cases.push((foreign, vec![], context.clone()));
    let mut ambiguous = all.clone();
    ambiguous.push(named_tool("build_list", "other", "build", Deferred));
    cases.push((ambiguous, vec![], context));
    for (catalog, active, metadata) in cases {
        assert_eq!(discover(catalog, active, Some(metadata), 1).await, original);
    }
}

#[tokio::test]
async fn producer_with_no_query_words_and_directly_active_alternative() {
    use kiana_ext_api::tool_types::ToolExposure::{Deferred, Direct};
    let (mut all, mut ctx) = discovery_fixture();
    all[1] = named_tool("recent", "ci", "fetch recent jobs", Deferred);
    ctx.tools[1].name = "recent".into();
    assert_eq!(
        discover(all.clone(), vec![], Some(ctx.clone()), 1).await,
        ["recent"]
    );
    all.push(named_tool("already", "ci", "known route", Direct));
    let mut source = ctx.tools[1].clone();
    source.name = "already".into();
    ctx.tools.push(source);
    assert_eq!(
        discover(all, vec!["already".into()], Some(ctx), 1).await,
        ["build_log"]
    );
}

#[derive(Default, Debug)]
struct SearchReplay {
    hit: bool,
    first_invoked: bool,
    completed: bool,
    turns: u64,
    input_tokens: u64,
}

fn simulated_catalog(name: &str, project: &str, run: Option<&str>) -> Option<&'static str> {
    match (name, project, run) {
        ("build_list", "kiana", _) => Some("run-42"),
        ("build_log", "kiana", Some("run-42")) => Some("verified log"),
        _ => None,
    }
}

// Identical two-step consumer, upper bound one activation per search.
// No guessing a missing id. The only possible source is a fixture response
// or a field supplied with the original task. Neither is saved by the ranker.
async fn replay_search(aware: bool, provided: bool) -> SearchReplay {
    use kiana_session_core::compaction::estimate_plain_text_tokens;
    let (all, mut context) = discovery_fixture();
    let mut report = SearchReplay::default();
    let mut active = vec![];
    let mut run = provided.then_some("run-42");
    let first = if provided { "build_log" } else { "build_list" };
    let mut transcript = format!("project=kiana run={run:?} query=build logs");
    for step in 0..2 {
        if run.is_some() {
            context.known_fields.push("run_id".into());
        }
        if !active.iter().any(|n| n == "build_log") || run.is_none() {
            let loaded = discover(
                all.clone(),
                active.clone(),
                aware.then(|| context.clone()),
                1,
            )
            .await;
            assert!(loaded.len() <= 1);
            report.turns += 1;
            report.input_tokens += estimate_plain_text_tokens(&transcript);
            transcript.push_str(&format!(" loaded={loaded:?}"));
            if step == 0 {
                report.hit = loaded.iter().any(|n| n == first);
            }
            active.extend(loaded);
        }
        let name = if run.is_some() {
            "build_log"
        } else {
            "build_list"
        };
        report.input_tokens += estimate_plain_text_tokens(&transcript);
        report.turns += 1;
        if !active.iter().any(|n| n == name) {
            break;
        }
        let response = simulated_catalog(name, "kiana", run).unwrap();
        if step == 0 {
            report.first_invoked = name == first;
        }
        if name == "build_log" {
            report.completed = response == "verified log";
            break;
        }
        run = Some(response);
        transcript.push_str(&format!(" {name} returned {response}"));
    }
    report
}

#[tokio::test]
async fn same_query_one_slot_covers_discovery_invocation_and_completion() {
    for provided in [false, true] {
        for aware in [false, true] {
            let report = replay_search(aware, provided).await;
            // Synthetic price of one microdollar per estimated input token.
            eprintln!(
                "provided={provided} aware={aware}: {report:?} fixture_input_usd={:.6}",
                report.input_tokens as f64 / 1e6
            );
            assert_eq!(report.hit, provided || aware);
            assert_eq!(report.first_invoked, provided || aware);
            assert_eq!(report.completed, provided || aware);
        }
    }
}

#[tokio::test]
async fn only_an_explicit_current_read_only_contract_gets_a_static_example_once() {
    use kiana_ext_api::tool_types::{ToolAnnotations, ToolExposure};
    use kiana_extensions::builtins::tool_search::tool::{
        ReviewedExampleTrial, ToolSearchToolOptions, create_tool_search_tool_definition,
    };
    let fixture: Value =
        serde_json::from_str(include_str!("../src/builtins/tool_search/builds_v1.json")).unwrap();
    for case in [
        "valid",
        "disabled",
        "wrong-service",
        "stale",
        "expired",
        "tight",
        "hidden",
        "active",
        "write",
        "changed",
        "untrusted",
        "different-input",
    ] {
        let mut info = tool_info(
            "mcp__ci__builds",
            "List recent builds.",
            ToolExposure::Deferred,
        );
        let mut active = Vec::new();
        let mut trial = ReviewedExampleTrial {
            service: "ci",
            version: 1,
            valid_until_ms: u64::MAX,
            budget_bytes: 512,
        };
        let mut output = fixture["output"].clone();
        info.annotations = Some(ToolAnnotations {
            read_only_hint: Some(true),
            ..Default::default()
        });
        match case {
            "wrong-service" => trial.service = "other",
            "stale" => trial.version = 2,
            "expired" => trial.valid_until_ms = 0,
            "tight" => trial.budget_bytes = 70,
            "hidden" => info.exposure = ToolExposure::Hidden,
            "active" => active.push(info.name.clone()),
            "write" => info.annotations = None,
            "changed" => output["properties"]["runs"] = json!({"type":"string"}),
            "untrusted" => output["x-kiana-discovery-example"] = json!({"run_id":"server-text"}),
            "different-input" => info.parameters["required"] = json!(["project"]),
            _ => {}
        }
        let host = FakeTools::new(vec![info], active);
        *host.trial.lock().unwrap() = (case != "disabled").then_some(trial);
        *host.schema.lock().unwrap() = Some(json!({"properties":{"structuredContent":output}}));
        let host = Arc::new(host);
        let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
            tools: Some(host.clone()),
        });
        for first in [true, false] {
            let result = execute_search(&definition, json!({"query":"recent builds"}))
                .await
                .unwrap();
            let kiana_ai::types::UserContentBlock::Text(text) = &result.content[0] else {
                panic!("expected text")
            };
            assert_eq!(
                text.text.contains("Reviewed output example v1"),
                first && case == "valid",
                "{case}"
            );
            assert_eq!(
                text.text.contains("<run>"),
                first && case == "valid",
                "{case}"
            );
            assert!(!text.text.contains("server-text"));
        }
        assert_eq!(
            host.lookups.lock().unwrap().len(),
            usize::from(matches!(case, "valid" | "tight" | "changed" | "untrusted")),
            "{case}"
        );
    }
}

fn result_text(result: &AgentToolResult<JsonValue>) -> &str {
    let kiana_ai::types::UserContentBlock::Text(text) = &result.content[0] else {
        panic!("expected text")
    };
    &text.text
}

fn reviewed_example_fixture() -> (Arc<FakeTools>, kiana_ext_api::tool_types::ToolDefinition) {
    use kiana_ext_api::tool_types::{ToolAnnotations, ToolExposure};
    use kiana_extensions::builtins::tool_search::tool::{
        ReviewedExampleTrial, ToolSearchToolOptions, create_tool_search_tool_definition,
    };

    let fixture: Value =
        serde_json::from_str(include_str!("../src/builtins/tool_search/builds_v1.json")).unwrap();
    let mut info = tool_info(
        "mcp__ci__builds",
        "List recent builds.",
        ToolExposure::Deferred,
    );
    info.annotations = Some(ToolAnnotations {
        read_only_hint: Some(true),
        ..Default::default()
    });
    let host = FakeTools::new(vec![info], Vec::new());
    *host.trial.lock().unwrap() = Some(ReviewedExampleTrial {
        service: "ci",
        version: 1,
        valid_until_ms: u64::MAX,
        budget_bytes: 512,
    });
    *host.schema.lock().unwrap() = Some(json!({
        "properties": {"structuredContent": fixture["output"]}
    }));
    let host = Arc::new(host);
    let definition = create_tool_search_tool_definition(ToolSearchToolOptions {
        tools: Some(host.clone()),
    });
    (host, definition)
}

async fn rediscover_reviewed_example(
    host: &FakeTools,
    definition: &kiana_ext_api::tool_types::ToolDefinition,
) -> String {
    host.active.lock().unwrap().clear();
    let result = execute_search(definition, json!({"query":"recent builds"}))
        .await
        .unwrap();
    result_text(&result).to_owned()
}

fn changed_output_schema() -> Value {
    json!({
        "properties": {
            "structuredContent": {
                "type": "object",
                "description": "SERVER_SCHEMA_TEXT",
                "properties": {"runs": {"type": "string"}},
                "required": ["runs"]
            }
        }
    })
}

#[tokio::test]
async fn reviewed_example_invalidates_once_after_the_output_contract_changes() {
    let (host, definition) = reviewed_example_fixture();
    let first = rediscover_reviewed_example(&host, &definition).await;
    assert!(first.contains("Reviewed output example v1"));
    assert!(first.contains("<run>"));
    assert!(!first.contains("Previous reviewed output example"));

    *host.schema.lock().unwrap() = Some(changed_output_schema());
    let second = rediscover_reviewed_example(&host, &definition).await;
    assert!(!second.contains("Reviewed output example"));
    assert!(!second.contains("<run>"));
    assert!(!second.contains("SERVER_SCHEMA_TEXT"));
    assert!(second.contains(
        "Previous reviewed output example is no longer valid because the tool contract changed."
    ));
    assert!(second.contains("Use IDs from the live result, not the old example."));

    let third = rediscover_reviewed_example(&host, &definition).await;
    assert!(!third.contains("Reviewed output example"));
    assert!(!third.contains("Previous reviewed output example"));
}

#[tokio::test]
async fn reviewed_example_invalidates_once_after_the_input_contract_changes() {
    let (host, definition) = reviewed_example_fixture();
    let first = rediscover_reviewed_example(&host, &definition).await;
    assert!(first.contains("Reviewed output example v1"));

    host.all.lock().unwrap()[0].parameters["required"] = json!(["project"]);
    let second = rediscover_reviewed_example(&host, &definition).await;
    assert!(!second.contains("Reviewed output example"));
    assert!(!second.contains("<run>"));
    assert!(second.contains(
        "Previous reviewed output example is no longer valid because the tool contract changed."
    ));

    let third = rediscover_reviewed_example(&host, &definition).await;
    assert!(!third.contains("Reviewed output example"));
    assert!(!third.contains("Previous reviewed output example"));
}

#[tokio::test]
async fn reviewed_example_invalidates_once_after_the_reviewed_version_changes() {
    let (host, definition) = reviewed_example_fixture();
    let first = rediscover_reviewed_example(&host, &definition).await;
    assert!(first.contains("Reviewed output example v1"));

    host.trial.lock().unwrap().as_mut().unwrap().version = 2;
    let second = rediscover_reviewed_example(&host, &definition).await;
    assert!(!second.contains("Reviewed output example"));
    assert!(second.contains(
        "Previous reviewed output example is no longer valid because the tool contract changed."
    ));

    let third = rediscover_reviewed_example(&host, &definition).await;
    assert!(!third.contains("Reviewed output example"));
    assert!(!third.contains("Previous reviewed output example"));
}

#[tokio::test]
async fn insufficient_budget_keeps_the_record_for_a_later_single_invalidation_hint() {
    let (host, definition) = reviewed_example_fixture();
    let first = rediscover_reviewed_example(&host, &definition).await;
    assert!(first.contains("Reviewed output example v1"));

    host.trial.lock().unwrap().as_mut().unwrap().budget_bytes = 16;
    *host.schema.lock().unwrap() = Some(changed_output_schema());
    let second = rediscover_reviewed_example(&host, &definition).await;
    assert!(!second.contains("Previous reviewed output example"));
    assert!(!second.contains("Reviewed output example"));

    host.trial.lock().unwrap().as_mut().unwrap().budget_bytes = 512;
    let third = rediscover_reviewed_example(&host, &definition).await;
    assert!(third.contains(
        "Previous reviewed output example is no longer valid because the tool contract changed."
    ));
    assert!(!third.contains("Reviewed output example"));

    let fourth = rediscover_reviewed_example(&host, &definition).await;
    assert!(!fourth.contains("Previous reviewed output example"));
    assert!(!fourth.contains("Reviewed output example"));
}

#[tokio::test]
async fn display_only_contract_fields_and_key_order_do_not_invalidate_the_example() {
    let (host, definition) = reviewed_example_fixture();
    let first = rediscover_reviewed_example(&host, &definition).await;
    assert!(first.contains("Reviewed output example v1"));
    assert!(first.contains("<run>"));

    host.all.lock().unwrap()[0].parameters = json!({
        "$comment": "input note",
        "description": "display only input",
        "properties": {},
        "title": "Builds",
        "type": "object"
    });
    let fixture: Value =
        serde_json::from_str(include_str!("../src/builtins/tool_search/builds_v1.json")).unwrap();
    let mut output = fixture["output"].clone();
    output["title"] = json!("Build runs");
    output["description"] = json!("display only output");
    output["$comment"] = json!("note");
    output["properties"]["runs"]["description"] = json!("run list");
    output["properties"]["runs"]["items"]["title"] = json!("One run");
    output["properties"]["runs"]["items"]["properties"]["run_id"]["$comment"] =
        json!("run id note");
    let mut reordered = Map::new();
    for key in [
        "$comment",
        "required",
        "description",
        "type",
        "properties",
        "title",
    ] {
        reordered.insert(key.to_owned(), output[key].clone());
    }
    *host.schema.lock().unwrap() = Some(json!({
        "properties": {"structuredContent": Value::Object(reordered)}
    }));

    let second = rediscover_reviewed_example(&host, &definition).await;
    assert!(second.contains("Reviewed output example v1"));
    assert!(second.contains("<run>"));
    assert!(!second.contains("Previous reviewed output example"));
    assert!(!second.contains("display only"));
}

#[tokio::test]
async fn overlapping_rediscovery_shows_the_invalidation_hint_once() {
    let (host, definition) = reviewed_example_fixture();
    let first = rediscover_reviewed_example(&host, &definition).await;
    assert!(first.contains("Reviewed output example v1"));

    *host.schema.lock().unwrap() = Some(changed_output_schema());
    let gate = Arc::new(SchemaGate {
        first: std::sync::atomic::AtomicBool::new(false),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    *host.schema_gate.lock().unwrap() = Some(gate.clone());
    *host.active_barrier.lock().unwrap() = Some(Arc::new(tokio::sync::Barrier::new(2)));
    host.active.lock().unwrap().clear();

    let first_search = {
        let definition = definition.clone();
        tokio::spawn(async move {
            execute_search(&definition, json!({"query":"recent builds"}))
                .await
                .unwrap()
        })
    };
    let second_search = {
        let definition = definition.clone();
        tokio::spawn(async move {
            execute_search(&definition, json!({"query":"recent builds"}))
                .await
                .unwrap()
        })
    };
    gate.entered.notified().await;
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    gate.release.notify_one();
    let first = first_search.await.unwrap();
    let second = second_search.await.unwrap();
    let texts = [result_text(&first), result_text(&second)];
    assert_eq!(
        texts
            .iter()
            .filter(|text| text.contains("Previous reviewed output example"))
            .count(),
        1
    );
}

#[path = "tool_search/capabilities.rs"]
mod capabilities;
#[path = "tool_search/coverage.rs"]
mod coverage;
