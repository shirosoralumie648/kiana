//! Checks workspace boundaries and LSP call hierarchy routing.

use kiana_config::trust::manager::ProjectTrustStore;
use serde_json::json;

use super::super::super::tests::TempDir;
use super::*;

fn trusted_space(root: &Path, agent_dir: &Path) -> Space {
    let trust = ProjectTrustStore::new(&agent_dir.to_string_lossy());
    let space = Space::open_with_trust(root, trust).unwrap();
    space.set_trusted(true).unwrap();
    space
}

fn sample_item(uri: &str) -> Value {
    json!({
        "name": "resolve_scope",
        "kind": 12,
        "uri": uri,
        "range": {
            "start": { "line": 4, "character": 0 },
            "end": { "line": 10, "character": 1 }
        },
        "selectionRange": {
            "start": { "line": 4, "character": 3 },
            "end": { "line": 4, "character": 16 }
        },
        "data": { "opaque": 42 }
    })
}

#[test]
fn parses_call_hierarchy_methods_and_enforces_trust_and_workspace_bounds() {
    let workspace = TempDir::new();
    let external = TempDir::new();
    let agent_dir = TempDir::new();
    let file = workspace.path().join("lib.rs");
    let outside = external.path().join("secret.rs");
    std::fs::write(&file, "fn resolve_scope() {}\n").unwrap();
    std::fs::write(&outside, "fn secret() {}\n").unwrap();

    let uri = format!("file://{}", file.display());
    let outside_uri = format!("file://{}", outside.display());
    let space = trusted_space(workspace.path(), agent_dir.path());

    // 1. textDocument/prepareCallHierarchy accepted.
    let prepare_frame = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "textDocument/prepareCallHierarchy",
        "params": {
            "textDocument": { "uri": uri },
            "position": { "line": 0, "character": 3 }
        }
    });
    let call = Call::parse(&space, &prepare_frame, None).unwrap();
    assert_eq!(call.method, "textDocument/prepareCallHierarchy");
    assert_eq!(call.path.as_deref(), Some(file.as_path()));

    // 2. callHierarchy/incomingCalls accepted and routes via item.uri.
    let incoming_frame = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "callHierarchy/incomingCalls",
        "params": { "item": sample_item(&uri) }
    });
    let call = Call::parse(&space, &incoming_frame, None).unwrap();
    assert_eq!(call.method, "callHierarchy/incomingCalls");
    assert_eq!(call.path.as_deref(), Some(file.as_path()));

    // 3. callHierarchy/outgoingCalls accepted and routes via item.uri.
    let outgoing_frame = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "callHierarchy/outgoingCalls",
        "params": { "item": sample_item(&uri) }
    });
    let call = Call::parse(&space, &outgoing_frame, None).unwrap();
    assert_eq!(call.method, "callHierarchy/outgoingCalls");
    assert_eq!(call.path.as_deref(), Some(file.as_path()));

    // 4. Rejects malformed item params.
    let malformed = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "callHierarchy/incomingCalls",
        "params": { "item": { "uri": uri } }
    });
    assert!(Call::parse(&space, &malformed, None).is_err());

    // 5. Rejects item.uri escaping workspace root.
    let escaped = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "callHierarchy/outgoingCalls",
        "params": { "item": sample_item(&outside_uri) }
    });
    let err = Call::parse(&space, &escaped, None).unwrap_err();
    assert_eq!(
        err.rpc(json!(5))["error"]["data"]["code"],
        "E_PATH_OUTSIDE_WORKSPACE"
    );

    // 6. Rejects all call hierarchy requests on untrusted space.
    space.set_trusted(false).unwrap();
    for frame in [&prepare_frame, &incoming_frame, &outgoing_frame] {
        let err = Call::parse(&space, frame, None).unwrap_err();
        assert_eq!(
            err.rpc(json!(1))["error"]["data"]["code"],
            "E_WORKSPACE_UNTRUSTED"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn proxies_call_hierarchy_and_updates_space_lsp_statuses_to_ready() {
    use std::sync::Arc;

    use kiana_tools::lsp::{LspConfig, LspServerConfig, LspServerManager, SharedLspBridge};

    let workspace = TempDir::new();
    let agent_dir = TempDir::new();
    let file = workspace.path().join("main.rs");
    std::fs::write(&file, "fn main() { helper(); }\nfn helper() {}\n").unwrap();

    let mock_server = workspace.path().join("mock_lsp.py");
    std::fs::write(
            &mock_server,
            r#"import json, sys

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        k, v = line.decode("utf-8").split(":", 1)
        headers[k.strip().lower()] = v.strip()
    length = int(headers.get("content-length", "0"))
    body = sys.stdin.buffer.read(length)
    return json.loads(body.decode("utf-8"))

def write_msg(obj):
    data = json.dumps(obj).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(data)}\r\n\r\n".encode("ascii") + data)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    msg_id = msg.get("id")
    if method == "initialize":
        write_msg({"jsonrpc": "2.0", "id": msg_id, "result": {"capabilities": {"callHierarchyProvider": True, "textDocumentSync": 1}}})
    elif method == "textDocument/prepareCallHierarchy":
        uri = msg["params"]["textDocument"]["uri"]
        write_msg({"jsonrpc": "2.0", "id": msg_id, "result": [{
            "name": "helper", "kind": 12, "uri": uri,
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 14}},
            "selectionRange": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 9}},
            "data": {"symbol_token": "tok-1"}
        }]})
    elif method == "callHierarchy/incomingCalls":
        item = msg["params"]["item"]
        write_msg({"jsonrpc": "2.0", "id": msg_id, "result": [{
            "from": {
                "name": "main", "kind": 12, "uri": item["uri"],
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 23}},
                "selectionRange": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}},
                "data": item.get("data")
            },
            "fromRanges": [{"start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 18}}]
        }]})
    elif method == "callHierarchy/outgoingCalls":
        item = msg["params"]["item"]
        write_msg({"jsonrpc": "2.0", "id": msg_id, "result": [{
            "to": {
                "name": "helper", "kind": 12, "uri": item["uri"],
                "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 14}},
                "selectionRange": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 9}},
                "data": item.get("data")
            },
            "fromRanges": [{"start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 18}}]
        }]})
    elif method == "shutdown":
        write_msg({"jsonrpc": "2.0", "id": msg_id, "result": None})
    elif method == "exit":
        break
