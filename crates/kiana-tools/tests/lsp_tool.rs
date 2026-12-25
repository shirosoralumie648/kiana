use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use kiana_agent_core::{AgentTool, AgentToolError, AgentToolResult};
use kiana_ai::types::UserContentBlock;
use kiana_ai::utils::validation::check_json_schema;
use kiana_lsp::{LspConfig, LspServerConfig, LspServerManager, jsonrpc};
use kiana_tools::lsp::{Position, Range};
use kiana_tools::{
    LspToolOptions, MAX_LSP_FILE_SIZE_BYTES, ToolsOptions, create_lsp_tool,
    create_lsp_tool_definition, create_tool,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

const SCENARIO: &str = "KIANA_TOOLS_FAKE_LSP_SCENARIO";
const LOG: &str = "KIANA_TOOLS_FAKE_LSP_LOG";
const CHANGED_SOURCE: &str = "fn changed() {}\n";

struct Fixture {
    root: TempDir,
    log: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("src")).unwrap();
        fs::write(root.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        let log = root.path().join("messages.log");
        fs::write(&log, "").unwrap();
        Self { root, log }
    }

    fn cwd(&self) -> String {
        self.root.path().to_str().unwrap().to_owned()
    }

    fn config(&self, scenario: &str) -> LspServerConfig {
        let executable = std::env::current_exe().unwrap();
        let mut config = LspServerConfig::new(executable.to_str().unwrap());
        config.args = vec!["--exact".into(), test_name!("fake_lsp_server_entry").into()];
        config.file_extensions = vec![".rs".into()];
        config.env.insert(SCENARIO.to_owned(), scenario.to_owned());
        config
            .env
            .insert(LOG.to_owned(), self.log.to_str().unwrap().to_owned());
        config
    }

    fn tool(&self, scenario: &str) -> AgentTool {
        create_tool(
            "lsp",
            self.cwd(),
            Some(ToolsOptions {
                lsp: Some(LspToolOptions {
                    servers: vec![self.config(scenario)],
                    ..Default::default()
                }),
                ..Default::default()
            }),
        )
        .unwrap()
    }

    fn methods(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    async fn wait_for_method(&self, method: &str) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !self.methods().iter().any(|seen| seen == method) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("did not receive {method}"));
    }
}

fn position(operation: &str) -> Value {
    json!({"operation": operation, "filePath": "src/main.rs", "line": 2, "character": 4})
}

async fn execute(
    tool: &AgentTool,
    params: Value,
    token: Option<&CancellationToken>,
) -> Result<AgentToolResult, AgentToolError> {
    tool.execute.execute("lsp-test", params, token, None).await
}

fn text(result: &AgentToolResult) -> &str {
    let [UserContentBlock::Text(value)] = &result.content[..] else {
        panic!("expected one text block");
    };
    &value.text
}

#[test]
fn schema_discriminates_all_nine_operations() {
    let definition = create_lsp_tool_definition(".", None);
    assert_eq!(definition.default_active, Some(false));
    let schema = &definition.parameters;
    let operations = [
        "goToDefinition",
        "findReferences",
        "hover",
        "documentSymbol",
        "workspaceSymbol",
        "goToImplementation",
        "prepareCallHierarchy",
        "incomingCalls",
        "outgoingCalls",
    ];
    assert_eq!(schema["properties"]["operation"]["enum"], json!(operations));
    assert_eq!(schema["oneOf"].as_array().unwrap().len(), operations.len());
    for operation in operations {
        let valid = match operation {
            "workspaceSymbol" => json!({"operation": operation, "query": ""}),
            "documentSymbol" => json!({"operation": operation, "filePath": "src/main.rs"}),
            _ => position(operation),
        };
        assert!(check_json_schema(schema, &valid), "{valid}");
        for field in valid.as_object().unwrap().keys() {
            let mut invalid = valid.clone();
            invalid.as_object_mut().unwrap().remove(field);
            assert!(!check_json_schema(schema, &invalid), "{invalid}");
        }
    }
    let mut invalid = position("hover");
    invalid["line"] = json!(0);
    assert!(!check_json_schema(schema, &invalid));
}

