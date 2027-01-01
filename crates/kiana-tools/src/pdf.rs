//! Read selected PDF pages as text when extractable, falling back to page images.

use std::ffi::OsStr;
use std::future::pending;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kiana_ai::types::{ImageContent, ImageKind, TextContent, TextKind, UserContentBlock};
use kiana_core::image_process::ImageResizeOptions;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::read::pdf_assembly::{assemble_mixed_pages, assemble_text_pages_detailed};
use crate::read::pdf_records::{PdfPageOutcome, PdfReadFailure, PdfReadOutcome};

const DEFAULT_MAX_PAGES: usize = 20;
const PASSWORD_MESSAGE: &str = "PDF 受密码保护，当前无法提取文字；请先解密或提供未加密副本。";
pub(crate) const MAX_TEXT_CHARS: usize = 120_000;

pub(crate) fn failed_pages(start: usize, end: usize, reason: &str) -> Vec<PdfPageOutcome> {
    (start..=end)
        .map(|page| PdfPageOutcome::skipped(page, "failed", reason))
        .collect()
}

pub(crate) fn digest_hex(bytes: &[u8]) -> String {
    format!("{:016x}", crate::read::fingerprint_bytes(bytes))
}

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
    read_pdf_pages_detailed(
        path,
        pages,
        PdfRenderOptions::default(),
        settings,
        signal,
        path_env,
    )
    .await
    .map(|outcome| outcome.content)
    .map_err(|failure| failure.message)
}

/// 与 [`read_pdf_pages`] 相同，但同时返回逐页状态、片段文本和失败原因。
pub(crate) async fn read_pdf_pages_detailed(
    path: &Path,
    pages: Option<&str>,
    options: PdfRenderOptions,
    settings: &PdfReadSettings,
    signal: Option<&CancellationToken>,
    path_env: Option<&OsStr>,
) -> Result<PdfReadOutcome, PdfReadFailure> {
    let cancelled = async {
        match signal {
            Some(token) => token.cancelled().await,
            None => pending().await,
        }
    };
    let timeout = Duration::from_millis(settings.timeout_ms);
    tokio::select! {
        biased;
        _ = cancelled => Err(PdfReadFailure::new("PDF read cancelled".to_string())),
        result = tokio::time::timeout(timeout, extract_pages_detailed(path, pages, options, settings, path_env)) => {
            match result {
                Ok(outcome) => outcome,
                Err(_) => Err(PdfReadFailure::new(format!(
                    "PDF read timed out after {} ms",
                    settings.timeout_ms
                ))),
            }
        }
    }
}

pub(crate) fn text_block(text: String) -> UserContentBlock {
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

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PdfRenderOptions {
    pub force_image: bool,
    pub resize: ImageResizeOptions,
    pub max_images: Option<u64>,
    pub max_bytes: Option<u64>,
}

/// One request owns one encoded image budget across text gaps and page ranges.
pub(crate) struct PageRenderer<'a> {
    path: &'a Path,
    path_env: Option<&'a OsStr>,
    edge: u32,
    page_limit: u64,
    remaining: u64,
    images_left: u64,
}

async fn bounded_output(
    stream: impl AsyncRead + Unpin,
    limit: u64,
    label: &str,
) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.take(limit + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::other(format!(
            "{label} exceeds {limit} bytes. Select fewer pages or use a smaller PDF."
        )));
    }
    Ok(bytes)
}

impl<'a> PageRenderer<'a> {
    fn new(path: &'a Path, path_env: Option<&'a OsStr>, options: PdfRenderOptions) -> Self {
        let resize = options.resize;
        let defaults = ImageResizeOptions::default();
        Self {
            path,
            path_env,
            edge: resize
                .max_width
                .min(resize.max_height)
                .min(defaults.max_width)
                .min(defaults.max_height),
            page_limit: resize.max_bytes.min(defaults.max_bytes),
            remaining: options
                .max_bytes
                .unwrap_or(u64::MAX)
                .min(crate::read::MAX_IMAGE_BYTES),
            images_left: options.max_images.unwrap_or(u64::MAX),
        }
    }

    fn raw_limit(&self) -> u64 {
        self.remaining.min(self.page_limit) / 4 * 3
    }

    pub(crate) async fn push_image(
        &mut self,
        content: &mut Vec<UserContentBlock>,
        page: usize,
    ) -> Result<String, String> {
        // A complete base64 quartet encodes up to three bytes. Stop the child
        // on the first excess byte, before allocating a base64 string.
        if self.images_left == 0 {
            return Err(format!(
                "PDF page {page} exceeds the model image count limit. Select fewer pages."
            ));
        }
        let limit = self.raw_limit();
        if limit == 0 || self.edge == 0 {
            return Err(format!(
                "PDF image budget exhausted at page {page}. Select fewer pages or check image limits."
            ));
        }
        let mut child = poppler_command("pdftoppm", self.path_env)
            .args(["-png", "-scale-to"])
            .arg(self.edge.to_string())
            .arg("-f")
            .arg(page.to_string())
            .arg("-l")
            .arg(page.to_string())
            .arg("-singlefile")
            .arg(self.path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| poppler_error("pdftoppm", error))?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let (bytes, errors, status) = tokio::try_join!(
            bounded_output(stdout, limit, "PDF page PNG"),
            bounded_output(stderr, 64 * 1024, "pdftoppm diagnostics"),
            child.wait(),
        )
        .map_err(|error| format!("Could not render PDF page {page}: {error}"))?;
        if !status.success() {
            return Err(format!(
                "pdftoppm failed ({status}): {}",
                String::from_utf8_lossy(&errors).trim()
            ));
        }
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || !bytes.ends_with(b"IEND\xae\x42\x60\x82") {
            return Err(format!(
                "pdftoppm did not produce a complete PNG for page {page}"
            ));
        }
        let digest = digest_hex(&bytes);
        let data = STANDARD.encode(&bytes);
        self.images_left -= 1;
        self.remaining -= data.len() as u64;
        content.push(UserContentBlock::Image(ImageContent {
            kind_image: ImageKind::Image,
            mime_type: "image/png".to_string(),
            data,
        }));
        Ok(digest)
    }
}

