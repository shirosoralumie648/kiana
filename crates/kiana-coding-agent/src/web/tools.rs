//! WebSearch / WebFetch 工具定义（第 12 周 web 集成的工具表接线）。
//!
//! `web::search`/`web::fetch` 是库层实现；本模块把它们包装成
//! [`ToolDefinition`](kiana_ext_api::types::ToolDefinition)，由
//! [`web_tools_extension`] 注册到扩展工具表。
//!
//! # 默认激活
//!
//! `web_fetch` 只依赖网络与 SSRF 校验，默认激活。
//!
//! `web_search` 从 `web.search` 读取凭据，并回退到 `BRAVE_API_KEY`、
//! `GOOGLE_CSE_API_KEY` + `GOOGLE_CSE_CX` 或 `BING_API_KEY`。有凭据才默认激活，
//! 避免没有 key 的会话多出永远失败的工具。需要强制启用/禁用时仍可用
//! `--tools web_search` / `--exclude-tools web_search` 覆盖。
//!
//! # 安全边界
//!
//! WebFetch 的每个 URL 都经过 `fetch::fetch_urls` 的三层 SSRF 校验；本模块不直接
//! 调用传输层。WebSearch 的端点来自引擎常量/配置，不做 DNS 预解析。

use std::cell::Cell;
use std::collections::HashSet;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::types::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_config::settings::schema::WebSearchSettings;
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::events::{ExtensionEventKind, ExtensionHandler};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::{ExtensionApi, ExtensionFactory, InlineExtension};
use serde::Serialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::web::fetch::{
    FetchFailure, FetchOptions, FetchedPage, MAX_FETCH_URLS, binary_extension, fetch_urls,
    truncate_chars,
};
use crate::web::http::{RedirectUrlCheck, ReqwestWebTransport, WebTransport, is_redirect};
use crate::web::search::{
    BingSearchEngine, BraveSearchEngine, GoogleCseEngine, SearchChain, SearchEngine, SearchQuery,
    SearchRecency,
};

const EXTRACTION_FALLBACK_CHARS: usize = 200;
const MAX_QUOTE_CHARS: usize = 125;
const DEFAULT_SEARCH_MAX_USES: usize = 8;

/// Model backend for prompt-guided extraction from fetched Markdown.
#[async_trait]
pub trait ExtractionModel: Send + Sync {
    async fn extract(
        &self,
        url: &str,
        markdown: &str,
        prompt: &str,
        signal: Option<&CancellationToken>,
    ) -> Result<String, String>;
}

/// Credentials and per-turn quota for `web_search`.
#[derive(Clone, PartialEq, Eq)]
pub struct WebSearchConfig {
    pub brave_api_key: Option<String>,
    pub google_cse_api_key: Option<String>,
    pub google_cse_cx: Option<String>,
    pub bing_api_key: Option<String>,
    pub max_uses: usize,
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            brave_api_key: None,
            google_cse_api_key: None,
            google_cse_cx: None,
            bing_api_key: None,
            max_uses: DEFAULT_SEARCH_MAX_USES,
        }
    }
}

impl From<WebSearchSettings> for WebSearchConfig {
    fn from(settings: WebSearchSettings) -> Self {
        Self::default().with_settings(settings)
    }
}

impl WebSearchConfig {
    fn with_settings(self, settings: WebSearchSettings) -> Self {
        Self {
            brave_api_key: settings.brave_api_key.or(self.brave_api_key),
            google_cse_api_key: settings.google_cse_api_key.or(self.google_cse_api_key),
            google_cse_cx: settings.google_cse_cx.or(self.google_cse_cx),
            bing_api_key: settings.bing_api_key.or(self.bing_api_key),
            max_uses: settings
                .max_uses
                .map(|limit| usize::try_from(limit).unwrap_or(usize::MAX))
                .unwrap_or(self.max_uses),
        }
    }

    fn with_env(&self, read_env: impl Fn(&str) -> Option<String>) -> Self {
        let resolve = |configured: &Option<String>, env_name| {
            configured
                .as_ref()
                .filter(|value| !value.trim().is_empty())
                .cloned()
                .or_else(|| read_env(env_name).filter(|value| !value.trim().is_empty()))
        };
        Self {
            brave_api_key: resolve(&self.brave_api_key, "BRAVE_API_KEY"),
            google_cse_api_key: resolve(&self.google_cse_api_key, "GOOGLE_CSE_API_KEY"),
            google_cse_cx: resolve(&self.google_cse_cx, "GOOGLE_CSE_CX"),
            bing_api_key: resolve(&self.bing_api_key, "BING_API_KEY"),
            max_uses: self.max_uses,
        }
    }
}

/// Dependencies and limits used by the Web tools.
#[derive(Clone)]
pub struct WebToolRuntime {
    pub transport: Arc<dyn WebTransport>,
    pub search_config: WebSearchConfig,
    pub extraction: Option<Arc<dyn ExtractionModel>>,
    pub binary_dir: Option<PathBuf>,
    /// Extract only when the Markdown exceeds this many Unicode characters.
    pub extract_threshold_chars: usize,
    /// Time budget for each extraction attempt.
    pub extraction_timeout: Duration,
    pub redirect_url_check: Option<RedirectUrlCheck>,
}

impl Default for WebToolRuntime {
    fn default() -> Self {
        Self::default_with_redirect_check(None)
    }
}

impl WebToolRuntime {
    pub fn default_with_redirect_check(redirect_url_check: Option<RedirectUrlCheck>) -> Self {
        // Keep the transport identity stable across calls and sessions for the fetch cache.
        static TRANSPORT: OnceLock<Arc<dyn WebTransport>> = OnceLock::new();
        Self {
            transport: Arc::clone(TRANSPORT.get_or_init(|| Arc::new(ReqwestWebTransport::new()))),
            search_config: WebSearchConfig::default(),
            extraction: None,
            binary_dir: None,
            extract_threshold_chars: 200,
            extraction_timeout: Duration::from_secs(15),
            redirect_url_check,
        }
    }
}

