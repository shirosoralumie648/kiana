#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use kiana_session::work_d0::{
    ConversationId, WorkRevision, WorkUid,
    intent::{GoalContract, IntentChange, IntentEdit, VersionedClause},
    ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest},
    types::{ClauseId, ConfirmationRef},
};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(15);
const TOKEN: &str = "local-agent-chat-fixture-token";

struct Host {
    child: Child,
    endpoint: String,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Host {
    fn start(root: &Path, agent: &Path, continuity: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kiana-host"))
            .args([
                "--protocol",
                "http",
                "--listen",
                "127.0.0.1:0",
                "--print-ready-json",
                "--offline",
                "--no-extensions",
                "--cwd",
            ])
            .arg(root)
            .env("KIANA_CODING_AGENT_DIR", agent)
            .env("KIANA_CONTINUITY_DIR", continuity)
            .env("KIANA_CONTINUITY_WORK", "1")
            .env("KIANA_HOST_TOKEN", TOKEN)
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        let ready: Value = serde_json::from_str(&ready).expect("HTTP daemon readiness");
        let endpoint = ready["base_url"]
            .as_str()
            .unwrap()
            .strip_prefix("http://")
            .unwrap()
            .to_owned();
        Self { child, endpoint }
    }

    fn rpc_stream(&self, path: &str, method: &str, params: Value) -> BufReader<TcpStream> {
        let payload = serde_json::to_vec(&json!({
            "v": 1, "schema_version": 3, "id": method, "method": method, "params": params,
        }))
        .unwrap();
        let mut wire = TcpStream::connect(&self.endpoint).unwrap();
        wire.set_read_timeout(Some(TIMEOUT)).unwrap();
        write!(wire, "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", self.endpoint, payload.len()).unwrap();
        wire.write_all(&payload).unwrap();
        let mut response = BufReader::new(wire);
        let mut status = String::new();
        response.read_line(&mut status).unwrap();
        assert!(status.starts_with("HTTP/1.1 200 "), "{method}: {status}");
        loop {
            let mut header = String::new();
            if response.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                break;
            }
        }
        response
    }

    fn rpc(&self, method: &str, params: Value) -> Value {
        let mut response = String::new();
        self.rpc_stream("/rpc", method, params)
            .read_to_string(&mut response)
            .unwrap();
        serde_json::from_str(&response).unwrap()
    }

    fn workflow(&self, method: &str, endpoint: &str, payload: Value) -> (u16, Value) {
        let body = if method == "GET" {
            Vec::new()
        } else {
            serde_json::to_vec(&payload).unwrap()
        };
        let mut wire = TcpStream::connect(&self.endpoint).unwrap();
        wire.set_read_timeout(Some(TIMEOUT)).unwrap();
        write!(wire, "{method} {endpoint} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", self.endpoint, body.len()).unwrap();
        wire.write_all(&body).unwrap();
        let mut response = String::new();
        wire.read_to_string(&mut response).unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let status = headers
            .split_ascii_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, serde_json::from_str(body).unwrap())
    }
}