"#,
        )
        .unwrap();

    let mut server_cfg = LspServerConfig::new("python3");
    server_cfg.args = vec![mock_server.to_string_lossy().into_owned()];
    server_cfg.file_extensions = vec![".rs".to_owned()];

    let mut config = LspConfig::default();
    config.servers.insert("rust".to_owned(), server_cfg);
    let manager = Arc::new(LspServerManager::new(config, workspace.path()));
    let bridge = SharedLspBridge::new(Arc::clone(&manager), workspace.path());
    Space::register_lsp_manager(workspace.path(), &manager);

    let space = trusted_space(workspace.path(), agent_dir.path());
    // Before any request, pool reports lazy `stopped` status.
    assert_eq!(space.info()["lsp_statuses"], json!({"rust": "stopped"}));

    let ws = Workspace::for_test(bridge);
    let cancel = CancellationToken::new();
    let uri = format!("file://{}", file.display());

    let prepare_frame = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "textDocument/prepareCallHierarchy",
        "params": {
            "textDocument": { "uri": uri },
            "position": { "line": 1, "character": 4 }
        }
    });
    let prepare_call = Call::parse(&space, &prepare_frame, None).unwrap();
    let prepared = prepare_call
        .execute(&space, &ws, None, &cancel)
        .await
        .unwrap();
    assert_eq!(prepared.as_array().unwrap().len(), 1);
    assert_eq!(prepared[0]["name"], "helper");
    assert_eq!(prepared[0]["data"]["symbol_token"], "tok-1");

    // After the request starts the server, Space::info reports real live `"ready"` status!
    assert_eq!(space.info()["lsp_statuses"], json!({"rust": "ready"}));

    let incoming_frame = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "callHierarchy/incomingCalls",
        "params": { "item": prepared[0].clone() }
    });
    let incoming = Call::parse(&space, &incoming_frame, None)
        .unwrap()
        .execute(&space, &ws, None, &cancel)
        .await
        .unwrap();
    assert_eq!(incoming[0]["from"]["name"], "main");
    assert_eq!(incoming[0]["from"]["data"]["symbol_token"], "tok-1");

    let outgoing_frame = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "callHierarchy/outgoingCalls",
        "params": { "item": incoming[0]["from"].clone() }
    });
    let outgoing = Call::parse(&space, &outgoing_frame, None)
        .unwrap()
        .execute(&space, &ws, None, &cancel)
        .await
        .unwrap();
    assert_eq!(outgoing[0]["to"]["name"], "helper");

    manager.shutdown_all().await.unwrap();
    assert_eq!(space.info()["lsp_statuses"], json!({"rust": "stopped"}));
}