/// 注册 `web_search`/`web_fetch` 的内联扩展工厂。
pub fn web_tools_extension() -> InlineExtension {
    web_tools_extension_with_redirect_url_check(None)
}

/// 注册 Web 工具，并为 `web_fetch` 的重定向目标安装会话权限检查。
pub fn web_tools_extension_with_redirect_url_check(
    redirect_url_check: Option<RedirectUrlCheck>,
) -> InlineExtension {
    web_tools_extension_with_runtime(WebToolRuntime::default_with_redirect_check(
        redirect_url_check,
    ))
}

/// Register the Web tools with injected dependencies.
pub fn web_tools_extension_with_runtime(runtime: WebToolRuntime) -> InlineExtension {
    let factory: ExtensionFactory = Arc::new(move |kiana: Arc<dyn ExtensionApi>| {
        let runtime = runtime.clone();
        Box::pin(async move {
            let turn_usage = Arc::new(AtomicUsize::new(0));
            kiana.register_tool(web_search_tool_definition_with_runtime(
                &runtime.search_config,
                Arc::clone(&runtime.transport),
                Arc::clone(&turn_usage),
            ));
            let _ = kiana.on(
                ExtensionEventKind::TurnStart,
                ExtensionHandler::Standard(Arc::new({
                    let turn_usage = Arc::clone(&turn_usage);
                    move |_, _| {
                        turn_usage.store(0, Ordering::Relaxed);
                        Box::pin(async { Ok(None) })
                    }
                })),
            );
            // Read merged settings once the session API is bound.
            let session_start = Rc::new(Cell::<Option<Unsubscribe>>::new(None));
            session_start.set(Some(kiana.on(
                ExtensionEventKind::SessionStart,
                ExtensionHandler::Standard(Arc::new({
                    let kiana = Arc::clone(&kiana);
                    let config = runtime.search_config.clone();
                    let transport = Arc::clone(&runtime.transport);
                    let session_start = Rc::clone(&session_start);
                    move |_, _| {
                        if let Some(settings) = kiana.get_settings().web.and_then(|web| web.search)
                        {
                            let session_config = config.clone().with_settings(settings);
                            if session_config != config {
                                kiana.register_tool(web_search_tool_definition_with_runtime(
                                    &session_config,
                                    Arc::clone(&transport),
                                    Arc::clone(&turn_usage),
                                ));
                                // Sync the new definition while the API handle is still live.
                                kiana.get_all_tools();
                            }
                        }
                        if let Some(unsubscribe) = session_start.take() {
                            unsubscribe();
                        }
                        Box::pin(async { Ok(None) })
                    }
                })),
            )));
            kiana.register_tool(web_fetch_tool_definition_with_runtime(runtime));
        })
    });
    InlineExtension::Named {
        name: "web-tools".to_string(),
        factory,
        // 扩展本身保持隐藏：它的价值在工具表里，不需要在扩展列表占一行。
        hidden: Some(true),
        replaceable: None,
        builtin: None,
    }
}

/// 是否至少配置了一个官方搜索引擎 API key。
///
/// Brave 只需 `BRAVE_API_KEY`；Google CSE 需要 `GOOGLE_CSE_API_KEY` +
/// `GOOGLE_CSE_CX` 成对出现；Bing 只需 `BING_API_KEY`。
pub fn search_api_key_configured() -> bool {
    search_api_key_configured_with(&WebSearchConfig::default())
}

/// Whether settings and environment variables enable any search engine.
pub fn search_api_key_configured_with(config: &WebSearchConfig) -> bool {
    let resolved = config.with_env(|name| std::env::var(name).ok());
    resolved.brave_api_key.is_some()
        || resolved.bing_api_key.is_some()
        || (resolved.google_cse_api_key.is_some() && resolved.google_cse_cx.is_some())
}

fn tool_error(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: None,
        stack: None,
    }
}

fn text_result(text: String, details: Value) -> AgentToolResult<Value> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        })],
        details,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn object_schema(properties: Value, required: Vec<&str>) -> Value {
    serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// `web_search` 工具定义。
pub fn web_search_tool_definition() -> ToolDefinition {
    web_search_tool_definition_with_executor(WebSearchExecutor {
        chain: build_search_chain(),
        max_uses: DEFAULT_SEARCH_MAX_USES,
        turn_usage: Arc::new(AtomicUsize::new(0)),
    })
}

fn web_search_tool_definition_with_runtime(
    config: &WebSearchConfig,
    transport: Arc<dyn WebTransport>,
    turn_usage: Arc<AtomicUsize>,
) -> ToolDefinition {
    web_search_tool_definition_with_executor(WebSearchExecutor {
        chain: build_search_chain_with(config, transport),
        max_uses: config.max_uses,
        turn_usage,
    })
}

fn web_search_tool_definition_with_executor(executor: WebSearchExecutor) -> ToolDefinition {
    ToolDefinition {
        name: "web_search".to_string(),
        label: "Web Search".to_string(),
        description: "Search the web through the configured search engine chain \
            (Brave / Google CSE / Bing). Returns normalized title, URL and snippet."
            .to_string(),
        prompt_snippet: Some("search the web".to_string()),
        prompt_guidelines: None,
        parameters: object_schema(
            serde_json::json!({
                "query": {"type": "string", "description": "Search query"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 20},
                "allowed_domains": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Only include results from these domains and their subdomains"
                },
                "blocked_domains": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Exclude results from these domains and their subdomains"
                },
                "recency": {"type": "string", "enum": ["day", "week", "month", "year"]},
            }),
            vec!["query"],
        ),
        constrained_sampling: None,
        render_shell: None,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(!executor.chain.ordered_ids().is_empty()),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(executor),
        render_call: None,
        render_result: None,
    }
}