#[tokio::test]
async fn all_operations_use_the_expected_lsp_requests() {
    let fixture = Fixture::new();
    let tool = fixture.tool("normal");
    let cases = [
        (position("goToDefinition"), "locations", "src/main.rs:5:2"),
        (
            json!({"operation": "findReferences", "filePath": "src/main.rs", "line": 2, "character": 4, "includeDeclaration": false}),
            "locations",
            "src/main.rs:5:2",
        ),
        (
            json!({"operation": "hover", "filePath": "src/main.rs", "line": 2.0, "character": 4}),
            "hover",
            "Fake hover",
        ),
        (
            json!({"operation": "documentSymbol", "filePath": "src/main.rs"}),
            "documentSymbols",
            "main — src/main.rs:5:2",
        ),
        (
            json!({"operation": "workspaceSymbol", "query": "main"}),
            "workspaceSymbols",
            "main — src/main.rs:5:2",
        ),
        (
            position("goToImplementation"),
            "locations",
            "src/main.rs:5:2",
        ),
        (
            position("prepareCallHierarchy"),
            "callHierarchyItems",
            "main — src/main.rs:5:2",
        ),
        (
            position("incomingCalls"),
            "incomingCalls",
            "main — src/main.rs:5:2",
        ),
        (
            position("outgoingCalls"),
            "outgoingCalls",
            "main — src/main.rs:5:2",
        ),
    ];
    for (params, kind, expected) in cases {
        let result = execute(&tool, params.clone(), None).await.unwrap();
        assert_eq!(result.details["operation"], params["operation"]);
        assert_eq!(result.details["resultCount"], 1);
        assert_eq!(result.details["result"]["kind"], kind);
        let expected = expected.replace('/', std::path::MAIN_SEPARATOR_STR);
        assert!(text(&result).contains(&expected), "{}", text(&result));
    }
    assert_eq!(
        fixture.methods(),
        [
            "initialize",
            "initialized",
            "textDocument/didOpen",
            "textDocument/definition",
            "textDocument/references",
            "textDocument/hover",
            "textDocument/documentSymbol",
            "workspace/symbol",
            "textDocument/implementation",
            "textDocument/prepareCallHierarchy",
            "textDocument/prepareCallHierarchy",
            "callHierarchy/incomingCalls",
            "textDocument/prepareCallHierarchy",
            "callHierarchy/outgoingCalls",
        ]
    );
}

#[tokio::test]
async fn large_file_is_rejected_before_any_lsp_message() {
    let fixture = Fixture::new();
    let file = fs::File::options()
        .write(true)
        .open(fixture.root.path().join("src/main.rs"))
        .unwrap();
    file.set_len(MAX_LSP_FILE_SIZE_BYTES + 1).unwrap();
    let error = execute(&fixture.tool("normal"), position("hover"), None)
        .await
        .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("LspFileTooLarge"));
    assert!(error.message.contains("10000001"), "{}", error.message);
    assert!(error.message.contains("10000000"), "{}", error.message);
    assert_eq!(fixture.methods().len(), 0);
}

#[tokio::test]
async fn gitignored_locations_are_removed_from_text_and_details() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    assert!(
        Command::new("git")
            .args(["init", "--quiet", "--template="])
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        root.join(".gitignore"),
        "/src/*.rs\n!/src/main.rs\nignored-dir/\n",
    )
    .unwrap();
    fs::write(root.join("src/.gitignore"), "!keep.rs\n").unwrap();
    fs::write(root.join("src/keep.rs"), "").unwrap();
    fs::write(root.join("src/generated code.rs"), "").unwrap();
    fs::create_dir(root.join("ignored-dir")).unwrap();
    fs::write(root.join("ignored-dir/inside.rs"), "").unwrap();
    let tool = fixture.tool("gitignore");

    for params in [
        position("goToDefinition"),
        json!({"operation": "workspaceSymbol", "query": "main"}),
        position("prepareCallHierarchy"),
        position("incomingCalls"),
        position("outgoingCalls"),
    ] {
        let result = execute(&tool, params, None).await.unwrap();
        assert_eq!(result.details["resultCount"], 2);
        let display_text = text(&result).replace(std::path::MAIN_SEPARATOR, "/");
        let details = kiana_json::stringify(&result.details);
        for output in [&display_text, &details] {
            assert!(output.contains("src/main.rs"), "{output}");
            assert!(output.contains("src/keep.rs"), "{output}");
            assert!(!output.contains("generated"), "{output}");
            assert!(!output.contains("ignored-dir"), "{output}");
        }
    }
}

