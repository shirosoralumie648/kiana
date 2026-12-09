use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kiana_server::{
    EventFeed,
    daemon::{DaemonConfig, DaemonControlOptions, DaemonServer, bind_daemon},
    v3_control::{LiveAdapter, traits::Clock},
};
use kiana_session::work_d0::Digest;
use kiana_session_core::work_protocol::framing::MAX_LINE_BYTES;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex},
    net::TcpListener,
};

#[derive(Default)]
struct FakeClock(AtomicU64);

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct TestDaemon {
    server: DaemonServer,
    address: SocketAddr,
}

impl TestDaemon {
    fn start(server: DaemonServer) -> Self {
        Self {
            server,
            address: SocketAddr::from(([127, 0, 0, 1], 8123)),
        }
    }

    fn socket(&self) -> BufReader<DuplexStream> {
        let (client, stream) = duplex(64 * 1024);
        let address = self.address;
        let server = self.server.clone();
        tokio::spawn(async move {
            let _ = server.serve_test_connection_io(stream, address).await;
        });
        BufReader::new(client)
    }

    async fn pair(&self, code: &str) -> Reply {
        exchange(
            &mut self.socket(),
            self.address,
            "POST",
            "/pair",
            &format!(
                "Origin: http://{}\r\nContent-Type: application/json\r\n",
                self.address
            ),
            &bytes(json!({"code":code})),
        )
        .await
    }

    async fn credentials(&self) -> Credentials {
        let code = self.server.pairing_code().unwrap();
        let paired = self.pair(&code).await;
        assert_eq!(paired.status, 200, "{}", paired.text());
        let cookie = paired.header("set-cookie").unwrap();
        assert!(cookie.starts_with(&format!("kiana_session_{}=", self.address.port())));
        assert!(cookie.ends_with("; HttpOnly; SameSite=Strict; Path=/"));
        Credentials {
            cookie: cookie.split(';').next().unwrap().into(),
            client_id: paired.json()["result"]["client_id"]
                .as_str()
                .unwrap()
                .into(),
        }
    }

    async fn rpc(&self, auth: &Credentials, body: Value) -> Reply {
        exchange(
            &mut self.socket(),
            self.address,
            "POST",
            "/rpc",
            &auth.headers(self.address, "application/json"),
            &bytes(body),
        )
        .await
    }
}

struct Credentials {
    cookie: String,
    client_id: String,
}

