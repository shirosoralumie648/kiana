use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Duration;

use kiana_agent_core::AgentToolResult;
use kiana_ai::types::UserContentBlock;
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session::AgentSession;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};

const SERVER_ENV: &str = "KIANA_TEST_EDIT_DIAGNOSTICS_SERVER";

async fn session(root: &Path, patch: bool, enabled: Option<bool>) -> AgentSession {
    let cwd = root.to_str().unwrap();
    let mut lsp = json!({"servers": {"fixture": {
        "command": std::env::current_exe().unwrap(),
        "args": ["--exact", test_name!("edit_diagnostic_server")],
        "env": {(SERVER_ENV): "1"},
        "fileExtensions": [".kianadiag"],
    }}});
    if let Some(enabled) = enabled {
        lsp["diagnosticsOnEdit"] = json!(enabled);
    }
    let tool_settings =
        json!({"lsp": lsp, "applyPatch": {"models": if patch { vec!["*"] } else { vec![] }}});
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.to_owned()),
        agent_dir: Some(cwd.to_owned()),
        model: kiana_ai::compat::get_model("anthropic", "claude-sonnet-4-5"),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(
            serde_json::from_value(json!({"tools": tool_settings})).unwrap(),
        )),
        tools: Some(vec!["read".into(), "write".into(), "edit".into()]),
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

fn text(result: &AgentToolResult<Value>) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn write_and_edit_return_current_diagnostics_only_for_matching_enabled_servers() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let workspace = tempfile::tempdir().unwrap();
            let active = session(workspace.path(), false, None).await;
            let write = |path, content| {
                let active = &active;
                async move {
                    active
                        .execute_tool_for_host(
                            "write",
                            json!({"path": path, "content": content}),
                            None,
                        )
                        .await
                        .unwrap()
                }
            };

            let unmatched = write("unmatched.txt", "first").await;
            assert_eq!(text(&unmatched), "Successfully wrote to unmatched.txt");
            assert!(
                active
                    .lsp_bridge()
                    .unwrap()
                    .manager()
                    .all_statuses()
                    .await
                    .is_empty()
            );

            let path = "source.kianadiag";
            let first = write(path, "first").await;
            assert!(text(&first).contains("\n\nLSP diagnostics:\n"));
            assert!(text(&first).contains("source.kianadiag:1:2 [warning] checked first"));
            assert_eq!(first.details["diagnostics"].as_array().unwrap().len(), 1);
            assert!(!text(&first).contains("fixture informational diagnostic"));

            let second = active
                .execute_tool_for_host(
                    "edit",
                    json!({"path": path, "edits": [{"oldText": "first", "newText": "second"}]}),
                    None,
                )
                .await
                .unwrap();
            assert!(text(&second).contains("source.kianadiag:1:2 [warning] checked second"));
            assert!(!text(&second).contains("stale diagnostic"));
            assert!(!text(&second).contains("checked first"));

            // A server with didChange and no didSave will not publish again for identical text.
            let same = write(path, "second").await;
            assert!(same.details.get("diagnostics").is_none());
            assert_eq!(text(&same), format!("Successfully wrote to {path}"));
            let clean = write(path, "clean").await;
            assert!(clean.details.get("diagnostics").is_none());
            assert_eq!(
                std::fs::read_to_string(workspace.path().join(path)).unwrap(),
                "clean"
            );
            active.lsp_bridge().unwrap().shutdown_all().await.unwrap();
            active.dispose();

            let workspace = tempfile::tempdir().unwrap();
            let disabled = session(workspace.path(), false, Some(false)).await;
            let result = disabled
                .execute_tool_for_host("write", json!({"path": path, "content": "first"}), None)
                .await
                .unwrap();
            assert_eq!(text(&result), format!("Successfully wrote to {path}"));
            assert!(
                disabled
                    .lsp_bridge()
                    .unwrap()
                    .manager()
                    .all_statuses()
                    .await
                    .is_empty()
            );
            disabled.dispose();
        })
        .await;
}

