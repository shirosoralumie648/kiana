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
        Self::start_with_mode(root, agent, continuity, false)
    }

    fn start_with_mode(root: &Path, agent: &Path, continuity: &Path, ephemeral: bool) -> Self {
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
            .env("KIANA_EPHEMERAL", if ephemeral { "1" } else { "0" })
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
        self.rpc_stream_with_status(path, method, params, 200)
    }

    fn rpc_stream_with_status(
        &self,
        path: &str,
        method: &str,
        params: Value,
        expected: u16,
    ) -> BufReader<TcpStream> {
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
        assert!(
            status.starts_with(&format!("HTTP/1.1 {expected} ")),
            "{method}: {status}"
        );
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
    let initial_model = host.rpc("session.model.get", json!({"session_id": session}));
    assert_eq!(
        initial_model["result"]["model"],
        Value::Null,
        "{initial_model}"
    );
    assert!(
        initial_model["result"].get("model").is_some(),
        "{initial_model}"
    );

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
                },
                "unknown": { "mode": "define", "contextWindow": 32768, "maxOutputTokens": 1024 },
                "new-default": { "mode": "define", "contextWindow": 32768, "maxOutputTokens": 1024 }
            }
        }),
    );
    assert_eq!(status, 200, "{created}");

    let (status, rejected) = host.workflow(
        "PUT",
        "/api/v1/models/active",
        json!({"provider": "local-cold", "model_id": "local-chat", "apply_to": "typo"}),
    );
    assert_eq!(status, 400, "{rejected}");

    let (status, activated) = host.workflow(
        "PUT",
        "/api/v1/models/active",
        json!({
            "provider": "local-cold",
            "model_id": "local-chat",
            "thinking_level": "off",
            "apply_to": "unconfigured",
        }),
    );
    assert_eq!(status, 200, "{activated}");
    assert_eq!(activated["provider"], "local-cold");
    assert_eq!(activated["model_id"], "local-chat");
    assert_eq!(activated["configured"], true);
    assert_eq!(activated["live_applied"], true);
    assert_eq!(activated["available"], true);

    let persisted_settings: Value =
        serde_json::from_str(&fs::read_to_string(agent.join("settings.json")).unwrap()).unwrap();
    assert_eq!(persisted_settings["defaultProvider"], "local-cold");
    assert_eq!(persisted_settings["defaultModel"], "local-chat");
    assert_eq!(
        persisted_settings["modelThinkingLevels"]["local-cold/local-chat"],
        "off"
    );

    let live = host.rpc("session.model.get", json!({"session_id": session}));
    assert_eq!(live["result"]["model"]["id"], "local-chat", "{live}");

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

    let explicit = restarted.rpc(
        "session.model.set",
        json!({"session_id": session, "provider": "local-cold", "id": "unknown"}),
    );
    assert_eq!(explicit["result"]["model"]["id"], "unknown", "{explicit}");

    let (status, updated_default) = restarted.workflow(
        "PUT",
        "/api/v1/models/active",
        json!({"provider": "local-cold", "model_id": "new-default", "apply_to": "unconfigured"}),
    );
    assert_eq!(status, 200, "{updated_default}");
    assert_eq!(updated_default["model_id"], "new-default");
    assert_eq!(updated_default["live_applied"], false);
    let (status, active) = restarted.workflow("GET", "/api/v1/models/active", Value::Null);
    assert_eq!(status, 200, "{active}");
    assert_eq!(active["model_id"], "new-default");
    let preserved = restarted.rpc("session.model.get", json!({"session_id": session}));
    assert_eq!(preserved["result"]["model"]["id"], "unknown", "{preserved}");

    let (status, legacy) = restarted.workflow(
        "PUT",
        "/api/v1/models/active",
        json!({"provider": "local-cold", "model_id": "local-chat"}),
    );
    assert_eq!(status, 200, "{legacy}");
    assert_eq!(legacy["live_applied"], true);
    let live = restarted.rpc("session.model.get", json!({"session_id": session}));
    assert_eq!(live["result"]["model"]["id"], "local-chat", "{live}");
}

