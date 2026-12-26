//! `web_fetch` 工具定义、严格参数解析、提示词抽取与长文本非抽取展示/落盘。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::ConcurrencySafety;
use kiana_agent_core::types::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_core::artifact_store::redact_secrets;
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::{
    WebToolRuntime, cancellable, object_schema, persist_binary_content, text_result, tool_error,
};
use crate::web::fetch::{FetchOptions, FetchedPage, fetch_urls};
use crate::web::http::is_redirect;

use budget::{FetchRunConfig, PageRunContext, assemble_text, enforce_total_inline_budget};
use page_body::{PageBudget, is_script_shell, normalize_text};
use params::{
    WebFetchDetails, WebFetchPageDetails, fill_non_body_page, fill_redirect_page,
    parse_fetch_params, tool_cwd, tool_session_id,
};
use persist::PersistedFilesGuard;

mod budget;
mod extract;
mod page_body;
mod params;
mod persist;
mod relevance;
mod trailer;

const TOTAL_INLINE_TOKEN_BUDGET: u64 = 6_000;
const TOTAL_INLINE_CHAR_BUDGET: usize = 24_000;
const TRAILER_RESERVE_TOKENS: u64 = 250;
const TRAILER_RESERVE_CHARS: usize = 800;
const MAX_EXTRACTION_INPUT_CHARS: usize = 100_000;
const EXTRACTION_TOTAL_BUDGET: Duration = Duration::from_secs(60);
const REMOTE_WORKSPACE_PERSIST_ERROR: &str = "remote workspace session: read and grep run on the remote host, so a client-local saved file cannot be read";
const MAX_WINDOW_BYTES: usize = 24_000;
const MAX_EXCERPT_LINES: usize = 200;
const MAX_CONTINUATION_LINES: usize = 200;
const SOFT_WRAP_CHARS: usize = 1_000;
const OMITTED_QUOTE_PLACEHOLDER: &str = "[Source quote omitted: exceeds 125 characters]";
const MAX_QUOTE_CHARS: usize = 125;
const EXTRACTION_INSTRUCTIONS: &str = "Answer the user's question, cite verifiable locations from the page (section headings or line numbers when known), do not invent locations, and keep every verbatim excerpt at most 125 characters long, even without quotation marks.";

pub(super) struct WebFetchExecutor {
    pub(super) runtime: WebToolRuntime,
}

pub fn web_fetch_tool_definition() -> ToolDefinition {
    web_fetch_tool_definition_with_runtime(WebToolRuntime::default())
}

