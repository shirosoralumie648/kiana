use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::timers::Instant;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{GoogleClientConfig, request_stream};
use crate::http::{
    BoxFuture, HttpClient, HttpError, HttpRequest, HttpResponse, TransportErrorKind,
};
use crate::types::{ProviderResponse, StreamOptions};

struct TestClient<F> {
    calls: AtomicUsize,
    handler: F,
}

impl<F> TestClient<F> {
    fn new(handler: F) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            handler,
        })
    }
}

impl<F> HttpClient for TestClient<F>
where
    F: Fn(usize, HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync,
{
    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        _signal: Option<&'a CancellationToken>,
    ) -> BoxFuture<'a, Result<HttpResponse, HttpError>> {
        let call = self.calls.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            tokio::task::yield_now().await;
            (self.handler)(call, request)
        })
    }
}

fn response(status: u16, headers: &[(&str, &str)], body: &str) -> HttpResponse {
    HttpResponse {
        response: ProviderResponse {
            status,
            headers: headers
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
        },
        body: Box::pin(futures::stream::iter([Ok(body.as_bytes().to_vec())])),
    }
}

#[tokio::test(start_paused = true)]
async fn google_stream_retries_disconnect_and_honors_retry_after() {
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let timestamps = attempts.clone();
    let fetch = TestClient::new(move |index, _: HttpRequest| {
        timestamps.lock().unwrap().push(Instant::now());
        match index {
            0 => Err(HttpError::new("socket closed: ECONNRESET")),
            1 => Ok(response(429, &[("Retry-After", "2")], "rate limited")),
            2 => Ok(response(200, &[], "")),
            _ => panic!("unexpected extra attempt"),
        }
    });
    let options = StreamOptions {
        fetch: Some(fetch),
        max_retries: Some(2),
        ..Default::default()
    };
    let _stream = request_stream(
        &GoogleClientConfig::default(),
        &json!({"model": "gemini"}),
        &options,
    )
    .await
    .expect("retry succeeds");
    let attempts = attempts.lock().unwrap();
    assert_eq!(attempts.len(), 3);
    let retry_delay = attempts[2] - attempts[1];
    assert!((Duration::from_secs(2)..=Duration::from_millis(2_001)).contains(&retry_delay));
}

#[tokio::test(start_paused = true)]
async fn google_stream_uses_the_transport_category_and_keeps_its_diagnostic() {
    use TransportErrorKind::{ConnectionReset, TlsCertificate};
    for (kind, expected_attempts) in [(ConnectionReset, 2), (TlsCertificate, 1)] {
        let fetch = TestClient::new(move |_, request: HttpRequest| {
            Err(HttpError::transport(kind, &request.url))
        });
        let options = StreamOptions {
            fetch: Some(fetch.clone()),
            max_retries: Some(1),
            ..Default::default()
        };
        let params = json!({"model": "gemini"});
        let failure = request_stream(&GoogleClientConfig::default(), &params, &options)
            .await
            .err()
            .expect("transport failure reaches the caller");
        assert_eq!(fetch.calls.load(Ordering::Relaxed), expected_attempts);
        assert!(failure.message.contains("googleapis.com"), "{failure:?}");
        if kind == TlsCertificate {
            assert!(failure.message.contains("SSL_CERT_FILE"));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn google_stream_rejects_retry_after_above_configured_limit() {
    let fetch = TestClient::new(|_, _: HttpRequest| {
        Ok(response(429, &[("retry-after", "20")], "rate limited"))
    });
    let options = StreamOptions {
        fetch: Some(fetch.clone()),
        max_retries: Some(2),
        max_retry_delay_ms: Some(1_000),
        ..Default::default()
    };
    let result = request_stream(
        &GoogleClientConfig::default(),
        &json!({"model": "gemini"}),
        &options,
    )
    .await;
    let error = result.err().expect("delay exceeds configured limit");
    assert_eq!(error.status, Some(429));
    assert!(
        error
            .message
            .contains("Server requested 20s retry delay (max: 1s)")
    );
    assert_eq!(fetch.calls.load(Ordering::Relaxed), 1);
}

struct AdcFile(PathBuf);

impl AdcFile {
    fn create(refresh_token: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kiana-adc-{}.json", uuid::Uuid::new_v4()));
        std::fs::write(
            &path,
            kiana_json::js_object::stringify(&json!({
                "type": "authorized_user",
                "token_uri": "https://adc.example.test/token",
                "refresh_token": refresh_token,
            })),
        )
        .expect("create ADC credentials");
        Self(path)
    }

    fn client(&self) -> GoogleClientConfig {
        GoogleClientConfig {
            vertexai: true,
            project: Some("project".into()),
            location: Some("global".into()),
            google_auth_key_filename: Some(self.0.to_str().unwrap().into()),
            ..Default::default()
        }
    }
}

impl Drop for AdcFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[tokio::test(start_paused = true)]
async fn vertex_adc_coalesces_refresh_and_isolates_sources_until_refresh_window() {
    let first = AdcFile::create("first");
    let second = AdcFile::create("second");
    let exchanges = Arc::new(AtomicUsize::new(0));
    let tokens_received = Arc::new(Mutex::new(Vec::new()));
    let fetch = TestClient::new({
        let exchanges = exchanges.clone();
        let tokens_received = tokens_received.clone();
        move |_, request: HttpRequest| {
            if request.url == "https://adc.example.test/token" {
                let form = String::from_utf8(request.body.unwrap()).unwrap();
                let source = form.split("refresh_token=").nth(1).unwrap();
                let exchange = exchanges.fetch_add(1, Ordering::Relaxed) + 1;
                Ok(response(
                    200,
                    &[],
                    &format!(r#"{{"access_token":"{source}-{exchange}","expires_in":300}}"#),
                ))
            } else {
                let token = request
                    .headers
                    .into_iter()
                    .find(|(key, _)| key == "authorization")
                    .unwrap()
                    .1;
                tokens_received.lock().unwrap().push(token);
                Ok(response(200, &[], ""))
            }
        }
    });
    let options = StreamOptions {
        fetch: Some(fetch),
        ..Default::default()
    };
    let first_client = first.client();
    let second_client = second.client();
    let params = json!({"model": "gemini"});
    let (one, two) = tokio::join!(
        request_stream(&first_client, &params, &options),
        request_stream(&first_client, &params, &options),
    );
    let _streams = (
        one.expect("first request"),
        two.expect("concurrent request"),
    );
    let _stream = request_stream(&second_client, &params, &options)
        .await
        .expect("second credential");
    tokio::time::advance(Duration::from_secs(180)).await;
    let _stream = request_stream(&first_client, &params, &options)
        .await
        .expect("refresh-ahead request");
    assert_eq!(exchanges.load(Ordering::Relaxed), 3);
    assert_eq!(
        tokens_received.lock().unwrap().as_slice(),
        [
            "Bearer first-1",
            "Bearer first-1",
            "Bearer second-2",
            "Bearer first-3"
        ]
    );
}
