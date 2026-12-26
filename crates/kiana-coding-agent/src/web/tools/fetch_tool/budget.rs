use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kiana_agent_core::types::AgentToolError;
use kiana_session_core::compaction::estimate_plain_text_tokens;
use tokio_util::sync::CancellationToken;

use super::super::tool_error;
use super::page_body::{
    OpeningSlice, PageBudget, continuation_limit, default_grep_pattern, opening_slice,
};
use super::params::{WebFetchPageDetails, count_lines};
use super::persist::{
    PersistHooks, PersistRequest, persist_text_content, persist_text_content_with_hooks,
};
use super::relevance::{RelevanceResult, relevant_excerpts};
use super::trailer::{InlineRenderMeta, PromptNote, render_trailer};
use super::{EXTRACTION_TOTAL_BUDGET, WebFetchExecutor};
use crate::web::fetch::FetchFailure;

pub(super) type PersistHookFactory = Arc<dyn Fn(usize) -> Option<PersistHooks> + Send + Sync>;

#[derive(Default)]
pub(super) struct FetchRunConfig {
    pub cwd: PathBuf,
    pub fallback_base: Option<PathBuf>,
    pub session_id: Option<String>,
    pub persist_hooks: Option<PersistHookFactory>,
}

pub(super) struct PageRunContext<'a> {
    pub prompt: Option<&'a str>,
    pub budget: &'a PageBudget,
    pub cfg: &'a FetchRunConfig,
    pub compact_trailer: bool,
    pub extraction_deadline: tokio::time::Instant,
    pub page_index: usize,
    pub registry: &'a Arc<Mutex<Vec<PathBuf>>>,
    pub signal: Option<&'a CancellationToken>,
}

