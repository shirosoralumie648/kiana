use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::time::Duration;

use kiana_lsp::client::{
    DEFAULT_OPEN_DOCUMENT_LIMIT, DiagnosticCode, DiagnosticSeverity, FileChangeKind,
};
use kiana_lsp::{LspClient, LspError, LspServerConfig, jsonrpc};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const TEST_TIMEOUT: Duration = Duration::from_secs(4);

async fn start(scenario: &str, root: &Path) -> LspClient {
    let command = std::env::current_exe().unwrap();
    let mut config = LspServerConfig::new(command.to_str().unwrap());
    config.args = ["--exact", test_name!("diagnostic_feedback_server")]
        .map(str::to_owned)
        .to_vec();
    config.env.insert(
        "KIANA_LSP_FEEDBACK_SCENARIO".to_owned(),
        scenario.to_owned(),
    );
    LspClient::start(config, root).await.unwrap()
}

#[tokio::test]
async fn save_waits_for_stable_versioned_push_and_accepts_verified_empty_report() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.rs");
    std::fs::write(&path, "fn main() {}\r\n汉😀").unwrap();
    let client = start("push", root.path()).await;
    let token = CancellationToken::new();
    let uri = client.open_document(&path, &token).await.unwrap();
    client
        .wait_for_diagnostics_stable(&uri, Duration::ZERO, TEST_TIMEOUT, &token)
        .await
        .unwrap();

    std::fs::write(&path, "save me").unwrap();
    let report = client
        .notify_file_saved_and_diagnose(&path, Duration::from_millis(150), TEST_TIMEOUT, &token)
        .await
        .unwrap();
    assert_eq!(report.uri, uri.as_str());
    assert_eq!(report.version, Some(2));
    assert!(report.from_push);
    assert!(!report.from_pull);
    assert_eq!(report.diagnostics.len(), 2);
    let error = &report.diagnostics[0];
    assert_eq!(error.severity, DiagnosticSeverity::Error);
    assert_eq!(error.range.start.character, 3);
    assert_eq!(error.code, Some(DiagnosticCode::Number(17)));
    let warning = &report.diagnostics[1];
    assert_eq!(warning.severity, DiagnosticSeverity::Warning);
    assert_eq!(warning.code, Some(DiagnosticCode::Text("W-FINAL".into())));
    assert_eq!(warning.message, "最终提示 😀");
    assert_eq!(warning.related_information[0].location.uri, uri.as_str());
    assert_eq!(
        warning.related_information[0].location.range.end.character,
        5
    );
    assert_eq!(warning.related_information[0].message, "关联位置");
    assert_eq!(warning.data, Some(Value::Null));

    std::fs::write(&path, "clear").unwrap();
    assert_eq!(
        client
            .notify_file_change(&path, FileChangeKind::Changed, &token)
            .await
            .unwrap(),
        uri
    );
    let report = client
        .wait_for_diagnostics_stable(&uri, Duration::ZERO, TEST_TIMEOUT, &token)
        .await
        .unwrap();
    assert_eq!(report.version, Some(3));
    assert!(report.from_push && report.diagnostics.is_empty());
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn pull_only_reuses_known_result_and_timeout_distinguishes_no_report() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.rs");
    std::fs::write(&path, "first text").unwrap();
    let token = CancellationToken::new();
    let client = start("pull", root.path()).await;
    let uri = client.open_document(&path, &token).await.unwrap();
    let first = client
        .wait_for_diagnostics_stable(&uri, Duration::ZERO, TEST_TIMEOUT, &token)
        .await
        .unwrap();
    assert!(first.from_pull && !first.from_push);
    assert_eq!(first.version, Some(1));
    assert_eq!(first.diagnostics[0].message, "pulled");
    let original_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, "other text").unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(original_mtime))
        .unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        original_mtime
    );
    let second = client
        .notify_file_saved_and_diagnose(&path, Duration::ZERO, TEST_TIMEOUT, &token)
        .await
        .unwrap();
    assert_eq!(second.version, Some(2));
    assert_eq!(second.diagnostics, first.diagnostics);
    client.shutdown().await.unwrap();

    let client = start("none", root.path()).await;
    let uri = client.open_document(&path, &token).await.unwrap();
    let result = client
        .wait_for_diagnostics_stable(&uri, Duration::ZERO, Duration::from_millis(25), &token)
        .await;
    assert!(matches!(result, Err(LspError::Timeout { .. })));
    token.cancel();
    assert_eq!(
        client
            .wait_for_diagnostics_stable(&uri, Duration::ZERO, TEST_TIMEOUT, &token)
            .await,
        Err(LspError::Cancelled)
    );
    client.shutdown().await.unwrap();
}