#[test]
fn http_explicit_ephemeral_sessions_never_open_a_journal() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("workspace");
    let agent = fixture.path().join("agent");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&agent).unwrap();
    let mut previous = Value::Null;
    for _ in 0..2 {
        let host =
            Host::start_with_mode(&workspace, &agent, &fixture.path().join("continuity"), true);
        let hello = host.rpc(
            "hello",
            json!({
                "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},
                "client":{"purpose":"daemon-rpc"},
            }),
        );
        assert_eq!(hello["result"]["protocol"], 1, "{hello}");
        let snapshot = host.rpc("foreground.snapshot", json!({}));
        let id = &snapshot["result"]["session_id"];
        assert!(id.is_string(), "{snapshot}");
        assert_ne!(id, &previous);
        previous = id.clone();
        drop(host);
        assert!(!agent.join("http-daemon").exists());
    }
}

#[test]
fn http_secondary_space_rejects_lease_conflict_and_broken_storage_then_reopens() {
    use kiana_session::subagent::result::sha256_hex;
    use kiana_session_core::session_writer_lease::SessionWriterLease;

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let workspace = root.join("workspace");
    let other = root.join("secondary");
    let agent = root.join("agent");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&other).unwrap();
    let file = agent
        .join("http-daemon")
        .join(sha256_hex(other.to_str().unwrap().as_bytes()))
        .join("session.jsonl");
    fs::create_dir_all(&file).unwrap();
    let host = Host::start(&workspace, &agent, &root.join("continuity"));
    let hello = host.rpc(
        "hello",
        json!({
            "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},
            "client":{"purpose":"daemon-rpc"},
        }),
    );
    assert_eq!(hello["result"]["protocol"], 1, "{hello}");
    let (status, space) = host.workflow("POST", "/api/v1/spaces/open", json!({"path": other}));
    assert_eq!(status, 200, "{space}");
    let id = space["space_id"].as_str().unwrap();
    let (status, trusted) = host.workflow(
        "POST",
        &format!("/api/v1/spaces/{id}/trust"),
        json!({"trusted":true}),
    );
    assert_eq!(status, 200, "{trusted}");
    let snapshot = || host.rpc("foreground.snapshot", json!({"space_id":id}));
    let broken = snapshot();
    assert_eq!(broken["error"]["code"], "E_INVALID", "{broken}");
    fs::remove_dir(&file).unwrap();
    let lease = SessionWriterLease::acquire(&file).unwrap();
    let (status, busy) = host.workflow(
        "POST", "/rpc",
        json!({"v": 1, "schema_version": 3, "id": "busy", "method":"foreground.snapshot", "params":{"space_id":id}}),
    );
    assert_eq!(status, 503, "{busy}");
    assert_eq!(busy["error"]["code"], "E_SESSION_BUSY", "{busy}");
    drop(lease);
    let reopened = snapshot();
    assert!(reopened["result"]["session_id"].is_string(), "{reopened}");
    assert!(file.is_file());
}

