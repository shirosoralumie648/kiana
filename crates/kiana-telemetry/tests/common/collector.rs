use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

pub struct CapturedRequest {
    #[allow(dead_code)]
    pub method: String,
    pub path: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub async fn spawn_collector(expected: usize) -> (String, mpsc::Receiver<CapturedRequest>) {
    spawn_collector_with(expected, |_| (200, Duration::ZERO)).await
}

pub async fn spawn_collector_with(
    expected: usize,
    reply: impl Fn(&CapturedRequest) -> (u16, Duration) + Send + Sync + 'static,
) -> (String, mpsc::Receiver<CapturedRequest>) {
    spawn_collector_with_headers(expected, move |request| {
        let (status, delay) = reply(request);
        (status, delay, "")
    })
    .await
}

pub async fn spawn_collector_with_headers(
    expected: usize,
    reply: impl Fn(&CapturedRequest) -> (u16, Duration, &'static str) + Send + Sync + 'static,
) -> (String, mpsc::Receiver<CapturedRequest>) {
    spawn_collector_with_response(expected, move |request| {
        let (status, delay, headers) = reply(request);
        (status, delay, headers, "{}")
    })
    .await
}

pub async fn spawn_collector_with_response(
    expected: usize,
    reply: impl Fn(&CapturedRequest) -> (u16, Duration, &'static str, &'static str)
    + Send
    + Sync
    + 'static,
) -> (String, mpsc::Receiver<CapturedRequest>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind collector");
    let address = listener.local_addr().expect("local addr");
    let (sender, receiver) = mpsc::channel(expected.max(1));
    tokio::spawn(async move {
        let reply = std::sync::Arc::new(reply);
        for _ in 0..expected {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let sender = sender.clone();
            let reply = reply.clone();
            tokio::spawn(async move {
                let request = read_request(&mut socket).await;
                let (status, delay, headers, body) = reply(&request);
                let _ = sender.send(request).await;
                tokio::time::sleep(delay).await;
                let response = format!(
                    "HTTP/1.1 {status} Collector\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (format!("http://{address}"), receiver)
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> CapturedRequest {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let read = socket.read(&mut chunk).await.expect("read request");
        assert!(read > 0, "connection closed before headers");
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(index) = find_subsequence(&buffer, b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = headers.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or_default().to_string();
    let path = request_parts.next().unwrap_or_default().to_string();
    let mut content_type = String::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("content-type") {
                content_type = value.trim().to_string();
            }
            if key.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length {
        let read = socket.read(&mut chunk).await.expect("read body");
        assert!(read > 0, "connection closed before body");
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length);
    CapturedRequest {
        method,
        path,
        content_type,
        body,
    }
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