#[tokio::test]
async fn multi_file_patch_keeps_available_results_and_caps_diagnostics() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let workspace = tempfile::tempdir().unwrap();
            let session = session(workspace.path(), true, None).await;
            let patch = "*** Begin Patch\n*** Add File: many.kianadiag\n+many\n*** Add File: silent.kianadiag\n+silent\n*** End Patch\n";
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                session.execute_tool_for_host("apply_patch", json!({"patch": patch}), None),
            )
            .await
            .expect("a silent file must not delay the patch indefinitely")
            .unwrap();
            let diagnostics = result.details["diagnostics"].as_array().unwrap();
            assert_eq!(diagnostics.len(), 20);
            assert!(diagnostics.iter().all(|item| item["path"].as_str().unwrap().ends_with("many.kianadiag")));
            assert_eq!(diagnostics[0]["severity"], "error");
            assert_eq!(diagnostics[19]["severity"], "error");
            assert!(text(&result).contains("Success. Updated the following files"));
            assert_eq!(result.is_error, None);
            assert_eq!(std::fs::read_to_string(workspace.path().join("silent.kianadiag")).unwrap(), "silent\n");
            session.lsp_bridge().unwrap().shutdown_all().await.unwrap();
            session.dispose();
        })
        .await;
}

#[test]
fn edit_diagnostic_server() {
    if std::env::var_os(SERVER_ENV).is_none() {
        return;
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    while let Some(request) = read_frame(&mut input) {
        let method = request["method"].as_str().unwrap();
        let params = &request["params"];
        let result = match method {
            "initialize" => {
                json!({"capabilities": {"textDocumentSync": {"openClose": true, "change": 1}}})
            }
            "textDocument/didOpen" | "textDocument/didChange" => {
                let uri = &params["textDocument"]["uri"];
                let version = params["textDocument"]["version"].as_i64().unwrap();
                let content = if method == "textDocument/didOpen" {
                    params["textDocument"]["text"].as_str().unwrap()
                } else {
                    publish(
                        &mut output,
                        uri,
                        version - 1,
                        vec![diagnostic(1, 0, "stale diagnostic")],
                    );
                    params["contentChanges"][0]["text"].as_str().unwrap()
                };
                if let Some(diagnostics) = diagnostics_for(content.trim_end()) {
                    publish(&mut output, uri, version, diagnostics);
                }
                continue;
            }
            "shutdown" => Value::Null,
            "exit" => return,
            _ => continue,
        };
        write_frame(
            &mut output,
            json!({"jsonrpc": "2.0", "id": request["id"], "result": result}),
        );
    }
}

fn diagnostics_for(content: &str) -> Option<Vec<Value>> {
    let information = diagnostic(3, 0, "fixture informational diagnostic");
    match content {
        "silent" => None,
        "clean" => Some(vec![information]),
        "many" => Some(
            (0..30)
                .map(|line| diagnostic(1, line, "fixture error"))
                .collect(),
        ),
        _ => Some(vec![
            information,
            diagnostic(2, 0, &format!("checked {content}")),
        ]),
    }
}

fn diagnostic(severity: u8, line: u32, message: &str) -> Value {
    json!({"severity": severity, "message": message, "range": {
        "start": {"line": line, "character": 1}, "end": {"line": line, "character": 2},
    }})
}

fn publish(output: &mut impl Write, uri: &Value, version: i64, diagnostics: Vec<Value>) {
    write_frame(
        output,
        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
        "params": {"uri": uri, "version": version, "diagnostics": diagnostics}}),
    );
}

fn read_frame(input: &mut impl BufRead) -> Option<Value> {
    let mut header = String::new();
    if input.read_line(&mut header).unwrap() == 0 {
        return None;
    }
    let length = header
        .strip_prefix("Content-Length:")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    header.clear();
    input.read_line(&mut header).unwrap();
    assert_eq!(header, "\r\n");
    let mut body = vec![0; length];
    input.read_exact(&mut body).unwrap();
    Some(kiana_json::parse_native(std::str::from_utf8(&body).unwrap()).unwrap())
}

fn write_frame(output: &mut impl Write, message: Value) {
    let body = kiana_json::stringify_native(&message);
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    output.flush().unwrap();
}