#[test]
fn http_work_replan_and_unverified_acceptance_require_explicit_bindings() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("workspace");
    let agent = fixture.path().join("agent");
    let continuity = fixture.path().join("continuity");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&agent).unwrap();
    fs::write(
        agent.join("trust.json"),
        serde_json::to_vec(&json!({ (workspace.to_str().unwrap()): true })).unwrap(),
    )
    .unwrap();
    let start = || {
        let host = Host::start(&workspace, &agent, &continuity);
        let hello = host.rpc(
            "hello",
            json!({
                "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},
                "client":{"purpose":"daemon-rpc"},
            }),
        );
        assert_eq!(hello["result"]["protocol"], 1, "{hello}");
        host
    };
    let host = start();
    let (status, created) = host.workflow(
        "POST",
        "/work",
        json!({
            "objective": "Review uploaded evidence", "acceptance_criteria": ["Unit tests pass"]
        }),
    );
    assert_eq!(status, 200, "{created}");
    let work = &created["work"];
    let uid = &work["workUid"];
    let (status, focused) =
        host.workflow("POST", "/work/focus", json!({"work_id": work["workId"]}));
    assert_eq!(status, 200, "{focused}");
    let mutate = |host: &Host, command: &str, key: &str, binding: Value, expected: u16| {
        let (status, listed) = host.workflow("GET", "/work", Value::Null);
        assert_eq!(status, 200, "{listed}");
        let current = &listed["works"][0];
        let mut request = json!({
            "command": command, "work_uid": uid,
            "expected_revision": current["revision"], "expected_owner_epoch": current["ownerEpoch"],
            "idempotency_key": key, "payload": {}
        });
        request
            .as_object_mut()
            .unwrap()
            .extend(binding.as_object().unwrap().clone());
        let (status, response) = host.workflow("POST", "/work/command", request);
        assert_eq!(status, expected, "{command}: {response}");
        if command == "acceptance.accept_unverified" {
            let code = if expected == 400 {
                "E_INVALID_PARAMS"
            } else {
                "E_CONFLICT"
            };
            assert_eq!(response["code"], code, "{response}");
        }
    };
    let acceptance = |host: &Host| {
        host.rpc("acceptance.get", json!({"work_uid": uid}))["result"]["view"]["acceptance_key"]
            .clone()
    };
    mutate(&host, "acceptance.submit", "submit-one", json!({}), 200);
    let inbox = host.rpc("inbox.list", json!({"kind":"acceptance"}));
    let id = &inbox["result"]["items"][0]["id"];
    assert!(id.is_string(), "{inbox}");
    let read = host.rpc(
        "inbox.read",
        json!({"ids":[id],"idempotency_key":"read-first-submission"}),
    );
    assert_eq!(read["result"]["unread_count"], 0, "{read}");
    drop(host);
    let host = start();
    let inbox = host.rpc("inbox.list", json!({"kind":"acceptance"}));
    assert_eq!(inbox["result"]["items"][0]["read"], true, "{inbox}");
    assert_eq!(
        inbox["result"]["items"][0]["acknowledged"], false,
        "{inbox}"
    );
    mutate(
        &host,
        "acceptance.replan",
        "replan",
        json!({"acceptance_key":acceptance(&host)}),
        200,
    );
    let response = host.rpc("plan.frontier", json!({"work_uid": uid}));
    let graph = &response["result"]["view"];
    assert_eq!(graph["graph_rev"], 1, "{response}");
    let attention = host.rpc("inbox.list", json!({"kind":"attention"}));
    assert_eq!(
        attention["result"]["items"][0]["work_uid"], *uid,
        "{attention}"
    );
    mutate(
        &host,
        "plan.approve",
        "stale-plan",
        json!({
            "expected_graph_rev":graph["graph_rev"],"graph_hash":"stale"
        }),
        409,
    );
    mutate(
        &host,
        "plan.approve",
        "approve-plan",
        json!({
            "expected_graph_rev":graph["graph_rev"],"graph_hash":graph["graph_hash"]
        }),
        200,
    );
    let (_, listed) = host.workflow("GET", "/work", Value::Null);
    assert_eq!(
        listed["works"][0]["control"]["plan"], "approved",
        "{listed}"
    );
    mutate(&host, "acceptance.submit", "submit-two", json!({}), 200);
    let second = host.rpc("inbox.list", json!({"kind":"acceptance"}));
    assert_ne!(second["result"]["items"][0]["id"], *id, "{second}");
    assert_eq!(second["result"]["items"][0]["read"], false, "{second}");
    let key = acceptance(&host);
    assert!(key.is_object(), "{key}");
    let (status, before) = host.workflow("GET", "/work", Value::Null);
    assert_eq!(status, 200, "{before}");
    let command = "acceptance.accept_unverified";
    mutate(
        &host,
        command,
        "missing-key",
        json!({"payload":{"confirm":true,"reason_code":"manual_review"}}),
        400,
    );
    mutate(
        &host,
        command,
        "missing-confirm",
        json!({"acceptance_key":key,"payload":{"reason_code":"manual_review"}}),
        400,
    );
    // A submission key is not a host review. The owner checks eligibility before the reason.
    for (id, payload) in [
        ("missing-reason", json!({"confirm":true})),
        (
            "with-reason",
            json!({"confirm":true,"reason_code":"manual_review"}),
        ),
    ] {
        mutate(
            &host,
            command,
            id,
            json!({"acceptance_key":key,"payload":payload}),
            409,
        );
    }
    let (status, listed) = host.workflow("GET", "/work", Value::Null);
    assert_eq!(status, 200, "{listed}");
    let current = &listed["works"][0];
    assert_eq!(current["state"], "submitted", "{listed}");
    assert_eq!(current["revision"], before["works"][0]["revision"]);
    let pending = host.rpc("acceptance.get", json!({"work_uid":uid}));
    let view = &pending["result"]["view"];
    assert_eq!(view["acceptance_key"], key, "{pending}");
    assert_eq!(view["verdict"], Value::Null, "{pending}");
    assert_eq!(view["decider"], Value::Null, "{pending}");
}

