use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::time::Duration;

use kiana_lsp::normalize::{Position, Range};
use kiana_lsp::{
    DiscoveryPolicy, LspConfig, LspError, LspServerConfig, LspServerManager, PrepareRenameResult,
    ServerLifecyclePolicy, ServerState, WorkspaceEditError, jsonrpc,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const DEADLINE: Duration = Duration::from_secs(8);

fn config(label: &str) -> LspServerConfig {
    let mut config = LspServerConfig::new(std::env::current_exe().unwrap().to_str().unwrap());
    config.args = vec!["--exact".into(), test_name!("stage_one_server").into()];
    config
        .env
        .insert("KIANA_LSP_STAGE_ONE_SCENARIO".into(), label.into());
    config.file_extensions.push("stage-one".into());
    config
}

fn manager(root: &Path, labels: &[&str]) -> LspServerManager {
    let config = LspConfig {
        servers: labels
            .iter()
            .map(|name| (name.to_string(), config(name)))
            .collect(),
    };
    LspServerManager::new(config, root).with_discovery_policy(DiscoveryPolicy::SystemOnly)
}

#[tokio::test]
async fn startup_reports_progress_and_requests_retry_transient_indexing_errors() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.stage-one");
    std::fs::write(&path, "fn main() {}\n").unwrap();
    let manager = manager(root.path(), &["progress"]);
    let token = CancellationToken::new();
    let released = async {
        loop {
            if let Some(status) = manager.status("progress").await.unwrap()
                && let Some(progress) = status.progress.first()
            {
                assert_eq!(status.state, ServerState::Starting);
                assert_eq!(progress.title, "Index workspace");
                assert_eq!(progress.percentage, Some(4));
                std::fs::write(root.path().join("finish-init"), "").unwrap();
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let (client, ()) = tokio::time::timeout(DEADLINE, async {
        tokio::join!(manager.client_for_file_shared(&path, &token), released)
    })
    .await
    .unwrap();
    let client = client.unwrap();
    client
        .request("stage/snapshot", Value::Null, &token)
        .await
        .unwrap();
    let indexing = manager.status("progress").await.unwrap().unwrap();
    assert_eq!(indexing.state, ServerState::Indexing);
    assert_eq!(indexing.progress[0].percentage, Some(64));
    assert_eq!(
        indexing.progress[0].message.as_deref(),
        Some("Loading symbols")
    );

    let result = client
        .request("stage/retry", json!({"unchanged": true}), &token)
        .await
        .unwrap();
    assert_eq!(result, 3);
    assert_eq!(
        manager.status("progress").await.unwrap().unwrap().state,
        ServerState::Running
    );
    manager.shutdown_all().await.unwrap();
}

#[tokio::test]
async fn refactors_return_previews_and_only_apply_an_approved_current_edit() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.stage-one");
    std::fs::write(&path, "汉😀old\n").unwrap();
    let manager = manager(root.path(), &["refactor"]);
    let token = CancellationToken::new();
    let client = manager.client_for_file_shared(&path, &token).await.unwrap();
    let position = Position {
        line: 0,
        character: 3,
    };
    let range = edit_range();
    assert_eq!(
        client
            .prepare_rename(&path, position, &token)
            .await
            .unwrap(),
        Some(PrepareRenameResult::RangeWithPlaceholder {
            range,
            placeholder: "old".into()
        })
    );
    assert_eq!(
        client
            .type_definition(&path, position, &token)
            .await
            .unwrap()[0]
            .range,
        range
    );

    let actions = client
        .code_actions(&path, range, json!({"diagnostics": []}), &token)
        .await
        .unwrap();
    let action = client
        .resolve_code_action(actions[0].clone(), &token)
        .await
        .unwrap();
    assert!(action["edit"].is_object());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "汉😀old\n");
    let edit = client
        .rename(&path, position, "新", &token)
        .await
        .unwrap()
        .unwrap();
    let plan = client.plan_workspace_edit(edit.clone()).await.unwrap();
    assert_eq!(plan.preview()[0].after(), "汉😀新\n");
    std::fs::write(&path, "汉😀else\n").unwrap();
    assert!(matches!(
        client.plan_workspace_edit(edit.clone()).await,
        Err(WorkspaceEditError::Changed(_))
    ));
    assert!(matches!(
        client.apply_workspace_edit(plan).await,
        Err(WorkspaceEditError::Changed(_))
    ));
    std::fs::write(&path, "汉😀old\n").unwrap();
    let plan = client.plan_workspace_edit(edit).await.unwrap();
    assert!(client.apply_workspace_edit(plan).await.unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "汉😀新\n");
    assert_eq!(
        client.document_version(&client.document_uri(&path).unwrap()),
        Some(2)
    );
    manager.shutdown_all().await.unwrap();
}

#[tokio::test]
async fn fanout_restart_reload_cooldown_and_idle_reap_preserve_instance_boundaries() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.stage-one");
    std::fs::write(&path, "fn main() {}\n").unwrap();
    let config = LspConfig {
        servers: ["left", "right"]
            .into_iter()
            .map(|name| {
                let mut config = config(name);
                config.max_restarts = 0;
                (name.to_owned(), config)
            })
            .collect(),
    };
    let manager =
        LspServerManager::new(config, root.path()).with_lifecycle_policy(ServerLifecyclePolicy {
            failure_cooldown: Duration::from_millis(65),
            idle_timeout: Duration::from_millis(30),
        });
    let token = CancellationToken::new();
    let results = manager
        .request_all(&path, "stage/snapshot", Value::Null, &token)
        .await;
    let [(left, a), (_, b)] = results.as_slice() else {
        panic!("expected two configured servers");
    };
    let (a, b) = (a.as_ref().unwrap(), b.as_ref().unwrap());
    assert_eq!(
        (a["label"].as_str(), b["label"].as_str()),
        (Some("left"), Some("right"))
    );
    assert_eq!(a["opened"], 1);
    assert!(manager.restart_server(left).await.unwrap());
    let clients = manager.clients_for_file(&path, &token).await;
    let client = clients[0].1.as_ref().unwrap();
    let snapshot = client
        .request("stage/snapshot", Value::Null, &token)
        .await
        .unwrap();
    assert_eq!(snapshot["opened"], 1);
    assert_ne!(snapshot["pid"], a["pid"]);
    assert_eq!(
        clients[1]
            .1
            .as_ref()
            .unwrap()
            .pid()
            .map(Value::from)
            .as_ref(),
        Some(&b["pid"])
    );

    manager.reload_workspace().await.unwrap();
    let snapshot = client
        .request("stage/snapshot", Value::Null, &token)
        .await
        .unwrap();
    assert_eq!(snapshot["reloads"], 1);
    assert!(matches!(
        client.request("stage/crash", Value::Null, &token).await,
        Err(LspError::ProcessExited { .. })
    ));
    let failure = manager.status("left").await.unwrap().unwrap();
    assert_eq!(failure.state, ServerState::Failed);
    tokio::time::sleep_until(failure.retry_at.unwrap()).await;
    let recovered = manager.client_for_file_shared(&path, &token).await.unwrap();
    assert!(manager.reap_idle_servers().await.unwrap().is_empty());
    drop((clients, recovered));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(manager.reap_idle_servers().await.unwrap().len(), 2);
    assert_eq!(
        manager.status("left").await.unwrap().unwrap().state,
        ServerState::Stopped
    );
}

