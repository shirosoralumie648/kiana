use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};

use kiana_lsp::jsonrpc;
use serde_json::{Value, json};

pub fn run(scenario: &str) {
    assert_eq!(
        std::env::var("KIANA_FAKE_AUTH_TOKEN").as_deref(),
        Ok("sensitive")
    );
    #[cfg(unix)]
    assert_eq!(unsafe { libc::getpgrp() }, std::process::id() as i32);
    #[cfg(unix)]
    let _descendant = if let Some(path) = std::env::var_os("KIANA_TEST_DESCENDANT_FIFO") {
        let fifo = OpenOptions::new().write(true).open(path).unwrap();
        Some(
            std::process::Command::new("sleep")
                .arg("30")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::from(fifo))
                .spawn()
                .unwrap(),
        )
    } else {
        None
    };
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    let mut first_start = false;
    if let Some(path) = std::env::var_os("KIANA_FAKE_LSP_STARTS") {
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        first_start = log.metadata().unwrap().len() == 0;
        writeln!(log, "{}", std::process::id()).unwrap();
    }
    let initialize = read(&mut input).expect("initialize");
    assert_eq!(initialize["method"], "initialize");
    assert!(initialize["params"]["processId"].is_number());
    assert!(initialize["params"]["rootUri"].is_string());
    if scenario == "hold_initialize" || (scenario == "hold_initialize_once" && first_start) {
        write_stderr("still loading the workspace");
        while read(&mut input).is_some() {}
        return;
    }
    if scenario == "fail_initialize" {
        write_stderr("could not load the workspace configuration");
        send(
            &mut output,
            &json!({
                "jsonrpc": "2.0",
                "id": initialize["id"],
                "error": {"code": -32000, "message": "invalid server settings"},
            }),
        );
        while read(&mut input).is_some() {}
        return;
    }
    if scenario == "crash_initialize" {
        let padding = "x".repeat(1024);
        let mut stderr = io::stderr().lock();
        for line in 0..96 {
            writeln!(stderr, "outdated startup diagnostic {line}: {padding}").unwrap();
        }
        writeln!(stderr, "final startup diagnostic").unwrap();
        std::process::exit(43);
    }
    let mut capabilities = json!({"hoverProvider": true});
    if scenario == "diagnostics" {
        verify_configuration(&mut input, &mut output, &initialize);
        capabilities["diagnosticProvider"] = json!({"identifier": "test", "interFileDependencies": false, "workspaceDiagnostics": false});
        capabilities["textDocumentSync"] =
            json!({"openClose": true, "change": 2, "save": {"includeText": true}});
    }
    reply(
        &mut output,
        &initialize["id"],
        json!({"capabilities": capabilities}),
    );
    let initialized = read(&mut input).expect("initialized");
    assert_eq!(initialized["method"], "initialized");
    assert!(initialized.get("id").is_none());

    let mut opened = HashMap::new();
    let mut latest_version = 0;
    let mut buffered = None;
    let mut shutdown = false;
    while let Some(message) = read(&mut input) {
        let id = &message["id"];
        let params = &message["params"];
        match message["method"].as_str() {
            Some("textDocument/didOpen") => {
                let document = &params["textDocument"];
                let uri = document["uri"].as_str().unwrap();
                assert_eq!(document["languageId"], "rust");
                let version = i32::try_from(document["version"].as_i64().unwrap()).unwrap();
                assert!(version > latest_version);
                latest_version = version;
                if scenario == "diagnostics" {
                    publish(&mut output, uri, version, json!([diagnostic("push")]));
                } else {
                    assert_eq!(document["text"], "fn main() {}\n");
                }
                assert!(opened.insert(uri.to_owned(), document.clone()).is_none());
            }
            Some("textDocument/didChange") => {
                let uri = params["textDocument"]["uri"].as_str().unwrap();
                let document = opened.get_mut(uri).unwrap();
                let previous = i32::try_from(document["version"].as_i64().unwrap()).unwrap();
                let version =
                    i32::try_from(params["textDocument"]["version"].as_i64().unwrap()).unwrap();
                assert!(version > latest_version);
                latest_version = version;
                if scenario == "diagnostics" {
                    assert_eq!(
                        params["contentChanges"][0]["range"],
                        json!({
                            "start": {"line": 0, "character": 0}, "end": {"line": 1, "character": 0},
                        })
                    );
                    publish(&mut output, uri, version, json!([]));
                    publish(&mut output, uri, previous, json!([diagnostic("stale")]));
                }
                document["version"] = params["textDocument"]["version"].clone();
                document["text"] = params["contentChanges"][0]["text"].clone();
            }
            Some("workspace/didChangeConfiguration") if scenario == "diagnostics" => {
                assert_eq!(params["settings"], settings());
            }
            Some("textDocument/diagnostic") if scenario == "diagnostics" => {
                assert_eq!(params["identifier"], "test");
                assert!(opened.contains_key(params["textDocument"]["uri"].as_str().unwrap()));
                let result = match params.get("previousResultId") {
                    None => {
                        json!({"kind": "full", "resultId": "first", "items": [diagnostic("pull")]})
                    }
                    Some(previous) => {
                        assert_eq!(previous, "first");
                        json!({"kind": "unchanged", "resultId": "second"})
                    }
                };
                reply(&mut output, id, result);
            }
            Some("textDocument/didSave") if scenario == "diagnostics" => {
                let uri = params["textDocument"]["uri"].as_str().unwrap();
                assert_eq!(params["text"], opened[uri]["text"]);
                notify(&mut output, "fake/saved", Value::Null);
            }
            Some("textDocument/didClose") if scenario == "diagnostics" => {
                let uri = params["textDocument"]["uri"].as_str().unwrap();
                assert!(opened.remove(uri).is_some());
                notify(&mut output, "fake/closed", Value::Null);
            }
            Some("textDocument/hover") => {
                let uri = params["textDocument"]["uri"].as_str().unwrap();
                assert!(opened.contains_key(uri), "hover before didOpen");
                assert!(id.is_number(), "request ID required");
                let line = params["position"]["line"].as_u64().unwrap();
                if scenario == "silent" || (scenario == "restart" && line == 99) {
                    write_stderr("still indexing hover results");
                } else if scenario == "crash_on_hover" {
                    write_stderr("runtime diagnostic immediately before exiting");
                    std::process::exit(47);
                }
                notify(&mut output, "fake/requestReceived", json!({ "id": id }));
                let hover = json!({
                    "contents": { "kind": "plaintext", "value": format!("hover {line}") }
                });
                match scenario {
                    "handshake" if opened[uri]["version"] == 2 => {
                        reply(
                            &mut output,
                            id,
                            json!({"contents": {"value": opened[uri]["text"]}}),
                        );
                    }
                    "silent" => {}
                    "restart" if line == 99 => {}
                    "concurrent" => match buffered.take() {
                        None => buffered = Some((id.clone(), hover)),
                        Some((first_id, first_hover)) => {
                            assert_ne!(id, &first_id, "requests must use different IDs");
                            assert_eq!(opened.len(), 1);
                            reply(&mut output, id, hover);
                            reply(&mut output, &first_id, first_hover);
                        }
                    },
                    "id_pairing" => {
                        let unmatched = json!(id.as_u64().unwrap() + 1000);
                        reply(&mut output, &unmatched, json!("wrong ID"));
                        send(
                            &mut output,
                            &json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "method": "workspace/configuration",
                                "params": { "items": [{ "section": "rust" }] },
                            }),
                        );
                        let response = read(&mut input).expect("response to server request");
                        assert_eq!(response["id"], *id);
                        assert_eq!(response["result"], json!([null]));
                        reply(&mut output, id, hover);
                    }
                    _ => reply(&mut output, id, hover),
                }
            }
            Some("$/cancelRequest") => {
                assert!(message.get("id").is_none());
                assert!(params["id"].is_number());
                notify(&mut output, "fake/cancelReceived", params.clone());
            }
            Some("shutdown") => {
                shutdown = true;
                if scenario == "parallel_shutdown" {
                    wait_for_peer_shutdown();
                }
                if scenario != "hold_shutdown" {
                    reply(&mut output, id, Value::Null);
                } else {
                    write_stderr("still waiting for background tasks");
                }
            }
            Some("exit") => {
                assert!(shutdown, "exit before shutdown");
                assert!(message.get("id").is_none());
                assert!(
                    read(&mut input).is_none(),
                    "client must close stdin after exit"
                );
                return;
            }
            other => panic!("unexpected message method {other:?}"),
        }
    }
    panic!("stdio closed before exit notification");
}