#[test]
fn focused_workflow_reopens_at_its_gate_and_cannot_cross_conversations() {
    const DOC: &str = "/api/v1/workflows/controlled";
    const RUN: &str = "/api/v1/workflows/controlled/run";
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("workspace");
    let agent = fixture.path().join("agent");
    let continuity = fixture.path().join("continuity");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&agent).unwrap();
    fs::write(
        agent.join("trust.json"),
        serde_json::to_vec(&json!({ (root.to_str().unwrap()): true })).unwrap(),
    )
    .unwrap();
    let start = || Host::start(&root, &agent, &continuity);
    let host = start();
    let (status,doc)=host.workflow("PUT",DOC,json!({"definition":{
        "id":"controlled","schema_version":1,"entry":"approve",
        "nodes":[{"type":"human_gate","id":"approve","prompt":"Accept the plan?","end":"passed"}]
    }}));
    assert_eq!(status, 200, "{doc}");
    let check = |host: &Host, expected: &str| {
        let deadline = std::time::Instant::now() + TIMEOUT;
        loop {
            let (status, doc) = host.workflow("GET", DOC, Value::Null);
            assert_eq!(status, 200, "{doc}");
            if doc["run"]["status"] == expected {
                return doc["run"].clone();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "expected {expected}: {doc}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let (status, created) = host.workflow(
        "POST",
        "/work",
        json!({"objective":"Plan a release","acceptance_criteria":["Release notes reviewed"]}),
    );
    assert_eq!(status, 200, "{created}");
    let work = &created["work"];
    let focus = json!({"work_id":work["workId"]});
    let (status, focused) = host.workflow("POST", "/work/focus", focus.clone());
    assert_eq!(status, 200, "{focused}");
    let (_, list) = host.workflow("GET", "/work", Value::Null);
    let context = json!({"work_uid":work["workUid"],"expected_revision":list["works"][0]["revision"],"max_budget_usd":1.25});
    assert_eq!(host.workflow("POST", RUN, json!({})).0, 409);
    let (status, started) = host.workflow("POST", RUN, json!({"target":context}));
    assert_eq!(status, 200, "{started}");
    let run = check(&host, "awaiting_human");
    assert_eq!(run["work_uid"], work["workUid"]);
    let id = run["run_id"].as_str().unwrap();
    drop(host);
    let host = start();
    let (status, focused) = host.workflow("POST", "/work/focus", focus);
    assert_eq!(status, 200, "{focused}");
    let restored = check(&host, "awaiting_human");
    assert_eq!(restored["run_id"], id);
    assert_eq!(restored["budget"]["limit_usd"], 1.25);
    assert_eq!(host.workflow("POST", RUN, json!({"target":context})).0, 409);
    assert_eq!(
        host.workflow(
            "POST",
            RUN,
            json!({"action":"approve_gate","expected_run_id":"stale"})
        )
        .0,
        409
    );
    assert_eq!(
        host.workflow(
            "POST",
            RUN,
            json!({"action":"approve_gate","expected_run_id":id,"expected_graph_revision":999})
        )
        .0,
        409
    );
    assert_eq!(host.workflow("POST", "/work/home", json!({})).0, 200);
    assert!(host.workflow("GET", DOC, Value::Null).1["run"].is_null());
    assert_ne!(
        host.workflow(
            "POST",
            RUN,
            json!({"action":"approve_gate","expected_run_id":id})
        )
        .0,
        200
    );
    let (status, focused) = host.workflow("POST", "/work/focus", json!({"work_id":work["workId"]}));
    assert_eq!(status, 200, "{focused}");
    let (status,approved)=host.workflow("POST",RUN,json!({"action":"approve_gate","expected_run_id":id,"expected_graph_revision":run["graph_revision"]}));
    assert_eq!(status, 200, "{approved}");
    let finished = check(&host, "finished");
    assert_eq!(finished["work_uid"], work["workUid"]);
    assert_eq!(finished["run_id"], id);
    assert_eq!(finished["outcome"], "passed");
    // Approval of a workflow node must not accept the separate Work.
    let (_, list) = host.workflow("GET", "/work", Value::Null);
    assert_ne!(list["works"][0]["state"], "accepted");
}

#[test]
fn plan_diff_reads_committed_revisions_and_survives_restart() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().join("workspace");
    let agent = fixture.path().join("agent");
    let continuity = fixture.path().join("continuity");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&agent).unwrap();
    fs::write(
        agent.join("trust.json"),
        serde_json::to_vec(&json!({ (workspace.to_str().unwrap()): true })).unwrap(),
    )
    .unwrap();
    let start = || {
        let host = Host::start(&workspace, &agent, &continuity);
        let hello = host.rpc(
            "hello",
            json!({
                "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},
                "client":{"purpose":"daemon-rpc"},
            }),
        );
        assert_eq!(hello["result"]["protocol"], 1, "{hello}");
        host
    };
    let host = start();
    let (status, created) = host.workflow(
        "POST",
        "/work",
        json!({
            "objective": "Review uploaded evidence", "acceptance_criteria": ["Unit tests pass"]
        }),
    );
    assert_eq!(status, 200, "{created}");
    let work = &created["work"];
    let uid = &work["workUid"];
    let (status, focused) =
        host.workflow("POST", "/work/focus", json!({"work_id": work["workId"]}));
    assert_eq!(status, 200, "{focused}");
    let change =
        |key: &str, steps: Value| {
            let (_, listed) = host.workflow("GET", "/work", Value::Null);
            let header = &listed["works"][0];
            let view = host.rpc("plan.frontier", json!({"work_uid":uid}));
            let graph = &view["result"]["view"];
            let (status, reply) = host.workflow("POST","/work/command",json!({
            "command":"plan.change_goal","work_uid":uid,
            "expected_revision":header["revision"],"expected_owner_epoch":header["ownerEpoch"],
            "expected_graph_rev":graph["graph_rev"],"graph_hash":graph["graph_hash"],
            "idempotency_key":key,"payload":{"confirm":true,"objective":key,"steps":steps}
        }));
            assert_eq!(status, 200, "{reply}");
        };
    let same = json!({"node_id":"same","title":"unchanged"});
    change(
        "plan-one",
        json!([same,{"node_id":"edit","title":"before"},{"node_id":"remove","title":"obsolete"}]),
    );
    change(
        "plan-two",
        json!([same,{"node_id":"edit","title":"after","prerequisites":["same"]},{"node_id":"added","title":"new"}]),
    );
    let result = host.rpc("plan.diff", json!({"work_uid":uid}));
    let diff = &result["result"]["view"];
    assert_eq!(diff["from_revision"], 1, "{result}");
    assert_eq!(diff["to_revision"], 2);
    assert_eq!(diff["added"][0]["node_id"], "added");
    assert_eq!(diff["removed"], json!(["remove"]));
    assert_eq!(diff["changed"].as_array().unwrap().len(), 1);
    assert_eq!(diff["changed"][0]["title"], "after");
    assert_eq!(diff["changed"][0]["prerequisites"], json!(["same"]));
    let etag = &result["result"]["etag"];
    assert!(etag.is_string(), "{result}");
    let mut conditional = host.rpc_stream_with_status(
        "/rpc",
        "plan.diff",
        json!({"work_uid":uid,"etag":etag}),
        304,
    );
    assert!(conditional.fill_buf().unwrap().is_empty());
    let header = host.rpc("work.header", json!({"work_uid":uid}));
    assert_eq!(
        header["result"]["view"]["goal_contract"]["objective"], "plan-two",
        "{header}"
    );
    assert!(header["result"]["view"]["routing"].is_null(), "{header}");
    let missing = host.rpc("plan.diff", json!({"work_uid":uid,"to_revision":7}));
    assert_eq!(missing["error"]["code"], "E_NOT_FOUND", "{missing}");
    let invalid: Value = serde_json::from_reader(host.rpc_stream_with_status(
        "/rpc",
        "plan.diff",
        json!({"work_uid":uid,"from_revision":"1"}),
        400,
    ))
    .unwrap();
    assert_eq!(invalid["error"]["code"], "E_INVALID_PARAMS", "{invalid}");
    drop(host);
    let report = append_projection_events(&agent, &workspace, uid);
    let host = start();
    let header = host.rpc("work.header", json!({"work_uid":uid}));
    assert_eq!(
        header["result"]["view"]["routing"]["strategy"], "PmWorkers",
        "{header}"
    );
    let compiled = host.rpc("compile.report", json!({"work_uid":uid,"run_id":"r1"}));
    assert_eq!(compiled["result"]["view"], report, "{compiled}");
    let latest = host.rpc("compile.report", json!({"work_uid":uid,"run_id":"@latest"}));
    assert_eq!(latest["result"]["view"], report, "{latest}");
    let absent = host.rpc("compile.report", json!({"work_uid":uid,"run_id":"r2"}));
    assert_eq!(absent["error"]["code"], "E_NOT_FOUND", "{absent}");
    let reopened = host.rpc(
        "plan.diff",
        json!({"work_uid":uid,"from_revision":1,"to_revision":2}),
    );
    assert_eq!(&reopened["result"]["view"], diff, "{reopened}");
    let reverse = host.rpc(
        "plan.diff",
        json!({"work_uid":uid,"from_revision":2,"to_revision":1}),
    );
    assert_eq!(reverse["result"]["view"]["removed"], json!(["added"]));
}

