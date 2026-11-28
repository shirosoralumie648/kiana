//! Render selected PDF pages as image attachments with Poppler.

use std::ffi::OsStr;
use std::future::pending;
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use kiana_ai::types::{ImageContent, ImageKind, TextContent, TextKind, UserContentBlock};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const DEFAULT_MAX_PAGES: usize = 20;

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

/// Read page images in page order with one timeout for inspection and rendering.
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
        result = tokio::time::timeout(timeout, render_pages(path, pages, settings, path_env)) => {
            result.map_err(|_| format!("PDF read timed out after {} ms", settings.timeout_ms))?
        }
    }
}

async fn render_pages(
    path: &Path,
    pages: Option<&str>,
    settings: &PdfReadSettings,
    path_env: Option<&OsStr>,
) -> Result<Vec<UserContentBlock>, String> {
    let range = pages
        .map(|raw| parse_page_range(raw, settings.max_pages))
        .transpose()?;
    // Poppler also accepts "-" as stdin. Pass an absolute path for all file names.
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    let header_path = path.clone();
    tokio::task::spawn_blocking(move || validate_pdf_header(&header_path))
        .await
        .map_err(|error| format!("Could not check PDF header: {error}"))??;

    let info = run_poppler("pdfinfo", path_env, |command| {
        command.arg(&path);
    })
    .await?;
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

    let temp = tempfile::tempdir()
        .map_err(|error| format!("Could not create PDF output directory: {error}"))?;
    let prefix = temp.path().join("page");
    run_poppler("pdftoppm", path_env, |command| {
        command
            .args(["-png", "-r", "150", "-f"])
            .arg(start.to_string())
            .arg("-l")
            .arg(end.to_string())
            .arg(&path)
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

    let mut content = vec![UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: format!("Read PDF pages {start}-{end} of {total}."),
        text_signature: None,
    })];
    for (_, image) in images {
        let bytes = tokio::fs::read(image).await.map_err(output_error)?;
        content.push(UserContentBlock::Image(ImageContent {
            kind_image: ImageKind::Image,
            mime_type: "image/png".to_string(),
            data: STANDARD.encode(bytes),
        }));
    }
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
