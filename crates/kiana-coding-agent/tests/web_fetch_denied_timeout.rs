use std::future::pending;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_provider,
    faux_tool_call,
};
use kiana_ai::types::{AssistantContentBlock, Message, StopReason, UserContentBlock};
use kiana_coding_agent::web::http::{RedirectUrlCheck, WebFetchResponse};
use kiana_coding_agent::web::{
    FetchFailure, FetchOptions, WebFetchPreapproval, WebHttpRequest, WebHttpResponse,
    WebToolRuntime, WebTransport, WebTransportError, evaluate_web_fetch_domain_permission,
    fetch_urls, web_tools_extension_with_runtime,
};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_extensions::ExtensionHost;
use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy, RuleDecision,
    parse_cli_rule,
};
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::agent_session::PromptOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;
use tokio::task::LocalSet;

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
    LocalSet::new()
        .run_until(async {
            let _extension_host = ExtensionHost::new().unwrap();
            let temp = tempfile::tempdir().unwrap();
            let cwd = temp.path().to_string_lossy().into_owned();
            let settings = SettingsManager::in_memory(Default::default());
            let transport = Arc::new(CountingTransport::default());
            let extension = web_tools_extension_with_runtime(WebToolRuntime {
                transport: transport.clone(),
                ..WebToolRuntime::default()
            });
            #[allow(
                clippy::arc_with_non_send_sync,
                reason = "thread-local resource loader"
            )]
            let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                cwd: cwd.clone(),
                agent_dir: cwd.clone(),
                settings_manager: Some(settings.clone()),
                extension_factories: vec![extension],
                ..Default::default()
            }));
            loader.reload(None).await.unwrap();

            let faux = faux_provider();
            let mut runtime_options = CreateModelRuntimeOptions::with_credentials(Arc::new(
                AuthStorage::in_memory(Default::default()),
            ));
            runtime_options.refresh_on_create = Some(false);
            let runtime = ModelRuntime::create(runtime_options).await.unwrap();
            runtime
                .register_native_provider(faux.provider.clone())
                .unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(cwd.clone()),
                model: faux.get_model(None).cloned(),
                model_runtime: Some(runtime),
                resource_loader: Some(loader),
                session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                settings_manager: Some(settings),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            session.bind_extensions(Default::default()).await;
            session.set_permission_mode(PermissionMode::BypassPermissions);
            let deny =
                parse_cli_rule("WebFetch(domain:blocked.example)", RuleDecision::Deny).unwrap();
            session.set_permission_rules(vec![deny.clone()]);

            let url = "https://blocked.example/wp16-deny";
            let cwd = temp.path();
            let engine = PermissionEngine::new(
                PermissionPolicy::new(PermissionMode::BypassPermissions, cwd).with_rule(deny),
            );
            let reason = "Permission denied by rule for tool 'web_fetch' (network).";
            assert_eq!(
                evaluate_web_fetch_domain_permission(
                    url,
                    &engine,
                    cwd,
                    WebFetchPreapproval::Default
                ),
                PermissionDecision::Deny {
                    reason: reason.into()
                },
            );

            faux.set_responses(vec![
                FauxResponseStep::Message(faux_assistant_message(
                    AssistantContentBlock::ToolCall(faux_tool_call(
                        "web_fetch",
                        [("url".into(), json!(url))].into(),
                    )),
                    FauxAssistantMessageOptions {
                        stop_reason: Some(StopReason::ToolUse),
                        ..Default::default()
                    },
                )),
                FauxResponseStep::Message(faux_assistant_message("Done", Default::default())),
            ]);
            session
                .prompt("Fetch the URL".into(), PromptOptions::default())
                .await
                .unwrap();

            let result = session
                .messages()
                .into_iter()
                .rev()
                .find_map(|message| match message {
                    AgentMessage::Standard(Message::ToolResult(result))
                        if result.tool_name == "web_fetch" =>
                    {
                        Some(result)
                    }
                    _ => None,
                })
                .expect("web_fetch tool result");
            assert!(result.is_error, "expected a permission error: {result:?}");
            let [UserContentBlock::Text(text)] = result.content.as_slice() else {
                panic!("expected one denial message");
            };
            assert_eq!(text.text, reason);
            assert_eq!(transport.calls.load(Ordering::Relaxed), 0);
            session.dispose();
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