impl Credentials {
    fn headers(&self, address: SocketAddr, content_type: &str) -> String {
        format!(
            "Origin: http://{address}\r\nX-Kiana-Client: {}\r\nCookie: {}\r\nContent-Type: {content_type}\r\n",
            self.client_id, self.cookie
        )
    }
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

async fn exchange(
    socket: &mut BufReader<DuplexStream>,
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &str,
    body: &[u8],
) -> Reply {
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\n\r\n",
        body.len()
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    socket.write_all(body).await.unwrap();
    socket.flush().await.unwrap();
    let mut line = String::new();
    socket.read_line(&mut line).await.unwrap();
    let status = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_else(|| panic!("{line:?}"))
        .parse()
        .unwrap();
    let mut reply = Reply {
        status,
        headers: Vec::new(),
        body: Vec::new(),
    };
    loop {
        line.clear();
        assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        let (key, value) = line.split_once(':').unwrap();
        reply.headers.push((key.into(), value.trim().into()));
    }
    if let Some(content_length) = reply.header("content-length") {
        reply.body.resize(content_length.parse().unwrap(), 0);
        socket.read_exact(&mut reply.body).await.unwrap();
    } else if reply.header("transfer-encoding") == Some("chunked") {
        // The initial SSE frame is deterministic; drop the socket when the caller is done.
        line.clear();
        socket.read_line(&mut line).await.unwrap();
        reply
            .body
            .resize(usize::from_str_radix(line.trim(), 16).unwrap(), 0);
        socket.read_exact(&mut reply.body).await.unwrap();
        let mut crlf = [0; 2];
        socket.read_exact(&mut crlf).await.unwrap();
        assert_eq!(&crlf, b"\r\n");
    }
    assert_ne!(reply.header("access-control-allow-origin"), Some("*"));
    reply
}

fn bytes(frame: Value) -> Vec<u8> {
    kiana_json::js_object::stringify(&frame).into_bytes()
}

fn frame(method: &str, params: Value) -> Value {
    json!({"v":1,"schema_version":3,"id":"http","method":method,"params":params})
}

fn hello() -> Value {
    frame(
        "hello",
        json!({
            "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"daemon-rpc"}
        }),
    )
}

#[tokio::test]
async fn http_status_matrix_drains_oversized_body_and_keeps_socket_reusable() {
    let clock = Arc::new(FakeClock::default());
    let server = DaemonServer::new(EventFeed::new(), DaemonConfig::default())
        .with_control_options(DaemonControlOptions::default(), clock);
    let daemon = TestDaemon::start(server);
    let auth = daemon.credentials().await;
    let headers = auth.headers(daemon.address, "application/json");
    let mut socket = daemon.socket();
    let body = bytes(hello());
    for invalid in [
        b"{".as_slice(),
        br#"{"v":1}"#,
        br#"{"v":2,"schema_version":3}"#,
    ] {
        let response = exchange(
            &mut socket,
            daemon.address,
            "POST",
            "/rpc",
            &headers,
            invalid,
        )
        .await;
        assert_eq!(response.status, 400);
    }
    let wrong_type = exchange(
        &mut daemon.socket(),
        daemon.address,
        "POST",
        "/rpc",
        &auth.headers(daemon.address, "text/plain"),
        &body,
    )
    .await;
    assert_eq!(wrong_type.status, 415);
    let mut errors = Vec::new();
    for invalid in [
        headers.replace(&format!("http://{}", daemon.address), "http://evil.example"),
        headers.replace(&auth.cookie, "invalid"),
        headers.replace(&format!("X-Kiana-Client: {}\r\n", auth.client_id), ""),
    ] {
        let response = exchange(
            &mut daemon.socket(),
            daemon.address,
            "POST",
            "/rpc",
            &invalid,
            &body,
        )
        .await;
        assert_eq!(response.status, 403);
        assert_eq!(response.json()["error"]["code"], "E_TOKEN_INVALID");
        errors.push(response.body);
    }
    assert!(errors.windows(2).all(|pair| pair[0] == pair[1]));
    let oversize = vec![b' '; MAX_LINE_BYTES + 1];
    assert_eq!(
        exchange(
            &mut socket,
            daemon.address,
            "POST",
            "/rpc",
            &headers,
            &oversize
        )
        .await
        .status,
        413
    );
    let ready = exchange(&mut socket, daemon.address, "POST", "/rpc", &headers, &body).await;
    assert_eq!(ready.status, 200, "{}", ready.text());
    assert_eq!(ready.json()["result"]["capabilities"], json!(["read"]));
    for _ in 0..4 {
        assert_eq!(
            daemon.rpc(&auth, hello()).await.json()["error"]["code"],
            "E_ALREADY_INITIALIZED"
        );
    }
    assert_eq!(daemon.rpc(&auth, hello()).await.status, 429);
    let read_only = daemon
        .rpc(
            &auth,
            frame(
                "focus.use",
                json!({"work_uid":"missing","expected_focus_epoch":0}),
            ),
        )
        .await;
    assert_eq!(read_only.json()["error"]["code"], "E_CAPABILITY_DENIED");
}

#[tokio::test]
async fn pairing_ttl_one_time_rate_limit_and_control_capability() {
    let clock = Arc::new(FakeClock::default());
    let mut options = DaemonControlOptions::default();
    assert!(options.apply_flag("--serve-control"));
    let server = DaemonServer::new(EventFeed::new(), DaemonConfig::default())
        .with_control_options(options, clock.clone());
    let daemon = TestDaemon::start(server);
    let expired = daemon.server.pairing_code().unwrap();
    clock.0.store(60_000, Ordering::SeqCst);
    assert_eq!(daemon.pair(&expired).await.status, 403);
    assert!(daemon.server.pairing_code().is_none());
    let code = daemon.server.renew_pairing_code().unwrap();
    let auth = daemon.credentials().await;
    for _ in 0..3 {
        assert_eq!(daemon.pair(&code).await.status, 403);
    }
    assert_eq!(daemon.pair(&code).await.status, 429);
    let ready = daemon.rpc(&auth, hello()).await;
    assert_eq!(
        ready.json()["result"]["capabilities"],
        json!(["read", "control"])
    );
    clock.0.store(960_000, Ordering::SeqCst);
    let expired = daemon.rpc(&auth, frame("auth.status", json!({}))).await;
    assert_eq!(expired.status, 403);
}

#[tokio::test]
async fn endpoint_reports_local_writer_unavailable_and_rejects_wildcard_listener() {
    let server = DaemonServer::new(EventFeed::new(), DaemonConfig::default());
    let local = tokio::task::LocalSet::new();
    let server = local
        .run_until(async {
            server.with_live_control(
                DaemonControlOptions {
                    serve_control: true,
                    ..Default::default()
                },
                Arc::new(FakeClock::default()),
                LiveAdapter::dynamic(|| None),
            )
        })
        .await;
    drop(local);
    let daemon = TestDaemon::start(server);
    let auth = daemon.credentials().await;
    let busy = daemon.rpc(&auth, hello()).await;
    assert_eq!(busy.status, 503);
    assert_eq!(busy.json()["error"]["data"]["retry_after_ms"], 250);
    let config = DaemonConfig {
        bind_addr: "0.0.0.0:0".parse().unwrap(),
        ..Default::default()
    };
    assert!(bind_daemon(EventFeed::new(), config).await.is_err());
    match TcpListener::bind("0.0.0.0:0").await {
        Ok(external) => assert!(daemon.server.clone().serve(external).await.is_err()),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            assert_ne!(
                std::env::var("KIANA_TEST_REQUIRE_DAEMON_SOCKET").as_deref(),
                Ok("1")
            );
            eprintln!("kernel pre-bound wildcard listener check unavailable: {error}");
        }
        Err(error) => panic!("{error}"),
    }
}

