#[path = "../../kiana-session/tests/common/mod.rs"]
mod session_harness;

use std::future::pending;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{Message, StopReason};
use kiana_coding_agent::web::http::{RedirectUrlCheck, WebFetchResponse};
use kiana_coding_agent::web::{
    FetchFailure, FetchOptions, WebFetchPreapproval, WebHttpRequest, WebHttpResponse,
    WebToolRuntime, WebTransport, WebTransportError, evaluate_web_fetch_domain_permission,
    fetch_urls, web_tools_extension_with_runtime,
};
use kiana_ext_api::types::InlineExtension;
use kiana_permissions::{
    PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy, RuleDecision,
    parse_cli_rule,
};
use kiana_session::agent_session::PromptOptions;
use serde_json::json;
use session_harness::{
    HarnessOptions, create_harness, faux_text_response, faux_tool_response, get_message_text,
    get_tool_result, run,
};

#[derive(Default)]
struct CountingTransport {
    calls: AtomicUsize,
    hang: AtomicBool,
}

#[async_trait]
impl WebTransport for CountingTransport {
    async fn execute(&self, request: WebHttpRequest) -> Result<WebHttpResponse, WebTransportError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.hang.load(Ordering::Relaxed) {
            pending::<()>().await;
        }
        Ok(WebHttpResponse {
            status: 200,
            headers: vec![("content-type".into(), "text/plain".into())],
            body: b"fetched fixture".to_vec(),
            final_url: request.url,
        })
    }

    async fn execute_for_fetch(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
    ) -> Result<WebFetchResponse, WebTransportError> {
        assert!(redirect_url_check.is_none());
        // Leave the timeout to the fetch layer under test.
        Ok(WebFetchResponse {
            response: self.execute(request).await?,
            redirect_targets: Vec::new(),
        })
    }
}

#[tokio::test]
async fn web_fetch_denied_timeout_deny_domain_never_calls_transport() {
    run(async {
        let transport = Arc::new(CountingTransport::default());
        let extension = web_tools_extension_with_runtime(WebToolRuntime {
            transport: transport.clone(),
            ..WebToolRuntime::default()
        });
        let InlineExtension::Named { factory, .. } = extension else {
            panic!("expected the registered Web tools extension");
        };
        let harness = create_harness(HarnessOptions {
            extension_factories: vec![factory],
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_permission_mode(PermissionMode::BypassPermissions);
        let deny = parse_cli_rule("WebFetch(domain:blocked.example)", RuleDecision::Deny).unwrap();
        harness.session.set_permission_rules(vec![deny.clone()]);

        let url = "https://blocked.example/wp16-deny";
        let cwd = harness.temp_dir.path();
        let engine = PermissionEngine::new(
            PermissionPolicy::new(PermissionMode::BypassPermissions, cwd).with_rule(deny),
        );
        let reason = "Permission denied by rule for tool 'web_fetch' (network).";
        assert_eq!(
            evaluate_web_fetch_domain_permission(url, &engine, cwd, WebFetchPreapproval::Default),
            PermissionDecision::Deny {
                reason: reason.into()
            },
        );

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("web_fetch", [("url".into(), json!(url))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt("Fetch the URL".into(), PromptOptions::default())
            .await
            .unwrap();

        let result = get_tool_result(&harness, "web_fetch");
        assert!(result.is_error, "expected a permission error: {result:?}");
        assert_eq!(
            get_message_text(&AgentMessage::Standard(Message::ToolResult(result))),
            reason
        );
        assert_eq!(transport.calls.load(Ordering::Relaxed), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn web_fetch_denied_timeout_timeout_is_not_cached() {
    let transport = Arc::new(CountingTransport::default());
    transport.hang.store(true, Ordering::Relaxed);
    let options = FetchOptions {
        timeout_ms: 50,
        ..FetchOptions::new(transport.clone())
    };
    // A public IP literal exercises URL validation without making a DNS or HTTP request.
    let urls = ["https://93.184.215.14/wp16-timeout".to_string()];
    let timed_out = tokio::time::timeout(Duration::from_secs(1), fetch_urls(&urls, &options))
        .await
        .expect("the overall fetch timeout must fire within one second");
    assert!(timed_out.pages.is_empty());
    assert_eq!(
        timed_out.failures,
        [FetchFailure {
            url: urls[0].clone(),
            reason: WebTransportError::Timeout { timeout_ms: 50 }.to_string(),
        }],
    );
    assert_eq!(transport.calls.load(Ordering::Relaxed), 1);

    // Preserve the cache key, including transport identity, across the retry.
    transport.hang.store(false, Ordering::Relaxed);
    let retried = fetch_urls(&urls, &options).await;
    assert_eq!(
        transport.calls.load(Ordering::Relaxed),
        2,
        "retry must miss the cache"
    );
    assert!(retried.failures.is_empty(), "{:?}", retried.failures);
    assert_eq!(retried.pages.len(), 1);
    assert_eq!(retried.pages[0].status, 200);
    assert_eq!(retried.pages[0].content, "fetched fixture");

    assert_eq!(fetch_urls(&urls, &options).await, retried);
    assert_eq!(
        transport.calls.load(Ordering::Relaxed),
        2,
        "the successful response should be cached"
    );
}
