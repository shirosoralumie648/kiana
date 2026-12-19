//! Streaming HTTP on the host fetch event loop. The response head crosses
//! a one-shot channel and the bounded body channel applies backpressure.
//! The last reader owns cancellation even when fetch is waiting for headers.
use super::{
    BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, SharedHttpClient,
    TransportErrorKind,
};
use crate::types::ProviderResponse;
use futures::{FutureExt, StreamExt, channel::oneshot};
use js_sys::{Array, Promise, Uint8Array};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{AbortController, Headers, Request, RequestInit, RequestRedirect, Response};

pub const ABORTED_MESSAGE: &str = "This operation was aborted";
pub const TIMEOUT_MESSAGE: &str = "The operation was aborted due to timeout";
pub const TERMINATED_MESSAGE: &str = "terminated";
pub use super::default_client::default_reqwest_client;
pub(crate) use super::default_client::try_default_reqwest_client;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch, js_name = fetch)]
    fn fetch(request: &Request) -> Result<Promise, JsValue>;
}

/// Zero JS state is retained between calls. The alias keeps existing provider
/// constructors source compatible on both targets.
#[derive(Clone)]
pub struct FetchClient {
    read_timeout: Option<Duration>,
    follow: bool,
}
pub type ReqwestHttpClient = FetchClient;

impl FetchClient {
    pub fn new() -> Result<Self, HttpError> {
        Self::with_read_timeout(Self::default_read_timeout())
    }
    pub fn default_read_timeout() -> Option<Duration> {
        super::default_client::read_timeout()
    }
    pub fn set_default_read_timeout(value: Option<Duration>) {
        super::default_client::set_read_timeout(value);
    }
    pub fn with_read_timeout(read_timeout: Option<Duration>) -> Result<Self, HttpError> {
        Ok(Self {
            read_timeout,
            follow: true,
        })
    }
    pub fn no_redirects() -> Self {
        Self {
            read_timeout: Self::default_read_timeout(),
            follow: false,
        }
    }
    pub fn with_read_timeout_no_redirects(
        read_timeout: Option<Duration>,
    ) -> Result<Self, HttpError> {
        Ok(Self {
            read_timeout,
            follow: false,
        })
    }
    pub fn shared(self) -> SharedHttpClient {
        Arc::new(self)
    }
}

fn request(
    opts: &HttpRequest,
    controller: &AbortController,
    follow: bool,
) -> Result<Request, JsValue> {
    let init = RequestInit::new();
    let headers = Headers::new()?;
    for (k, v) in &opts.headers {
        headers.append(k, v)?;
    }
    init.set_method(&opts.method);
    init.set_headers_headers(&headers);
    init.set_signal(Some(&controller.signal()));
    if !follow {
        // Workers supports "manual" and "follow". Match the native
        // Policy::none response when the host exposes the redirect status.
        init.set_redirect(RequestRedirect::Manual);
    }
    if let Some(data) = &opts.body {
        init.set_body_opt_u8_array(Some(&Uint8Array::from(data.as_slice())));
    }
    Request::new_with_str_and_init(&opts.url, &init)
}

async fn timer(limit: Option<Duration>) {
    match limit {
        Some(d) => crate::web::sleep(d).await,
        None => std::future::pending().await,
    }
}

struct Abort(AbortController);
impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

type Chunk = Result<Vec<u8>, HttpError>;
async fn transfer(
    client: FetchClient,
    opts: HttpRequest,
    cancel: CancellationToken,
    mut head: oneshot::Sender<Result<HttpResponse, HttpError>>,
) {
    let error = |kind| HttpError::transport(kind, &opts.url);
    let deadline = timer(opts.timeout_ms.map(Duration::from_millis));
    tokio::pin!(deadline);
    let Ok(raw) = AbortController::new() else {
        let _ = head.send(Err(error(TransportErrorKind::Network)));
        return;
    };
    let controller = Abort(raw);
    let response = tokio::select! {
        biased;
        _ = head.cancellation() => return,
        _ = cancel.cancelled() => Err(HttpError::new(ABORTED_MESSAGE)),
        _ = &mut deadline => Err(error(TransportErrorKind::Timeout)),
        _ = timer(client.read_timeout) => Err(error(TransportErrorKind::Timeout)),
        response = async {
            let req = request(&opts, &controller.0, client.follow).map_err(|_| error(TransportErrorKind::InvalidRequest))?;
            let promise = fetch(&req).map_err(|_| error(TransportErrorKind::Network))?;
            JsFuture::from(promise).await.and_then(JsCast::dyn_into::<Response>)
                .map_err(|_| error(TransportErrorKind::Network))
        } => response,
    };
    let response = match response {
        Ok(r) => r,
        Err(e) => {
            let _ = head.send(Err(e));
            return;
        }
    };
    if !client.follow && response.status() == 0 {
        // Browser fetch hides manual redirects behind an opaque response.
        let _ = head.send(Err(error(TransportErrorKind::Redirect)));
        return;
    }
    let mut headers = indexmap::IndexMap::new();
    if let Ok(Some(pairs)) = js_sys::try_iter(&response.headers()) {
        for pair in pairs.flatten() {
            let pair = Array::from(&pair);
            if let (Some(k), Some(v)) = (pair.get(0).as_string(), pair.get(1).as_string()) {
                headers.insert(k, v);
            }
        }
    }
    let status = response.status();
    let (writer, reader) = mpsc::channel::<Chunk>(2);
    // Keep terminal errors off the bounded data queue: a slow reader must
    // not prevent a deadline or cancellation from aborting the network.
    let (fail, failure) = oneshot::channel::<HttpError>();
    let body = futures::stream::unfold(reader, |mut r| async move { Some((r.recv().await?, r)) })
        .chain(
            failure
                .into_stream()
                .filter_map(|result| async move { result.ok().map(Err) }),
        );
    if head
        .send(Ok(HttpResponse {
            response: ProviderResponse { status, headers },
            body: Box::pin(body),
        }))
        .is_err()
    {
        return;
    }
    let Some(raw) = response.body() else {
        return;
    };
    let mut stream = wasm_streams::ReadableStream::from_raw(raw).into_stream();
    let reason = loop {
        let result = tokio::select! {
            biased;
            _ = writer.closed() => return,
            _ = cancel.cancelled() => break HttpError::new(ABORTED_MESSAGE),
            _ = &mut deadline => break error(TransportErrorKind::Timeout),
            _ = timer(client.read_timeout) => break error(TransportErrorKind::Timeout),
            chunk = stream.next() => match chunk {
                Some(Ok(bytes)) => Uint8Array::new(&bytes).to_vec(),
                Some(Err(_)) => break error(TransportErrorKind::Network),
                None => return,
            },
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break HttpError::new(ABORTED_MESSAGE),
            _ = &mut deadline => break error(TransportErrorKind::Timeout),
            sent = writer.send(Ok(result)) => if sent.is_err() { return; },
        }
    };
    let _ = fail.send(reason.with_response_status(Some(status)));
}

impl HttpClient for FetchClient {
    fn execute<'a>(
        &'a self,
        opts: HttpRequest,
        signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        let client = self.clone();
        let cancel = signal.cloned().unwrap_or_default();
        Box::pin(async move {
            let (tx, rx) = oneshot::channel();
            spawn_local(transfer(client, opts, cancel, tx));
            rx.await.map_err(|_| HttpError::new(TERMINATED_MESSAGE))?
        })
    }
}
