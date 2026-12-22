//! Forwards daemon events over SSE or WebSocket, including reconnect cursors.

#[path = "ide/mod.rs"]
mod ide;
#[path = "local_http.rs"]
mod local_http;
#[path = "terminal/mod.rs"]
mod terminal;

mod page;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_VERSION, UPGRADE};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use crate::event_feed::{
    DEFAULT_DURABLE_CAPACITY, EventChannel, EventFeed, FeedEvent, Subscription,
};

use super::security::{Endpoint, RateSource, one_header, require_loopback};
use super::{DaemonServer, ServerBody, full_body, query_param, text_response};
pub(super) use ide::{Ide, IdeError, fleet_api, tool_paths};
pub(super) use local_http::LocalHttp;
pub(super) use local_http::SpaceSessionFactory;
pub(super) use local_http::cockpit;

const WEBSOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const WEBSOCKET_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Transport {
    pub(super) endpoint: Endpoint,
    pub(super) source: RateSource,
    // The upgraded WebSocket keeps sharing this lease after the Hyper connection returns.
    lease: Option<Arc<OwnedSemaphorePermit>>,
}

impl Transport {
    pub(super) fn untracked(endpoint: Endpoint, source: RateSource) -> Self {
        Self {
            endpoint,
            source,
            lease: None,
        }
    }

    pub(super) fn upgrade_websocket<F>(
        self,
        mut request: Request<Incoming>,
        shutdown: tokio_util::sync::CancellationToken,
        connect: impl FnOnce(WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>) -> F + Send + 'static,
    ) -> Response<ServerBody>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let Some(key) = one_header(&request, "sec-websocket-key") else {
            return text_response(StatusCode::BAD_REQUEST, "invalid Sec-WebSocket-Key");
        };
        let accept = derive_accept_key(key.as_bytes());
        let upgrade = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let _lease = self.lease;
            tokio::select! {
                () = shutdown.cancelled() => {}
                () = async {
                    let Ok(upgraded) = upgrade.await else { return };
                    let config = WebSocketConfig::default()
                        .max_message_size(Some(WEBSOCKET_MAX_MESSAGE_BYTES))
                        .max_frame_size(Some(WEBSOCKET_MAX_MESSAGE_BYTES));
                    let websocket = WebSocketStream::from_raw_socket(
                        TokioIo::new(upgraded), Role::Server, Some(config),
                    ).await;
                    connect(websocket).await;
                } => {}
            }
        });
        Response::builder()
            .status(StatusCode::SWITCHING_PROTOCOLS)
            .header(CONNECTION, "upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_ACCEPT, accept)
            .body(full_body(Bytes::new()))
            .expect("upgrade response")
    }
}

impl DaemonServer {
    /// Serve a pre-bound loopback TCP listener until shutdown or task cancellation.
    pub async fn serve(self, listener: TcpListener) -> io::Result<()> {
        let address = listener.local_addr()?;
        require_loopback(address)?;
        self.serve_listener(Endpoint::Tcp(address), || async {
            let (stream, peer) = listener.accept().await?;
            Ok((stream, RateSource::Tcp(peer.ip())))
        })
        .await
    }

    pub(super) async fn serve_listener<I, A: Future<Output = io::Result<(I, RateSource)>>>(
        self,
        endpoint: Endpoint,
        mut accept: impl FnMut() -> A,
    ) -> io::Result<()>
    where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let _cancel = self.shutdown.clone().drop_guard();
        let capacity = self.config.max_connections.clamp(1, Semaphore::MAX_PERMITS);
        let permits = Arc::new(Semaphore::new(capacity));
        let mut heartbeat = periodic(self.config.heartbeat_interval.max(Duration::from_millis(1)));
        let mut cleanup = periodic(Duration::from_secs(30));