/// `web_fetch` 工具定义。
pub fn web_fetch_tool_definition() -> ToolDefinition {
    web_fetch_tool_definition_with_runtime(WebToolRuntime::default())
}

fn web_fetch_tool_definition_with_runtime(runtime: WebToolRuntime) -> ToolDefinition {
    ToolDefinition {
        name: "web_fetch".to_string(),
        label: "Web Fetch".to_string(),
        description: "Fetch one or more http(s) URLs in parallel, convert HTML to Markdown, \
            and save binary responses to files. Provide a prompt to extract information when \
            an extraction model is configured. Private/link-local/cloud-metadata \
            addresses are rejected."
            .to_string(),
        prompt_snippet: Some("fetch web pages".to_string()),
        prompt_guidelines: None,
        parameters: object_schema(
            serde_json::json!({
                "url": {"type": "string"},
                "prompt": {"type": "string"},
                "urls": {
                    "type": "array",
                    "items": {"type": "string"},
                    "maxItems": MAX_FETCH_URLS,
                },
            }),
            Vec::new(),
        ),
        constrained_sampling: None,
        render_shell: None,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        // 只依赖网络与 SSRF 校验，默认激活。
        default_active: Some(true),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(WebFetchExecutor { runtime }),
        render_call: None,
        render_result: None,
    }
}

struct WebSearchExecutor {
    chain: SearchChain,
    max_uses: usize,
    turn_usage: Arc<AtomicUsize>,
}

impl WebSearchExecutor {
    async fn search(&self, params: Value) -> Result<AgentToolResult<Value>, AgentToolError> {
        let query = params
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .ok_or_else(|| tool_error("web_search requires a non-empty `query`"))?;
        let mut query = SearchQuery::new(query);
        if let Some(limit) = params.get("limit").and_then(Value::as_u64) {
            query.limit = limit.clamp(1, 20) as usize;
        }
        query.allowed_domains = search_domains_from_params(&params, "allowed_domains")?;
        query.blocked_domains = search_domains_from_params(&params, "blocked_domains")?;
        query.validate_domain_filters().map_err(tool_error)?;
        if let Some(recency) = params.get("recency") {
            query.recency = Some(
                SearchRecency::parse(recency.as_str().unwrap_or_default()).map_err(tool_error)?,
            );
        }

        if self
            .turn_usage
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                (used < self.max_uses).then(|| used + 1)
            })
            .is_err()
        {
            let code = "web_search_max_uses_exceeded";
            let mut result = text_result(
                format!(
                    "{code}: web_search reached max_uses = {} for this turn",
                    self.max_uses
                ),
                serde_json::json!({"code": code, "max_uses": self.max_uses}),
            );
            result.is_error = Some(true);
            return Ok(result);
        }

        let response = self
            .chain
            .run(&query)
            .await
            .map_err(|error| tool_error(error.to_string()))?;
        let mut text = String::new();
        for (index, result) in response.results.iter().enumerate() {
            text.push_str(&format!(
                "{}. {}\n   {}\n   {}\n",
                index + 1,
                result.title,
                result.url,
                result.snippet
            ));
        }
        if text.is_empty() {
            text.push_str("(no results)");
        }
        Ok(text_result(
            text,
            serde_json::to_value(&response).unwrap_or(Value::Null),
        ))
    }
}

fn search_domains_from_params(params: &Value, name: &str) -> Result<Vec<String>, AgentToolError> {
    let Some(domains) = params.get(name) else {
        return Ok(Vec::new());
    };
    domains
        .as_array()
        .ok_or_else(|| tool_error(format!("`{name}` must be an array of strings")))?
        .iter()
        .map(|domain| {
            domain
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| tool_error(format!("`{name}` must contain strings")))
        })
        .collect()
}

#[async_trait]
impl ToolDefinitionExecute for WebSearchExecutor {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> kiana_ext_api::BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(cancellable(signal, self.search(params)))
    }
}

fn build_search_chain() -> SearchChain {
    let runtime = WebToolRuntime::default();
    build_search_chain_with(&runtime.search_config, runtime.transport)
}

/// Build the search chain using settings first and environment variables as fallback.
pub fn build_search_chain_with(
    config: &WebSearchConfig,
    transport: Arc<dyn WebTransport>,
) -> SearchChain {
    build_search_chain_from_resolved(config.with_env(|name| std::env::var(name).ok()), transport)
}

fn build_search_chain_from_resolved(
    config: WebSearchConfig,
    transport: Arc<dyn WebTransport>,
) -> SearchChain {
    let brave = config.brave_api_key.map(|key| {
        Arc::new(BraveSearchEngine::new(Arc::clone(&transport), key)) as Arc<dyn SearchEngine>
    });
    let google = config
        .google_cse_api_key
        .zip(config.google_cse_cx)
        .map(|(key, cx)| {
            Arc::new(GoogleCseEngine::new(Arc::clone(&transport), key, cx)) as Arc<dyn SearchEngine>
        });
    let bing = config
        .bing_api_key
        .map(|key| Arc::new(BingSearchEngine::new(transport, key)) as Arc<dyn SearchEngine>);
    SearchChain::new(
        brave,
        google.into_iter().collect(),
        bing.into_iter().collect(),
    )
}

struct WebFetchExecutor {
    runtime: WebToolRuntime,
}

