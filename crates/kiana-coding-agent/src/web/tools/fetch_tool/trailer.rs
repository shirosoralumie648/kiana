use kiana_session_core::compaction::estimate_plain_text_tokens;

use super::params::WebFetchPageDetails;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PromptNote {
    None,
    NoMatch,
    MatchedButLimited(Option<String>),
}

pub(super) struct InlineRenderMeta {
    pub next_offset: usize,
    pub continuation_limit: usize,
    pub excerpt_ranges: Vec<(usize, usize)>,
    pub default_grep_pattern: Option<String>,
    pub partial_first_line: bool,
    pub prompt_note: PromptNote,
    pub compact: bool,
}

pub(super) fn non_body_trailer() -> String {
    "\n[No readable body] This is not a successful page read; do not answer from it as if it were.\n"
        .to_string()
}

pub(super) fn redirect_trailer() -> String {
    "\n[Cross-host redirect not followed] The target URL is after `->` in the message above; call web_fetch again with that target URL to read it.\n"
        .to_string()
}

fn grep_line(path_json: &str, pattern: Option<&str>) -> String {
    let pat: String = pattern.unwrap_or("keyword").chars().take(40).collect();
    let pattern_json = kiana_json::js_quote(&pat);
    format!("grep(path={path_json}, pattern={pattern_json}, literal=true)\n")
}

fn outside_workspace_note(compact: bool) -> &'static str {
    if compact {
        "Outside workspace: read/grep may fail in ReadOnly/non-interactive mode.\n"
    } else {
        "Note: this file is outside the workspace; read/grep may ask permission interactively and fail in ReadOnly or non-interactive (-p) runs unless pre-allowed by read permission rules. If blocked, re-call web_fetch with a narrower prompt using words that appear verbatim on the page for inline excerpts.\n"
    }
}

fn closing_notes() -> &'static str {
    "Cache: best-effort 15 minutes in-memory reuse (50 MiB LRU, entries may be evicted). Per-session folder files pruned past 64 files / 256 MiB; other sessions' files are kept. Saved files are temporary.\n"
}

fn render_extracted_trailer(d: &WebFetchPageDetails, meta: &InlineRenderMeta) -> String {
    let limit = meta.continuation_limit;
    if meta.compact {
        let mut out = String::from("\n[Extracted summary] ");
        if let Some(path) = &d.saved_text_path {
            let path_json = kiana_json::js_quote(path);
            out.push_str(&format!(
                "Full unextracted text saved to: {path_json}\nread(path={path_json}, offset=1, limit={limit})\n"
            ));
            if d.saved_in_workspace == Some(false) {
                out.push_str(outside_workspace_note(true));
            }
        } else {
            let err = d
                .content_persistence_error
                .as_deref()
                .unwrap_or("unknown error");
            out.push_str(&format!("Full text was NOT saved to a file: {err}\n"));
        }
        return out;
    }
    let mut out = format!(
        "\n[Extracted summary: extractionApplied=true] This is a model-generated summary for your prompt, not the verbatim page text. Full unextracted text is {} characters, {} lines.\n",
        d.total_content_chars, d.total_lines
    );
    if let Some(path) = &d.saved_text_path {
        let path_json = kiana_json::js_quote(path);
        out.push_str(&format!("Full unextracted text saved to: {path_json}\n"));
        out.push_str(&format!(
            "Read the full unextracted text: read(path={path_json}, offset=1, limit={limit})\n"
        ));
        out.push_str(&grep_line(&path_json, meta.default_grep_pattern.as_deref()));
        out.push_str(closing_notes());
        if d.saved_in_workspace == Some(false) {
            out.push_str(outside_workspace_note(false));
        }
    } else {
        let err = d
            .content_persistence_error
            .as_deref()
            .unwrap_or("unknown error");
        out.push_str(&format!("Full text was NOT saved to a file: {err}\n"));
        out.push_str(closing_notes());
    }
    out
}

fn render_prompt_note(out: &mut String, d: &WebFetchPageDetails, note: &PromptNote, compact: bool) {
    match note {
        PromptNote::None => {}
        PromptNote::NoMatch => {
            if compact {
                out.push_str("\n[No keyword match for prompt] Use opening above.\n");
            } else if d.saved_text_path.is_some() {
                out.push_str("\n[No keyword match for prompt] Local keyword matching found no excerpt for this prompt; use the continuous opening above or search the saved full text with other keywords.\n");
            } else {
                out.push_str("\n[No keyword match for prompt] Local keyword matching found no excerpt for this prompt; use the continuous opening above or re-call with other keywords or a narrower prompt.\n");
            }
        }
        PromptNote::MatchedButLimited(term) => {
            if let Some(path) = &d.saved_text_path {
                let path_json = kiana_json::js_quote(path);
                if compact {
                    out.push_str("\n[Keywords matched; excerpts over budget]\n");
                    out.push_str(&grep_line(&path_json, term.as_deref()));
                } else {
                    out.push_str("\n[Prompt keywords matched, but matching excerpts did not fit the inline budget alongside the opening]\n");
                    out.push_str(&grep_line(&path_json, term.as_deref()));
                }
            } else if compact {
                out.push_str("\n[Keywords matched; excerpts over budget] Narrow prompt.\n");
            } else {
                out.push_str("\n[Prompt keywords matched, but matching excerpts did not fit the inline budget] No saved file is available to search; re-call web_fetch with a more specific prompt using words that appear in the page.\n");
            }
        }
    }
}