/// Longest char-boundary prefix of `text` within both budgets.
pub(super) fn fit_prefix(text: &str, max_chars: usize, max_tokens: u64) -> &str {
    if text.is_empty() {
        return text;
    }
    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .collect();
    let fits_at = |idx: usize| -> bool {
        let s = &text[..boundaries[idx]];
        s.chars().count() <= max_chars && estimate_plain_text_tokens(s) <= max_tokens
    };
    if fits_at(boundaries.len() - 1) {
        return text;
    }
    if !fits_at(0) {
        return "";
    }
    let mut lo = 0usize;
    let mut hi = boundaries.len() - 1;
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if fits_at(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    &text[..boundaries[lo]]
}

fn cap_summary(summary: &str, max_chars: usize, max_tokens: u64) -> String {
    fit_prefix(summary, max_chars, max_tokens).to_string()
}

pub(super) fn prompt_note_from(
    has_prompt: bool,
    fits_inline: bool,
    rel: Option<&RelevanceResult>,
) -> PromptNote {
    if !has_prompt || fits_inline {
        return PromptNote::None;
    }
    let Some(r) = rel else {
        return PromptNote::None;
    };
    if !r.has_terms {
        PromptNote::None
    } else if !r.matched {
        PromptNote::NoMatch
    } else {
        // Either `windows` was empty or the combined inline content exceeded budget.
        PromptNote::MatchedButLimited(r.suggested_grep.clone())
    }
}

impl WebFetchExecutor {
    pub(super) async fn fill_text_page(
        &self,
        mut details: WebFetchPageDetails,
        normalized: String,
        ctx: &PageRunContext<'_>,
    ) -> Result<WebFetchPageDetails, AgentToolError> {
        let budget = ctx.budget;
        let lines: Vec<&str> = normalized.split('\n').collect();
        details.total_lines = count_lines(&normalized);
        details.total_content_chars = normalized.chars().count();
        details.page.content = normalized.clone();
        let fits_inline = details.total_content_chars <= budget.body_chars
            && estimate_plain_text_tokens(&normalized) <= budget.body_tokens;
        let over_threshold = normalized
            .chars()
            .nth(self.runtime.extract_threshold_chars)
            .is_some();
        let mut summary = None;
        if let Some(p) = ctx
            .prompt
            .filter(|_| over_threshold && self.runtime.extraction.is_some())
        {
            let (applied, s, diagnostic) = self
                .try_extract_summary(&details.page, p, ctx.extraction_deadline, ctx.signal)
                .await?;
            details.extraction_applied = applied;
            details.extraction_diagnostic = diagnostic;
            summary = s;
        }

        if !fits_inline || details.extraction_applied {
            self.persist_page_text(&mut details, &normalized, ctx)
                .await?;
        }

        if details.extraction_applied {
            let summary = summary.unwrap_or_default();
            details.page.content =
                cap_summary(&summary, budget.content_chars, budget.content_tokens);
            details.page.truncated = false;
            details.body_status = "extracted";
            let limit = continuation_limit(&lines, 1);
            let meta = InlineRenderMeta {
                next_offset: 1,
                continuation_limit: limit,
                excerpt_ranges: Vec::new(),
                default_grep_pattern: default_grep_pattern(&normalized),
                partial_first_line: false,
                prompt_note: PromptNote::None,
                compact: ctx.compact_trailer,
            };
            details.trailer = render_trailer(&details, &meta);
        } else {
            self.build_fallback_inline(&mut details, &normalized, &lines, ctx);
        }
        Ok(details)
    }

    async fn persist_page_text(
        &self,
        details: &mut WebFetchPageDetails,
        normalized: &str,
        ctx: &PageRunContext<'_>,
    ) -> Result<(), AgentToolError> {
        let was_extracted = details.extraction_applied;
        let req = PersistRequest {
            text: normalized.to_string(),
            final_url: details.page.final_url.clone(),
            content_type: details.page.content_type.clone(),
            cwd: ctx.cfg.cwd.clone(),
            fallback_base: ctx.cfg.fallback_base.clone(),
            session_tag: ctx.cfg.session_id.clone(),
            signal: ctx.signal.cloned(),
            registry: Arc::clone(ctx.registry),
        };
        let hooks = ctx
            .cfg
            .persist_hooks
            .as_ref()
            .and_then(|factory| factory(ctx.page_index));
        let saved = if ctx.cfg.persist_hooks.is_some() {
            persist_text_content_with_hooks(req, hooks).await
        } else {
            persist_text_content(req).await
        };
        match saved {
            Ok(saved) => {
                details.saved_text_path = Some(saved.path.to_string_lossy().into_owned());
                details.saved_in_workspace = Some(saved.in_workspace);
                Ok(())
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::Interrupted
                    || ctx.signal.is_some_and(|s| s.is_cancelled()) =>
            {
                Err(tool_error("Operation aborted"))
            }
            Err(e) => {
                details.content_persistence_error = Some(e.to_string());
                details.saved_text_path = None;
                details.saved_in_workspace = None;
                if was_extracted {
                    details.extraction_applied = false;
                    details.extraction_diagnostic = Some(
                        "extraction_failed: content save failed; showing non-extracted page text"
                            .to_string(),
                    );
                }
                Ok(())
            }
        }
    }

    pub(super) fn build_fallback_inline(
        &self,
        details: &mut WebFetchPageDetails,
        normalized: &str,
        lines: &[&str],
        ctx: &PageRunContext<'_>,
    ) {
        let budget = ctx.budget;
        let fits_inline = details.total_content_chars <= budget.body_chars
            && estimate_plain_text_tokens(normalized) <= budget.body_tokens;
        let opening = if fits_inline {
            OpeningSlice {
                text: normalized.to_string(),
                end_line: lines.len(),
                partial_first_line: false,
            }
        } else {
            opening_slice(
                lines,
                budget.opening_chars.min(budget.content_chars),
                budget.opening_tokens.min(budget.content_tokens),
            )
        };
        let next_offset = opening.next_offset();
        let partial_first_line = opening.partial_first_line;
        let mut content = opening.text;
        let mut excerpt_ranges: Vec<(usize, usize)> = Vec::new();
        let mut body_status = if fits_inline { "full" } else { "truncated" };
        let mut rel = None;
        if let Some(p) = ctx.prompt.filter(|_| !fits_inline) {
            let open_chars = content.chars().count();
            let open_tokens = estimate_plain_text_tokens(&content);
            // `relevant_excerpts` guarantees its rendered text fits its budgets;
            // reserve the separator and div_ceil join seams so the combined
            // candidate is guaranteed to fit `content_*` without rejection.
            let rel_chars = budget
                .content_chars
                .saturating_sub(open_chars + 4)
                .min(budget.excerpt_chars.saturating_sub(4));
            let rel_tokens = budget
                .content_tokens
                .saturating_sub(open_tokens + 3)
                .min(budget.excerpt_tokens.saturating_sub(8));
            let r = relevant_excerpts(lines, p, rel_chars, rel_tokens);
            if !r.windows.is_empty() {
                let candidate = format!("{}\n\n{}", r.rendered, content);
                if candidate.chars().count() <= budget.content_chars
                    && estimate_plain_text_tokens(&candidate) <= budget.content_tokens
                {
                    content = candidate;
                    excerpt_ranges = r.windows.clone();
                    body_status = "excerpts";
                }
            }
            rel = Some(r);
        }
        details.page.content = content;
        details.page.truncated = !fits_inline;
        details.body_status = body_status;
        let prompt_note = prompt_note_from(ctx.prompt.is_some(), fits_inline, rel.as_ref());
        let limit = continuation_limit(lines, next_offset);
        let meta = InlineRenderMeta {
            next_offset,
            continuation_limit: limit,
            excerpt_ranges,
            default_grep_pattern: default_grep_pattern(normalized),
            partial_first_line,
            prompt_note,
            compact: ctx.compact_trailer,
        };
        details.trailer = render_trailer(details, &meta);
    }

    pub(super) fn new_extraction_deadline() -> tokio::time::Instant {
        tokio::time::Instant::now() + EXTRACTION_TOTAL_BUDGET
    }
}

/// Shorten `text` to fit budgets while keeping both its head and its tail so a
/// trailing `-> target (HTTP status)` stays visible on long redirect URLs.
pub(super) fn fit_head_tail(text: &str, max_chars: usize, max_tokens: u64) -> String {
    if text.chars().count() <= max_chars && estimate_plain_text_tokens(text) <= max_tokens {
        return text.to_string();
    }
    if max_chars < 4 || max_tokens < 2 {
        return fit_prefix(text, max_chars, max_tokens).to_string();
    }
    let head = fit_prefix(text, max_chars / 2, max_tokens / 2);
    let rem_chars = max_chars.saturating_sub(head.chars().count() + 3);
    let rem_tokens = max_tokens.saturating_sub(estimate_plain_text_tokens(head) + 1);
    let rev: String = text.chars().rev().collect();
    let tail: String = fit_prefix(&rev, rem_chars, rem_tokens)
        .chars()
        .rev()
        .collect();
    format!("{head}...{tail}")
}

pub(super) fn enforce_total_inline_budget(
    processed: &mut [WebFetchPageDetails],
    budget: &PageBudget,
) {
    for d in processed {
        match d.body_status {
            "full" => {
                // `full` content is bounded by `body_*`; only bound its trailer.
                d.trailer = fit_prefix(
                    &d.trailer,
                    budget.full_trailer_chars,
                    budget.full_trailer_tokens,
                )
                .to_string();
            }
            "binary" => {
                let mut extra = String::new();
                if let Some(path) = &d.saved_path {
                    extra.push_str(&format!("\n[Binary content also saved to {path}]\n"));
                }
                if let Some(error) = &d.binary_persistence_error {
                    extra.push_str(&format!(
                        "\n[binary_persistence_failed: {}]\n",
                        fit_prefix(error, 300, 75)
                    ));
                }
                d.trailer =
                    fit_prefix(&extra, budget.trailer_chars, budget.trailer_tokens).to_string();
                d.page.content =
                    fit_prefix(&d.page.content, budget.content_chars, budget.content_tokens)
                        .to_string();
            }
            "redirect" => {
                d.page.content =
                    fit_head_tail(&d.page.content, budget.content_chars, budget.content_tokens);
                d.trailer =
                    fit_prefix(&d.trailer, budget.trailer_chars, budget.trailer_tokens).to_string();
            }
            _ => {
                // `truncated` / `excerpts` / `extracted` content is already built within
                // `content_*`; non-body content is a fixed ~230-char notice.
                // Never touch non-extracted `d.page.content`: fallback parity relies on it.
                // Trailers for non-extracted prompts extend a prompt-independent shared
                // prefix, so longest-fitting prefixing preserves byte-length monotonicity.
                d.page.content =
                    fit_prefix(&d.page.content, budget.content_chars, budget.content_tokens)
                        .to_string();
                d.trailer =
                    fit_prefix(&d.trailer, budget.trailer_chars, budget.trailer_tokens).to_string();
            }
        }
    }
}

pub(super) fn assemble_text(
    processed: &[WebFetchPageDetails],
    failures: &[FetchFailure],
    budget: &PageBudget,
) -> String {
    let mut text = String::new();
    for d in processed {
        let page = &d.page;
        text.push_str("## ");
        text.push_str(fit_prefix(
            &page.final_url,
            budget.header_url_chars,
            budget.header_url_tokens,
        ));
        text.push_str(&format!(" (status {})\n{}", page.status, page.content));
        text.push_str(&d.trailer);
        if !d.trailer.ends_with("\n\n") {
            text.push('\n');
        }
    }
    for failure in failures {
        text.push_str("## ");
        text.push_str(fit_prefix(
            &failure.url,
            budget.failure_url_chars,
            budget.failure_url_tokens,
        ));
        text.push_str(" (failed)\n");
        text.push_str(fit_prefix(
            &failure.reason,
            budget.failure_reason_chars,
            budget.failure_reason_tokens,
        ));
        text.push_str("\n\n");
    }
    if text.is_empty() {
        text.push_str("(no pages)");
    }
    text
}