#[async_trait]
impl ToolDefinitionExecute for WebFetchExecutor {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> kiana_ext_api::BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(cancellable(signal, self.fetch(params, signal)))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebFetchPageDetails {
    #[serde(flatten)]
    page: FetchedPage,
    #[serde(skip_serializing_if = "Option::is_none")]
    extraction_diagnostic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    binary_persistence_error: Option<String>,
}

#[derive(Serialize)]
struct WebFetchDetails {
    pages: Vec<WebFetchPageDetails>,
    failures: Vec<FetchFailure>,
}

impl WebFetchExecutor {
    async fn fetch(
        &self,
        params: Value,
        signal: Option<&CancellationToken>,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        let urls = fetch_urls_from_params(&params)?;
        if urls.is_empty() {
            return Err(tool_error("web_fetch requires `url` or a non-empty `urls`"));
        }
        if urls.len() > MAX_FETCH_URLS {
            return Err(tool_error(format!(
                "web_fetch accepts at most {MAX_FETCH_URLS} URLs per call"
            )));
        }
        let prompt = params
            .get("prompt")
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| tool_error("`prompt` must be a string"))
            })
            .transpose()?;
        let options = FetchOptions {
            redirect_url_check: self.runtime.redirect_url_check.clone(),
            ..FetchOptions::new(Arc::clone(&self.runtime.transport))
        };
        let batch = fetch_urls(&urls, &options).await;
        let mut pages = Vec::with_capacity(batch.pages.len());
        let mut text = String::new();
        for page in batch.pages {
            let details = self.process_page(page, prompt, signal).await;
            let page = &details.page;
            text.push_str(&format!(
                "## {} (status {})\n{}\n",
                page.final_url, page.status, page.content
            ));
            if page.truncated {
                text.push_str("\n[Content truncated]\n");
            }
            if let Some(diagnostic) = &details.extraction_diagnostic {
                text.push_str(&format!("\n[{diagnostic}]\n"));
            }
            if let Some(path) = &details.saved_path {
                text.push_str(&format!("\n[Binary content also saved to {path}]\n"));
            }
            if let Some(error) = &details.binary_persistence_error {
                text.push_str(&format!("\n[binary_persistence_failed: {error}]\n"));
            }
            text.push('\n');
            pages.push(details);
        }
        for failure in &batch.failures {
            text.push_str(&format!(
                "## {} (failed)\n{}\n\n",
                failure.url, failure.reason
            ));
        }
        if text.is_empty() {
            text.push_str("(no pages)");
        }
        let is_error = pages.is_empty();
        // Build a structured Value. The tool result's JSON encoding uses kiana_json.
        let details = serde_json::to_value(WebFetchDetails {
            pages,
            failures: batch.failures,
        })
        .map_err(|error| tool_error(format!("failed to build web fetch result: {error}")))?;
        let mut result = text_result(text, details);
        if is_error {
            result.is_error = Some(true);
        }
        Ok(result)
    }

    async fn process_page(
        &self,
        page: FetchedPage,
        prompt: Option<&str>,
        signal: Option<&CancellationToken>,
    ) -> WebFetchPageDetails {
        let mut details = WebFetchPageDetails {
            page,
            extraction_diagnostic: None,
            saved_path: None,
            binary_persistence_error: None,
        };
        let page = &mut details.page;
        if let (Some(bytes), Some(mime_type)) = (page.binary_bytes.take(), &page.mime_type) {
            page.content = format!("Binary content ({mime_type}, {} bytes)", page.bytes);
            match persist_binary_content(bytes, mime_type, self.runtime.binary_dir.clone()).await {
                Ok(path) => details.saved_path = Some(path.to_string_lossy().into_owned()),
                Err(error) => details.binary_persistence_error = Some(error.to_string()),
            }
        } else if let Some(prompt) = prompt
            && !is_redirect(page.status)
        {
            let diagnostic = match self.runtime.extraction.as_deref() {
                Some(model) => {
                    if page
                        .content
                        .chars()
                        .nth(self.runtime.extract_threshold_chars)
                        .is_none()
                    {
                        return details;
                    }
                    match self.extract(model, page, prompt, signal).await {
                        Ok(summary) => {
                            page.content = summary;
                            page.truncated = false;
                            return details;
                        }
                        Err(error) => format!(
                            "extraction_failed: {}",
                            truncate_chars(&error, MAX_QUOTE_CHARS).0
                        ),
                    }
                }
                None => "Prompt extraction unavailable: no extraction model configured".to_string(),
            };
            let (preview, truncated) = truncate_chars(&page.content, EXTRACTION_FALLBACK_CHARS);
            page.content = preview;
            page.truncated |= truncated;
            details.extraction_diagnostic = Some(diagnostic);
        }
        details
    }

    async fn extract(
        &self,
        model: &dyn ExtractionModel,
        page: &FetchedPage,
        prompt: &str,
        signal: Option<&CancellationToken>,
    ) -> Result<String, String> {
        let timeout = self.runtime.extraction_timeout;
        let attempt = |prompt| async move {
            tokio::time::timeout(
                timeout,
                model.extract(&page.final_url, &page.content, prompt, signal),
            )
            .await
            .map_err(|_| format!("model timed out after {} ms", timeout.as_millis()))?
        };
        let summary = attempt(prompt).await?;
        if quote_windows(&summary).next().is_none() {
            return Ok(summary);
        }
        let source_windows: HashSet<_> = quote_windows(&page.content)
            .map(|range| &page.content[range])
            .collect();
        if !quote_windows(&summary).any(|range| source_windows.contains(&summary[range])) {
            return Ok(summary);
        }

        let retry_prompt = format!(
            "{prompt}\n\nParaphrase the source. Every verbatim excerpt, even without quotation marks, must be at most {MAX_QUOTE_CHARS} characters."
        );
        let summary = attempt(&retry_prompt).await?;
        Ok(remove_overlong_quotes(summary, &source_windows))
    }
}

