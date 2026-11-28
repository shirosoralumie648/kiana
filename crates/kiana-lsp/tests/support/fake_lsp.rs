use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};

use kiana_lsp::jsonrpc;
use serde_json::{Value, json};

pub fn run(scenario: &str) {
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    let initialize = read(&mut input).expect("initialize");
    assert_eq!(initialize["method"], "initialize");
    assert!(initialize["params"]["processId"].is_number());
    assert!(initialize["params"]["rootUri"].is_string());
    if let Some(path) = std::env::var_os("KIANA_FAKE_LSP_STARTS") {
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .unwrap();
        writeln!(log, "{}", std::process::id()).unwrap();
    }
    if scenario == "hold_initialize" {
        while read(&mut input).is_some() {}
        return;
    }
    reply(
        &mut output,
        &initialize["id"],
        json!({ "capabilities": { "hoverProvider": true } }),
    );
    let initialized = read(&mut input).expect("initialized");
    assert_eq!(initialized["method"], "initialized");
    assert!(initialized.get("id").is_none());

    let mut opened = HashMap::new();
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
                assert_eq!(document["version"], 1);
                assert_eq!(document["text"], "fn main() {}\n");
                assert!(opened.insert(uri.to_owned(), document.clone()).is_none());
            }
            Some("textDocument/hover") => {
                let uri = params["textDocument"]["uri"].as_str().unwrap();
                assert!(opened.contains_key(uri), "hover before didOpen");
                assert!(id.is_number(), "request ID required");
                notify(&mut output, "fake/requestReceived", json!({ "id": id }));
                let line = params["position"]["line"].as_u64().unwrap();
                let hover = json!({
                    "contents": { "kind": "plaintext", "value": format!("hover {line}") }
                });
                match scenario {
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
                if scenario != "hold_shutdown" {
                    reply(&mut output, id, Value::Null);
                }
            }
            Some("exit") => {
                assert!(shutdown, "exit before shutdown");
                assert!(message.get("id").is_none());
                return;
            }
            other => panic!("unexpected message method {other:?}"),
        }
    }
    panic!("stdio closed before exit notification");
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
