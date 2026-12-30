//! 组装 PDF 逐页读取结果：文本预算、截断、超预算页和混排图片页。

use super::NON_VISION_IMAGE_NOTE;
use super::pdf_records::{PdfPageOutcome, PdfReadFailure, PdfReadOutcome};
use crate::pdf::{MAX_TEXT_CHARS, PageRenderer, digest_hex, failed_pages, text_block};

const TRUNCATION_NOTE: &str = "\n…(已截断，请用 pages 参数分段读取)";
const IMAGE_NOTE: &str = "\nPDF text may omit charts, colors, or layout. Use pages with pdfImage=true to inspect the original page.";

pub(crate) fn assemble_text_pages_detailed(
    start: usize,
    total: usize,
    parts: &[&str],
) -> PdfReadOutcome {
    let mut body_out = String::new();
    let end = start.saturating_add(parts.len().saturating_sub(1));
    let header = format!(
        "Read PDF pages {start}-{end} of {total} as text ({} pages).",
        parts.len()
    );
    let reserved =
        header.chars().count() + TRUNCATION_NOTE.chars().count() + IMAGE_NOTE.chars().count();
    let mut budget = MAX_TEXT_CHARS.saturating_sub(reserved);
    let mut last_page = start.saturating_sub(1);
    let mut written = 0usize;
    let mut truncated = false;
    let mut pages = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        let page = start + idx;
        if budget == 0 {
            truncated = true;
            pages.push(PdfPageOutcome::skipped(
                page,
                "over_budget",
                "text budget exhausted",
            ));
            continue;
        }
        let body = part.trim();
        let prefix = format!("\n\n--- Page {page} ---\n");
        let prefix_len = prefix.chars().count();
        if prefix_len >= budget {
            budget = 0;
            truncated = true;
            pages.push(PdfPageOutcome::skipped(
                page,
                "over_budget",
                "text budget exhausted",
            ));
            continue;
        }
        let remaining = budget - prefix_len;
        let taken: String = body.chars().take(remaining).collect();
        let full = taken.chars().count() == body.chars().count();
        budget = budget.saturating_sub(prefix_len + taken.chars().count());
        body_out.push_str(&prefix);
        body_out.push_str(&taken);
        last_page = page;
        written += 1;
        let digest = Some(digest_hex(taken.as_bytes()));
        pages.push(PdfPageOutcome::rendered(
            page,
            "text",
            !full,
            Some(taken),
            digest,
        ));
        if !full {
            truncated = true;
        }
    }
    let range_label = if written == 0 {
        format!("{start}-{start}")
    } else {
        format!("{start}-{last_page}")
    };
    let mut text =
        format!("Read PDF pages {range_label} of {total} as text ({written} pages).{body_out}");
    if truncated {
        text.push_str(TRUNCATION_NOTE);
    }
    text.push_str(IMAGE_NOTE);
    PdfReadOutcome {
        content: vec![text_block(text)],
        pages,
        total,
    }
}

pub(crate) async fn assemble_mixed_pages(
    start: usize,
    end: usize,
    total: usize,
    parts: &[&str],
    usable: &[bool],
    mut renderer: PageRenderer<'_>,
) -> Result<PdfReadOutcome, PdfReadFailure> {
    let mut body = Vec::new();
    let mut outcomes = Vec::new();
    // Reserve the largest possible header, including all notices, before emitting page text.
    let header = format!(
        "Read PDF pages {start}-{end} of {total} ({} pages).",
        parts.len()
    );
    let reserved = header.chars().count()
        + TRUNCATION_NOTE.chars().count()
        + IMAGE_NOTE.chars().count()
        + NON_VISION_IMAGE_NOTE.chars().count();
    let mut budget = MAX_TEXT_CHARS.saturating_sub(reserved);
    let mut last_page = start.saturating_sub(1);
    let mut written = 0usize;
    let mut truncated = false;
    for (i, part) in parts.iter().enumerate() {
        let page = start + i;
        if budget == 0 {
            truncated = true;
            outcomes.push(PdfPageOutcome::skipped(
                page,
                "over_budget",
                "text budget exhausted",
            ));
            continue;
        }
        if usable[i] {
            let prefix = format!("--- Page {page} ---\n");
            let prefix_len = prefix.chars().count();
            if prefix_len >= budget {
                budget = 0;
                truncated = true;
                outcomes.push(PdfPageOutcome::skipped(
                    page,
                    "over_budget",
                    "text budget exhausted",
                ));
                continue;
            }
            let remaining = budget - prefix_len;
            let text = part.trim();
            let taken: String = text.chars().take(remaining).collect();
            let full = taken.chars().count() == text.chars().count();
            budget = budget.saturating_sub(prefix_len + taken.chars().count());
            let digest = Some(digest_hex(taken.as_bytes()));
            body.push(text_block(format!("{prefix}{taken}")));
            outcomes.push(PdfPageOutcome::rendered(
                page,
                "text",
                !full,
                Some(taken),
                digest,
            ));
            last_page = page;
            written += 1;
            if !full {
                truncated = true;
            }
        } else {
            let digest = match renderer.push_image(&mut body, page).await {
                Ok(digest) => digest,
                Err(message) => {
                    let failed = failed_pages(start, end, &message);
                    return Err(PdfReadFailure::with_pages(message, total, failed));
                }
            };
            outcomes.push(PdfPageOutcome::rendered(
                page,
                "image",
                false,
                None,
                Some(digest),
            ));
            last_page = page;
            written += 1;
        }
    }
    let header = if truncated {
        let range_label = if written == 0 {
            format!("{start}-{start}")
        } else {
            format!("{start}-{last_page}")
        };
        format!("Read PDF pages {range_label} of {total} ({written} pages).{TRUNCATION_NOTE}")
    } else {
        format!("Read PDF pages {start}-{end} of {total}.")
    };
    let header = format!("{header}{IMAGE_NOTE}");
    let mut content = vec![text_block(header)];
    content.extend(body);
    Ok(PdfReadOutcome {
        content,
        pages: outcomes,
        total,
    })
}
