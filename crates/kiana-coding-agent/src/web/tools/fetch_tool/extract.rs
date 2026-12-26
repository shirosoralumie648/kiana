use std::collections::HashSet;
use std::ops::Range;

use kiana_agent_core::types::AgentToolError;
use tokio_util::sync::CancellationToken;

use super::super::{ExtractionModel, tool_error};
use super::page_body::is_usable_summary;
use super::{
    EXTRACTION_INSTRUCTIONS, MAX_EXTRACTION_INPUT_CHARS, MAX_QUOTE_CHARS,
    OMITTED_QUOTE_PLACEHOLDER, WebFetchExecutor,
};
use crate::web::fetch::{FetchedPage, truncate_chars};

impl WebFetchExecutor {
    pub(super) async fn try_extract_summary(
        &self,
        page: &FetchedPage,
        prompt: &str,
        deadline: tokio::time::Instant,
        signal: Option<&CancellationToken>,
    ) -> Result<(bool, Option<String>, Option<String>), AgentToolError> {
        if signal.is_some_and(|s| s.is_cancelled()) {
            return Err(tool_error("Operation aborted"));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok((
                false,
                None,
                Some("extraction_skipped: extraction time budget exhausted".to_string()),
            ));
        }
        if page.content.chars().count() > MAX_EXTRACTION_INPUT_CHARS {
            return Ok((
                false,
                None,
                Some("extraction_skipped: page exceeds 100000 character input limit".to_string()),
            ));
        }
        let Some(model) = self.runtime.extraction.as_deref() else {
            return Ok((false, None, None));
        };
        let extracted = self.extract(model, page, prompt, signal, deadline).await;
        if signal.is_some_and(|s| s.is_cancelled()) {
            return Err(tool_error("Operation aborted"));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok((
                false,
                None,
                Some("extraction_skipped: extraction time budget exhausted".to_string()),
            ));
        }
        Ok(match extracted {
            Ok(s) if is_usable_summary(&s) => (true, Some(s), None),
            Ok(_) => (
                false,
                None,
                Some("extraction_failed: model returned an empty summary".to_string()),
            ),
            Err(e) => (
                false,
                None,
                Some(format!(
                    "extraction_failed: {}",
                    truncate_chars(&e, MAX_QUOTE_CHARS).0
                )),
            ),
        })
    }

    async fn extract(
        &self,
        model: &dyn ExtractionModel,
        page: &FetchedPage,
        prompt: &str,
        signal: Option<&CancellationToken>,
        deadline: tokio::time::Instant,
    ) -> Result<String, String> {
        let attempt = |prompt: &str| {
            let prompt = prompt.to_owned();
            async move {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err("extraction time budget exhausted".to_string());
                }
                let timeout = self.runtime.extraction_timeout.min(remaining);
                tokio::time::timeout(
                    timeout,
                    model.extract(&page.final_url, &page.content, &prompt, signal),
                )
                .await
                .map_err(|_| format!("model timed out after {} ms", timeout.as_millis()))?
            }
        };
        let guided_prompt = format!("{prompt}\n\n{EXTRACTION_INSTRUCTIONS}");
        let summary = attempt(&guided_prompt).await?;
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
            "{guided_prompt}\n\nParaphrase the source. Every verbatim excerpt, even without quotation marks, must be at most {MAX_QUOTE_CHARS} characters."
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
        output.push_str(OMITTED_QUOTE_PLACEHOLDER);
        start = range.end;
    }
    output.push_str(&summary[start..]);
    output
}