/// Simulate events persisted by a delegation and a compilation while the
/// client is disconnected. Mismatched identities must never shadow the owner.
fn append_projection_events(agent: &Path, workspace: &Path, uid: &Value) -> Value {
    use kiana_session::workspace_home::WorkspaceHome;
    let workspace = workspace.canonicalize().unwrap();
    let workspace_home = WorkspaceHome::prepare(&agent.join("http-daemon"), &workspace).unwrap();
    let mut session = workspace_home.open(workspace.to_str().unwrap()).unwrap();
    let owner = session.get_session_id().to_owned();
    let report = json!({
        "work_uid":uid, "run_id":"r1", "strategy":"C1",
        "cached_input_tokens":350, "uncached_input_tokens":61, "thinking_reserve":100,
        "concord":{"fresh":1,"patched":0,"suppressed":0},
        "invalidation_counts":{"checked":1,"invalidated":0}, "items":[],
        "attestation_ref":"digest"
    });
    for (sid, route) in [
        (owner.as_str(), "project_governance"),
        ("other", "direct_worker"),
    ] {
        session
            .append_custom_entry(
                "kiana.work.engagement_route",
                Some(json!({
                    "sessionId":sid,"workUid":uid,"event":"planned","effectiveRoute":route
                })),
            )
            .unwrap();
        session
            .append_custom_entry(
                "kiana.work.compile",
                Some(json!({
                    "sessionId":sid, "workUid":uid, "runId":"r1", "report":report
                })),
            )
            .unwrap();
    }
    session
        .append_custom_entry(
            "kiana.work.compile",
            Some(json!({
                "sessionId":owner,"workUid":uid,"runId":"r2","report":report
            })),
        )
        .unwrap();
    report
}