#[tokio::test]
async fn daemon_get_golden_sha256_and_no_cors_wildcard() {
    let config = DaemonConfig {
        auth_token: Some("legacy".into()),
        ..Default::default()
    };
    let daemon = TestDaemon::start(DaemonServer::new(EventFeed::new(), config));
    for (path, header, status, hash) in [
        (
            "/healthz",
            "",
            200,
            "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df",
        ),
        (
            "/events/latest",
            "",
            401,
            "e9d83f01c9aff03af6380e341aad90a5547d378ef54582383c6c9a35c53181af",
        ),
        (
            "/events/latest?token=legacy",
            "",
            401,
            "e9d83f01c9aff03af6380e341aad90a5547d378ef54582383c6c9a35c53181af",
        ),
        (
            "/rpc",
            "Authorization: Bearer legacy\r\n",
            404,
            "907ba78b4545338d3539683e63ecb51cf51c10adc9dabd86e92bd52339f298b9",
        ),
    ] {
        let answer = exchange(
            &mut daemon.socket(),
            daemon.address,
            "GET",
            path,
            header,
            &[],
        )
        .await;
        assert_eq!(answer.status, status);
        assert_eq!(
            Digest::from_bytes(&answer.body).as_str(),
            hash,
            "{}",
            answer.text()
        );
    }
    let answer = exchange(
        &mut daemon.socket(),
        daemon.address,
        "GET",
        "/events",
        "Authorization: Bearer legacy\r\n",
        &[],
    )
    .await;
    assert_eq!(answer.status, 200);
    assert_eq!(
        answer.text(),
        "id: 0\nevent: server.connected\ndata: {\"seq\":0,\"type\":\"server.connected\",\"data\":{\"heartbeatIntervalSeconds\":15}}\n\n"
    );
}

