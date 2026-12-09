use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use kiana_server::EventFeed;
use kiana_server::daemon::{DaemonConfig, DaemonServer, bind_daemon};
use kiana_server::dual_client_fixture::DualClientFixture;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::net::TcpListener;

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Endpoint<'a> {
    server: &'a DaemonServer,
    address: SocketAddr,
}

impl Endpoint<'_> {
    fn connect(&self) -> DuplexStream {
        let (client, stream) = duplex(128 * 1024);
        let server = self.server.clone();
        let address = self.address;
        tokio::spawn(async move { server.serve_test_connection_io(stream, address).await });
        client
    }
}

impl std::fmt::Display for Endpoint<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.address.fmt(formatter)
    }
}

async fn rpc(
    address: &Endpoint<'_>,
    token: &str,
    role: &str,
    method: &str,
    params: &Value,
) -> Value {
    let id = format!("{role}-{method}");
    let body = kiana_json::stringify(&json!({
        "v": 1, "schema_version": 3, "id": id, "method": method, "params": params,
    }));
    let mut stream = address.connect();
    stream.write_all(format!(
        "POST /rpc HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ).as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200 "), "{response}");
    let frame = kiana_json::parse(body).unwrap();
    assert_eq!(frame["v"], 1);
    assert_eq!(frame["id"], id);
    frame
}

#[tokio::test]
async fn dual_client_focus_approval_and_acceptance_over_http() {
    let dir = Workspace(std::env::temp_dir().join(format!("kiana-dual-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&dir.0).unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::time::timeout(Duration::from_secs(30), async {
                let fixture = DualClientFixture::start_in_memory(&dir.0, 4).await.unwrap();
                let authority = fixture.data["endpoint"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("http://")
                    .unwrap()
                    .strip_suffix("/rpc")
                    .unwrap();
                let endpoint = Endpoint { server: fixture.injected_server().unwrap(), address: authority.parse().unwrap() };
                let address = &endpoint;
                let roles = ["tui", "desktop"];
                let tokens = roles.map(|role| fixture.data["tokens"][role].as_str().unwrap());
                assert_ne!(tokens[0], tokens[1]);
                let hello = |role, token| {
                    json!({
                        "protocol": {"min": 1, "max": 1},
                        "protocol_schema": {"min": 3, "max": 3},
                        "client": {"purpose": role},
                        "token": token,
                    })
                };
                let tui_hello = hello(roles[0], tokens[0]);
                let desktop_hello = hello(roles[1], tokens[1]);
                let (tui, desktop) = tokio::join!(
                    rpc(address, tokens[0], roles[0], "hello", &tui_hello),
                    rpc(address, tokens[1], roles[1], "hello", &desktop_hello),
                );
                assert_eq!(tui["result"]["identity"]["purpose"], "tui");
                assert_eq!(desktop["result"]["identity"]["purpose"], "desktop");
                assert_ne!(
                    tui["result"]["identity"]["client_id"],
                    desktop["result"]["identity"]["client_id"]
                );
                let snapshot = rpc(
                    address,
                    tokens[1],
                    roles[1],
                    "foreground.snapshot",
                    &json!({}),
                )
                .await;
                let id = &fixture.data["rounds"][3]["approval.decide"][0]["approval_id"];
                assert!(
                    snapshot["result"]["approvals"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|item| &item["binding"]["approval_id"] == id)
                );
                let detail = rpc(
                    address,
                    tokens[1],
                    roles[1],
                    "detail.read",
                    &json!({"kind":"approval", "id":id}),
                )
                .await;
                let review = &detail["result"]["view"]["data"];
                assert_eq!(review["payload"]["truncated"], false, "{review}");
                assert!(review["args"].is_object());
                assert!(
                    review["actions"]
                        .as_array()
                        .unwrap()
                        .contains(&json!("allow_once"))
                );
                let mut wrong_scope = review["decision_scope"].clone();
                wrong_scope["resource_scope"] = json!(["unrelated-resource"]);
                let conflict = rpc(address, tokens[1], roles[1], "approval.decide",
                    &json!({"approval_id": id, "decision_seq": review["decision_seq"], "decision":"allow_once", "scope":wrong_scope})).await;
                assert_eq!(conflict["error"]["code"], "E_CONFLICT");
                let allow = rpc(address, tokens[1], roles[1], "approval.decide",
                    &json!({"approval_id": id, "decision_seq": review["decision_seq"], "decision":"allow_once", "scope":review["decision_scope"]})).await;
                assert_eq!(allow["result"]["status"], "ApprovedPendingExecution", "{allow}");
                let refreshed = rpc(address, tokens[1], roles[1], "foreground.snapshot", &json!({})).await;
                assert!(!refreshed["result"]["approvals"].as_array().unwrap().iter().any(|item| &item["binding"]["approval_id"] == id));
                let unavailable = rpc(address, tokens[1], roles[1], "work.command", &json!({
                    "command":"run.pause", "work_uid":"missing", "payload":{}, "idempotency_key":"pause"
                })).await;
                assert_eq!(unavailable["error"]["code"], "E_NOT_FOUND");
                let audit = rpc(
                    address,
                    tokens[0],
                    roles[0],
                    "detail.read",
                    &json!({
                        "kind": "audit",
                        "id": fixture.data["rounds"][0]["focus.use"][0]["work_uid"],
                    }),
                )
                .await;
                assert_eq!(audit["result"]["view"]["kind"], "audit", "{audit}");
                assert_eq!(
                    audit["result"]["view"]["data"]["ephemeral"], true,
                    "{audit}"
                );

                for cases in &fixture.data["rounds"].as_array().unwrap()[..3] {
                    for method in ["focus.use", "approval.decide", "work.command"] {
                        let (tui, desktop) = tokio::join!(
                            rpc(address, tokens[0], roles[0], method, &cases[method][0]),
                            rpc(address, tokens[1], roles[1], method, &cases[method][1]),
                        );
                        let (winner, success, conflict) = if tui.get("result").is_some() {
                            (0, tui, desktop)
                        } else {
                            (1, desktop, tui)
                        };
                        assert!(success.get("result").is_some(), "{success}");
                        assert_eq!(
                            conflict["error"]["code"], "E_CONFLICT",
                            "{method}: {conflict}"
                        );
                        if method == "focus.use" {
                            let release = rpc(
                                address,
                                tokens[winner],
                                roles[winner],
                                "focus.release",
                                &json!({"expected_focus_epoch": success["result"]["focus_epoch"]}),
                            )
                            .await;
                            assert_eq!(release["result"]["released"], true, "{release}");
                        }
                    }
                }
                fixture.stop().await.unwrap();
            })
            .await
            .unwrap();
        })
        .await;
}