async fn render_range_detailed(
    mut renderer: PageRenderer<'_>,
    start: usize,
    end: usize,
    total: usize,
) -> Result<PdfReadOutcome, PdfReadFailure> {
    let fail = |message: String| {
        let pages = failed_pages(start, end, &message);
        PdfReadFailure::with_pages(message, total, pages)
    };
    let mut content = vec![text_block(format!(
        "Read PDF pages {start}-{end} of {total}."
    ))];
    let mut pages = Vec::new();
    for page in start..=end {
        let digest = renderer
            .push_image(&mut content, page)
            .await
            .map_err(fail)?;
        pages.push(PdfPageOutcome::rendered(
            page,
            "image",
            false,
            None,
            Some(digest),
        ));
    }
    Ok(PdfReadOutcome {
        content,
        pages,
        total,
    })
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

async fn extract_pages_detailed(
    path: &Path,
    pages: Option<&str>,
    options: PdfRenderOptions,
    settings: &PdfReadSettings,
    path_env: Option<&OsStr>,
) -> Result<PdfReadOutcome, PdfReadFailure> {
    let (abs, total, start, end) = inspect_range(path, pages, settings, path_env)
        .await
        .map_err(PdfReadFailure::new)?;
    let renderer = PageRenderer::new(&abs, path_env, options);
    if options.force_image {
        return render_range_detailed(renderer, start, end, total).await;
    }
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
        Err(error) if is_password_error(&error) => {
            return Err(PdfReadFailure::new(PASSWORD_MESSAGE.to_string()));
        }
        Err(_) => return render_range_detailed(renderer, start, end, total).await,
    };
    let raw = String::from_utf8_lossy(&out.stdout);
    let mut parts: Vec<&str> = raw.split('\u{c}').collect();
    if parts.last().is_some_and(|s| s.trim().is_empty()) {
        parts.pop();
    }
    if parts.len() != end - start + 1 {
        return render_range_detailed(renderer, start, end, total).await;
    }
    let usable: Vec<bool> = parts.iter().map(|s| page_text_usable(s)).collect();
    if !usable.iter().any(|u| *u) {
        return render_range_detailed(renderer, start, end, total).await;
    }
    if usable.iter().all(|u| *u) {
        return Ok(assemble_text_pages_detailed(start, total, &parts));
    }
    assemble_mixed_pages(start, end, total, &parts, &usable, renderer).await
}

#[expect(
    clippy::disallowed_methods,
    reason = "Poppler 子进程需保留参数与输出/错误语义"
)]
fn poppler_command(program: &str, path_env: Option<&OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .env("LC_ALL", "C");
    if let Some(path_env) = path_env {
        command.env("PATH", path_env);
    }
    command
}

fn poppler_error(program: &str, error: std::io::Error) -> String {
    if error.kind() == ErrorKind::NotFound {
        format!(
            "{program} was not found. Install Poppler with `apt install poppler-utils` or `brew install poppler`."
        )
    } else {
        format!("Could not run {program}: {error}")
    }
}

async fn run_poppler(
    program: &str,
    path_env: Option<&OsStr>,
    args: impl FnOnce(&mut Command),
) -> Result<Output, String> {
    let mut command = poppler_command(program, path_env);
    args(&mut command);
    let output = command
        .output()
        .await
        .map_err(|error| poppler_error(program, error))?;

    if !output.status.success() {
        return Err(format!(
            "{program} failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn png_read_is_bounded_by_both_page_and_request() {
        let resize = ImageResizeOptions {
            max_bytes: 8,
            max_width: 900,
            ..ImageResizeOptions::default()
        };
        let renderer = PageRenderer::new(
            Path::new("test.pdf"),
            None,
            PdfRenderOptions {
                resize,
                ..Default::default()
            },
        );
        assert_eq!(renderer.edge, 900);
        assert_eq!(renderer.remaining, 50 * 1024 * 1024);
        assert_eq!(renderer.raw_limit(), 6);
        assert_eq!(
            bounded_output(&b"123456"[..], renderer.raw_limit(), "PNG")
                .await
                .unwrap(),
            b"123456"
        );
        assert!(
            bounded_output(&b"1234567"[..], renderer.raw_limit(), "PNG")
                .await
                .is_err()
        );
        let mut renderer = PageRenderer::new(
            Path::new("test.pdf"),
            None,
            PdfRenderOptions {
                resize,
                max_bytes: Some(7),
                max_images: Some(0),
                ..Default::default()
            },
        );
        let mut content = Vec::new();
        let error = renderer.push_image(&mut content, 2).await.unwrap_err();
        assert!(error.contains("model image count limit"));
        assert!(content.is_empty());
        assert_eq!(renderer.raw_limit(), 3);
        assert!(
            bounded_output(&b"1234"[..], renderer.raw_limit(), "PNG")
                .await
                .is_err()
        );
    }
}