fn render_non_extracted_trailer(d: &WebFetchPageDetails, meta: &InlineRenderMeta) -> String {
    let mut out = String::new();
    // Shared prefix: depends only on prompt-independent fields so the no-prompt
    // trailer is always a string prefix of the prompted trailer.
    if meta.compact {
        out.push_str(&format!(
            "\n[Long page: {} characters, {} lines]\n",
            d.total_content_chars, d.total_lines
        ));
    } else {
        out.push_str(&format!(
            "\n[Content truncated: full text is {} characters, {} lines (normalized).]\n",
            d.total_content_chars, d.total_lines
        ));
    }
    if let Some(path) = &d.saved_text_path {
        let path_json = kiana_json::js_quote(path);
        if meta.compact {
            out.push_str(&format!(
                "Continue: read(path={path_json}, offset={}, limit={})\n",
                meta.next_offset, meta.continuation_limit
            ));
        } else {
            out.push_str(&format!("Full text saved to: {path_json}\n"));
            out.push_str(&format!(
                "Continue reading after the inline opening: read(path={path_json}, offset={}, limit={})\n",
                meta.next_offset, meta.continuation_limit
            ));
            if meta.partial_first_line {
                out.push_str("Inline preview cut inside line 1; this offset restarts at line 1.\n");
            }
            out.push_str(&grep_line(&path_json, meta.default_grep_pattern.as_deref()));
            out.push_str(closing_notes());
        }
        if d.saved_in_workspace == Some(false) {
            out.push_str(outside_workspace_note(meta.compact));
        }
    } else if let Some(err) = &d.content_persistence_error {
        out.push_str(&format!("Full text was NOT saved to a file: {err}\n"));
        out.push_str(closing_notes());
    } else {
        out.push_str(closing_notes());
    }

    // Variable suffix: prompt- and excerpt-dependent hints and notes.
    if !meta.excerpt_ranges.is_empty() {
        if let Some(path) = &d.saved_text_path {
            let path_json = kiana_json::js_quote(path);
            if !meta.compact {
                out.push_str("Excerpt line ranges are 1-based lines in the saved full text:\n");
            }
            let max_hints = if meta.compact { 1 } else { 6 };
            for (start, end) in meta.excerpt_ranges.iter().take(max_hints) {
                out.push_str(&format!(
                    "  Excerpt lines {start}-{end}: read(path={path_json}, offset={start}, limit={})\n",
                    end - start + 1
                ));
            }
        } else if !meta.compact {
            out.push_str(
                "Inline excerpts above are from normalized 1-based lines (no saved file).\n",
            );
        }
    } else {
        render_prompt_note(&mut out, d, &meta.prompt_note, meta.compact);
    }
    if let Some(diag) = &d.extraction_diagnostic {
        if meta.compact {
            out.push_str(&format!("\n[{diag}]\n"));
        } else {
            out.push_str(&format!(
                "\n[{diag}] Showing non-extracted page content instead.\n"
            ));
        }
    }
    out
}

pub(super) fn render_trailer(d: &WebFetchPageDetails, meta: &InlineRenderMeta) -> String {
    match d.body_status {
        "full" => {
            if d.extraction_diagnostic.is_none() && d.content_persistence_error.is_none() {
                return "\n".to_string();
            }
            let mut out = String::from("\n");
            if let Some(diag) = &d.extraction_diagnostic {
                out.push_str(&format!(
                    "[{diag}] Showing non-extracted page content instead (the full page text is shown above).\n"
                ));
            }
            if let Some(err) = &d.content_persistence_error {
                out.push_str(&format!("[content_persistence_failed: {err}]\n"));
            }
            out
        }
        "truncated" | "excerpts" => render_non_extracted_trailer(d, meta),
        "extracted" => render_extracted_trailer(d, meta),
        "scriptShell" | "empty" => non_body_trailer(),
        "redirect" => redirect_trailer(),
        _ => "\n".to_string(),
    }
}

const VARIABLE_SUFFIX_LINE_PREFIXES: &[&str] = &[
    "Excerpt line ranges are 1-based lines",
    "  Excerpt lines ",
    "Inline excerpts above are from normalized",
    "[No keyword match for prompt]",
    "[Keywords matched; excerpts over budget]",
    "[Prompt keywords matched",
    "[extraction_",
];