fn write_stderr(message: &str) {
    writeln!(io::stderr().lock(), "{message}").unwrap();
}

fn verify_configuration(
    input: &mut impl BufRead,
    output: &mut io::StdoutLock<'_>,
    initialize: &Value,
) {
    for (key, value) in [
        ("KIANA_SAFE_SETTING", "retained"),
        ("RUSTC_WRAPPER", "sccache"),
        ("MY_AUTH_MODE", "offline"),
    ] {
        assert_eq!(std::env::var(key).as_deref(), Ok(value));
    }
    for key in [
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "LD_AUDIT",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "NODE_OPTIONS",
        "NPM_CONFIG_NODE_OPTIONS",
        "BASH_ENV",
        "ENV",
        "PYTHONSTARTUP",
    ] {
        assert!(
            std::env::var_os(key).is_none(),
            "unsafe variable passed through: {key}"
        );
    }
    let params = &initialize["params"];
    assert_eq!(params["initializationOptions"], json!({"enabled": true}));
    assert_eq!(
        params["capabilities"]["textDocument"]["publishDiagnostics"]["versionSupport"],
        true
    );
    assert!(params["capabilities"]["textDocument"]["diagnostic"].is_object());
    assert_eq!(
        params["capabilities"]["textDocument"]["synchronization"]["didSave"],
        true
    );
    assert_eq!(params["capabilities"]["workspace"]["configuration"], true);
    send(
        output,
        &json!({
            "jsonrpc": "2.0", "id": initialize["id"], "method": "workspace/configuration",
            "params": {"items": [{"section": "rust.check.command"}, {"section": "missing"}, {}]},
        }),
    );
    let configuration = read(input).expect("configuration response during initialize");
    assert_eq!(configuration["id"], initialize["id"]);
    assert_eq!(configuration["result"], json!(["clippy", null, settings()]));
}

