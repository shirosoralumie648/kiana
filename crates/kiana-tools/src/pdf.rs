//! Read selected PDF pages as text when extractable, falling back to page images.

use std::ffi::OsStr;
use std::future::pending;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kiana_ai::types::{ImageContent, ImageKind, TextContent, TextKind, UserContentBlock};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const DEFAULT_MAX_PAGES: usize = 20;
const PASSWORD_MESSAGE: &str = "PDF 受密码保护，当前无法提取文字；请先解密或提供未加密副本。";
const MAX_TEXT_CHARS: usize = 120_000;

#[derive(Debug, Clone, Copy)]
pub struct PdfReadSettings {
    pub max_pages: usize,
    pub inline_pages: usize,
    pub timeout_ms: u64,
}

impl Default for PdfReadSettings {
    fn default() -> Self {
        Self {
            max_pages: DEFAULT_MAX_PAGES,
            inline_pages: 10,
            timeout_ms: 30_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRange {
    pub start: usize,
    pub end: Option<usize>,
}

/// Parse a 1-based inclusive range using the default page limit.
pub fn parse_pdf_page_range(raw: &str) -> Result<PageRange, String> {
    parse_page_range(raw, DEFAULT_MAX_PAGES)
}

fn parse_page_range(raw: &str, max_pages: usize) -> Result<PageRange, String> {
    let invalid = || {
        format!(
            "Invalid page range \"{raw}\". Use a page or range such as \"5\", \"1-5\", or \"3-\"."
        )
    };
    let parse_page = |part: &str| {
        if !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid());
        }
        part.parse::<usize>()
            .ok()
            .filter(|&page| page > 0)
            .ok_or_else(invalid)
    };
    let (first, last) = match raw.trim().split_once('-') {
        Some((first, "")) => (first, None),
        Some((first, last)) => (first, Some(last)),
        None => (raw.trim(), Some(raw.trim())),
    };
    let start = parse_page(first)?;
    let end = last.map(parse_page).transpose()?;
    if let Some(end) = end {
        if start > end {
            return Err(invalid());
        }
        if end - start + 1 > max_pages {
            return Err(range_limit_error(raw, max_pages));
        }
    }
    Ok(PageRange { start, end })
}

fn range_limit_error(raw: &str, max_pages: usize) -> String {
    format!("Page range \"{raw}\" exceeds maximum of {max_pages} pages")
}

/// Check the PDF magic bytes without loading the document.
pub fn validate_pdf_header(path: &Path) -> Result<(), String> {
    let io_error = |error| format!("Could not read PDF {}: {error}", path.display());
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(io_error)?;
    let invalid = || {
        format!(
            "{} is not a valid PDF (expected a %PDF- header)",
            path.display()
        )
    };
    if !file.metadata().map_err(io_error)?.is_file() {
        return Err(invalid());
    }
    let mut header = [0; 5];
    match file.read_exact(&mut header) {
        Ok(()) if &header == b"%PDF-" => Ok(()),
        Ok(()) => Err(invalid()),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Err(invalid()),
        Err(error) => Err(io_error(error)),
    }
}

/// Read page text (preferred) or page images with one timeout for inspection and extraction.
pub async fn read_pdf_pages(
    path: &Path,
    pages: Option<&str>,
    settings: &PdfReadSettings,
    signal: Option<&CancellationToken>,
    path_env: Option<&OsStr>,
) -> Result<Vec<UserContentBlock>, String> {
    let cancelled = async {
        match signal {
            Some(token) => token.cancelled().await,
            None => pending().await,
        }
    };
    let timeout = Duration::from_millis(settings.timeout_ms);
    tokio::select! {
        biased;
        _ = cancelled => Err("PDF read cancelled".to_string()),
        result = tokio::time::timeout(timeout, extract_pages(path, pages, settings, path_env)) => {
            result.map_err(|_| format!("PDF read timed out after {} ms", settings.timeout_ms))?
        }
    }
}

fn text_block(text: String) -> UserContentBlock {
    UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text,
        text_signature: None,
    })
}