        loop {
            tokio::select! {
                biased;
                () = self.shutdown.cancelled() => return Ok(()),
                _ = cleanup.tick() => {
                    self.admission.purge_expired();
                    if let Some(control) = &self.control {
                        control.purge_expired();
                        if let Some(local) = &control.local_http {
                            local.terminals.purge_expired();
                        }
                    }
                }
                _ = heartbeat.tick() => {
                    if self.feed.subscriber_count() > 0 {
                        let _ = self.feed.publish_heartbeat(now_unix_millis());
                    }
                }
                connection = accept_with_backoff(&mut accept) => {
                    let (stream, source) = connection?;
                    if let Ok(permit) = Arc::clone(&permits).try_acquire_owned() {
                        let server = self.clone();
                        let transport = Transport {
                            endpoint,
                            source,
                            lease: Some(Arc::new(permit)),
                        };
                        tokio::spawn(async move {
                            let _ = server.serve_connection(stream, transport).await;
                        });
                    }
                }
            }
        }
    }

    pub(super) async fn serve_connection<I>(
        &self,
        stream: I,
        transport: Transport,
    ) -> Result<(), hyper::Error>
    where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let server = self.clone();
        let cancellation = self.shutdown.child_token();
        let _cancel_requests = cancellation.clone().drop_guard();
        let requests = cancellation.clone();
        let service = service_fn(move |request| {
            let server = server.clone();
            let transport = transport.clone();
            let cancel = requests.child_token();
            async move {
                let response = if let Some(control) = server.control.as_deref()
                    && let Some(local) = control.local_http.as_deref()
                {
                    server
                        .handle_local(request, transport, cancel, local, control)
                        .await
                } else {
                    server.handle(request, transport, cancel).await
                };
                Ok::<_, Infallible>(response)
            }
        });
        let http = hyper::server::conn::http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(self.config.header_timeout)
            .max_headers(64)
            .max_buf_size(32 * 1024)
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades();
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Ok(()),
            result = http => result,
        }
    }

    pub(super) fn handle_sse(&self, request: &Request<Incoming>) -> Response<ServerBody> {
        let events = self.event_stream(request);
        let stream = futures::stream::unfold(events, |mut events| async move {
            let frame = Frame::data(Bytes::from(events.next().await?.sse()));
            Some((Ok::<_, Infallible>(frame), events))
        });
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .header("cache-control", "no-store")
            .body(StreamBody::new(stream).boxed_unsync())
            .expect("sse response")
    }

    pub(super) fn handle_websocket(
        &self,
        request: Request<Incoming>,
        transport: Transport,
    ) -> Response<ServerBody> {
        let events = self.event_stream(&request);
        transport.upgrade_websocket(request, self.shutdown.clone(), |socket| {
            forward_websocket(socket, events)
        })
    }

    fn event_stream(&self, request: &Request<Incoming>) -> EventStream {
        let local = self
            .control
            .as_ref()
            .is_some_and(|control| control.local_http.is_some());
        EventStream::new(&self.feed, requested_since(request), local)
    }
}