fn settings() -> Value {
    json!({"rust": {"check": {"command": "clippy"}}})
}

fn diagnostic(message: &str) -> Value {
    json!({"message": message, "range": {
        "start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1},
    }})
}

fn publish(output: &mut io::StdoutLock<'_>, uri: &str, version: i32, diagnostics: Value) {
    notify(
        output,
        "textDocument/publishDiagnostics",
        json!({"uri": uri, "version": version, "diagnostics": diagnostics}),
    );
}

fn wait_for_peer_shutdown() {
    let ready = std::env::var_os("KIANA_FAKE_SHUTDOWN_READY").unwrap();
    let peer = std::env::var_os("KIANA_FAKE_SHUTDOWN_PEER").unwrap();
    std::fs::write(ready, "ready").unwrap();
    while !std::fs::exists(&peer).unwrap() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn read(input: &mut impl BufRead) -> Option<Value> {
    let mut line = String::new();
    let mut length = None;
    loop {
        line.clear();
        let read = input.read_line(&mut line).unwrap();
        if read == 0 {
            return None;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = Some(value.trim().parse().unwrap());
        }
    }
    let mut body = vec![0; length.expect("Content-Length")];
    input.read_exact(&mut body).unwrap();
    Some(serde_json::from_slice(&body).unwrap())
}

fn notify(output: &mut io::StdoutLock<'_>, method: &str, params: Value) {
    send(
        output,
        &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
    );
}

fn reply(output: &mut io::StdoutLock<'_>, id: &Value, result: Value) {
    send(
        output,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    );
}

fn send(output: &mut io::StdoutLock<'_>, message: &Value) {
    output
        .write_all(&jsonrpc::encode(message).unwrap())
        .unwrap();
    output.flush().unwrap();
}
