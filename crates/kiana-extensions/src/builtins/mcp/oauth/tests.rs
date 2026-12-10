use super::*;
use kiana_mcp::auth_provider::{FetchInit, FetchResponse};

struct SourceCheckingFetch;

#[async_trait]
impl McpFetch for SourceCheckingFetch {
    async fn fetch(&self, _: &Url, _: FetchInit) -> Result<FetchResponse, McpTransportError> {
        panic!("OAuth discarded the source URL")
    }

    async fn validate_target(&self, source: &Url, target: &Url) -> Result<(), McpTransportError> {
        assert_eq!(source.host_str(), Some("mcp.example"));
        if target.path() == "/slow" {
            return std::future::pending().await;
        }
        Err(McpTransportError::network("rejected by inner fetch"))
    }

    async fn fetch_with_source(
        &self,
        source: &Url,
        target: &Url,
        init: FetchInit,
    ) -> Result<FetchResponse, McpTransportError> {
        assert_eq!(source.host_str(), Some("mcp.example"));
        assert_eq!(target.host_str(), Some("auth.example"));
        assert_eq!(init.timeout, Some(Duration::from_secs(1)));
        assert!(init.signal.is_some());
        std::future::pending().await
    }
}

#[tokio::test(start_paused = true)]
async fn timed_fetch_preserves_source_validation_and_request_budgets() {
    let fetch = timed_fetch(Arc::new(SourceCheckingFetch));
    let source = Url::parse("https://mcp.example/mcp").unwrap();
    let target = Url::parse("https://auth.example/oauth").unwrap();
    assert!(
        fetch
            .validate_target(&source, &target)
            .await
            .unwrap_err()
            .to_string()
            .contains("rejected by inner fetch")
    );

    let slow = Url::parse("https://auth.example/slow").unwrap();
    let start = tokio::time::Instant::now();
    assert_eq!(
        fetch
            .validate_target(&source, &slow)
            .await
            .unwrap_err()
            .name(),
        "TimeoutError"
    );
    let elapsed_ms = start.elapsed().as_millis();
    let budget_ms = u128::from(OAUTH_REQUEST_TIMEOUT_MS);
    assert!((budget_ms..=budget_ms + 1).contains(&elapsed_ms));

    let init = FetchInit::get()
        .with_timeout(Some(Duration::from_secs(1)))
        .with_signal(Some(CancellationToken::new()));
    let start = tokio::time::Instant::now();
    let Err(error) = fetch.fetch_with_source(&source, &target, init).await else {
        panic!("pending OAuth request should time out");
    };
    assert_eq!(error.name(), "TimeoutError");
    assert!((1_000..=1_001).contains(&start.elapsed().as_millis()));
}

#[test]
fn refuses_wildcard_callback_hosts() {
    for url in ["http://0.0.0.0/cb", "http://[::]/cb"] {
        let overrides = LoginOAuthOverrides {
            callback_url: Some(url),
            ..Default::default()
        };
        assert!(apply_login_oauth_overrides(McpOAuthSettings::default(), &overrides).is_err());
    }
}

#[cfg(windows)]
#[test]
fn uses_a_windows_directory_handle_that_can_update_lock_times() {
    let directory = tempfile::tempdir().unwrap();
    touch_lock(directory.path()).unwrap();
}