fn mock_completion(listener: &TcpListener) -> Value {
    let (mut wire, _) = listener.accept().unwrap();
    wire.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut reader = BufReader::new(&wire);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    assert!(first.starts_with("POST /v1/chat/completions "), "{first}");
    let mut size = None;
    loop {
        let mut header = String::new();
        let read = reader.read_line(&mut header).unwrap();
        if read == 0 || header == "\r\n" {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            size = Some(value.trim().parse().unwrap());
        }
    }
    let mut body = vec![0; size.unwrap()];
    reader.read_exact(&mut body).unwrap();
    let events = concat!(
        "data: {\"id\":\"loopback\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"local-chat\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Reply from loopback\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"loopback\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"local-chat\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    write!(wire, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{events}", events.len()).unwrap();
    serde_json::from_slice(&body).unwrap()
}

fn configure_agent(agent: &Path, upstream: &TcpListener) {
    fs::create_dir(agent).unwrap();
    fs::write(
        agent.join("settings.json"),
        serde_json::to_vec(&json!({
            "defaultProvider": "local-fixture", "defaultModel": "local-chat",
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(agent.join("models.json"), serde_json::to_vec(&json!({
        "schemaVersion": 2, "providers": {"local-fixture": {
            "baseUrl": format!("http://{}/v1", upstream.local_addr().unwrap()),
            "auth": {"kind":"none"}, "api": "openai-completions",
            "models": {"local-chat": {"mode": "define", "contextWindow": 32768, "maxOutputTokens": 1024}},
        }},
    })).unwrap()).unwrap();
}

fn assert_assistant_reply(host: &Host, session: &str, since: &Value) {
    let stream = host.rpc_stream(
        "/rpc?stream=1",
        "sessions.subscribe",
        json!({"session_id": session, "since": since}),
    );
    let mut assistant_text = String::new();
    for line in stream.lines() {
        let line = line.unwrap();
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        let frame: Value = serde_json::from_str(data).unwrap();
        if frame["type"] == "run.failed" {
            panic!("agent run failed: {frame}");
        }
        if frame["type"] == "message.delta"
            && let Some(delta) = frame["payload"]["delta"].as_str()
        {
            assistant_text.push_str(delta);
        }
        if frame["type"] == "run.settled" {
            assert!(
                assistant_text.contains("Reply from loopback"),
                "{assistant_text:?}"
            );
            return;
        }
    }
    panic!("session stream ended without a settled reply");
}

#[tokio::test]
async fn http_agent_chat_without_work_keeps_focused_epoch_cas() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("workspace");
    let continuity = fixture.path().join("continuity");
    let agent = fixture.path().join("agent");
    fs::create_dir(&workspace).unwrap();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    configure_agent(&agent, &upstream);
    let host = Host::start(&workspace, &agent, &continuity);
    let hello = host.rpc(
        "hello",
        json!({
            "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},
            "client":{"purpose":"daemon-rpc"},
        }),
    );
    assert_eq!(hello["result"]["protocol"], 1, "{hello}");
    let snapshot = host.rpc("foreground.snapshot", json!({}));
    let session = snapshot["result"]["session_id"].as_str().unwrap();
    assert_eq!(snapshot["result"]["focus"]["resolution"], "none");
    let backend = std::thread::spawn(move || mock_completion(&upstream));
    let prompt = json!({"session_id":session,"text":"Please reply from the loopback provider", "attachments":[],"expected_focus_epoch":0,"idempotency_key":"fresh-agent-chat"});
    let accepted = host.rpc("session.prompt", prompt.clone());
    assert!(accepted["result"]["turn_id"].is_string(), "{accepted}");
    assert_eq!(
        host.rpc("session.prompt", prompt.clone())["result"],
        accepted["result"]
    );
    let mut reused = prompt;
    reused["text"] = json!("Reusing the key must not start a different turn");
    assert_eq!(
        host.rpc("session.prompt", reused)["error"]["code"],
        "E_IDEMPOTENCY_MISMATCH"
    );
    assert_assistant_reply(&host, session, &snapshot["result"]["watermark_seq"]);
    let upstream = backend.join().unwrap();
    assert_eq!(upstream["model"], "local-chat");
    let user = upstream["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(user["role"], "user");
    let text = "Please reply from the loopback provider";
    let content = &user["content"];
    assert!(
        content == text
            || content
                .as_array()
                .is_some_and(|parts| parts.iter().any(|part| part["text"] == text)),
        "{content}"
    );

    let ledger = DurableWorkLedgerV3::new(continuity.join("work"), session);
    let caller = ConversationId(session.into());
    let work = WorkUid("focus-fixture".into());
    ledger
        .commit_async(
            WorkRevision::ZERO,
            LedgerChange::CreateWork {
                request: LedgerRequest {
                    work_uid: work.clone(),
                    caller: caller.clone(),
                    expected: WorkRevision::ZERO,
                },
                owner: caller,
                detached: false,
            },
        )
        .await
        .unwrap();
    // The fixture writer holds the directory lease until its ledger is dropped.
    drop(ledger);
    let focus = host.rpc(
        "focus.use",
        json!({"work_uid":work,"expected_focus_epoch":0}),
    );
    assert_eq!(focus["result"]["focus_epoch"], 1, "{focus}");
    let stale = host.rpc("session.prompt", json!({"session_id":session,"text":"Stale Work prompt", "attachments":[],"expected_focus_epoch":0,"idempotency_key":"stale-work"}));
    assert_eq!(stale["error"]["code"], "E_CONFLICT", "{stale}");
    assert_eq!(stale["error"]["data"]["reason"], "focus_epoch_mismatch");
    assert_eq!(stale["error"]["data"]["current"]["work_uid"], work.0);
}

#[test]
fn http_workflow_start_binds_an_owned_work_and_freezes_its_budget() {
    const PATH: &str = "/api/v1/workflows/governed";
    const RUN: &str = "/api/v1/workflows/governed/run";
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let host = Host::start(
        &workspace,
        &fixture.path().join("agent"),
        &fixture.path().join("continuity"),
    );
    let (status, document) = host.workflow("PUT", PATH, json!({"definition": {
        "schema_version": 1, "id": "governed", "entry": "confirmation",
        "nodes": [{"id": "confirmation", "type": "human_gate", "prompt": "Review the plan", "end": "passed"}],
    }}));
    assert_eq!(status, 200, "{document}");
    let objective = "Review the plan for parser boundary behavior";
    let mut goal = GoalContract::default();
    goal.apply_change(IntentChange {
        expected: goal.revision(),
        confirmation: ConfirmationRef::new("confirmed-fixture").unwrap(),
        edit: IntentEdit::Add {
            clause: VersionedClause::Clause {
                id: ClauseId::new("objective").unwrap(),
                text: objective.into(),
            },
        },
    })
    .unwrap();
    let mut request = json!({"work": {
        "objective": objective,
        "goal": goal,
        "acceptance": [{"id": "AC-1", "statement": "When reviewed, the workflow shall finish."}],
        "max_budget_usd": 1.25,
        "frozen_interfaces": {},
        "packages": [],
    }});
    let (status, started) = host.workflow("POST", RUN, request.clone());
    assert_eq!(status, 200, "{started}");
    let uid = started["run"]["work_uid"]
        .as_str()
        .expect("started Work identity");
    assert_eq!(started["run"]["budget"]["limit_usd"], 1.25);
    assert_eq!(started["run"]["budget"]["warning"], false);
    let wait = |expected: &str| {
        let until = std::time::Instant::now() + TIMEOUT;
        loop {
            let (status, current) = host.workflow("GET", PATH, Value::Null);
            assert_eq!(status, 200, "{current}");
            assert_eq!(current["run"]["work_uid"], uid);
            if current["run"]["status"] == expected {
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "expected {expected}: {current}"
            );
            std::thread::sleep(Duration::from_millis(40));
        }
    };
    wait("awaiting_human");
    let (status, approved) = host.workflow("POST", RUN, json!({"action": "approve_gate"}));
    assert_eq!(status, 200, "{approved}");
    wait("finished");
    request["work"]["work_uid"] = json!(uid);
    request["work"]["max_budget_usd"] = json!(2.50);
    let (status, rejected) = host.workflow("POST", RUN, request);
    assert_eq!(status, 409, "{rejected}");
    assert_eq!(rejected["code"], "E_WORK_PLAN_CONFLICT");
}

#[test]
fn http_cold_start_active_model_selection_unblocks_chat_and_persists_history_across_restart() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("workspace");
    let continuity = fixture.path().join("continuity");
    let agent = fixture.path().join("agent");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&agent).unwrap();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}/v1", upstream.local_addr().unwrap());

    let host = Host::start(&workspace, &agent, &continuity);
    let (status, initial_active) = host.workflow("GET", "/api/v1/models/active", Value::Null);
    assert_eq!(status, 200, "{initial_active}");
    assert_eq!(initial_active["configured"], false, "{initial_active}");

    let (status, created) = host.workflow(
        "POST",
        "/api/v1/providers/local-cold",
        json!({
            "label": "Cold Start Loopback",
            "api": "openai-completions",
            "baseUrl": base_url,
            "auth": { "kind": "none" },
            "models": {
                "local-chat": {
                    "mode": "define",
                    "contextWindow": 32768,
                    "maxOutputTokens": 1024
                }
            }
        }),
    );
    assert_eq!(status, 200, "{created}");

    let (status, activated) = host.workflow(
        "PUT",
        "/api/v1/models/active",
        json!({
            "provider": "local-cold",
            "model_id": "local-chat",
            "thinking_level": "off",
        }),
    );
    assert_eq!(status, 200, "{activated}");
    assert_eq!(activated["provider"], "local-cold");
    assert_eq!(activated["model_id"], "local-chat");
    assert_eq!(activated["configured"], true);
    assert_eq!(activated["available"], true);

    let persisted_settings: Value =
        serde_json::from_str(&fs::read_to_string(agent.join("settings.json")).unwrap()).unwrap();
    assert_eq!(persisted_settings["defaultProvider"], "local-cold");
    assert_eq!(persisted_settings["defaultModel"], "local-chat");
    assert_eq!(persisted_settings["defaultThinkingLevel"], "off");

    let hello = host.rpc(
        "hello",
        json!({
            "protocol": { "min": 1, "max": 1 },
            "protocol_schema": { "min": 3, "max": 3 },
            "client": { "purpose": "daemon-rpc" },
        }),
    );
    assert_eq!(hello["result"]["protocol"], 1, "{hello}");
    let snapshot = host.rpc("foreground.snapshot", json!({}));
    let session = snapshot["result"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let backend = std::thread::spawn(move || mock_completion(&upstream));
    let accepted = host.rpc(
        "session.prompt",
        json!({
            "session_id": session,
            "text": "Cold start prompt after active model selection",
            "attachments": [],
            "expected_focus_epoch": 0,
            "idempotency_key": "cold-start-chat",
        }),
    );
    assert!(accepted["result"]["turn_id"].is_string(), "{accepted}");
    assert_assistant_reply(&host, &session, &snapshot["result"]["watermark_seq"]);
    let upstream_req = backend.join().unwrap();
    assert_eq!(upstream_req["model"], "local-chat");
    drop(host);

    // Restart kiana-host against the same workspace & agent_dir and verify session + chat survive.
    let restarted = Host::start(&workspace, &agent, &continuity);
    let hello = restarted.rpc(
        "hello",
        json!({
            "protocol": { "min": 1, "max": 1 },
            "protocol_schema": { "min": 3, "max": 3 },
            "client": { "purpose": "daemon-rpc" },
        }),
    );
    assert_eq!(hello["result"]["protocol"], 1, "{hello}");
    let next_snapshot = restarted.rpc("foreground.snapshot", json!({}));
    assert_eq!(
        next_snapshot["result"]["session_id"].as_str(),
        Some(session.as_str())
    );
    let messages = restarted.rpc(
        "sessions.messages",
        json!({ "session_id": session, "limit": 50 }),
    );
    let wire = messages.to_string();
    assert!(
        wire.contains("Cold start prompt after active model selection"),
        "expected persisted user prompt after restart: {wire}"
    );
    assert!(
        wire.contains("Reply from loopback"),
        "expected persisted assistant reply after restart: {wire}"
    );
}