#[tokio::test]
async fn non_loopback_bind_and_prebound_listener_are_refused() {
    for address in ["0.0.0.0:0", "[::]:0"] {
        let config = DaemonConfig {
            bind_addr: address.parse::<SocketAddr>().unwrap(),
            ..Default::default()
        };
        assert_eq!(
            bind_daemon(EventFeed::new(), config)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
    let listener = match TcpListener::bind("0.0.0.0:0").await {
        Ok(listener) => listener,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            eprintln!("could not create a prebound listener in this environment: {error}");
            return;
        }
        Err(error) => panic!("could not bind test listener: {error}"),
    };
    let server = DaemonServer::new(EventFeed::new(), DaemonConfig::default());
    assert_eq!(
        server.serve(listener).await.unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[tokio::test]
async fn live_acceptance_close_or_reconcile_enforces_cas_and_validation() {
    use std::sync::Arc;

    use kiana_config::auth::storage::AuthStorage;
    use kiana_config::models::runtime::{
        CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption,
    };
    use kiana_config::settings::SettingsManager;
    use kiana_server::daemon::DaemonControlOptions;
    use kiana_server::v3_control::{LiveAdapter, traits::SystemClock};
    use kiana_session::continuity::ContinuityOptions;
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session::subagent::{
        work::{
            RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkMode,
            WorkRecovery, WorkRequest,
        },
        work_store::{WorkLifecycle as StoredLifecycle, WorkRecord},
    };
    use kiana_session_core::session_manager::SessionManager;

    async fn rpc_cookie(
        address: &Endpoint<'_>,
        client_id: &str,
        cookie: &str,
        id: &str,
        method: &str,
        params: &Value,
    ) -> Value {
        let body = kiana_json::stringify(&json!({
            "v": 1, "schema_version": 3, "id": id, "method": method, "params": params,
        }));
        let mut stream = address.connect();
        stream.write_all(format!(
            "POST /rpc HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Kiana-Client: {client_id}\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ).as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        assert!(
            head.starts_with("HTTP/1.1 200 ")
                || head.starts_with("HTTP/1.1 400 ")
                || head.starts_with("HTTP/1.1 409 "),
            "{response}"
        );
        let frame = kiana_json::parse(body).unwrap();
        assert_eq!(frame["v"], 1);
        assert_eq!(frame["id"], id);
        frame
    }

    let dir =
        Workspace(std::env::temp_dir().join(format!("kiana-reconcile-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&dir.0).unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            tokio::time::timeout(Duration::from_secs(30), async {
                let cwd = dir.0.to_str().unwrap();
                let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
                    credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
                    models_path: ModelsPathOption::Disabled,
                    allow_model_network: false,
                    refresh_on_create: Some(false),
                    ..Default::default()
                })
                .await
                .unwrap();
                let mut continuity = ContinuityOptions::new(dir.0.join("state"));
                continuity.checkpoints = false;
                continuity.background = false;
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_owned()),
                    agent_dir: Some(dir.0.join("agent").to_string_lossy().into_owned()),
                    model_runtime: Some(model_runtime),
                    session_manager: Some(SessionManager::create(cwd, Some(cwd), None).unwrap()),
                    settings_manager: Some(SettingsManager::in_memory(Default::default())),
                    continuity: Some(continuity),
                    memory_enabled_override: Some(false),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                let store = session.durable_work_store().unwrap();

                let mut frozen_works = Vec::new();
                for index in 0..3 {
                    let work = session
                        .create_work(format!("Frozen work {index}"), Vec::new())
                        .await
                        .unwrap();
                    let run_id = RunId::new(format!("frozen-run-{index}"));
                    store
                        .begin_run(WorkRecord::new(
                            WorkRequest {
                                protocol: WORK_PROTOCOL_VERSION,
                                work_id: work.work_id,
                                run_id,
                                plan_id: None,
                                profile: "general-purpose".into(),
                                prompt: "Frozen run".into(),
                                mode: WorkMode::Task,
                                approval: WorkApproval::Headless,
                                recovery: WorkRecovery::Fail,
                                acceptance_policy: WorkAcceptancePolicy::ReportOnly,
                                acceptance_criteria: Vec::new(),
                                workdir: None,
                                isolation: None,
                                depth: 1,
                                max_turns: None,
                                token_budget: None,
                                timeout_seconds: None,
                                max_calls: None,
                                read_only: true,
                                resumable: false,
                                profile_hash: None,
                            },
                            session.session_id(),
                            None,
                            None,
                            100 + index,
                        ))
                        .await
                        .unwrap();
                    let updated = store
                        .set_work_state(
                            &session.session_id(),
                            work.work_id,
                            &[],
                            StoredLifecycle::NeedsManualReconciliation,
                        )
                        .await
                        .unwrap();
                    frozen_works.push(updated);
                }

                let daemon = DaemonServer::new(EventFeed::new(), DaemonConfig::default())
                    .with_live_control(
                        DaemonControlOptions {
                            serve_control: true,
                            ..Default::default()
                        },
                        Arc::new(SystemClock),
                        LiveAdapter::new(session.clone()),
                    );
                let pairing_code = daemon.pairing_code().unwrap();
                let address = Endpoint { server: &daemon, address: ([127, 0, 0, 1], 30001).into() };

                let pair_body = kiana_json::stringify(&json!({"code": pairing_code}));
                let mut pair_stream = address.connect();
                pair_stream
                    .write_all(
                        format!(
                            "POST /pair HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{pair_body}",
                            pair_body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let mut pair_response = String::new();
                pair_stream.read_to_string(&mut pair_response).await.unwrap();
                let (pair_head, pair_body_text) = pair_response.split_once("\r\n\r\n").unwrap();
                assert!(pair_head.starts_with("HTTP/1.1 200 "), "{pair_response}");
                let client_id = kiana_json::parse(pair_body_text).unwrap()["result"]["client_id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                let cookie = pair_head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("set-cookie")
                            .then(|| value.trim().split(';').next().unwrap().to_owned())
                    })
                    .expect("pair response must set session cookie");

                let hello = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-hello",
                    "hello",
                    &json!({
                        "protocol": {"min": 1, "max": 1},
                        "protocol_schema": {"min": 3, "max": 3},
                        "client": {"purpose": "desktop"},
                    }),
                )
                .await;
                assert!(hello.get("result").is_some(), "{hello}");

                let mut keys = Vec::new();
                for (idx, work) in frozen_works.iter().enumerate() {
                    let acc = rpc_cookie(
                        &address,
                        &client_id,
                        &cookie,
                        &format!("acc-get-{idx}"),
                        "acceptance.get",
                        &json!({"work_uid": work.work_uid}),
                    )
                    .await;
                    assert_eq!(
                        acc["result"]["view"]["gate_outcome"],
                        "NeedsManualReconciliation",
                        "{acc}"
                    );
                    assert!(
                        acc["result"]["view"]["acceptance_key"].is_object(),
                        "frozen work must expose authoritative acceptance_key: {acc}"
                    );
                    keys.push(acc["result"]["view"]["acceptance_key"].clone());
                }

                // 缺少 confirm / 空证据 / 空白 reason / 过期 revision 必须全部被拒绝。
                let missing_confirm = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-no-confirm",
                    "work.command",
                    &json!({
                        "work_uid": frozen_works[0].work_uid,
                        "command": "acceptance.close_or_reconcile",
                        "expected_revision": frozen_works[0].revision,
                        "expected_owner_epoch": frozen_works[0].owner_epoch,
                        "acceptance_key": keys[0],
                        "payload": {"confirm": false, "outcome": "abandon", "detail": {"reason": "operator confirmed"}},
                        "idempotency_key": "reconcile-no-confirm",
                    }),
                )
                .await;
                assert_eq!(missing_confirm["error"]["code"], "E_INVALID_PARAMS", "{missing_confirm}");

                let empty_evidence = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-empty-evidence",
                    "work.command",
                    &json!({
                        "work_uid": frozen_works[0].work_uid,
                        "command": "acceptance.close_or_reconcile",
                        "expected_revision": frozen_works[0].revision,
                        "expected_owner_epoch": frozen_works[0].owner_epoch,
                        "acceptance_key": keys[0],
                        "payload": {"confirm": true, "outcome": "mark_executed", "detail": {"evidence": []}},
                        "idempotency_key": "reconcile-empty-evidence",
                    }),
                )
                .await;
                assert_eq!(empty_evidence["error"]["code"], "E_INVALID_PARAMS", "{empty_evidence}");

                let blank_reason = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-blank-reason",
                    "work.command",
                    &json!({
                        "work_uid": frozen_works[0].work_uid,
                        "command": "acceptance.close_or_reconcile",
                        "expected_revision": frozen_works[0].revision,
                        "expected_owner_epoch": frozen_works[0].owner_epoch,
                        "acceptance_key": keys[0],
                        "payload": {"confirm": true, "outcome": "abandon", "detail": {"reason": "   "}},
                        "idempotency_key": "reconcile-blank-reason",
                    }),
                )
                .await;
                assert_eq!(blank_reason["error"]["code"], "E_INVALID_PARAMS", "{blank_reason}");

                let stale_rev = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-stale-rev",
                    "work.command",
                    &json!({
                        "work_uid": frozen_works[0].work_uid,
                        "command": "acceptance.close_or_reconcile",
                        "expected_revision": frozen_works[0].revision.saturating_add(99),
                        "expected_owner_epoch": frozen_works[0].owner_epoch,
                        "acceptance_key": keys[0],
                        "payload": {"confirm": true, "outcome": "abandon", "detail": {"reason": "operator confirmed"}},
                        "idempotency_key": "reconcile-stale-rev",
                    }),
                )
                .await;
                assert_eq!(stale_rev["error"]["code"], "E_CONFLICT", "{stale_rev}");

                // 1) MarkExecuted
                let executed = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-exec",
                    "work.command",
                    &json!({
                        "work_uid": frozen_works[0].work_uid,
                        "command": "acceptance.close_or_reconcile",
                        "expected_revision": frozen_works[0].revision,
                        "expected_owner_epoch": frozen_works[0].owner_epoch,
                        "acceptance_key": keys[0],
                        "payload": {
                            "confirm": true,
                            "outcome": "mark_executed",
                            "detail": {
                                "evidence": [{"source": "execution", "record_digest": "a".repeat(64)}],
                            },
                        },
                        "idempotency_key": "reconcile-exec",
                    }),
                )
                .await;
                assert_eq!(executed["result"]["closed"], false, "{executed}");

                // 2) MarkNotExecutedAndRetry
                let retried = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-retry",
                    "work.command",
                    &json!({
                        "work_uid": frozen_works[1].work_uid,
                        "command": "acceptance.close_or_reconcile",
                        "expected_revision": frozen_works[1].revision,
                        "expected_owner_epoch": frozen_works[1].owner_epoch,
                        "acceptance_key": keys[1],
                        "payload": {
                            "confirm": true,
                            "outcome": "mark_not_executed_and_retry",
                            "detail": {"reason": "confirmed side effect did not run"},
                        },
                        "idempotency_key": "reconcile-retry",
                    }),
                )
                .await;
                assert_eq!(retried["result"]["closed"], false, "{retried}");

                // 3) Abandon
                let abandoned = rpc_cookie(
                    &address,
                    &client_id,
                    &cookie,
                    "reconcile-abandon",
                    "work.command",
                    &json!({
                        "work_uid": frozen_works[2].work_uid,
                        "command": "acceptance.close_or_reconcile",
                        "expected_revision": frozen_works[2].revision,
                        "expected_owner_epoch": frozen_works[2].owner_epoch,
                        "acceptance_key": keys[2],
                        "payload": {
                            "confirm": true,
                            "outcome": "abandon",
                            "detail": {"reason": "no longer needed"},
                        },
                        "idempotency_key": "reconcile-abandon",
                    }),
                )
                .await;
                assert_eq!(abandoned["result"]["closed"], true, "{abandoned}");

                session.dispose();
            })
            .await
            .unwrap();
        })
        .await;
}