/// Every overlong verbatim run contains a matching window of 126 Unicode characters.
fn quote_windows(text: &str) -> impl Iterator<Item = Range<usize>> {
    text.char_indices()
        .zip(text.char_indices().skip(MAX_QUOTE_CHARS))
        .map(|((start, _), (end, last))| start..end + last.len_utf8())
}

fn remove_overlong_quotes(summary: String, source_windows: &HashSet<&str>) -> String {
    let mut omitted: Vec<Range<usize>> = Vec::new();
    for range in
        quote_windows(&summary).filter(|range| source_windows.contains(&summary[range.clone()]))
    {
        if let Some(previous) = omitted.last_mut()
            && range.start <= previous.end
        {
            previous.end = range.end;
        } else {
            omitted.push(range);
        }
    }
    if omitted.is_empty() {
        return summary;
    }
    let mut output = String::new();
    let mut start = 0;
    for range in omitted {
        output.push_str(&summary[start..range.start]);
        output.push_str("[Source quote omitted: exceeds 125 characters]");
        start = range.end;
    }
    output.push_str(&summary[start..]);
    output
}

/// Save a binary response with a MIME-derived extension and return its path.
pub async fn persist_binary_content(
    bytes: Vec<u8>,
    mime_type: &str,
    binary_dir: Option<PathBuf>,
) -> io::Result<PathBuf> {
    let media_type = mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let extension = binary_extension(&media_type).unwrap_or("bin");
    tokio::task::spawn_blocking(move || {
        let id = kiana_ai::utils::uuid::uuidv7(None).map_err(io::Error::other)?;
        let owns_dir = binary_dir.is_none();
        let dir = binary_dir
            .unwrap_or_else(|| std::env::temp_dir().join(format!("kiana-web-fetch-{id}")));
        let mut directory = DirBuilder::new();
        directory.recursive(!owns_dir);
        let mut file = OpenOptions::new();
        file.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            directory.mode(0o700);
            file.mode(0o600);
        }
        directory.create(&dir)?;
        let path = dir.join(format!("web-fetch-{id}.{extension}"));
        let result = file.open(&path).and_then(|mut file| {
            let result = file.write_all(&bytes);
            drop(file);
            if result.is_err() {
                let _ = fs::remove_file(&path);
            }
            result
        });
        if result.is_err() && owns_dir {
            let _ = fs::remove_dir(&dir);
        }
        result.map(|()| path)
    })
    .await
    .map_err(io::Error::other)?
}

/// 在取消信号与工具工作之间做 `biased` 选择：已取消的调用即使工作已经就绪也优先
/// 返回 `Operation aborted`，与 read/find 等工具一致。
async fn cancellable<T, F>(signal: Option<&CancellationToken>, work: F) -> Result<T, AgentToolError>
where
    F: std::future::Future<Output = Result<T, AgentToolError>>,
{
    match signal {
        Some(token) => tokio::select! {
            biased;
            _ = token.cancelled() => Err(tool_error("Operation aborted")),
            result = work => result,
        },
        None => work.await,
    }
}

