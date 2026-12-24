use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

/// Causes the request builder to fail before it opens a socket.
pub const INVALID_HEADER: &str = "invalid header";

pub struct CapturedRequest {
    pub path: String,
    pub body: Vec<u8>,
}

pub struct Collector {
    pub endpoint: String,
    requests: mpsc::UnboundedReceiver<CapturedRequest>,
    task: tokio::task::JoinHandle<()>,
}

impl Collector {
    pub fn take_requests(&mut self) -> Vec<CapturedRequest> {
        std::iter::from_fn(|| self.requests.try_recv().ok()).collect()
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Returns None when the sandbox denies creation of loopback sockets.
pub async fn spawn_collector() -> Option<Collector> {
    let listener = match TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("skipping: loopback TCP is unavailable: {error}");
            return None;
        }
        Err(error) => panic!("bind collector: {error}"),
    };
    let address = listener.local_addr().expect("local addr");
    let (sender, requests) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let read = socket.read(&mut chunk).await.expect("read");
                assert!(read > 0, "collector connection closed");
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(index) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    break index + 4;
                }
            };
            let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
            let mut lines = headers.lines();
            let path = lines
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or_default()
                .to_string();
            let content_length = lines
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let mut body = buffer[header_end..].to_vec();
            while body.len() < content_length {
                let read = socket.read(&mut chunk).await.expect("read body");
                assert!(read > 0, "collector body closed");
                body.extend_from_slice(&chunk[..read]);
            }
            body.truncate(content_length);
            let _ = sender.send(CapturedRequest { path, body });
            let _ = socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
                )
                .await;
            let _ = socket.shutdown().await;
        }
    });
    Some(Collector {
        endpoint: format!("http://{address}"),
        requests,
        task,
    })
}

/// Wrap a test session in the production lifecycle without setting up a replacement factory.
pub fn session_runtime(
    harness: &super::Harness,
) -> kiana_session::agent_session_runtime::AgentSessionRuntime {
    use std::sync::Arc;

    use kiana_session::agent_session_runtime::AgentSessionRuntime;
    use kiana_session::agent_session_services::AgentSessionServices;

    let session = &harness.session;
    let services = AgentSessionServices {
        cwd: harness.temp_dir.path().display().to_string(),
        agent_dir: harness.temp_dir.path().join("agent").display().to_string(),
        model_runtime: session.model_runtime().clone(),
        settings_manager: session.settings_manager(),
        effective_env: None,
        resource_loader: session.resource_loader(),
        diagnostics: Vec::new(),
    };
    AgentSessionRuntime::new(
        session.clone(),
        services,
        Arc::new(|_| panic!("this fixture does not replace its session")),
        Vec::new(),
        None,
    )
}