fn is_password_error(error: &str) -> bool {
    let lower = error.to_lowercase();
    !lower.contains("was not found")
        && [
            "incorrect password",
            "password incorrect",
            "encrypted",
            "requires a password",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

async fn inspect_range(
    path: &Path,
    pages: Option<&str>,
    settings: &PdfReadSettings,
    path_env: Option<&OsStr>,
) -> Result<(PathBuf, usize, usize, usize), String> {
    let range = pages
        .map(|raw| parse_page_range(raw, settings.max_pages))
        .transpose()?;
    // Poppler also accepts "-" as stdin. Pass an absolute path for all file names.
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    let header_path = path.clone();
    tokio::task::spawn_blocking(move || validate_pdf_header(&header_path))
        .await
        .map_err(|error| format!("Could not check PDF header: {error}"))??;

    let info = match run_poppler("pdfinfo", path_env, |command| {
        command.arg(&path);
    })
    .await
    {
        Ok(info) => info,
        Err(error) if is_password_error(&error) => return Err(PASSWORD_MESSAGE.to_string()),
        Err(error) => return Err(error),
    };
    let total = String::from_utf8_lossy(&info.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|&total| total > 0)
        .ok_or_else(|| "pdfinfo did not report a valid page count".to_string())?;

    if range.is_none() && total > settings.inline_pages {
        return Err(format!(
            "PDF has {total} pages. Provide the pages parameter to select a page range."
        ));
    }
    let start = range.map_or(1, |range| range.start);
    if start > total {
        return Err(format!("Page {start} is outside this {total}-page PDF"));
    }
    let end = range
        .and_then(|range| range.end)
        .unwrap_or(total)
        .min(total);
    let count = end - start + 1;
    if count > settings.max_pages {
        return Err(match pages {
            Some(raw) => range_limit_error(raw, settings.max_pages),
            None => format!(
                "PDF has {total} pages and exceeds maximum of {} pages. Provide the pages parameter.",
                settings.max_pages
            ),
        });
    }
    Ok((path, total, start, end))
}

async fn render_page_pngs(
    path: &Path,
    start: usize,
    end: usize,
    path_env: Option<&OsStr>,
) -> Result<(tempfile::TempDir, Vec<(usize, PathBuf)>), String> {
    let temp = tempfile::tempdir()
        .map_err(|error| format!("Could not create PDF output directory: {error}"))?;
    let prefix = temp.path().join("page");
    run_poppler("pdftoppm", path_env, |command| {
        command
            .args(["-png", "-r", "150", "-f"])
            .arg(start.to_string())
            .arg("-l")
            .arg(end.to_string())
            .arg(path)
            .arg(&prefix);
    })
    .await?;

    let output_error = |error| format!("Could not read rendered PDF pages: {error}");
    let mut entries = tokio::fs::read_dir(temp.path())
        .await
        .map_err(output_error)?;
    let mut images = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(output_error)? {
        let filename = entry.file_name();
        if let Some(page) = filename
            .to_str()
            .and_then(|name| name.strip_prefix("page-"))
            .and_then(|name| name.strip_suffix(".png"))
            .and_then(|number| number.parse::<usize>().ok())
        {
            images.push((page, entry.path()));
        }
    }
    images.sort_unstable_by_key(|(page, _)| *page);
    if !images.iter().map(|(page, _)| *page).eq(start..=end) {
        return Err(format!(
            "pdftoppm did not produce all requested pages ({start}-{end})"
        ));
    }
    Ok((temp, images))
}

async fn push_image(content: &mut Vec<UserContentBlock>, image: &Path) -> Result<(), String> {
    let bytes = tokio::fs::read(image)
        .await
        .map_err(|error| format!("Could not read rendered PDF pages: {error}"))?;
    content.push(UserContentBlock::Image(ImageContent {
        kind_image: ImageKind::Image,
        mime_type: "image/png".to_string(),
        data: STANDARD.encode(bytes),
    }));
    Ok(())
}

async fn render_range(
    path: &Path,
    start: usize,
    end: usize,
    total: usize,
    path_env: Option<&OsStr>,
) -> Result<Vec<UserContentBlock>, String> {
    let (_temp, images) = render_page_pngs(path, start, end, path_env).await?;
    let mut content = vec![text_block(format!(
        "Read PDF pages {start}-{end} of {total}."
    ))];
    for (_, image) in images {
        push_image(&mut content, &image).await?;
    }
    Ok(content)
}

fn is_page_number_line(line: &str) -> bool {
    let t = line.trim();
    t.chars().any(|c| c.is_ascii_digit())
        && t.chars().all(|c| {
            c.is_ascii_digit()
                || matches!(
                    c,
                    ' ' | '-' | '–' | '—' | '.' | '/' | '第' | '页' | 'P' | 'p'
                )
        })
}

fn page_text_usable(s: &str) -> bool {
    let filtered: String = s
        .lines()
        .filter(|line| !is_page_number_line(line))
        .collect::<Vec<_>>()
        .join("\n");
    let t = filtered.trim();
    if t.is_empty() {
        return false;
    }
    let n = t.chars().filter(|c| !c.is_whitespace()).count();
    let bad = t
        .chars()
        .filter(|c| *c == '\u{FFFD}' || *c == '■' || (c.is_control() && *c != '\n' && *c != '\t'))
        .count();
    n >= 20 && bad * 5 <= n
}

fn assemble_text_pages(start: usize, total: usize, parts: &[&str]) -> Vec<UserContentBlock> {
    let mut body_out = String::new();
    let mut budget = MAX_TEXT_CHARS;
    let mut last_page = start.saturating_sub(1);
    let mut written = 0usize;
    let mut truncated = false;
    for (idx, part) in parts.iter().enumerate() {
        let page = start + idx;
        if budget == 0 {
            truncated = true;
            break;
        }
        let body = part.trim();
        let prefix = format!("\n\n--- Page {page} ---\n");
        let prefix_len = prefix.chars().count();
        let remaining = budget.saturating_sub(prefix_len);
        let taken: String = body.chars().take(remaining).collect();
        let full = taken.chars().count() == body.chars().count() && prefix_len <= budget;
        budget = budget.saturating_sub(prefix_len + taken.chars().count());
        body_out.push_str(&prefix);
        body_out.push_str(&taken);
        last_page = page;
        written += 1;
        if !full {
            truncated = true;
            break;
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
        text.push_str("\n…(已截断，请用 pages 参数分段读取)");
    }
    vec![text_block(text)]
}

async fn extract_pages(
    path: &Path,
    pages: Option<&str>,
    settings: &PdfReadSettings,
    path_env: Option<&OsStr>,
) -> Result<Vec<UserContentBlock>, String> {
    let (abs, total, start, end) = inspect_range(path, pages, settings, path_env).await?;
    let extracted = run_poppler("pdftotext", path_env, |command| {
        command
            .arg("-layout")
            .arg("-f")
            .arg(start.to_string())
            .arg("-l")
            .arg(end.to_string())
            .arg(&abs)
            .arg("-");
    })
    .await;
    let out = match extracted {
        Ok(out) => out,
        Err(error) if is_password_error(&error) => return Err(PASSWORD_MESSAGE.to_string()),
        Err(_) => return render_range(&abs, start, end, total, path_env).await,
    };
    let raw = String::from_utf8_lossy(&out.stdout);
    let mut parts: Vec<&str> = raw.split('\u{c}').collect();
    if parts.last().is_some_and(|s| s.trim().is_empty()) {
        parts.pop();
    }
    if parts.len() != end - start + 1 {
        return render_range(&abs, start, end, total, path_env).await;
    }
    let usable: Vec<bool> = parts.iter().map(|s| page_text_usable(s)).collect();
    if !usable.iter().any(|u| *u) {
        return render_range(&abs, start, end, total, path_env).await;
    }
    if usable.iter().all(|u| *u) {
        return Ok(assemble_text_pages(start, total, &parts));
    }
    let mut rendered: Vec<(usize, PathBuf)> = Vec::new();
    let mut temps = Vec::new();
    let mut idx = 0;
    while idx < usable.len() {
        if usable[idx] {
            idx += 1;
            continue;
        }
        let run_start = idx;
        while idx < usable.len() && !usable[idx] {
            idx += 1;
        }
        let (temp, images) =
            render_page_pngs(&abs, start + run_start, start + idx - 1, path_env).await?;
        rendered.extend(images);
        temps.push(temp);
    }
    let mut body = Vec::new();
    // Keep room for the header line so the whole text stays within MAX_TEXT_CHARS.
    let mut budget = MAX_TEXT_CHARS.saturating_sub(128);
    let mut last_page = start.saturating_sub(1);
    let mut written = 0usize;
    let mut truncated = false;
    for (i, part) in parts.iter().enumerate() {
        let page = start + i;
        if budget == 0 {
            truncated = true;
            break;
        }
        if usable[i] {
            let prefix = format!("--- Page {page} ---\n");
            let prefix_len = prefix.chars().count();
            let remaining = budget.saturating_sub(prefix_len);
            let text = part.trim();
            let taken: String = text.chars().take(remaining).collect();
            let full = taken.chars().count() == text.chars().count() && prefix_len <= budget;
            budget = budget.saturating_sub(prefix_len + taken.chars().count());
            body.push(text_block(format!("{prefix}{taken}")));
            last_page = page;
            written += 1;
            if !full {
                truncated = true;
                break;
            }
        } else if let Some((_, image)) = rendered.iter().find(|(p, _)| *p == page) {
            push_image(&mut body, image).await?;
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
        format!(
            "Read PDF pages {range_label} of {total} ({written} pages).\n…(已截断，请用 pages 参数分段读取)"
        )
    } else {
        format!("Read PDF pages {start}-{end} of {total}.")
    };
    let mut content = vec![text_block(header)];
    content.extend(body);
    drop(temps);
    Ok(content)
}

async fn run_poppler(
    program: &str,
    path_env: Option<&OsStr>,
    args: impl FnOnce(&mut Command),
) -> Result<Output, String> {
    let mut command = Command::new(program);
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .env("LC_ALL", "C");
    if let Some(path_env) = path_env {
        command.env("PATH", path_env);
    }
    args(&mut command);
    let output = command.output().await.map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            format!("{program} was not found. Install Poppler with `apt install poppler-utils` or `brew install poppler`.")
        } else {
            format!("Could not run {program}: {error}")
        }
    })?;
    if !output.status.success() {
        return Err(format!(
            "{program} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output)
}