fn fetch_urls_from_params(params: &Value) -> Result<Vec<String>, AgentToolError> {
    if let Some(urls) = params.get("urls").and_then(Value::as_array)
        && !urls.is_empty()
    {
        return urls
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| tool_error("`urls` must contain strings"))
            })
            .collect();
    }
    if let Some(url) = params.get("url").and_then(Value::as_str) {
        return Ok(vec![url.to_string()]);
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::test_support::{ScriptedTransport, response};
    use std::collections::VecDeque;
    use std::path::Path;
    use std::sync::Mutex;

    const FETCH_URL: &str = "https://93.184.216.34/extraction";
    const PROMPT: &str = "Summarize the main finding";

    #[derive(Default)]
    struct ScriptedExtraction {
        responses: Mutex<VecDeque<Result<String, String>>>,
        calls: Mutex<Vec<(String, String, String)>>,
        delay: Duration,
    }

    impl ScriptedExtraction {
        fn new(responses: impl IntoIterator<Item = Result<String, String>>) -> Arc<Self> {
            Arc::new(Self {
                responses: Mutex::new(responses.into_iter().collect()),
                ..Self::default()
            })
        }
    }

    #[async_trait]
    impl ExtractionModel for ScriptedExtraction {
        async fn extract(
            &self,
            url: &str,
            markdown: &str,
            prompt: &str,
            _signal: Option<&CancellationToken>,
        ) -> Result<String, String> {
            self.calls.lock().unwrap().push((
                url.to_string(),
                markdown.to_string(),
                prompt.to_string(),
            ));
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("scripted extraction response")
        }
    }

    fn fetch_runtime(content_type: &str, body: impl AsRef<[u8]>) -> WebToolRuntime {
        WebToolRuntime {
            transport: ScriptedTransport::new(vec![Ok(response(FETCH_URL, content_type, body))]),
            ..WebToolRuntime::default()
        }
    }

    async fn run_prompted_fetch(runtime: WebToolRuntime) -> AgentToolResult<Value> {
        WebFetchExecutor { runtime }
            .fetch(
                serde_json::json!({"url": FETCH_URL, "prompt": PROMPT}),
                None,
            )
            .await
            .expect("web_fetch result")
    }

    fn result_text(result: &AgentToolResult<Value>) -> &str {
        let UserContentBlock::Text(text) = &result.content[0] else {
            panic!("expected text content");
        };
        &text.text
    }

    #[tokio::test]
    async fn web_fetch_extraction_calls_model_and_returns_summary() {
        let source = "Source detail. ".repeat(20);
        let summary = "A concise finding.";
        let model = ScriptedExtraction::new([Ok(summary.to_string())]);
        let result = run_prompted_fetch(WebToolRuntime {
            extraction: Some(model.clone()),
            ..fetch_runtime("text/html", format!("<p>{}</p>", source.trim_end()))
        })
        .await;

        let schema = web_fetch_tool_definition().parameters;
        assert_eq!(schema["properties"]["prompt"]["type"], "string");
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&"prompt".into())
        );
        let calls = model.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, FETCH_URL);
        assert_eq!(calls[0].1, source.trim_end());
        assert_eq!(calls[0].2, PROMPT);
        assert_eq!(result.is_error, None);
        assert!(result_text(&result).contains(summary));
        assert!(!result_text(&result).contains(source.trim_end()));
        assert_eq!(result.details["pages"][0]["content"], summary);
    }

    #[tokio::test]
    async fn web_fetch_extraction_enforces_125_char_quote_limit() {
        let overlong = "原".repeat(126);
        let second_overlong = "文".repeat(140);
        let allowed = "短".repeat(125);
        let source = format!("{overlong}\n\n{second_overlong}\n\n{allowed}");
        let model = ScriptedExtraction::new([
            Ok(format!("Opening: ‘{overlong}’.")),
            Ok(format!(
                "Summary before {overlong} and \"{second_overlong}\". Summary after ‘{allowed}’."
            )),
        ]);
        let result = run_prompted_fetch(WebToolRuntime {
            extraction: Some(model.clone()),
            ..fetch_runtime("text/plain", source)
        })
        .await;

        let calls = model.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].2, PROMPT);
        assert!(calls[1].2.starts_with(PROMPT));
        assert!(calls[1].2.contains("at most 125 characters"));
        let content = result.details["pages"][0]["content"].as_str().unwrap();
        assert!(result_text(&result).contains(content));
        assert!(!content.contains(&overlong));
        assert!(!content.contains(&second_overlong));
        assert!(content.contains(&allowed));
        assert!(content.contains("Summary before"));
        assert!(content.contains("Summary after"));
        assert_eq!(content.matches("Source quote omitted").count(), 2);
    }

    #[tokio::test]
    async fn web_fetch_extraction_falls_back_on_model_error_with_diagnostic() {
        let source = "正文".repeat(130);
        let model = ScriptedExtraction::new([Err("model offline".to_string())]);
        let result = run_prompted_fetch(WebToolRuntime {
            extraction: Some(model.clone()),
            ..fetch_runtime("text/plain", &source)
        })
        .await;

        assert_eq!(model.calls.lock().unwrap().len(), 1);
        assert_ne!(result.is_error, Some(true));
        assert_eq!(result.details["pages"][0]["content"], "正文".repeat(100));
        assert_eq!(result.details["pages"][0]["truncated"], true);
        assert_eq!(
            result.details["pages"][0]["extractionDiagnostic"],
            "extraction_failed: model offline"
        );
        assert!(result_text(&result).contains("[extraction_failed: model offline]"));
        assert!(!result_text(&result).contains(&source));
    }

    #[tokio::test(start_paused = true)]
    async fn web_fetch_extraction_falls_back_on_model_timeout() {
        let model = Arc::new(ScriptedExtraction {
            delay: Duration::from_secs(60),
            ..ScriptedExtraction::default()
        });
        let result = run_prompted_fetch(WebToolRuntime {
            extraction: Some(model.clone()),
            extraction_timeout: Duration::from_millis(10),
            ..fetch_runtime("text/plain", "x".repeat(201))
        })
        .await;

        assert_eq!(model.calls.lock().unwrap().len(), 1);
        assert_ne!(result.is_error, Some(true));
        assert_eq!(result.details["pages"][0]["content"], "x".repeat(200));
        assert!(result_text(&result).contains("[extraction_failed: model timed out after 10 ms]"));
    }

    #[tokio::test]
    async fn web_fetch_extraction_notes_when_unconfigured() {
        let source = "This is source Markdown. ".repeat(20);
        let result = run_prompted_fetch(fetch_runtime("text/markdown", &source)).await;

        assert_ne!(result.is_error, Some(true));
        assert_eq!(result.details["pages"][0]["content"], &source[..200]);
        assert!(
            result_text(&result)
                .trim_end()
                .ends_with("[Prompt extraction unavailable: no extraction model configured]")
        );
        assert!(!result_text(&result).contains(&source));
    }

    #[tokio::test]
    async fn web_fetch_extraction_skips_markdown_at_the_threshold() {
        let model = ScriptedExtraction::new([]);
        let result = run_prompted_fetch(WebToolRuntime {
            extraction: Some(model.clone()),
            extract_threshold_chars: 3,
            ..fetch_runtime("text/plain", "短文章")
        })
        .await;

        assert!(model.calls.lock().unwrap().is_empty());
        assert_eq!(result.details["pages"][0]["content"], "短文章");
    }

    #[tokio::test]
    async fn web_fetch_extraction_persists_binary_pdf_with_extension() {
        let bytes = b"%PDF-1.7\n\x00\xff\n%%EOF\n";
        let directory = tempfile::tempdir().expect("temporary binary directory");
        let model = ScriptedExtraction::new([]);
        let result = run_prompted_fetch(WebToolRuntime {
            extraction: Some(model.clone()),
            binary_dir: Some(directory.path().to_path_buf()),
            ..fetch_runtime("application/pdf", bytes)
        })
        .await;

        assert!(model.calls.lock().unwrap().is_empty());
        assert_ne!(result.is_error, Some(true));
        let details = &result.details["pages"][0];
        assert_eq!(details["mimeType"], "application/pdf");
        assert!(details.get("binaryBytes").is_none());
        let path = Path::new(details["savedPath"].as_str().expect("saved path"));
        assert_eq!(path.parent(), Some(directory.path()));
        assert_eq!(path.extension().unwrap(), "pdf");
        assert!(result_text(&result).contains(&format!("also saved to {}", path.display())));
        assert_eq!(fs::read(path).expect("saved PDF"), bytes);
    }

    #[tokio::test]
    async fn web_fetch_extraction_saves_octet_stream_in_a_temp_subdirectory() {
        let bytes = b"\x00\xff\x80";
        let result = run_prompted_fetch(fetch_runtime("application/octet-stream", bytes)).await;
        let path = Path::new(
            result.details["pages"][0]["savedPath"]
                .as_str()
                .expect("saved path"),
        );
        let directory = path.parent().expect("binary directory");
        let contents = fs::read(path).expect("saved binary file");
        fs::remove_file(path).expect("remove saved binary file");
        fs::remove_dir(directory).expect("remove binary directory");

        assert_eq!(directory.parent(), Some(std::env::temp_dir().as_path()));
        assert_eq!(path.extension().unwrap(), "bin");
        assert_eq!(contents, bytes);
    }

    #[test]
    fn tool_definitions_have_object_schemas() {
        for tool in [web_search_tool_definition(), web_fetch_tool_definition()] {
            assert!(tool.parameters.is_object(), "{}", tool.name);
            assert!(!tool.name.is_empty());
        }
    }

    #[test]
    fn web_fetch_is_active_by_default() {
        assert_eq!(web_fetch_tool_definition().default_active, Some(true));
    }

    #[test]
    fn web_search_default_activation_follows_api_key_presence() {
        // `search_api_key_configured` 与工具定义的默认值必须使用同一判定，避免
        // “有 key 但工具被隐藏”或“无 key 但工具默认激活”两类漂移。
        assert_eq!(
            web_search_tool_definition().default_active,
            Some(search_api_key_configured())
        );
    }

    #[tokio::test]
    async fn web_search_filters_and_max_uses_reset_across_turns() {
        use kiana_config::settings::SettingsManager;
        use kiana_ext_api::events::{ExtensionEvent, TurnStartEvent, TurnStartEventType};
        use kiana_extensions::{engine, runner};
        use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
        use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
        use kiana_session_core::session_manager::SessionManager;

        tokio::task::LocalSet::new()
            .run_until(async {
                let js = std::rc::Rc::new(engine::JsEngine::new().expect("JS engine"));
                engine::install(&js).expect("engine prelude");
                runner::context::install(&js).expect("extension context");
                runner::dispatch::install(js.clone()).expect("extension dispatcher");

                for (settings_limit, max_uses) in [(None, 8), (Some(2), 2)] {
                    let mut settings = serde_json::json!({
                        "web": {"search": {"braveApiKey": "settings-key"}}
                    });
                    if let Some(limit) = settings_limit {
                        settings["web"]["search"]["maxUses"] = serde_json::json!(limit);
                    }
                    let settings_manager =
                        SettingsManager::in_memory(serde_json::from_value(settings).unwrap());
                    let root = tempfile::tempdir().expect("temporary session directory");
                    let cwd = root.path().to_string_lossy().into_owned();
                    let body = r#"{"web":{"results":[
                        {"title":"exact","url":"https://example.com/"},
                        {"title":"subdomain","url":"https://sub.example.com/"},
                        {"title":"suffix lookalike","url":"https://badexample.com/"}
                    ]}}"#;
                    let scripted_response = Ok(response("", "application/json", body));
                    let transport = ScriptedTransport::new(vec![scripted_response; max_uses + 1]);
                    let runtime = WebToolRuntime {
                        transport: transport.clone(),
                        ..WebToolRuntime::default()
                    };
                    let loader =
                        Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                            cwd: cwd.clone(),
                            agent_dir: cwd.clone(),
                            settings_manager: Some(settings_manager.clone()),
                            extension_factories: vec![web_tools_extension_with_runtime(runtime)],
                            ..Default::default()
                        }));
                    loader.reload(None).await.expect("load extensions");
                    let session = create_agent_session(CreateAgentSessionOptions {
                        cwd: Some(cwd.clone()),
                        agent_dir: Some(cwd.clone()),
                        settings_manager: Some(settings_manager),
                        resource_loader: Some(loader),
                        session_manager: Some(
                            SessionManager::in_memory(&cwd, None, None).expect("session storage"),
                        ),
                        ..Default::default()
                    })
                    .await
                    .expect("create session")
                    .session;
                    session.bind_extensions(Default::default()).await;
                    assert!(
                        session
                            .get_active_tool_names()
                            .iter()
                            .any(|name| name == "web_search")
                    );
                    let tool = session
                        .get_tool_definition("web_search")
                        .expect("registered search");
                    assert_eq!(tool.default_active, Some(true));
                    let runner = session.extension_runner();
                    let execute = |params| {
                        tool.execute.execute(
                            "search",
                            params,
                            None,
                            None,
                            runner.create_tool_context("search", None),
                        )
                    };
                    let turn_start = |turn_index| {
                        runner.emit(ExtensionEvent::TurnStart(TurnStartEvent {
                            event_type: TurnStartEventType::TurnStart,
                            turn_index,
                            timestamp: 0,
                        }))
                    };
                    turn_start(0).await.expect("first turn starts");
                    let error = execute(serde_json::json!({
                        "query": "query",
                        "allowed_domains": ["example.com"],
                        "blocked_domains": ["badexample.com"],
                    }))
                    .await
                    .expect_err("conflicting domains");
                    assert_eq!(
                        error.message,
                        "allowed_domains and blocked_domains cannot both be specified"
                    );
                    assert!(transport.requests().is_empty());

                    let params = serde_json::json!({
                        "query": "query",
                        "allowed_domains": ["EXAMPLE.COM"],
                        "blocked_domains": [],
                    });
                    for _ in 0..max_uses {
                        let result = execute(params.clone()).await.expect("search within quota");
                        assert_eq!(result.is_error, None);
                        assert_eq!(result.details["results"].as_array().unwrap().len(), 2);
                        assert!(!result_text(&result).contains("badexample.com"));
                    }
                    let result = execute(params.clone())
                        .await
                        .expect("structured quota error");
                    assert_eq!(result.is_error, Some(true));
                    assert_eq!(result.details["code"], "web_search_max_uses_exceeded");
                    assert_eq!(result.details["max_uses"], max_uses);
                    assert_eq!(transport.requests().len(), max_uses);

                    turn_start(1).await.expect("next turn starts");
                    let result = execute(params).await.expect("search in new turn");
                    assert_eq!(result.is_error, None);
                    let requests = transport.requests();
                    assert_eq!(requests.len(), max_uses + 1);
                    assert!(requests[0].headers.iter().any(|(name, value)| {
                        name == "x-subscription-token" && value == "settings-key"
                    }));
                }
            })
            .await;
    }

    #[tokio::test]
    async fn web_search_keys_settings_override_env_and_control_default_active() {
        let config = WebSearchConfig::from(WebSearchSettings {
            brave_api_key: Some("settings-key".into()),
            google_cse_api_key: Some(" ".into()),
            google_cse_cx: Some("settings-cx".into()),
            ..Default::default()
        });
        let resolved = config.with_env(|name| match name {
            "BRAVE_API_KEY" => Some("env-brave".into()),
            "GOOGLE_CSE_API_KEY" => Some("env-google".into()),
            "GOOGLE_CSE_CX" => Some("env-cx".into()),
            _ => None,
        });
        assert_eq!(resolved.google_cse_api_key.as_deref(), Some("env-google"));
        assert_eq!(resolved.google_cse_cx.as_deref(), Some("settings-cx"));
        assert!(search_api_key_configured_with(&config));

        let transport = ScriptedTransport::new(vec![Ok(response("", "application/json", "{}"))]);
        let chain = build_search_chain_from_resolved(resolved, transport.clone());
        assert_eq!(chain.ordered_ids(), ["brave", "google-cse"]);
        chain.run(&SearchQuery::new("query")).await.expect("search");
        assert!(
            transport.requests()[0]
                .headers
                .iter()
                .any(|(name, value)| { name == "x-subscription-token" && value == "settings-key" })
        );

        for (config, expected_active) in [(WebSearchConfig::default(), false), (config, true)] {
            let executor = WebSearchExecutor {
                chain: build_search_chain_from_resolved(
                    config.with_env(|_| None),
                    transport.clone(),
                ),
                max_uses: config.max_uses,
                turn_usage: Arc::new(AtomicUsize::new(0)),
            };
            assert_eq!(
                web_search_tool_definition_with_executor(executor).default_active,
                Some(expected_active)
            );
        }
    }

    #[tokio::test]
    async fn web_search_recency_reaches_engine_urls() {
        let mut auth_error = response("", "application/json", "{}");
        auth_error.status = 401;
        let transport = ScriptedTransport::new(vec![
            Ok(auth_error.clone()),
            Ok(auth_error),
            Ok(response("", "application/json", "{}")),
        ]);
        let config = WebSearchConfig {
            brave_api_key: Some("test-brave".into()),
            google_cse_api_key: Some("test-google".into()),
            google_cse_cx: Some("test-cx".into()),
            bing_api_key: Some("test-bing".into()),
            ..Default::default()
        };
        let executor = WebSearchExecutor {
            chain: build_search_chain_with(&config, transport.clone()),
            max_uses: config.max_uses,
            turn_usage: Arc::new(AtomicUsize::new(0)),
        };
        let error = executor
            .search(serde_json::json!({"query": "query", "recency": "hour"}))
            .await
            .expect_err("invalid recency");
        assert_eq!(
            error.message,
            "recency must be one of: day, week, month, year"
        );
        assert!(transport.requests().is_empty());

        let result = executor
            .search(serde_json::json!({"query": "query", "recency": "week"}))
            .await
            .expect("Bing fallback succeeds");
        assert_eq!(result.details["engine"], "bing");
        let queries: Vec<_> = transport
            .requests()
            .into_iter()
            .map(|request| request.url.split_once('?').unwrap().1.to_owned())
            .collect();
        assert_eq!(
            queries,
            [
                "q=query&count=10&freshness=pw",
                "key=test-google&cx=test-cx&q=query&num=10&dateRestrict=w1",
                "q=query&count=10&freshness=Week",
            ]
        );
    }

    #[test]
    fn fetch_params_accept_url_or_urls() {
        assert_eq!(
            fetch_urls_from_params(&serde_json::json!({"url": "https://example.com"}))
                .expect("url"),
            vec!["https://example.com".to_string()]
        );
        assert_eq!(
            fetch_urls_from_params(&serde_json::json!({"urls": ["https://a", "https://b"]}))
                .expect("urls"),
            vec!["https://a".to_string(), "https://b".to_string()]
        );
        // 空的 `urls` 不应遮蔽有效的 `url`（模型可能同时给出两个字段）。
        assert_eq!(
            fetch_urls_from_params(&serde_json::json!({"url": "https://example.com", "urls": []}))
                .expect("fallback to url"),
            vec!["https://example.com".to_string()]
        );
        assert!(
            fetch_urls_from_params(&serde_json::json!({"urls": [1]}))
                .expect_err("non-string")
                .message
                .contains("must contain strings")
        );
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn cancelled_signal_wins_over_ready_work() {
        let token = CancellationToken::new();
        token.cancel();
        let polls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&polls);
        let result = cancellable(Some(&token), async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok::<_, AgentToolError>(())
        })
        .await;
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().message, "Operation aborted");
        assert_eq!(
            polls.load(Ordering::SeqCst),
            0,
            "cancelled work must not run"
        );
    }

    #[tokio::test]
    async fn work_runs_without_a_signal() {
        let result = cancellable(None, async { Ok::<_, AgentToolError>(42) }).await;
        assert_eq!(result.expect("work"), 42);
    }
}