#[tokio::test]
async fn file_events_and_lru_close_arrive_in_document_order() {
    let root = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..=DEFAULT_OPEN_DOCUMENT_LIMIT)
        .map(|index| root.path().join(format!("file{index}.rs")))
        .collect();
    for path in &paths {
        std::fs::write(path, "fn main() {}").unwrap();
    }
    let client = start("files", root.path()).await;
    let token = CancellationToken::new();
    for path in &paths[..DEFAULT_OPEN_DOCUMENT_LIMIT] {
        client.open_document(path, &token).await.unwrap();
    }
    let first = client.open_document(&paths[0], &token).await.unwrap();
    let second = client.document_uri(&paths[1]).unwrap();
    let old_second_version = client.document_version(&second).unwrap();
    let created = client
        .notify_file_change(
            &paths[DEFAULT_OPEN_DOCUMENT_LIMIT],
            FileChangeKind::Created,
            &token,
        )
        .await
        .unwrap();
    client
        .open_document(&paths[DEFAULT_OPEN_DOCUMENT_LIMIT], &token)
        .await
        .unwrap();
    assert_eq!(client.document_version(&first), Some(1));
    assert_eq!(client.document_version(&second), None);
    std::fs::remove_file(&paths[0]).unwrap();
    client
        .notify_file_change(&paths[0], FileChangeKind::Deleted, &token)
        .await
        .unwrap();
    assert_eq!(client.document_version(&first), None);
    assert_eq!(
        client.open_document(&paths[1], &token).await.unwrap(),
        second
    );
    let second_version = client.document_version(&second).unwrap();
    assert!(second_version > old_second_version);

    // The fake publishes the pre-eviction diagnostic before replying, acting as a wire barrier.
    let log = client
        .request("test/fileLog", Value::Null, &token)
        .await
        .unwrap();
    assert_eq!(
        log,
        json!([
            ["workspace/didCreateFiles", created.as_str()],
            ["workspace/didChangeWatchedFiles", created.as_str(), 1],
            ["textDocument/didClose", second.as_str()],
            ["textDocument/didClose", first.as_str()],
            ["workspace/didDeleteFiles", first.as_str()],
            ["workspace/didChangeWatchedFiles", first.as_str(), 3],
        ])
    );
    assert!(client.diagnostics(&second).is_empty());
    let stale = client
        .wait_for_diagnostics_stable(&second, Duration::ZERO, Duration::from_millis(25), &token)
        .await;
    assert!(matches!(stale, Err(LspError::Timeout { .. })));
    client
        .request(
            "test/freshDiagnostics",
            json!({"textDocument": {"uri": second.as_str()}}),
            &token,
        )
        .await
        .unwrap();
    let fresh = client
        .wait_for_diagnostics_stable(&second, Duration::ZERO, TEST_TIMEOUT, &token)
        .await
        .unwrap();
    assert_eq!(fresh.version, Some(second_version));
    assert_eq!(fresh.diagnostics[0].message, "after reopening");
    client.shutdown().await.unwrap();
}

#[test]
fn diagnostic_feedback_server() {
    let Ok(scenario) = std::env::var("KIANA_LSP_FEEDBACK_SCENARIO") else {
        return;
    };
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let initialize = read(&mut input).unwrap();
    assert_eq!(initialize["method"], "initialize");
    let mut capabilities = json!({"textDocumentSync": {"openClose": true, "change": 2, "save": {"includeText": true}}});
    if scenario == "pull" {
        capabilities["diagnosticProvider"] = json!({"identifier": "checked", "interFileDependencies": false, "workspaceDiagnostics": false});
    }
    if scenario == "files" {
        let options = json!({"filters": [{"scheme": "file", "pattern": {"glob": "**/*.rs"}}]});
        capabilities["workspace"]["fileOperations"] =
            json!({"didCreate": options, "didDelete": options});
        send(
            &mut output,
            json!({"id": "watch", "method": "client/registerCapability", "params": {
                "registrations": [ {"id": "watcher", "method": "workspace/didChangeWatchedFiles", "registerOptions": {
                    "watchers": [{"globPattern": {"baseUri": initialize["params"]["rootUri"], "pattern": "**/*.rs"}, "kind": 5}]
                }}]
            }}),
        );
        let registered = read(&mut input).unwrap();
        assert_eq!(registered["id"], "watch");
        assert_eq!(registered.get("result"), Some(&Value::Null));
    }
    reply(
        &mut output,
        &initialize,
        json!({"capabilities": capabilities}),
    );
    run_server(&scenario, &mut input, &mut output);
}

