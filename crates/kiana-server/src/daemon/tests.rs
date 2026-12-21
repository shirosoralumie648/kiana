use std::io;

use futures::StreamExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio_tungstenite::client_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::*;
use tokio::net::TcpStream;

fn address() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8123))
}

fn open(server: &DaemonServer) -> DuplexStream {
    let (client, stream) = duplex(16 * 1024);
    let server = server.clone();
    tokio::spawn(async move {
        let _ = server.serve_test_connection_io(stream, address()).await;
    });
    client
}

async fn http(server: &DaemonServer, method: &str, path: &str, host: &str, extra: &str) -> String {
    let mut stream = open(server);
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\nConnection: close\r\n{extra}\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

async fn http_get(server: &DaemonServer, path: &str, extra: &str) -> String {
    http(server, "GET", path, &address().to_string(), extra).await
}

fn feed_with_event(n: u64) -> EventFeed {
    let feed = EventFeed::new();
    feed.publish(EventChannel::Durable, "message.final", &json!({"n": n}))
        .unwrap();
    feed
}

#[tokio::test]
async fn health_and_latest_page_are_served_over_real_http() {
    let server = DaemonServer::new(feed_with_event(1), DaemonConfig::default());
    let health = http_get(&server, "/healthz", "").await;
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    assert!(health.ends_with("ok"));

    let latest = http_get(&server, "/events/latest?limit=10", "").await;
    assert!(latest.starts_with("HTTP/1.1 200"), "{latest}");
    let body = latest.split("\r\n\r\n").nth(1).unwrap();
    let value: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(value["events"].as_array().unwrap().len(), 1);
    assert_eq!(value["events"][0]["type"], "message.final");
    assert_eq!(value["events"][0]["data"]["n"], 1);
    assert_eq!(value["since"], 1);
}

#[tokio::test]
async fn projections_require_a_valid_host_and_control_routes_are_opt_in() {
    let server = DaemonServer::new(EventFeed::new(), DaemonConfig::default());
    for (method, path) in [
        ("GET", "/events"),
        ("GET", "/events/latest"),
        ("POST", "/rpc"),
    ] {
        let rejected = http(&server, method, path, "evil.com", "").await;
        assert!(rejected.starts_with("HTTP/1.1 403"), "{rejected}");
    }
    let wrong_port = http(&server, "GET", "/healthz", "127.0.0.1:8080", "").await;
    assert!(wrong_port.starts_with("HTTP/1.1 403"), "{wrong_port}");
    assert!(server.pairing_code().is_none());
    assert!(server.renew_pairing_code().is_none());
    let pair = http(&server, "POST", "/pair", &address().to_string(), "").await;
    assert!(pair.starts_with("HTTP/1.1 404"), "{pair}");
}

#[tokio::test]
async fn cors_preflight_uses_the_explicit_origin_allowlist() {
    let custom = "https://app.example.test";
    let mut config = DaemonConfig::default();
    config.allowed_origins.push(custom.into());
    let server = DaemonServer::new(EventFeed::new(), config);
    for origin in ["tauri://localhost", "https://tauri.localhost", custom] {
        let preflight = http(
            &server,
            "OPTIONS",
            "/events/ticket",
            &address().to_string(),
            &format!("Origin: {origin}\r\nAccess-Control-Request-Method: POST\r\nAccess-Control-Request-Headers: Authorization, Content-Type\r\n"),
        )
        .await;
        assert!(preflight.starts_with("HTTP/1.1 204"), "{preflight}");
        assert!(preflight.contains(&format!("access-control-allow-origin: {origin}\r\n")));
        assert!(preflight.contains("access-control-allow-methods: POST"));
        assert!(preflight.contains("vary: Origin"));
    }
    let forbidden = http_get(
        &server,
        "/events/latest",
        "Origin: https://other.example.test\r\n",
    )
    .await;
    assert!(forbidden.starts_with("HTTP/1.1 403"), "{forbidden}");
    assert!(!forbidden.contains("access-control-allow-origin"));
}

#[tokio::test]
async fn auth_token_is_required_and_query_credentials_are_refused() {
    let server = DaemonServer::new(
        EventFeed::new(),
        DaemonConfig {
            auth_token: Some("s3cret".into()),
            ..Default::default()
        },
    );
    for (target, header) in [
        ("/events/latest", ""),
        ("/events/latest", "Authorization: Bearer wrong\r\n"),
        ("/events/latest?token=s3cret", ""),
        (
            "/events/latest?%74oken=s3cret",
            "Authorization: Bearer s3cret\r\n",
        ),
    ] {
        let unauthorized = http_get(&server, target, header).await;
        assert!(unauthorized.starts_with("HTTP/1.1 401"), "{unauthorized}");
    }
    let authorized = http_get(
        &server,
        "/events/latest",
        "Authorization: Bearer s3cret\r\n",
    )
    .await;
    assert!(authorized.starts_with("HTTP/1.1 200"), "{authorized}");
    let health = http_get(&server, "/healthz", "").await;
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
}

#[tokio::test]
async fn sse_replays_events_and_wakes_for_a_live_event() {
    let feed = feed_with_event(1);
    let server = DaemonServer::new(feed.clone(), DaemonConfig::default());
    let mut stream = open(&server);
    stream
        .write_all(
            format!(
                "GET /events?since=0 HTTP/1.1\r\nHost: {}\r\nAccept: text/event-stream\r\n\r\n",
                address()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut text = read_until(&mut stream, "event: message.final").await;
    assert!(text.contains("HTTP/1.1 200"), "{text}");
    assert!(text.contains("content-type: text/event-stream"), "{text}");
    assert!(text.contains("event: server.connected"), "{text}");
    feed.publish(EventChannel::Volatile, "message.delta", &json!({"n": 2}))
        .unwrap();
    text.push_str(&read_until(&mut stream, "event: message.delta").await);
    assert!(text.contains("\"n\":1"), "{text}");
}

async fn read_until(stream: &mut DuplexStream, needle: &str) -> String {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut text = Vec::new();
        while !String::from_utf8_lossy(&text).contains(needle) {
            let mut chunk = [0u8; 4096];
            let size = stream.read(&mut chunk).await.unwrap();
            assert_ne!(size, 0, "{}", String::from_utf8_lossy(&text));
            text.extend_from_slice(&chunk[..size]);
        }
        String::from_utf8(text).unwrap()
    })
    .await
    .unwrap_or_else(|_| panic!("missing {needle}"))
}

#[tokio::test]
async fn websocket_handshake_and_since_replay_work() {
    let server = DaemonServer::new(feed_with_event(7), DaemonConfig::default());
    let endpoint = format!("ws://{}/events?since=0", address());
    let mut cross_origin = endpoint.clone().into_client_request().unwrap();
    cross_origin
        .headers_mut()
        .insert("origin", "http://example.invalid".parse().unwrap());
    assert!(matches!(client_async(cross_origin, open(&server)).await,
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status() == StatusCode::FORBIDDEN));

    let (mut websocket, response) = client_async(endpoint, open(&server)).await.unwrap();
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    for expected in ["server.connected", "message.final"] {
        let message = tokio::time::timeout(Duration::from_secs(2), websocket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(matches!(message, Message::Text(text) if text.contains(expected)));
    }
    websocket.close(None).await.unwrap();
}

#[test]
fn query_and_event_type_helpers() {
    assert_eq!(
        query_param(Some("since=4&x=a%20b"), "since"),
        Some("4".into())
    );
    assert_eq!(query_param(Some("x=a+b"), "x"), Some("a b".into()));
    assert_eq!(query_param(Some("x=a&x=b"), "x"), None);
    assert_eq!(query_param(None, "since"), None);
    for volatile in [
        "message_update",
        "tool_execution_update",
        "bash_execution_update",
    ] {
        assert_eq!(channel_for_event_type(volatile), EventChannel::Volatile);
    }
    for durable in [
        "agent_end",
        "message_end",
        "tool_execution_end",
        "queue_update",
    ] {
        assert_eq!(channel_for_event_type(durable), EventChannel::Durable);
    }
}

#[tokio::test]
async fn tcp_bind_serves_local_request_when_sockets_are_available() {
    let (address, task) = match bind_daemon(EventFeed::new(), DaemonConfig::default()).await {
        Ok(binding) => binding,
        Err(err) if socket_access_restricted(&err) => return,
        Err(err) => panic!("{err}"),
    };
    let mut client = TcpStream::connect(address).await.unwrap();
    client
        .write_all(
            format!("GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn unix_socket_is_private_and_removed_when_the_listener_stops() {
    use std::fs::{self, DirBuilder};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};

    let directory = std::env::temp_dir().join(format!("kd-{}", uuid::Uuid::new_v4().simple()));
    DirBuilder::new().mode(0o700).create(&directory).unwrap();
    let path = directory.join("http.sock");
    let task = bind_daemon_unix(EventFeed::new(), DaemonConfig::default(), &path);
    let task = match task {
        Ok(task) => task,
        Err(err) if socket_access_restricted(&err) => {
            fs::remove_dir(directory).unwrap();
            return;
        }
        Err(err) => panic!("{err}"),
    };
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o600);
    let mut stream = tokio::net::UnixStream::connect(&path).await.unwrap();
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(!path.exists());
    fs::remove_dir(directory).unwrap();
}

fn socket_access_restricted(error: &io::Error) -> bool {
    let restricted =
        error.kind() == io::ErrorKind::PermissionDenied && error.raw_os_error().is_some();
    if restricted {
        assert_ne!(
            std::env::var("KIANA_TEST_REQUIRE_DAEMON_SOCKET").as_deref(),
            Ok("1"),
            "socket acceptance test cannot bind: {error}",
        );
        eprintln!("kernel socket acceptance unavailable: {error}");
    }
    restricted
}

#[tokio::test]
async fn upgraded_socket_keeps_its_connection_permit_until_closed() {
    use tokio::sync::{Mutex, mpsc};

    let feed = feed_with_event(1);
    let daemon = DaemonServer::new(
        feed.clone(),
        DaemonConfig {
            max_connections: 1,
            ..DaemonConfig::default()
        },
    );
    let (connections, accept) = mpsc::channel::<DuplexStream>(1);
    let accept = Mutex::new(accept);
    let listener = tokio::spawn(async move {
        daemon
            .serve_listener(Endpoint::Tcp(address()), || async {
                let stream = accept
                    .lock()
                    .await
                    .recv()
                    .await
                    .ok_or(io::ErrorKind::InvalidInput)?;
                Ok((stream, RateSource::Tcp(address().ip())))
            })
            .await
    });

    let (client, server) = duplex(16 * 1024);
    connections.send(server).await.unwrap();
    let (websocket, _) = client_async(format!("ws://{}/events", address()), client)
        .await
        .unwrap();
    assert_eq!(feed.subscriber_count(), 1);

    let (mut blocked, server) = duplex(16 * 1024);
    connections.send(server).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(
        Duration::from_secs(2),
        blocked.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(response.is_empty());

    drop(websocket);
    tokio::time::timeout(Duration::from_secs(2), async {
        while feed.subscriber_count() > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (mut admitted, server) = duplex(16 * 1024);
    connections.send(server).await.unwrap();
    admitted
        .write_all(
            format!(
                "GET /healthz HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                address()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(2),
        admitted.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    listener.abort();
}
