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
//! `web_search` 需要 `BRAVE_API_KEY`/`GOOGLE_CSE_API_KEY`+`GOOGLE_CSE_CX`/
//! `BING_API_KEY` 之一：**注册时**按环境变量决定 `default_active`，有 key 才默认激活，
//! 避免没有 key 的会话多出永远失败的工具。需要强制启用/禁用时仍可用
//! `--tools web_search` / `--exclude-tools web_search` 覆盖。
//!
//! # 安全边界
//!
//! WebFetch 的每个 URL 都经过 `fetch::fetch_urls` 的三层 SSRF 校验；本模块不直接
//! 调用传输层。WebSearch 的端点来自引擎常量/配置，不做 DNS 预解析。

use std::collections::HashSet;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::types::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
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
};

const EXTRACTION_FALLBACK_CHARS: usize = 200;
const MAX_QUOTE_CHARS: usize = 125;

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

/// Dependencies and limits used by `web_fetch`.
#[derive(Clone)]
pub struct WebToolRuntime {
    pub transport: Arc<dyn WebTransport>,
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

/// Register the Web tools with injected `web_fetch` dependencies.
pub fn web_tools_extension_with_runtime(runtime: WebToolRuntime) -> InlineExtension {
    let factory: ExtensionFactory = Arc::new(move |kiana: Arc<dyn ExtensionApi>| {
        let runtime = runtime.clone();
        Box::pin(async move {
            kiana.register_tool(web_search_tool_definition());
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
    fn present(name: &str) -> bool {
        std::env::var(name)
            .ok()
            .is_some_and(|value| !value.trim().is_empty())
    }
    present("BRAVE_API_KEY")
        || present("BING_API_KEY")
        || (present("GOOGLE_CSE_API_KEY") && present("GOOGLE_CSE_CX"))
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
        // 注册时按环境变量决定：至少配置一个官方搜索 API key 才默认激活。
        default_active: Some(search_api_key_configured()),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(WebSearchExecutor),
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

struct WebSearchExecutor;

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
        Box::pin(async move {
            let work = async {
                let query = params
                    .get("query")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|query| !query.is_empty())
                    .ok_or_else(|| tool_error("web_search requires a non-empty `query`"))?;
                let limit = params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|limit| (limit as usize).clamp(1, 20))
                    .unwrap_or(10);
                let chain = build_search_chain();
                let response = chain
                    .run(&SearchQuery {
                        query: query.to_string(),
                        limit,
                        recency: None,
                    })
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
            };
            cancellable(signal, work).await
        })
    }
}

fn build_search_chain() -> SearchChain {
    let transport: Arc<dyn WebTransport> = Arc::new(ReqwestWebTransport::new());
    let brave = std::env::var("BRAVE_API_KEY")
        .ok()
        .filter(|key| !key.is_empty())
        .map(|key| {
            Arc::new(BraveSearchEngine::new(Arc::clone(&transport), key)) as Arc<dyn SearchEngine>
        });
    let google = match (
        std::env::var("GOOGLE_CSE_API_KEY"),
        std::env::var("GOOGLE_CSE_CX"),
    ) {
        (Ok(key), Ok(cx)) if !key.is_empty() && !cx.is_empty() => Some(Arc::new(
            GoogleCseEngine::new(Arc::clone(&transport), key, cx),
        )
            as Arc<dyn SearchEngine>),
        _ => None,
    };
    let bing = std::env::var("BING_API_KEY")
        .ok()
        .filter(|key| !key.is_empty())
        .map(|key| {
            Arc::new(BingSearchEngine::new(Arc::clone(&transport), key)) as Arc<dyn SearchEngine>
        });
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