/// Byte offsets `(core_end, shared_end)` on line boundaries for safe trimming.
/// `text[..core_end]` keeps the shared header and complete saved-path/`read`/`grep`
/// commands (including a compact `MatchedButLimited` grep line after the variable
/// suffix); `text[shared_end..]` is the prompt-dependent variable suffix.
pub(super) fn trailer_fit_bounds(text: &str) -> (usize, usize) {
    let mut shared_end = text.len();
    let mut pos = 0usize;
    for raw in text.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        if VARIABLE_SUFFIX_LINE_PREFIXES
            .iter()
            .any(|prefix| line.starts_with(prefix))
        {
            shared_end = pos;
            break;
        }
        pos += raw.len();
    }
    let mut first_content_end = None;
    let mut error_end = None;
    let mut read_end = None;
    let mut grep_end = None;
    let mut offset = 0usize;
    for raw in text.split_inclusive('\n') {
        offset += raw.len();
        if first_content_end.is_none() && !raw.trim().is_empty() {
            first_content_end = Some(offset);
        }
        if error_end.is_none() && raw.starts_with("Full text was NOT saved to a file:") {
            error_end = Some(offset);
        }
        if read_end.is_none() && raw.contains("read(path=") {
            read_end = Some(offset);
        }
        if grep_end.is_none() && raw.contains("grep(path=") {
            grep_end = Some(offset);
        }
    }
    let core_end = grep_end
        .or(read_end)
        .or(error_end)
        .or(first_content_end)
        .unwrap_or(shared_end);
    (core_end.min(text.len()), shared_end)
}

/// Keep the complete continuation metadata (`core`) intact and fit only optional
/// notes and prompt-specific hints after it, dropping whole lines in order rather
/// than cutting through a path or `read(...)` command.
pub(super) fn fit_trailer_lines(text: &str, tail_chars: usize, tail_tokens: u64) -> String {
    let (core_end, _) = trailer_fit_bounds(text);
    let mut out = String::with_capacity(text.len().min(core_end + tail_chars));
    out.push_str(&text[..core_end]);
    let mut used_chars = 0usize;
    let mut used_tokens = 0u64;
    for raw in text[core_end..].split_inclusive('\n') {
        let line_chars = raw.chars().count();
        let line_tokens = estimate_plain_text_tokens(raw);
        if used_chars + line_chars > tail_chars || used_tokens + line_tokens > tail_tokens {
            break;
        }
        used_chars += line_chars;
        used_tokens += line_tokens;
        out.push_str(raw);
    }
    out
}

/// Whole-line prefix of `text` fitting both limits, never cutting a line.
pub(super) fn whole_line_prefix(text: &str, max_chars: usize, max_tokens: u64) -> String {
    let mut out = String::new();
    let mut used_chars = 0usize;
    let mut used_tokens = 0u64;
    for raw in text.split_inclusive('\n') {
        let line_chars = raw.chars().count();
        let line_tokens = estimate_plain_text_tokens(raw);
        if used_chars + line_chars > max_chars || used_tokens + line_tokens > max_tokens {
            break;
        }
        used_chars += line_chars;
        used_tokens += line_tokens;
        out.push_str(raw);
    }
    out
}

/// Shrink a rendered excerpt prefix (never the continuous opening after it) to
/// `max_chars`/`max_tokens`, keeping whole excerpt lines. Returns the new
/// content and excerpt byte length, or `None` when nothing can be trimmed.
pub(super) fn trim_excerpt_prefix(
    content: &str,
    prefix_len: usize,
    max_chars: usize,
    max_tokens: u64,
) -> Option<(String, usize)> {
    if prefix_len == 0
        || prefix_len + 2 > content.len()
        || !content.is_char_boundary(prefix_len)
        || !content[prefix_len..].starts_with("\n\n")
    {
        return None;
    }
    let excerpt = &content[..prefix_len];
    let opening = &content[prefix_len + 2..];
    if excerpt.chars().count() <= max_chars && estimate_plain_text_tokens(excerpt) <= max_tokens {
        return None;
    }
    let kept = whole_line_prefix(excerpt, max_chars, max_tokens);
    let kept = kept.trim_end_matches('\n');
    if kept.is_empty() {
        Some((opening.to_string(), 0))
    } else {
        Some((format!("{kept}\n\n{opening}"), kept.len()))
    }
}

/// Reduced trailer used only when the batch is still over budget after optional
/// notes and excerpt trimming: keep the complete `read(...)` continuation line,
/// optionally preceded by the status header line, and never split either line.
pub(super) fn continuation_trailer(text: &str, include_header: bool) -> String {
    let Some(read_line) = text.lines().find(|line| line.contains("read(path=")) else {
        return text.to_string();
    };
    let mut out = String::from("\n");
    if include_header
        && let Some(header) = text
            .lines()
            .take_while(|line| *line != read_line)
            .find(|line| !line.trim().is_empty())
    {
        out.push_str(header);
        out.push('\n');
    }
    out.push_str(read_line);
    out.push('\n');
    out
}