fn run_server(scenario: &str, input: &mut impl BufRead, output: &mut impl Write) {
    let mut events = Vec::new();
    let mut versions = HashMap::new();
    while let Some(request) = read(input) {
        let params = &request["params"];
        let method = request["method"].as_str().unwrap();
        let uri = &params["textDocument"]["uri"];
        match method {
            "initialized" => {}
            "textDocument/didOpen" if scenario == "push" => {
                publish(output, uri, 1, json!([diagnostic("from open")]));
            }
            "textDocument/didOpen" if scenario == "files" => {
                let version = params["textDocument"]["version"].as_i64().unwrap();
                if let Some(previous) = versions.insert(uri.as_str().unwrap().to_owned(), version) {
                    publish(
                        output,
                        uri,
                        previous,
                        json!([diagnostic("before eviction")]),
                    );
                }
            }
            "textDocument/didOpen" => {}
            "textDocument/didChange" if scenario == "push" => {
                let version = params["textDocument"]["version"].as_i64().unwrap();
                if version == 2 {
                    assert_eq!(
                        params["contentChanges"][0]["range"]["end"],
                        json!({"line": 1, "character": 3})
                    );
                }
                publish(
                    output,
                    uri,
                    1,
                    json!([diagnostic("stale document version")]),
                );
                if version == 3 {
                    publish(output, uri, version, json!([]));
                }
            }
            "textDocument/didChange" => {}
            "textDocument/didSave" if scenario == "push" => {
                assert_eq!(params["text"], "save me");
                publish(output, uri, 2, json!([diagnostic("interim")]));
                std::thread::sleep(Duration::from_millis(30));
                let mut warning = diagnostic("最终提示 😀");
                warning["severity"] = json!(2);
                warning["code"] = json!("W-FINAL");
                warning["relatedInformation"] = json!([{"location": {"uri": uri, "range": warning["range"]}, "message": "关联位置"}]);
                warning["data"] = Value::Null;
                publish(output, uri, 2, json!([warning, diagnostic("error")]));
            }
            "textDocument/didSave" => {}
            "textDocument/diagnostic" => {
                assert_eq!(params["identifier"], "checked");
                let report = if let Some(previous) = params.get("previousResultId") {
                    assert_eq!(previous, "known");
                    json!({"kind": "unchanged", "resultId": "known"})
                } else {
                    json!({"kind": "full", "resultId": "known", "items": [diagnostic("pulled")]})
                };
                reply(output, &request, report);
            }
            "textDocument/didClose" => events.push(json!([method, uri])),
            "workspace/didCreateFiles" | "workspace/didDeleteFiles" => {
                events.push(json!([method, params["files"][0]["uri"]]));
            }
            "workspace/didChangeWatchedFiles" => events.push(json!([
                method,
                params["changes"][0]["uri"],
                params["changes"][0]["type"]
            ])),
            "test/fileLog" => reply(output, &request, json!(events)),
            "test/freshDiagnostics" => {
                publish(
                    output,
                    uri,
                    versions[uri.as_str().unwrap()],
                    json!([diagnostic("after reopening")]),
                );
                reply(output, &request, Value::Null);
            }
            "shutdown" => reply(output, &request, Value::Null),
            "exit" => return,
            _ => panic!("unexpected LSP method {method}"),
        }
    }
}

fn diagnostic(message: &str) -> Value {
    json!({"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 5}}, "message": message, "code": 17})
}

fn publish(output: &mut impl Write, uri: &Value, version: i64, items: Value) {
    send(
        output,
        json!({"method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": version, "diagnostics": items}}),
    );
}

fn reply(output: &mut impl Write, request: &Value, result: Value) {
    send(output, json!({"id": request["id"], "result": result}));
}

fn send(output: &mut impl Write, mut message: Value) {
    message["jsonrpc"] = json!("2.0");
    output
        .write_all(&jsonrpc::encode(&message).unwrap())
        .unwrap();
    output.flush().unwrap();
}

fn read(input: &mut impl BufRead) -> Option<Value> {
    let mut line = String::new();
    if input.read_line(&mut line).unwrap() == 0 {
        return None;
    }
    let length: usize = line
        .strip_prefix("Content-Length:")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    line.clear();
    input.read_line(&mut line).unwrap();
    assert_eq!(line, "\r\n");
    let mut body = vec![0; length];
    Read::read_exact(input, &mut body).unwrap();
    Some(serde_json::from_slice(&body).unwrap())
}