#[tokio::test]
async fn missing_server_executable_and_unmatched_extension_are_structured_errors() {
    let fixture = Fixture::new();
    let mut config = fixture.config("normal");
    config.command = fixture
        .root
        .path()
        .join("missing-test-language-server")
        .to_str()
        .unwrap()
        .to_owned();
    let tool = create_lsp_tool(
        fixture.cwd(),
        Some(LspToolOptions {
            servers: vec![config],
            ..Default::default()
        }),
    );
    let error = execute(&tool, position("hover"), None).await.unwrap_err();
    assert_eq!(error.name.as_deref(), Some("LspServerNotFound"));
    assert!(error.message.contains("server not found"));
    assert!(error.message.contains("missing-test-language-server"));

    fs::write(fixture.root.path().join("file.txt"), "text").unwrap();
    let mut params = position("hover");
    params["filePath"] = json!("file.txt");
    let error = execute(&tool, params, None).await.unwrap_err();
    assert_eq!(error.name.as_deref(), Some("LspServerNotFound"));
    assert!(error.message.contains("configure tools.lsp.servers"));
    assert_eq!(fixture.methods().len(), 0);
}

#[tokio::test]
async fn malformed_arguments_are_rejected_before_any_lsp_message() {
    let fixture = Fixture::new();
    let tool = fixture.tool("normal");
    for (params, field) in [
        (json!({"operation": "workspaceSymbol"}), "query"),
        (
            json!({"operation": "hover", "line": 2, "character": 4}),
            "filePath",
        ),
        (
            json!({"operation": "hover", "filePath": "src/main.rs", "character": 4}),
            "line",
        ),
        (
            json!({"operation": "hover", "filePath": "src/main.rs", "line": 2}),
            "character",
        ),
        (json!({"operation": "unknown"}), "unknown"),
    ] {
        let error = execute(&tool, params, None).await.unwrap_err();
        assert_eq!(error.name.as_deref(), Some("InvalidLspInput"));
        assert!(error.message.contains(field), "{}", error.message);
    }
    assert_eq!(fixture.methods().len(), 0);
}

#[tokio::test]
async fn cancellation_during_request_sends_cancel_notification() {
    let fixture = Fixture::new();
    let tool = fixture.tool("silent");
    let token = CancellationToken::new();
    let cancel = async {
        fixture.wait_for_method("textDocument/hover").await;
        token.cancel();
    };
    let (result, ()) = tokio::join!(execute(&tool, position("hover"), Some(&token)), cancel);
    let error = result.unwrap_err();
    assert_eq!(error.name.as_deref(), Some("AbortError"));
    assert!(error.message.contains("cancelled"));
    fixture.wait_for_method("$/cancelRequest").await;
}

