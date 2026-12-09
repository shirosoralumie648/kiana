use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use kiana_sdk::{InitializeRequest, KianaClient, KianaOptions, ToolCallOutput};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const BIN: &str = env!("CARGO_BIN_EXE_kiana");
const WAIT: Duration = Duration::from_secs(25);

fn sdk_options(root: &Path) -> KianaOptions {
    KianaOptions::new()
        .executable(BIN)
        .cwd(root)
        .env("HOME", root.display().to_string())
        .env(
            "KIANA_CODING_AGENT_DIR",
            root.join("agent").display().to_string(),
        )
        .offline(true)
        .no_extensions(true)
        .no_mcp(true)
        .session_dir(root.join("sessions"))
        .initialize(InitializeRequest {
            max_line_bytes: Some(64 * 1024),
            ..Default::default()
        })
        .on_tool(
            "sdk_status",
            "Read host status",
            json!({"type":"object"}),
            |_, _| async { Ok(ToolCallOutput::text("ready")) },
        )
}

#[tokio::test]
async fn rust_sdk_initializes_the_compiled_binary_and_closes_cleanly() {
    let scratch = tempfile::tempdir().unwrap();
    tokio::time::timeout(WAIT, async {
        let model = mock_model(scratch.path()).await;
        let session = KianaClient::connect(
            sdk_options(scratch.path())
                .model("e2e/headless-sdk")
                .allow("sdk_status"),
        )
        .await
        .unwrap();
        let response = session.initialize_response().unwrap();
        assert_eq!(response.protocol_version, "1.0");
        assert_eq!(response.max_line_bytes, 64 * 1024);
        assert!(response.capabilities.multimodal_input);
        assert_eq!(session.registered_tools()[0].name, "sdk_status");
        assert!(session.session_id().is_some_and(|id| !id.is_empty()));
        let reply = session.prompt("Read the status").await.unwrap();
        assert_eq!(reply.text, "Status received: ready", "{:?}", reply.result);
        assert_eq!(
            Some(reply.result.session_id.as_str()),
            session.session_id().as_deref()
        );
        assert_eq!(model.received_requests().await.unwrap().len(), 2);
        session.interrupt().await.unwrap();
        session.close().await.unwrap();
    })
    .await
    .unwrap();
}

async fn mock_model(root: &Path) -> MockServer {
    let server = MockServer::start().await;
    let agent = root.join("agent");
    std::fs::create_dir(&agent).unwrap();
    std::fs::write(agent.join("models.json"), kiana_json::stringify_native(&json!({
        "providers":{"e2e":{
            "api":"openai-completions", "baseUrl":format!("{}/v1", server.uri()), "apiKey":"fixture-key",
            "models":[{"id":"headless-sdk", "name":"SDK fixture", "contextWindow":32000, "maxTokens":1024,
                "input":["text"], "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}}]
        }}
    }))).unwrap();
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let messages = body["messages"].as_array().unwrap();
            if messages.iter().any(|message| message["role"] == "tool") {
                let result = messages
                    .iter()
                    .find(|message| message["role"] == "tool")
                    .unwrap();
                if result["content"] != "ready" {
                    return ResponseTemplate::new(400)
                        .set_body_string("Missing host tool callback result");
                }
                return completion(
                    json!({"role":"assistant", "content":"Status received: ready"}),
                    "stop",
                );
            }
            if !body["tools"].as_array().is_some_and(|tools| {
                tools
                    .iter()
                    .any(|tool| tool["function"]["name"] == "sdk_status")
            }) {
                return ResponseTemplate::new(400)
                    .set_body_string("Host tool missing from the model request");
            }
            completion(
                json!({"role":"assistant", "tool_calls":[{"index":0, "id":"sdk-status-1",
                "type":"function", "function":{"name":"sdk_status", "arguments":"{}"}}]}),
                "tool_calls",
            )
        })
        .mount(&server)
        .await;
    server
}

fn completion(delta: Value, finish: &str) -> ResponseTemplate {
    let chunk = kiana_json::stringify_native(&json!({
        "id":"sdk-completion", "object":"chat.completion.chunk", "created":0, "model":"headless-sdk",
        "choices":[{"index":0,"delta":delta,"finish_reason":finish}],
        "usage":{"prompt_tokens":10,"completion_tokens":2,"total_tokens":12}
    }));
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

#[tokio::test]
async fn compiled_binary_replies_to_unknown_control_and_keeps_the_session_open() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let mut child = Command::new(BIN)
        .current_dir(root)
        .env("HOME", root)
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--offline",
            "--no-mcp",
            "--no-extensions",
            "--session-dir",
        ])
        .arg(root.join("sessions"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    tokio::time::timeout(WAIT, async {
        let header: Value =
            kiana_json::js_parse::parse(&output.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(header["type"], "session");
        assert!(header["id"].as_str().is_some_and(|id| !id.is_empty()));
        assert!(header["version"].as_u64().is_some());
        assert!(
            header["timestamp"]
                .as_str()
                .is_some_and(|time| !time.is_empty())
        );
        assert_eq!(
            Path::new(header["cwd"].as_str().unwrap())
                .canonicalize()
                .unwrap(),
            root.canonicalize().unwrap()
        );
        for (id, subtype, expected) in [
            ("unknown", "unsupported_sdk_command", "error"),
            ("interrupt", "interrupt", "success"),
            ("end", "end_session", "success"),
        ] {
            let request = kiana_json::stringify_native(&json!({
                "type":"control_request", "request_id":id, "request":{"subtype":subtype}
            }));
            input.write_all(request.as_bytes()).await.unwrap();
            input.write_all(b"\n").await.unwrap();
            let reply: Value =
                kiana_json::js_parse::parse(&output.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(reply["type"], "control_response", "{reply}");
            assert_eq!(reply["response"]["request_id"], id);
            assert_eq!(reply["response"]["subtype"], expected);
            if expected == "error" {
                assert_eq!(reply["response"]["error_info"]["code"], "invalid_request");
                assert!(
                    reply["response"]["error"]
                        .as_str()
                        .unwrap()
                        .contains(subtype)
                );
            }
        }
        assert!(child.wait().await.unwrap().success());
    })
    .await
    .unwrap();
}