fn edit_range() -> Range {
    Range {
        start: Position {
            line: 0,
            character: 3,
        },
        end: Position {
            line: 0,
            character: 6,
        },
    }
}

#[cfg(unix)]
#[tokio::test]
async fn restart_revalidates_a_local_install_and_watchers_match_the_project_root() {
    use kiana_lsp::FileChangeKind;
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("packages/app");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("pyproject.toml"), "").unwrap();
    let path = project.join("src/main.py");
    std::fs::write(&path, "pass\n").unwrap();
    let fixture = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .replace('\'', "'\\''");
    for (venv, label) in [(".venv", "local-one"), ("venv", "local-two")] {
        let bin = project.join(venv).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let command = bin.join("pyright-langserver");
        std::fs::write(
            &command,
            format!(
                "#!/bin/sh\nKIANA_LSP_STAGE_ONE_SCENARIO={label} exec '{fixture}' --exact {}\n",
                test_name!("stage_one_server")
            ),
        )
        .unwrap();
        std::fs::set_permissions(command, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let manager = LspServerManager::new(LspConfig::default(), root.path())
        .with_discovery_policy(DiscoveryPolicy::TrustedWorkspace);
    let token = CancellationToken::new();
    let client = manager.client_for_file_shared(&path, &token).await.unwrap();
    client
        .notify_file_change(&path, FileChangeKind::Created, &token)
        .await
        .unwrap();
    let report = client
        .request("stage/snapshot", Value::Null, &token)
        .await
        .unwrap();
    assert_eq!(report["label"], "local-one");
    assert_eq!(report["created"], 1);
    let id = manager.all_statuses().await.pop().unwrap().0;
    assert_eq!(id.project_root, project);
    std::fs::set_permissions(
        project.join(".venv/bin/pyright-langserver"),
        std::fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    assert!(manager.restart_server(&id).await.unwrap());
    let client = manager.client_for_file_shared(&path, &token).await.unwrap();
    let report = client
        .request("stage/snapshot", Value::Null, &token)
        .await
        .unwrap();
    assert_eq!(report["label"], "local-two");
    manager.shutdown_all().await.unwrap();
}

#[test]
fn stage_one_server() {
    let Ok(label) = std::env::var("KIANA_LSP_STAGE_ONE_SCENARIO") else {
        return;
    };
    let mut input = io::BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    let initialize = read(&mut input).unwrap();
    assert_eq!(initialize["method"], "initialize");
    let caps = &initialize["params"]["capabilities"];
    assert_eq!(caps["window"]["workDoneProgress"], true);
    assert_eq!(caps["textDocument"]["rename"]["prepareSupport"], true);
    assert_eq!(caps["workspace"]["workspaceEdit"]["documentChanges"], true);
    if label == "progress" {
        send(
            &mut output,
            json!({"jsonrpc": "2.0", "id": "progress-create", "method": "window/workDoneProgress/create", "params": {"token": "index"}}),
        );
        assert_eq!(
            read(&mut input).unwrap(),
            json!({"jsonrpc": "2.0", "id": "progress-create", "result": null})
        );
        progress(
            &mut output,
            json!({"kind": "begin", "title": "Index workspace", "percentage": 4}),
        );
        while !Path::new("finish-init").is_file() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let mut capabilities = json!({"textDocumentSync": 1});
    if label.starts_with("local-") {
        capabilities["workspace"]["fileOperations"]["didCreate"] = json!({"filters": [{
            "scheme": "file", "pattern": {"glob": "src/**/*.py", "matches": "file"}
        }]});
    }
    reply(
        &mut output,
        &initialize,
        json!({"capabilities": capabilities}),
    );
    let (mut opened, mut retries, mut reloads, mut created) = (0, 0, 0, 0);
    let mut last_id = Value::Null;
    while let Some(message) = read(&mut input) {
        let params = &message["params"];
        let uri = &params["textDocument"]["uri"];
        let edit = |uri: &Value, name: &Value| {
            json!({"documentChanges": [{
                "textDocument": {"uri": uri, "version": 1}, "edits": [{"range": edit_range(), "newText": name}]
            }]})
        };
        let result = match message["method"].as_str().unwrap() {
            "initialized" if label == "progress" => {
                progress(
                    &mut output,
                    json!({"kind": "report", "message": "Loading symbols", "percentage": 64}),
                );
                continue;
            }
            "stage/retry" => {
                assert_ne!(last_id, message["id"]);
                last_id = message["id"].clone();
                assert_eq!(params["unchanged"], true);
                retries += 1;
                if retries < 3 {
                    let (code, error) = if retries == 1 {
                        (-32801, "Content modified")
                    } else {
                        (-32803, "Index is not ready")
                    };
                    send(
                        &mut output,
                        json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": code, "message": error}}),
                    );
                    continue;
                }
                progress(&mut output, json!({"kind": "end"}));
                json!(retries)
            }
            "stage/snapshot" => {
                json!({"label": label, "opened": opened, "reloads": reloads, "created": created, "pid": std::process::id()})
            }
            "stage/crash" => std::process::exit(46),
            "textDocument/didOpen" => {
                opened += 1;
                continue;
            }
            "workspace/didChangeConfiguration" => {
                reloads += 1;
                continue;
            }
            "workspace/didCreateFiles" => {
                created += 1;
                continue;
            }
            "textDocument/prepareRename" => json!({"range": edit_range(), "placeholder": "old"}),
            "textDocument/rename" => edit(uri, &params["newName"]),
            "textDocument/typeDefinition" => {
                json!([{"targetUri": uri, "targetRange": edit_range(), "targetSelectionRange": edit_range()}])
            }
            "textDocument/codeAction" => json!([{"title": "Fix", "data": {"uri": uri}}]),
            "codeAction/resolve" => {
                json!({"title": "Fix", "edit": edit(&params["data"]["uri"], &json!("fixed"))})
            }
            "shutdown" => Value::Null,
            "exit" => break,
            _ if message.get("id").is_none() => continue,
            _ => panic!("unexpected request {message}"),
        };
        reply(&mut output, &message, result);
    }
}

fn progress(output: &mut impl Write, value: Value) {
    send(
        output,
        json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "index", "value": value}}),
    );
}

fn reply(output: &mut impl Write, message: &Value, result: Value) {
    send(
        output,
        json!({"jsonrpc": "2.0", "id": message["id"], "result": result}),
    );
}

fn send(output: &mut impl Write, message: Value) {
    output
        .write_all(&jsonrpc::encode(&message).unwrap())
        .unwrap();
    output.flush().unwrap();
}

fn read(input: &mut impl BufRead) -> Option<Value> {
    let mut header = String::new();
    if input.read_line(&mut header).unwrap() == 0 {
        return None;
    }
    let length: usize = header
        .strip_prefix("Content-Length: ")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    header.clear();
    input.read_line(&mut header).unwrap();
    assert_eq!(header, "\r\n");
    let mut bytes = vec![0; length];
    Read::read_exact(input, &mut bytes).unwrap();
    Some(serde_json::from_slice(&bytes).unwrap())
}