#[tokio::test]
async fn request_timeout_is_forwarded_and_a_timed_out_request_is_cancelled() {
    let fixture = Fixture::new();
    let tool = create_lsp_tool(
        fixture.cwd(),
        Some(LspToolOptions {
            servers: vec![fixture.config("silent")],
            request_timeout: Some(Duration::from_millis(50)),
            ..Default::default()
        }),
    );
    let error = tokio::time::timeout(
        Duration::from_secs(5),
        execute(&tool, position("hover"), None),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(error.name.as_deref(), Some("LspTimeout"));
    assert!(
        error
            .message
            .contains("The request to show symbol information timed out after 50 ms."),
        "{error:?}"
    );
    fixture.wait_for_method("$/cancelRequest").await;
}

#[tokio::test]
#[allow(clippy::arc_with_non_send_sync)]
async fn injected_manager_answers_workspace_search_on_its_local_set() {
    let fixture = Fixture::new();
    tokio::task::LocalSet::new()
        .run_until(async {
            let manager = Arc::new(LspServerManager::new(
                LspConfig {
                    servers: [("fake".to_owned(), fixture.config("normal"))]
                        .into_iter()
                        .collect(),
                },
                fixture.root.path(),
            ));
            let tool = create_lsp_tool(
                fixture.cwd(),
                Some(LspToolOptions {
                    manager: Some(Arc::clone(&manager)),
                    ..Default::default()
                }),
            );
            let result = execute(
                &tool,
                json!({"operation": "workspaceSymbol", "query": "main"}),
                None,
            )
            .await
            .unwrap();
            assert_eq!(result.details["resultCount"], 1);
            assert_eq!(
                fixture.methods(),
                ["initialize", "initialized", "workspace/symbol"]
            );
            manager.shutdown_all().await.unwrap();
        })
        .await;
}

#[tokio::test]
async fn shared_bridge_and_model_tool_use_one_server_for_raw_requests() {
    let fixture = Fixture::new();
    let mut options = LspToolOptions {
        servers: vec![fixture.config("bridge")],
        ..Default::default()
    };
    let bridge = options.shared_bridge(&fixture.cwd()).unwrap();
    let tool = create_lsp_tool(fixture.cwd(), Some(options));
    let result = execute(&tool, position("hover"), None).await.unwrap();
    assert!(text(&result).contains("Fake hover"));

    let cancel = CancellationToken::new();
    let document = bridge
        .route_file(Path::new("src/main.rs"), &cancel)
        .await
        .unwrap();
    let position = Position {
        line: 1,
        character: 3,
    };
    let completion = document
        .completion(position, Some(json!({"triggerKind": 1})), &cancel)
        .await
        .unwrap();
    let item = &completion["items"][0];
    assert_eq!(item["data"], json!({"opaque": ["server", 7]}));
    let resolved = document
        .resolve_completion_item(item.clone(), &cancel)
        .await
        .unwrap();
    assert_eq!(resolved["detail"], "resolved on the same server");
    assert_eq!(resolved["data"], item["data"]);

    let hover = document.hover(position, &cancel).await.unwrap();
    assert_eq!(hover["contents"]["kind"], "markdown");
    let definition = document.definition(position, &cancel).await.unwrap();
    assert_eq!(definition[0]["targetUri"], document.uri());
    let type_definition = document.type_definition(position, &cancel).await.unwrap();
    assert_eq!(type_definition["uri"], document.uri());
    let implementation = document.implementation(position, &cancel).await.unwrap();
    assert_eq!(implementation["uri"], document.uri());
    let references = document.references(position, false, &cancel).await.unwrap();
    assert_eq!(references[0]["uri"], document.uri());
    let symbols = document.document_symbols(&cancel).await.unwrap();
    assert_eq!(symbols[0]["name"], "main");
    let symbols = bridge
        .workspace_symbols(None, "main", &cancel)
        .await
        .unwrap();
    assert_eq!(symbols[0]["location"]["uri"], document.uri());

    let preparation = document.prepare_rename(position, &cancel).await.unwrap();
    assert_eq!(preparation["placeholder"], "main");
    let rename = document.rename(position, "renamed", &cancel).await.unwrap();
    let change = &rename["documentChanges"][0];
    assert_eq!(change["textDocument"]["uri"], document.uri());
    assert_eq!(
        change["textDocument"]["version"],
        document.document_version().unwrap()
    );
    assert_eq!(change["edits"][0]["newText"], "renamed");
    let actions = document
        .code_actions(
            Range {
                start: position,
                end: position,
            },
            json!({"diagnostics": [], "only": ["quickfix"]}),
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[0]["data"], json!({"action": 2}));

    assert_eq!(
        fixture.methods(),
        [
            "initialize",
            "initialized",
            "textDocument/didOpen",
            "textDocument/hover",
            "textDocument/completion",
            "completionItem/resolve",
            "textDocument/hover",
            "textDocument/definition",
            "textDocument/typeDefinition",
            "textDocument/implementation",
            "textDocument/references",
            "textDocument/documentSymbol",
            "workspace/symbol",
            "textDocument/prepareRename",
            "textDocument/rename",
            "textDocument/codeAction",
        ]
    );
    bridge.manager().shutdown_all().await.unwrap();
}

#[tokio::test]
async fn shared_bridge_synchronizes_disk_versions_and_reports_diagnostics() {
    let fixture = Fixture::new();
    let bridge = LspToolOptions {
        servers: vec![fixture.config("bridge")],
        ..Default::default()
    }
    .shared_bridge(&fixture.cwd())
    .unwrap();
    let cancel = CancellationToken::new();
    let path = Path::new("src/main.rs");
    let document = bridge.route_file(path, &cancel).await.unwrap();
    let mut subscription = document.subscribe_diagnostics();
    let timeout = Duration::from_secs(5);
    assert_eq!(document.document_version(), None);
    document.did_open(&cancel).await.unwrap();
    let opened = document.document_version().unwrap();
    let report = tokio::time::timeout(timeout, subscription.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(report.uri, document.uri());
    assert_eq!(report.version, Some(opened));
    assert_eq!(report.diagnostics[0]["message"], "open report");

    fs::write(fixture.root.path().join(path), CHANGED_SOURCE).unwrap();
    document.did_change(&cancel).await.unwrap();
    let changed = document.document_version().unwrap();
    assert!(changed > opened);
    let report = tokio::time::timeout(timeout, subscription.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(report.version, Some(changed));
    assert_eq!(report.diagnostics[0]["message"], "change report");
    assert_eq!(document.current_diagnostics(), report.diagnostics);

    document.did_save(&cancel).await.unwrap();
    assert_eq!(document.document_version(), Some(changed));
    let stable = document
        .wait_for_diagnostics_stable(Duration::from_millis(10), timeout, &cancel)
        .await
        .unwrap();
    assert!(stable.from_push);
    assert_eq!(stable.uri, document.uri());
    assert_eq!(stable.version, Some(changed));
    assert_eq!(stable.diagnostics[0].message, "save report");
    document.did_close(&cancel).await.unwrap();
    assert_eq!(document.document_version(), None);
    assert!(document.current_diagnostics().is_empty());

    document.did_open(&cancel).await.unwrap();
    assert!(document.document_version().unwrap() > changed);
    bridge.manager().shutdown_all().await.unwrap();
    assert_eq!(
        fixture.methods(),
        [
            "initialize",
            "initialized",
            "textDocument/didOpen",
            "textDocument/didChange",
            "textDocument/didSave",
            "textDocument/didClose",
            "textDocument/didOpen",
            "shutdown",
            "exit",
        ]
    );
}

// The client spawns this same test binary with an environment guard and --exact.
#[test]
fn fake_lsp_server_entry() {
    let Ok(scenario) = std::env::var(SCENARIO) else {
        return;
    };
    let log_path = std::env::var_os(LOG).unwrap();
    let mut log = OpenOptions::new()
        .append(true)
        .open(Path::new(&log_path))
        .unwrap();
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    let mut root = String::new();
    let mut opened = false;
    let mut version = 0;
    let mut cancelled_id = None;
    while let Some(message) = read_frame(&mut input) {
        let method = message["method"].as_str().unwrap();
        writeln!(log, "{method}").unwrap();
        let id = &message["id"];
        let params = &message["params"];
        let uri = format!("{root}/src/main.rs");
        let range =
            json!({"start": {"line": 4, "character": 1}, "end": {"line": 4, "character": 5}});
        let target = |uri: &str| json!({"uri": uri, "range": range});
        let symbol = |uri: &str| json!({"name": "main", "kind": 12, "uri": uri, "range": range, "selectionRange": range, "data": {"opaque": ["server", 7]}});
        let mut targets = vec![uri.clone()];
        if scenario == "gitignore" {
            targets.extend([
                format!("{root}/src/generated%20code.rs"),
                format!("{root}/ignored-dir/inside.rs"),
                format!("{root}/src/keep.rs"),
            ]);
        }
        if method.starts_with("textDocument/did") {
            assert!(
                message.get("id").is_none(),
                "{method} must be a notification"
            );
            assert_eq!(params["textDocument"]["uri"], uri);
            synchronize_document(
                method,
                params,
                &mut version,
                &mut opened,
                &uri,
                &range,
                (scenario == "bridge").then_some(&mut output),
            );
            continue;
        }
        if method.starts_with("textDocument/") {
            assert!(opened, "{method} before didOpen");
            assert_eq!(params["textDocument"]["uri"], uri);
            if !matches!(
                method,
                "textDocument/documentSymbol" | "textDocument/codeAction"
            ) {
                assert_eq!(params["position"], json!({"line": 1, "character": 3}));
            }
        }
        let response =
            match method {
                "initialize" => {
                    root = params["rootUri"]
                        .as_str()
                        .unwrap()
                        .trim_end_matches('/')
                        .to_owned();
                    if scenario == "bridge" {
                        json!({"capabilities": {"textDocumentSync": {
                            "openClose": true, "change": 1, "save": {"includeText": true},
                        }}})
                    } else {
                        json!({"capabilities": {}})
                    }
                }
                "initialized" => continue,
                "textDocument/definition" => {
                    json!(targets.iter().map(|uri| json!({
                "targetUri": uri, "targetRange": range, "targetSelectionRange": range,
            })).collect::<Vec<_>>())
                }
                "textDocument/references" => {
                    assert_eq!(params["context"]["includeDeclaration"], false);
                    json!([target(&uri)])
                }
                "textDocument/hover" if scenario == "silent" => {
                    cancelled_id = Some(id.clone());
                    continue;
                }
                "textDocument/hover" => {
                    json!({"contents": {"kind": "markdown", "value": "Fake hover"}})
                }
                "textDocument/documentSymbol" => {
                    assert!(params.get("position").is_none());
                    json!([{"name": "main", "kind": 12, "range": range, "selectionRange": range}])
                }
                "workspace/symbol" => {
                    assert_eq!(params, &json!({"query": "main"}));
                    json!(
                        targets
                            .iter()
                            .map(|uri| json!({"name": "main", "kind": 12, "location": target(uri)}))
                            .collect::<Vec<_>>()
                    )
                }
                "textDocument/implementation" | "textDocument/typeDefinition" => target(&uri),
                "textDocument/prepareCallHierarchy" => {
                    json!(targets.iter().map(|uri| symbol(uri)).collect::<Vec<_>>())
                }
                "callHierarchy/incomingCalls" | "callHierarchy/outgoingCalls" => {
                    assert_eq!(params, &json!({"item": symbol(&uri)}));
                    let key = if method.ends_with("incomingCalls") {
                        "from"
                    } else {
                        "to"
                    };
                    json!(
                        targets
                            .iter()
                            .map(|uri| json!({(key): symbol(uri), "fromRanges": [range]}))
                            .collect::<Vec<_>>()
                    )
                }
                "$/cancelRequest" => {
                    assert_eq!(params.get("id"), cancelled_id.as_ref());
                    continue;
                }
                "shutdown" => Value::Null,
                "exit" => return,
                "completionItem/resolve" => {
                    assert!(opened);
                    bridge_response(method, params, &uri, version, &range)
                }
                _ if scenario == "bridge" => bridge_response(method, params, &uri, version, &range),
                _ => panic!("unexpected method {method}"),
            };
        write_frame(
            &mut output,
            json!({"jsonrpc": "2.0", "id": id, "result": response}),
        );
    }
}

fn synchronize_document(
    method: &str,
    params: &Value,
    version: &mut i64,
    opened: &mut bool,
    uri: &str,
    range: &Value,
    diagnostics: Option<&mut impl Write>,
) {
    let incoming_version = || params["textDocument"]["version"].as_i64().unwrap();
    match method {
        "textDocument/didOpen" => {
            assert!(!*opened, "didOpen sent twice");
            let opened_version = incoming_version();
            assert!(opened_version > *version);
            *version = opened_version;
            *opened = true;
            if let Some(output) = diagnostics {
                publish_diagnostics(output, uri, *version, "open report", range);
            }
        }
        "textDocument/didChange" => {
            assert!(*opened);
            assert_eq!(params["contentChanges"], json!([{"text": CHANGED_SOURCE}]));
            let changed_version = incoming_version();
            assert!(changed_version > *version);
            if let Some(output) = diagnostics {
                let sibling = uri.strip_suffix("main.rs").unwrap().to_owned() + "other.rs";
                publish_diagnostics(output, &sibling, changed_version, "unrelated report", range);
                publish_diagnostics(output, uri, *version, "stale report", range);
                publish_diagnostics(output, uri, changed_version, "change report", range);
            }
            *version = changed_version;
        }
        "textDocument/didSave" => {
            assert!(*opened);
            assert_eq!(params["text"], CHANGED_SOURCE);
            if let Some(output) = diagnostics {
                publish_diagnostics(output, uri, *version, "save report", range);
            }
        }
        "textDocument/didClose" => {
            assert!(*opened);
            *opened = false;
        }
        _ => panic!("unexpected notification {method}"),
    }
}

fn bridge_response(method: &str, params: &Value, uri: &str, version: i64, range: &Value) -> Value {
    match method {
        "textDocument/completion" => {
            assert_eq!(params["context"], json!({"triggerKind": 1}));
            json!({"isIncomplete": false, "items": [{
                "label": "main", "data": {"opaque": ["server", 7]},
            }]})
        }
        "completionItem/resolve" => {
            assert_eq!(
                params,
                &json!({"label": "main", "data": {"opaque": ["server", 7]}})
            );
            let mut item = params.clone();
            item["detail"] = json!("resolved on the same server");
            item
        }
        "textDocument/prepareRename" => json!({"range": range, "placeholder": "main"}),
        "textDocument/rename" => json!({"documentChanges": [{
            "textDocument": {"uri": uri, "version": version},
            "edits": [{"range": range, "newText": params["newName"]}],
        }]}),
        "textDocument/codeAction" => {
            assert_eq!(
                params["context"],
                json!({"diagnostics": [], "only": ["quickfix"]})
            );
            json!([{"title": "Fake fix", "kind": "quickfix", "data": {"action": 2}}])
        }
        _ => panic!("unexpected method {method}"),
    }
}

fn publish_diagnostics(
    output: &mut impl Write,
    uri: &str,
    version: i64,
    message: &str,
    range: &Value,
) {
    write_frame(
        output,
        json!({
            "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                "uri": uri, "version": version,
                "diagnostics": [{"range": range, "message": message}],
            },
        }),
    );
}

fn write_frame(output: &mut impl Write, message: Value) {
    let frame = jsonrpc::encode(&message).unwrap();
    output.write_all(&frame).unwrap();
    output.flush().unwrap();
}

fn read_frame(input: &mut impl BufRead) -> Option<Value> {
    let mut line = String::new();
    let mut length = None;
    loop {
        line.clear();
        if input.read_line(&mut line).unwrap() == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = Some(value.trim().parse().unwrap());
        }
    }
    let mut payload = vec![0; length.unwrap()];
    input.read_exact(&mut payload).unwrap();
    Some(kiana_json::parse(std::str::from_utf8(&payload).unwrap()).unwrap())
}