#[tokio::test]
async fn authenticated_event_ticket_is_scoped_and_single_use() {
    let config = DaemonConfig {
        auth_token: Some("bearer-token".into()),
        ..Default::default()
    };
    let daemon = TestDaemon::start(DaemonServer::new(EventFeed::new(), config));
    let origin = "Origin: tauri://localhost\r\n";
    let unauthorized = exchange(
        &mut daemon.socket(),
        daemon.address,
        "POST",
        "/events/ticket",
        origin,
        &[],
    )
    .await;
    assert_eq!(unauthorized.status, 401);
    let issued = exchange(
        &mut daemon.socket(),
        daemon.address,
        "POST",
        "/events/ticket",
        "Origin: tauri://localhost\r\nAuthorization: Bearer bearer-token\r\n",
        &[],
    )
    .await;
    assert_eq!(issued.status, 200);
    assert_eq!(issued.header("cache-control"), Some("no-store"));
    let issue = issued.json();
    assert_eq!(issue["expires_in_seconds"], 30);
    let ticket = issue["ticket"].as_str().unwrap();
    for (path, headers) in [
        (format!("/events/latest?ticket={ticket}"), origin),
        (
            format!("/events?ticket={ticket}"),
            "Origin: https://tauri.localhost\r\n",
        ),
    ] {
        let forbidden = exchange(
            &mut daemon.socket(),
            daemon.address,
            "GET",
            &path,
            headers,
            &[],
        )
        .await;
        assert_eq!(forbidden.status, 401);
    }
    let path = format!("/events?ticket={ticket}");
    let opened = exchange(
        &mut daemon.socket(),
        daemon.address,
        "GET",
        &path,
        origin,
        &[],
    )
    .await;
    assert_eq!(opened.status, 200);
    assert!(opened.text().contains("server.connected"));
    let replayed = exchange(
        &mut daemon.socket(),
        daemon.address,
        "GET",
        &path,
        origin,
        &[],
    )
    .await;
    assert_eq!(replayed.status, 401);

    let local_issue = exchange(
        &mut daemon.socket(),
        daemon.address,
        "POST",
        "/events/ticket",
        &format!(
            "Origin: http://{}\r\nAuthorization: Bearer bearer-token\r\n",
            daemon.address
        ),
        &[],
    )
    .await;
    assert_eq!(local_issue.status, 200);
    let local_issue = local_issue.json();
    let local_ticket = local_issue["ticket"].as_str().unwrap();
    let local_events = exchange(
        &mut daemon.socket(),
        daemon.address,
        "GET",
        &format!("/events?ticket={local_ticket}"),
        "",
        &[],
    )
    .await;
    assert_eq!(local_events.status, 200);
}

#[tokio::test]
async fn request_limits_are_enforced_per_source_and_authenticated_client() {
    let source = TestDaemon::start(DaemonServer::new(
        EventFeed::new(),
        DaemonConfig {
            requests_per_source_per_minute: 1,
            ..Default::default()
        },
    ));
    for expected in [200, 429] {
        let reply = exchange(
            &mut source.socket(),
            source.address,
            "GET",
            "/healthz",
            "",
            &[],
        )
        .await;
        assert_eq!(reply.status, expected);
    }

    let control = TestDaemon::start(
        DaemonServer::new(
            EventFeed::new(),
            DaemonConfig {
                requests_per_client_per_minute: 1,
                ..Default::default()
            },
        )
        .with_control_options(
            DaemonControlOptions::default(),
            Arc::new(FakeClock::default()),
        ),
    );
    let auth = control.credentials().await;
    assert_eq!(control.rpc(&auth, hello()).await.status, 200);
    assert_eq!(
        control
            .rpc(&auth, frame("auth.status", json!({})))
            .await
            .status,
        429
    );
}

#[tokio::test]
async fn complete_headers_and_body_have_deadlines() {
    let daemon = TestDaemon::start(DaemonServer::new(
        EventFeed::new(),
        DaemonConfig {
            header_timeout: Duration::from_millis(80),
            body_timeout: Duration::from_millis(80),
            ..Default::default()
        },
    ));
    let mut header = daemon.socket();
    header
        .write_all(b"GET /healthz HTTP/1.1\r\n")
        .await
        .unwrap();
    let mut aborted = String::new();
    tokio::time::timeout(Duration::from_secs(2), header.read_to_string(&mut aborted))
        .await
        .unwrap()
        .unwrap();
    assert!(!aborted.starts_with("HTTP/1.1 200"), "{aborted}");

    let mut body = daemon.socket();
    body.write_all(
        format!(
            "POST /events/ticket HTTP/1.1\r\nHost: {}\r\nContent-Length: 2\r\n\r\n",
            daemon.address
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(2), body.read_to_string(&mut response))
        .await
        .unwrap()
        .unwrap();
    assert!(response.starts_with("HTTP/1.1 408"), "{response}");
}