pub(super) fn web_fetch_tool_definition_with_runtime(runtime: WebToolRuntime) -> ToolDefinition {
    ToolDefinition {
        name: "web_fetch".to_string(),
        label: "Web Fetch".to_string(),
        description: concat!(
            "Fetch up to 20 HTTP(S) URLs in parallel (urls maxItems=20). ",
            "Each URL has a 30 s (30 seconds) timeout and a 10 MiB (10485760 bytes) response-body limit. ",
            "Fitting pages are returned in full. Long pages save full text to a per-session folder under .kiana/web-fetch/ in the session working directory (fallback: system temp kiana-web-fetch folder), report total characters and lines, show a continuous opening, and give exact read(path=..., offset=..., limit=...) and grep(path=..., pattern=..., literal=true) hints. Remote workspace sessions cannot read client-local files, so long pages stay inline without saved-file hints. ",
            "Inline budgets total 6000 estimated tokens and 24000 characters per call across pages, headers, and trailers. ",
            "With a prompt, the result never returns less page content than omitting prompt unless extraction succeeded; extraction errors and timeouts fall back to non-extracted page content. ",
            "Optional string fields accept null as omitted. Private/link-local/cloud-metadata addresses are rejected."
        )
        .to_string(),
        prompt_snippet: Some("fetch web pages".to_string()),
        prompt_guidelines: None,
        parameters: object_schema(
            serde_json::json!({
                "url": {
                    "type": "string",
                    "description": "Single HTTP(S) URL to fetch. Optional when urls is non-empty; a non-empty urls array takes precedence. null is treated as omitted. Non-string non-null values fail before any network request."
                },
                "prompt": {
                    "type": "string",
                    "description": "Optional question or topic describing what to find in the page. Empty, whitespace-only, or null behaves identically to omitting prompt. Without an extraction model, prompt selects relevant inline excerpts on long pages and never truncates away page content; with an extraction model, failures and timeouts fall back to non-extracted page content."
                },
                "urls": {
                    "type": "array",
                    "items": {
                        "type": "string",
                        "description": "One HTTP(S) URL to fetch."
                    },
                    "maxItems": crate::web::fetch::MAX_FETCH_URLS,
                    "description": "Up to 20 HTTP(S) URLs fetched in parallel. A non-empty array overrides url; omit, pass [], or pass null to use url."
                }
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
        default_active: Some(true),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(WebFetchExecutor { runtime }),
        render_call: None,
        render_result: None,
    }
}

impl WebFetchExecutor {
    #[cfg(test)]
    async fn fetch(
        &self,
        params: Value,
        cwd: std::path::PathBuf,
        signal: Option<&CancellationToken>,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        self.fetch_with(
            params,
            FetchRunConfig {
                cwd,
                ..FetchRunConfig::default()
            },
            signal,
        )
        .await
    }

    async fn fetch_with(
        &self,
        params: Value,
        cfg: FetchRunConfig,
        signal: Option<&CancellationToken>,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        let (urls, prompt) = parse_fetch_params(&params)?;
        if signal.is_some_and(|s| s.is_cancelled()) {
            return Err(tool_error("Operation aborted"));
        }
        let mut persist_guard = PersistedFilesGuard {
            registry: Arc::new(Mutex::new(Vec::new())),
            keep: false,
        };
        let options = FetchOptions {
            max_chars: usize::MAX,
            redirect_url_check: self.runtime.redirect_url_check.clone(),
            ..FetchOptions::new(Arc::clone(&self.runtime.transport))
        };
        let batch = fetch_urls(&urls, &options).await;
        if signal.is_some_and(|s| s.is_cancelled()) {
            return Err(tool_error("Operation aborted"));
        }
        let extraction_deadline = Self::new_extraction_deadline();
        let entry_count = batch.pages.len() + batch.failures.len();
        let budget = PageBudget::for_batch(entry_count);
        let compact_trailer = budget.compact;
        let mut processed = Vec::with_capacity(batch.pages.len());
        for (page_index, page) in batch.pages.into_iter().enumerate() {
            let run_ctx = PageRunContext {
                prompt: prompt.as_deref(),
                budget: &budget,
                cfg: &cfg,
                compact_trailer,
                extraction_deadline,
                page_index,
                registry: &persist_guard.registry,
                signal,
            };
            processed.push(self.process_page(page, &run_ctx).await?);
        }
        let non_body = processed
            .iter()
            .filter(|d| matches!(d.body_status, "scriptShell" | "empty"))
            .count();
        let is_error = processed.is_empty() || non_body == processed.len();
        enforce_total_inline_budget(&mut processed, &batch.failures, &budget);
        let text = assemble_text(&processed, &batch.failures, &budget);
        let details = serde_json::to_value(WebFetchDetails {
            pages: processed,
            failures: batch.failures,
        })
        .map_err(|error| tool_error(format!("failed to build web fetch result: {error}")))?;
        let mut result = text_result(text, details);
        if is_error {
            result.is_error = Some(true);
        }
        persist_guard.keep = true;
        Ok(result)
    }

    async fn process_page(
        &self,
        page: FetchedPage,
        ctx: &PageRunContext<'_>,
    ) -> Result<WebFetchPageDetails, AgentToolError> {
        if ctx.signal.is_some_and(|s| s.is_cancelled()) {
            return Err(tool_error("Operation aborted"));
        }
        let mut details = WebFetchPageDetails {
            page,
            extraction_applied: false,
            body_status: "full",
            total_content_chars: 0,
            total_lines: 0,
            saved_text_path: None,
            saved_in_workspace: None,
            content_persistence_error: None,
            extraction_diagnostic: None,
            saved_path: None,
            binary_persistence_error: None,
            excerpt_prefix_len: 0,
            trailer: String::new(),
        };
        if details.page.binary_bytes.is_some() && details.page.mime_type.is_some() {
            if let (Some(bytes), Some(mime_type)) = (
                details.page.binary_bytes.take(),
                details.page.mime_type.clone(),
            ) {
                details.page.content =
                    format!("Binary content ({mime_type}, {} bytes)", details.page.bytes);
                let persisted = if self.runtime.remote_workspace {
                    Err(REMOTE_WORKSPACE_PERSIST_ERROR.to_string())
                } else {
                    persist_binary_content(bytes, &mime_type, self.runtime.binary_dir.clone())
                        .await
                        .map(|path| path.to_string_lossy().into_owned())
                        .map_err(|error| error.to_string())
                };
                match persisted {
                    Ok(path) => details.saved_path = Some(path),
                    Err(error) => details.binary_persistence_error = Some(error),
                }
            }
            details.page.truncated = false;
            details.body_status = "binary";
            details.total_content_chars = details.page.content.chars().count();
            details.total_lines = 0;
            details.extraction_applied = false;
            details.trailer = "\n".to_string();
            return Ok(details);
        }
        if is_redirect(details.page.status) {
            fill_redirect_page(&mut details);
            return Ok(details);
        }
        let normalized = normalize_text(&redact_secrets(&details.page.content).0);
        let is_html = details
            .page
            .content_type
            .to_ascii_lowercase()
            .contains("html");
        let non_body = if normalized.trim().is_empty() {
            Some("empty")
        } else if is_html && is_script_shell(&normalized) {
            Some("scriptShell")
        } else {
            None
        };
        if let Some(status) = non_body {
            fill_non_body_page(&mut details, status, &normalized);
            return Ok(details);
        }
        self.fill_text_page(details, normalized, ctx).await
    }
}

#[async_trait]
impl ToolDefinitionExecute for WebFetchExecutor {
    fn concurrency_safety(&self, _params: &Value) -> Option<ConcurrencySafety> {
        Some(ConcurrencySafety::Shared)
    }

    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> kiana_ext_api::BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        let cfg = FetchRunConfig {
            cwd: tool_cwd(&ctx),
            session_id: tool_session_id(&ctx),
            ..FetchRunConfig::default()
        };
        Box::pin(cancellable(signal, self.fetch_with(params, cfg, signal)))
    }
}

#[cfg(test)]
mod tests;