pub(super) fn is_websocket_upgrade(request: &Request<Incoming>) -> bool {
    one_header(request, "upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        && request.version() == hyper::Version::HTTP_11
        && one_header(request, SEC_WEBSOCKET_VERSION.as_str()) == Some("13")
        && request.headers().get_all(CONNECTION).iter().any(|header| {
            header.to_str().is_ok_and(|header| {
                header
                    .split(',')
                    .any(|value| value.trim().eq_ignore_ascii_case("upgrade"))
            })
        })
        && one_header(request, "sec-websocket-key").is_some_and(valid_websocket_key)
}

fn valid_websocket_key(key: &str) -> bool {
    let Some(key) = key.strip_suffix("==") else {
        return false;
    };
    key.len() == 22
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
}

fn requested_since(request: &Request<Incoming>) -> Option<u64> {
    query_param(request.uri().query(), "since")
        .or_else(|| query_param(request.uri().query(), "from_seq"))
        .and_then(|value| value.parse().ok())
        .or_else(|| one_header(request, "last-event-id")?.parse().ok())
}

async fn forward_websocket(
    mut websocket: WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>,
    mut events: EventStream,
) {
    loop {
        let outgoing = tokio::select! {
            incoming = websocket.next() => match incoming {
                None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break,
                Some(Ok(Message::Ping(payload))) => Message::Pong(payload),
                Some(Ok(_)) => continue,
            },
            event = events.next() => match event {
                Some(event) => Message::Text(event.ws().into()),
                None => break,
            },
        };
        if !matches!(
            tokio::time::timeout(WEBSOCKET_WRITE_TIMEOUT, websocket.send(outgoing)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
}

struct EventStream {
    subscription: Subscription,
    last_seq: u64,
    needs_snapshot: bool,
    connected: bool,
    done: bool,
    local: bool,
}

enum StreamFrame {
    Feed(Arc<FeedEvent>, bool),
    Overflow {
        last_seq: u64,
        dropped_from_seq: u64,
    },
}

impl EventStream {
    fn new(feed: &EventFeed, since: Option<u64>, local: bool) -> Self {
        let watermark = feed.next_seq().saturating_sub(1);
        let outcome = feed.subscribe(since);
        let needs_snapshot = local
            && since.is_some_and(|since| {
                since > watermark || outcome.gap.is_some() && durable_history_full(feed)
            });
        Self {
            subscription: outcome.subscription,
            last_seq: since.unwrap_or(watermark).min(watermark),
            needs_snapshot,
            connected: false,
            done: false,
            local,
        }
    }

    async fn next(&mut self) -> Option<StreamFrame> {
        if self.done {
            return None;
        }
        if self.connected && self.needs_snapshot {
            return Some(self.overflow(self.last_seq.saturating_add(1)));
        }
        if let Some(event) = self.subscription.recv().await {
            if self.connected && (!self.local || event.channel() == EventChannel::Durable) {
                self.last_seq = event.seq();
            }
            self.connected = true;
            return Some(StreamFrame::Feed(event, self.local));
        }
        if self.subscription.is_failed() {
            return Some(self.overflow(self.last_seq.saturating_add(1)));
        }
        None
    }

    fn overflow(&mut self, dropped_from_seq: u64) -> StreamFrame {
        self.done = true;
        StreamFrame::Overflow {
            last_seq: self.last_seq,
            dropped_from_seq,
        }
    }
}

fn durable_history_full(feed: &EventFeed) -> bool {
    // A sequence gap can consist entirely of non-replayable heartbeats. A gap in
    // the default host feed only requires a new snapshot when it has filled its log.
    feed.latest_page(DEFAULT_DURABLE_CAPACITY).events.len() == DEFAULT_DURABLE_CAPACITY
}

impl StreamFrame {
    fn ws(self) -> String {
        match self {
            Self::Feed(event, true) => local_http::ws_frame(&event),
            Self::Feed(event, false) => event.to_ws_frame().to_owned(),
            Self::Overflow {
                last_seq,
                dropped_from_seq,
            } => overflow_json(last_seq, dropped_from_seq),
        }
    }

    fn sse(self) -> String {
        match self {
            Self::Feed(event, true) => local_http::sse_frame(&event),
            Self::Feed(event, false) => event.to_sse_frame(),
            Self::Overflow {
                last_seq,
                dropped_from_seq,
            } => format!(
                "event: overflow\ndata: {}\n\n",
                overflow_json(last_seq, dropped_from_seq),
            ),
        }
    }
}

fn overflow_json(last_seq: u64, dropped_from_seq: u64) -> String {
    kiana_json::js_object::stringify(&serde_json::json!({
        "seq": last_seq,
        "type": "overflow",
        "data": {
            "dropped_from_seq": dropped_from_seq,
            "resnapshot_required": true,
            "snapshot_ref": "/events/latest",
        }
    }))
}

fn periodic(interval: Duration) -> tokio::time::Interval {
    let mut timer = interval_at(Instant::now() + interval, interval);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    timer
}

fn now_unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

async fn accept_with_backoff<F, T>(mut accept: impl FnMut() -> F) -> io::Result<T>
where
    F: Future<Output = io::Result<T>>,
{
    loop {
        match accept().await {
            Err(err)
                if !matches!(
                    err.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            result => return result,
        }
    }
}

#[tokio::test]
async fn transient_accept_failure_resumes_service() {
    let mut attempts = [Err(io::ErrorKind::ConnectionAborted.into()), Ok(42)].into_iter();
    let result = accept_with_backoff(|| std::future::ready(attempts.next().unwrap())).await;
    assert_eq!(result.unwrap(), 42);
}

#[tokio::test]
async fn local_replay_preserves_cursors_after_heartbeats_and_reports_overflow() {
    let feed = EventFeed::with_limits(2, 10);
    feed.publish_heartbeat(100).unwrap();
    feed.publish(EventChannel::Durable, "ready", &0).unwrap();
    let mut stream = EventStream::new(&feed, Some(0), true);
    let connected = stream.next().await.unwrap().sse();
    assert!(connected.starts_with("event: server.connected\n"));
    assert!(stream.next().await.unwrap().sse().starts_with("id: 2\n"));
    feed.publish_heartbeat(101).unwrap();
    assert!(
        stream
            .next()
            .await
            .unwrap()
            .sse()
            .starts_with("event: server.heartbeat\n")
    );

    for now in 0..3 {
        feed.publish_heartbeat(now).unwrap();
    }
    let overflow: serde_json::Value =
        serde_json::from_str(&stream.next().await.unwrap().ws()).unwrap();
    assert_eq!(overflow["seq"], 2);
    assert_eq!(overflow["data"]["dropped_from_seq"], 3);
    assert_eq!(overflow["data"]["resnapshot_required"], true);
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn standard_stream_reports_overflow_before_closing() {
    let feed = EventFeed::with_limits(2, 10);
    let mut stream = EventStream::new(&feed, None, false);
    assert!(
        stream
            .next()
            .await
            .unwrap()
            .sse()
            .contains("server.connected")
    );
    feed.publish(EventChannel::Durable, "first", &0).unwrap();
    assert!(stream.next().await.unwrap().sse().starts_with("id: 1\n"));
    for now in 0..3 {
        feed.publish(EventChannel::Durable, "queued", &now).unwrap();
    }

    let overflow: serde_json::Value =
        kiana_json::parse_native(&stream.next().await.unwrap().ws()).unwrap();
    assert_eq!(overflow["type"], "overflow");
    assert_eq!(overflow["seq"], 1);
    assert_eq!(overflow["data"]["dropped_from_seq"], 2);
    assert!(stream.next().await.is_none());
}
