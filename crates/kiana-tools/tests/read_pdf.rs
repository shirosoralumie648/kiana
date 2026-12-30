use crate::file_tools_test_support;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use file_tools_test_support::{TestContext, execute, text_output};
use kiana_ai::types::UserContentBlock;
use kiana_tools::pdf::{PageRange, PdfReadSettings, parse_pdf_page_range};
use kiana_tools::read::create_read_tool_definition;
use serde_json::json;
use tempfile::tempdir;

async fn render_pdf(
    path: &Path,
    pages: Option<&str>,
    settings: &PdfReadSettings,
    signal: Option<&tokio_util::sync::CancellationToken>,
    path_env: Option<&std::ffi::OsStr>,
) -> Result<Vec<UserContentBlock>, String> {
    kiana_tools::pdf::read_pdf_pages(path, pages, settings, signal, path_env).await
}

fn write_pdf(path: &Path, page_count: usize) {
    let kids = (3..3 + page_count)
        .map(|page| format!("{page} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {page_count} >>"),
    ];
    objects.extend((0..page_count).map(|_| {
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Resources << >> /Contents {} 0 R >>",
            3 + page_count
        )
    }));
    objects.push("<< /Length 0 >>\nstream\nendstream".to_string());

    let mut pdf = "%PDF-1.4\n".to_string();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", index + 1).unwrap();
    }
    let xref = pdf.len();
    let size = objects.len() + 1;
    writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n ").unwrap();
    }
    writeln!(
        pdf,
        "trailer\n<< /Root 1 0 R /Size {size} >>\nstartxref\n{xref}\n%%EOF"
    )
    .unwrap();
    fs::write(path, pdf).unwrap();
}

#[cfg(unix)]
fn write_command(dir: &Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==";

#[cfg(unix)]
fn fake_renderer(dir: &Path) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let mut png = String::new();
    for byte in STANDARD.decode(PNG_BASE64).unwrap() {
        write!(png, "\\{byte:03o}").unwrap();
    }
    write_command(
        dir,
        "pdftoppm",
        &format!(
            r#"set -eu
[ "$#" -eq 9 ]
[ "$1 $2 $3 $4 $6 $8" = "-png -scale-to 2000 -f -l -singlefile" ]
[ "$5" -eq "$7" ]
[ -f "$9" ]
printf '{png}'"#
        ),
    );
}

#[cfg(unix)]
fn assert_pages(content: &[UserContentBlock], summary: &str, count: usize) {
    assert!(matches!(&content[0], UserContentBlock::Text(text) if text.text == summary));
    assert_eq!(content.len(), count + 1);
    for block in &content[1..] {
        let UserContentBlock::Image(image) = block else {
            panic!("expected page image");
        };
        assert_eq!(image.mime_type, "image/png");
        assert_eq!(image.data, PNG_BASE64);
    }
}

#[tokio::test]
async fn read_pdf_pages() {
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("document.PDF");
    write_pdf(&pdf, 3);
    let settings = PdfReadSettings::default();
    assert_eq!(
        parse_pdf_page_range("5").unwrap(),
        PageRange {
            start: 5,
            end: Some(5),
        }
    );
    let read = |pages| {
        render_pdf(
            &pdf,
            Some(pages),
            &settings,
            None,
            Some(temp.path().as_os_str()),
        )
    };
    for raw in ["", "abc", "0-2", "5-3", "1x-2", "1--"] {
        assert!(
            read(raw)
                .await
                .unwrap_err()
                .contains(&format!("Invalid page range \"{raw}\""))
        );
    }
    assert_eq!(
        read("1-30").await.unwrap_err(),
        "Page range \"1-30\" exceeds maximum of 20 pages"
    );

    #[cfg(unix)]
    {
        write_command(temp.path(), "pdfinfo", "printf 'Pages:           3\n'");
        fake_renderer(temp.path());
        assert_pages(&read("1-2").await.unwrap(), "Read PDF pages 1-2 of 3.", 2);
        assert_pages(&read("3-").await.unwrap(), "Read PDF pages 3-3 of 3.", 1);

        write_pdf(&pdf, 25);
        write_command(temp.path(), "pdfinfo", "printf 'Pages:           25\n'");
        assert_eq!(
            read("3-").await.unwrap_err(),
            "Page range \"3-\" exceeds maximum of 20 pages"
        );
        assert_pages(&read("5").await.unwrap(), "Read PDF pages 5-5 of 25.", 1);
        assert_pages(&read("6-").await.unwrap(), "Read PDF pages 6-25 of 25.", 20);
    }

    fs::write(temp.path().join("notes.txt"), "text").unwrap();
    let context = TestContext::new(temp.path());
    let tool = create_read_tool_definition(temp.path().to_string_lossy(), None);
    let result = execute(&tool, json!({"path": "notes.txt", "pages": "1"}), &context)
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(text_output(&result).contains("pages is only supported for PDF files"));
}

#[tokio::test]
async fn read_pdf_guards() {
    use std::process::Command;

    const CHILD: &str = "KIANA_TEST_READ_PDF_GUARDS_CHILD";
    let temp = tempdir().unwrap();
    if std::env::var_os(CHILD).is_none() {
        let pdf = temp.path().join("single.PDF");
        write_pdf(&pdf, 1);
        let settings = PdfReadSettings::default();
        match render_pdf(&pdf, Some("1"), &settings, None, None).await {
            Ok(content) => {
                assert_eq!(content.len(), 2);
                assert!(matches!(
                    content.first(),
                    Some(UserContentBlock::Text(text)) if text.text == "Read PDF pages 1-1 of 1."
                ));
                let UserContentBlock::Image(image) = &content[1] else {
                    panic!("expected rendered page image");
                };
                assert_eq!(image.mime_type, "image/png");
                assert!(image.data.starts_with("iVBORw0KGgo"));
            }
            Err(error) if error.contains("was not found") => {
                eprintln!("skipping real Poppler PDF render check: {error}");
            }
            Err(error) => panic!("real Poppler PDF render failed: {error}"),
        }

        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name!("read_pdf_guards")])
            .env(CHILD, "1")
            .env("PATH", temp.path())
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let pdf = temp.path().join("document.PDF");
    let settings = PdfReadSettings::default();
    fs::write(&pdf, "%PDF").unwrap();
    let context = TestContext::new(temp.path());
    let tool = create_read_tool_definition(temp.path().to_string_lossy(), None);
    let result = execute(&tool, json!({"path": "document.PDF"}), &context)
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(text_output(&result).contains("not a valid PDF"));

    write_pdf(&pdf, 11);
    let read = |pages| render_pdf(&pdf, pages, &settings, None, Some(temp.path().as_os_str()));
    #[cfg(unix)]
    {
        let error = expect_render_error(read(Some("1")).await);
        assert!(error.contains("pdfinfo"), "{error}");
        assert_install_hint(&error);

        write_command(temp.path(), "pdfinfo", "printf 'Pages:           11\n'");
        let error = expect_render_error(read(None).await);
        assert!(error.contains("11 pages"), "{error}");
        assert!(error.contains("Provide the pages parameter"), "{error}");

        let error = expect_render_error(read(Some("1")).await);
        assert!(error.contains("pdftoppm"), "{error}");
        assert_install_hint(&error);

        fake_renderer(temp.path());
        assert_pages(
            &read(Some("3-")).await.unwrap(),
            "Read PDF pages 3-11 of 11.",
            9,
        );
    }
    #[cfg(not(unix))]
    {
        let error = expect_render_error(read(Some("1")).await);
        assert!(error.contains("pdfinfo"), "{error}");
        assert_install_hint(&error);
    }
}

fn expect_render_error(result: Result<Vec<UserContentBlock>, String>) -> String {
    match result {
        Err(error) => error,
        Ok(content) => {
            let text = content
                .iter()
                .filter_map(|block| match block {
                    UserContentBlock::Text(text) => Some(text.text.as_str()),
                    UserContentBlock::Image(_) => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let images = content
                .iter()
                .filter(|block| matches!(block, UserContentBlock::Image(_)))
                .count();
            panic!("expected PDF render error, got text: {text:?}, images: {images}");
        }
    }
}

fn assert_install_hint(error: &str) {
    assert!(error.contains("apt install poppler-utils"), "{error}");
    assert!(error.contains("brew install poppler"), "{error}");
}

#[cfg(unix)]
#[tokio::test]
async fn read_pdf_tool_records_non_text() {
    use std::process::Command;
    use std::sync::Arc;

    use file_tools_test_support::image_blocks;
    use kiana_tools::read::{PriorReadStatus, ReadStateRegistry, ReadToolOptions};

    const CHILD: &str = "KIANA_TEST_READ_PDF_TOOL_CHILD";
    let temp = tempdir().unwrap();
    if std::env::var_os(CHILD).is_none() {
        write_command(temp.path(), "pdfinfo", "printf 'Pages:           3\n'");
        fake_renderer(temp.path());
        // Use a child so this test can set PATH without mutating the test runner's environment.
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name!("read_pdf_tool_records_non_text")])
            .env(CHILD, "1")
            .env("PATH", temp.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let pdf = temp.path().join("document.PDF");
    write_pdf(&pdf, 3);
    let state = Arc::new(ReadStateRegistry::new());
    let tool = create_read_tool_definition(
        temp.path().to_string_lossy(),
        Some(ReadToolOptions {
            read_state: Some(Arc::clone(&state)),
            ..ReadToolOptions::default()
        }),
    );
    let context = TestContext::new(temp.path());
    let result = execute(
        &tool,
        json!({"path": "document.PDF", "pages": "1-2"}),
        &context,
    )
    .await
    .unwrap();
    assert_eq!(result.is_error, None);
    assert_eq!(text_output(&result), "Read PDF pages 1-2 of 3.");
    let images = image_blocks(&result);
    assert_eq!(images.len(), 2);
    assert!(
        images.iter().all(|image| {
            image.mime_type == "image/png" && image.data.starts_with("iVBORw0KGgo")
        })
    );
    assert_eq!(state.check_prior_read(&pdf), PriorReadStatus::NotText);
}

#[cfg(unix)]
#[tokio::test]
async fn read_pdf_cancellation_and_timeout() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    let temp = tempdir().unwrap();
    let pdf = temp.path().join("slow.pdf");
    write_pdf(&pdf, 3);
    write_command(
        temp.path(),
        "pdfinfo",
        r#": > "$1.started"
exec /bin/sleep 60"#,
    );
    let settings = PdfReadSettings::default();
    let path_env = Some(temp.path().as_os_str());
    let signal = CancellationToken::new();
    let cancel_after_spawn = async {
        let started = temp.path().join("slow.pdf.started");
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        signal.cancel();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            render_pdf(&pdf, None, &settings, Some(&signal), path_env),
            cancel_after_spawn,
        )
    })
    .await
    .expect("PDF inspection starts and responds to cancellation");
    assert_eq!(result.unwrap_err(), "PDF read cancelled");

    let fast_timeout = PdfReadSettings {
        timeout_ms: 50,
        ..settings
    };
    assert_eq!(
        render_pdf(&pdf, None, &fast_timeout, None, path_env)
            .await
            .unwrap_err(),
        "PDF read timed out after 50 ms"
    );
}

#[cfg(unix)]
fn write_font_pdf(path: &Path, page_texts: &[&str]) {
    let count = page_texts.len();
    let font_id = 3 + count * 2;
    let kids = (0..count)
        .map(|i| format!("{} 0 R", 3 + i * 2))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
    ];
    for i in 0..count {
        let content_id = 4 + i * 2;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 {font_id} 0 R >> >> /Contents {content_id} 0 R >>"
        ));
        let text = page_texts[i];
        let stream = if text.is_empty() {
            String::new()
        } else {
            format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET")
        };
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ));
    }
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string());

    let mut pdf = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = pdf.len();
    let size = objects.len() + 1;
    let mut tail = format!("xref\n0 {size}\n0000000000 65535 f \n");
    for offset in offsets {
        tail.push_str(&format!("{offset:010} 00000 n \n"));
    }
    tail.push_str(&format!(
        "trailer\n<< /Root 1 0 R /Size {size} >>\nstartxref\n{xref}\n%%EOF\n"
    ));
    pdf.extend_from_slice(tail.as_bytes());
    fs::write(path, pdf).unwrap();
}

#[cfg(unix)]
fn texts_and_images(content: &[UserContentBlock]) -> (Vec<String>, usize) {
    let mut texts = Vec::new();
    let mut images = 0;
    for block in content {
        match block {
            UserContentBlock::Text(t) => texts.push(t.text.clone()),
            UserContentBlock::Image(_) => images += 1,
        }
    }
    (texts, images)
}

#[cfg(unix)]
#[tokio::test]
async fn text_pdf_prefers_extracted_text_without_images() {
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("text.pdf");
    write_font_pdf(
        &pdf,
        &[
            "Hello PDF AlphaBeta 244 page one",
            "Hello PDF AlphaBeta 244 page two",
        ],
    );
    let content = render_pdf(&pdf, Some("1-2"), &PdfReadSettings::default(), None, None)
        .await
        .unwrap();
    let (texts, images) = texts_and_images(&content);
    assert_eq!(images, 0, "expected no images, got {texts:?}");
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("as text (2 pages)"), "{}", texts[0]);
    assert!(texts[0].contains("--- Page 1 ---") && texts[0].contains("--- Page 2 ---"));
    assert!(texts[0].contains("Hello PDF AlphaBeta 244 page one"));
    assert!(texts[0].contains("Hello PDF AlphaBeta 244 page two"));
}

#[cfg(unix)]
#[tokio::test]
async fn scanned_and_mixed_pdf_render_only_non_text_pages() {
    use base64::Engine as _;
    let temp = tempdir().unwrap();
    let settings = PdfReadSettings::default();
    let scan = temp.path().join("scan.pdf");
    write_font_pdf(&scan, &["", ""]);
    let scan_content = render_pdf(&scan, Some("1-2"), &settings, None, None)
        .await
        .unwrap();
    let (scan_texts, scan_images) = texts_and_images(&scan_content);
    assert_eq!(scan_images, 2, "scanned pages should render as images");
    assert!(scan_texts[0].contains("Read PDF pages 1-2 of 2."));

    let mixed = temp.path().join("mixed.pdf");
    write_font_pdf(
        &mixed,
        &[
            "Hello PDF AlphaBeta 244 mixed page one",
            "",
            "Hello PDF AlphaBeta 244 page three",
        ],
    );
    let mixed_content = render_pdf(&mixed, Some("1-3"), &settings, None, None)
        .await
        .unwrap();
    let (mixed_texts, mixed_images) = texts_and_images(&mixed_content);
    assert_eq!(
        mixed_images, 1,
        "only blank page should render: {mixed_texts:?}"
    );
    let page2_png = temp.path().join("direct-page2");
    let out = std::process::Command::new(real_tool_on_path("pdftoppm"))
        .args(["-png", "-scale-to", "2000", "-f", "2", "-l", "2"])
        .arg(&mixed)
        .arg(&page2_png)
        .output()
        .unwrap();
    assert!(out.status.success());
    let expected_b64 = base64::engine::general_purpose::STANDARD
        .encode(fs::read(temp.path().join("direct-page2-2.png")).unwrap());
    assert!(
        matches!(&mixed_content[2], UserContentBlock::Image(img) if img.data == expected_b64),
        "mixed PDF image must be page 2's render"
    );
    assert_eq!(mixed_texts.len(), 3);
    assert!(mixed_texts[0].contains("Read PDF pages 1-3 of 3."));
    assert!(
        mixed_texts[1].contains("--- Page 1 ---")
            && mixed_texts[1].contains("AlphaBeta 244 mixed page one")
    );
    assert!(
        matches!(mixed_content[2], UserContentBlock::Image(_)),
        "page 2 must be image"
    );
    assert!(
        mixed_texts[2].contains("--- Page 3 ---")
            && mixed_texts[2].contains("AlphaBeta 244 page three")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn password_pdf_fails_without_rendering_images() {
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("locked.pdf");
    write_font_pdf(&pdf, &["Hello PDF AlphaBeta 244 secret"]);
    let bin = temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let real_pdfinfo = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|dir| dir.join("pdfinfo"))
        .find(|p| p.is_file())
        .expect("pdfinfo on PATH");
    std::os::unix::fs::symlink(real_pdfinfo, bin.join("pdfinfo")).unwrap();
    write_command(
        &bin,
        "pdftotext",
        "echo 'Error: Incorrect password' >&2\nexit 1",
    );
    let marker = temp.path().join("pdftoppm-called");
    write_command(
        &bin,
        "pdftoppm",
        &format!("touch '{}'\nexit 1", marker.display()),
    );
    let err = render_pdf(
        &pdf,
        Some("1"),
        &PdfReadSettings::default(),
        None,
        Some(bin.as_os_str()),
    )
    .await
    .unwrap_err();
    assert!(err.contains("密码"), "{err}");
    assert!(
        !marker.exists(),
        "pdftoppm must not run for password-protected PDFs"
    );
}

#[cfg(unix)]
/// One page holding `chars` letters, wrapped in small type: pdftotext skips text past the page edge.
fn full_page(page: usize, chars: usize) -> String {
    const PER_LINE: usize = 100;
    let lines = "A".repeat(PER_LINE);
    let body = format!("({lines}) Tj T* ").repeat(chars / PER_LINE);
    format!("BT /F1 5 Tf 6 TL 36 760 Td (page {page}) Tj T* {body}ET")
}

fn write_stream_pdf(path: &Path, streams: &[String]) {
    let count = streams.len();
    let font_id = 3 + count * 2;
    let kids = (0..count)
        .map(|i| format!("{} 0 R", 3 + i * 2))
        .collect::<Vec<_>>()
        .join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"),
    ];
    for (i, stream) in streams.iter().enumerate() {
        let content_id = 4 + i * 2;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 {font_id} 0 R >> >> /Contents {content_id} 0 R >>"
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ));
    }
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string());
    let mut pdf = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", index + 1).as_bytes());
    }
    let xref = pdf.len();
    let size = objects.len() + 1;
    let mut tail = format!("xref\n0 {size}\n0000000000 65535 f \n");
    for offset in offsets {
        tail.push_str(&format!("{offset:010} 00000 n \n"));
    }
    tail.push_str(&format!(
        "trailer\n<< /Root 1 0 R /Size {size} >>\nstartxref\n{xref}\n%%EOF\n"
    ));
    pdf.extend_from_slice(tail.as_bytes());
    fs::write(path, pdf).unwrap();
}

#[cfg(unix)]
fn real_tool_on_path(name: &str) -> std::path::PathBuf {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("{name} on PATH"))
}

#[cfg(unix)]
#[tokio::test]
async fn mixed_pdf_page_number_only_page_renders_matching_png() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let temp = tempdir().unwrap();
    let pdf = temp.path().join("pageno-mixed.pdf");
    write_stream_pdf(
        &pdf,
        &[
            "0 0.8 0 rg 50 100 500 500 re f BT /F1 12 Tf 72 720 Td (Hello PDF AlphaBeta 244 page one) Tj ET".into(),
            "0 0 1 rg 50 100 500 500 re f BT /F1 12 Tf 72 40 Td (12) Tj ET".into(),
            "BT /F1 12 Tf 72 720 Td (Hello PDF AlphaBeta 244 page three) Tj ET".into(),
        ],
    );
    let bin = temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let log = temp.path().join("pdftoppm-args.log");
    let real_pdftoppm = real_tool_on_path("pdftoppm");
    write_command(
        &bin,
        "pdftoppm",
        &format!(
            "printf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"",
            log.display(),
            real_pdftoppm.display()
        ),
    );
    for tool in ["pdfinfo", "pdftotext"] {
        std::os::unix::fs::symlink(real_tool_on_path(tool), bin.join(tool)).unwrap();
    }
    let content = render_pdf(
        &pdf,
        Some("1-3"),
        &PdfReadSettings::default(),
        None,
        Some(bin.as_os_str()),
    )
    .await
    .unwrap();
    assert_eq!(
        content.len(),
        4,
        "expected header, page 1 text, page 2 image, page 3 text"
    );
    assert!(matches!(&content[1], UserContentBlock::Text(t) if t.text.contains("page one")));
    assert!(matches!(&content[3], UserContentBlock::Text(t) if t.text.contains("page three")));
    let UserContentBlock::Image(image) = &content[2] else {
        panic!("page 2 with only page number text must render as image");
    };
    let args_log = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = args_log.lines().collect();
    assert_eq!(lines.len(), 1, "only page 2 should be rendered: {lines:?}");
    assert!(
        lines[0].contains("-f 2 -l 2"),
        "wrong render range: {lines:?}"
    );

    let direct_dir = tempdir().unwrap();
    let out = std::process::Command::new(&real_pdftoppm)
        .args(["-png", "-scale-to", "2000", "-f", "2", "-l", "2"])
        .arg(&pdf)
        .arg(direct_dir.path().join("page"))
        .output()
        .unwrap();
    assert!(out.status.success());
    let expected_png = fs::read(direct_dir.path().join("page-2.png")).unwrap();
    assert_eq!(
        image.data,
        STANDARD.encode(expected_png),
        "image must be page 2's render"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn pdfinfo_password_error_returns_chinese_password_message() {
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("locked-info.pdf");
    write_font_pdf(&pdf, &["Hello PDF AlphaBeta 244 secret"]);
    let bin = temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    write_command(
        &bin,
        "pdfinfo",
        "echo 'Command Line Error: Incorrect password' >&2\nexit 1",
    );
    std::os::unix::fs::symlink(real_tool_on_path("pdftotext"), bin.join("pdftotext")).unwrap();
    let marker = temp.path().join("pdftoppm-called");
    write_command(
        &bin,
        "pdftoppm",
        &format!("touch '{}'\nexit 1", marker.display()),
    );
    let err = render_pdf(
        &pdf,
        Some("1"),
        &PdfReadSettings::default(),
        None,
        Some(bin.as_os_str()),
    )
    .await
    .unwrap_err();
    assert!(err.contains("密码") && err.contains("解密"), "{err}");
    assert!(!marker.exists(), "pdftoppm must not run");
}

#[cfg(unix)]
#[tokio::test]
async fn text_budget_exhaustion_reports_actual_pages_and_truncation() {
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("long-pages.pdf");
    let streams: Vec<String> = (1..=20).map(|p| full_page(p, 6400)).collect();
    write_stream_pdf(&pdf, &streams);
    let content = render_pdf(&pdf, Some("1-20"), &PdfReadSettings::default(), None, None)
        .await
        .unwrap();
    let (texts, images) = texts_and_images(&content);
    assert_eq!(images, 0);
    assert_eq!(texts.len(), 1);
    let t = &texts[0];
    assert!(
        t.chars().count() <= 120_000,
        "text PDF exceeds budget: {}",
        t.chars().count()
    );
    assert!(
        t.contains("已截断，请用 pages 参数分段读取"),
        "missing truncation note: {}",
        &t[..t.len().min(120)]
    );
    assert!(
        !t.contains("pages 1-20 of 20 as text"),
        "header must not claim all 20 pages: {}",
        &t[..t.len().min(120)]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn mixed_text_budget_reports_actual_pages_and_skips_pages_after_budget() {
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("long-mixed.pdf");
    let mut streams: Vec<String> = (1..=19).map(|p| full_page(p, 7000)).collect();
    streams.push(String::new());
    write_stream_pdf(&pdf, &streams);
    let content = render_pdf(&pdf, Some("1-20"), &PdfReadSettings::default(), None, None)
        .await
        .unwrap();
    let (texts, images) = texts_and_images(&content);
    assert_eq!(
        images, 0,
        "page 20 must be omitted after the text budget is spent"
    );
    let header = &texts[0];
    assert!(
        header.contains("已截断，请用 pages 参数分段读取"),
        "missing truncation note: {header}"
    );
    assert!(
        !header.contains("Read PDF pages 1-20 of 20."),
        "header must not claim all 20 pages: {header}"
    );
    let written = texts.len() - 1;
    assert!(
        written > 0 && written < 20,
        "unexpected included page count {written}"
    );
    assert!(
        header.starts_with(&format!(
            "Read PDF pages 1-{written} of 20 ({written} pages)."
        )),
        "header must report the included pages: {header}"
    );
    assert!(
        texts[1..].iter().all(|text| text.starts_with("--- Page ")),
        "only text page blocks may follow the header"
    );
    let total_chars: usize = texts.iter().map(|text| text.chars().count()).sum();
    assert!(
        total_chars <= 120_000,
        "mixed PDF text exceeded the shared budget: {total_chars}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn real_encrypted_pdfinfo_password_returns_chinese_message() {
    use base64::Engine as _;
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("encrypted-real.pdf");
    const ENC_PDF_B64: &str = "JVBERi0xLjcKJcfsj6IKJSVJbnZvY2F0aW9uOiBncyAtcSAtZE5PUEFVU0UgLWRCQVRDSCAtc0RFVklDRT1wZGZ3cml0ZSAtc1VzZXJQYXNzd29yZD0/IC1zT3duZXJQYXNzd29yZD0/IC1kRW5jcnlwdGlvblI9MyAtc091dHB1dEZpbGU9PyA/CjUgMCBvYmoKPDwvTGVuZ3RoIDYgMCBSL0ZpbHRlciAvRmxhdGVEZWNvZGU+PgpzdHJlYW0KOoIGWd38Qg0asDsNCh4wMvDHWvX38J/TbSkM2Yn0qsM0DzHX+vP4GnP6V+7UAPlNYtxaDK25iF75HRExV0sJ3DZMZ8zi4F8iraElJJgGR1Mnl7sAvWmZUHgFzvTHwY4Tj20R55jOg2VuZHN0cmVhbQplbmRvYmoKNiAwIG9iagoxMDMKZW5kb2JqCjQgMCBvYmoKPDwvVHlwZS9QYWdlL01lZGlhQm94IFswIDAgNTk1IDg0Ml0KL1JvdGF0ZSAwL1BhcmVudCAzIDAgUgovUmVzb3VyY2VzPDwvUHJvY1NldFsvUERGIC9UZXh0XQovRm9udCA4IDAgUgo+PgovQ29udGVudHMgNSAwIFIKPj4KZW5kb2JqCjMgMCBvYmoKPDwgL1R5cGUgL1BhZ2VzIC9LaWRzIFsKNCAwIFIKXSAvQ291bnQgMQo+PgplbmRvYmoKMSAwIG9iago8PC9UeXBlIC9DYXRhbG9nIC9QYWdlcyAzIDAgUgovTWV0YWRhdGEgOSAwIFIKPj4KZW5kb2JqCjggMCBvYmoKPDwvUjcKNyAwIFI+PgplbmRvYmoKNyAwIG9iago8PC9CYXNlRm9udC9IZWx2ZXRpY2EvVHlwZS9Gb250Ci9TdWJ0eXBlL1R5cGUxPj4KZW5kb2JqCjkgMCBvYmoKPDwvVHlwZS9NZXRhZGF0YQovU3VidHlwZS9YTUwvTGVuZ3RoIDExODI+PnN0cmVhbQo8P3hwYWNrZXQgYmVnaW49J++7vycgaWQ9J1c1TTBNcENlaGlIenJlU3pOVGN6a2M5ZCc/Pgo8P2Fkb2JlLXhhcC1maWx0ZXJzIGVzYz0iQ1JMRiI/Pgo8eDp4bXBtZXRhIHhtbG5zOng9J2Fkb2JlOm5zOm1ldGEvJyB4OnhtcHRrPSdYTVAgdG9vbGtpdCAyLjkuMS0xMywgZnJhbWV3b3JrIDEuNic+CjxyZGY6UkRGIHhtbG5zOnJkZj0naHR0cDovL3d3dy53My5vcmcvMTk5OS8wMi8yMi1yZGYtc3ludGF4LW5zIycgeG1sbnM6aVg9J2h0dHA6Ly9ucy5hZG9iZS5jb20vaVgvMS4wLyc+CjxyZGY6RGVzY3JpcHRpb24gcmRmOmFib3V0PSIiIHhtbG5zOnBkZj0naHR0cDovL25zLmFkb2JlLmNvbS9wZGYvMS4zLycgcGRmOlByb2R1Y2VyPSdHUEwgR2hvc3RzY3JpcHQgOS41NS4wJy8+CjxyZGY6RGVzY3JpcHRpb24gcmRmOmFib3V0PSIiIHhtbG5zOnhtcD0naHR0cDovL25zLmFkb2JlLmNvbS94YXAvMS4wLyc+PHhtcDpNb2RpZnlEYXRlPjIwMjYtMTItMjZUMTY6MDE6MzYrMDg6MDA8L3htcDpNb2RpZnlEYXRlPgo8eG1wOkNyZWF0ZURhdGU+MjAyNi0xMi0yNlQxNjowMTozNiswODowMDwveG1wOkNyZWF0ZURhdGU+Cjx4bXA6Q3JlYXRvclRvb2w+VW5rbm93bkFwcGxpY2F0aW9uPC94bXA6Q3JlYXRvclRvb2w+PC9yZGY6RGVzY3JpcHRpb24+CjxyZGY6RGVzY3JpcHRpb24gcmRmOmFib3V0PSIiIHhtbG5zOnhhcE1NPSdodHRwOi8vbnMuYWRvYmUuY29tL3hhcC8xLjAvbW0vJyB4YXBNTTpEb2N1bWVudElEPSd1dWlkOjFmNTI1NTAwLTM5MWYtMTFmZC0wMDAwLTI3NDFmOGExZDg1ZicvPgo8cmRmOkRlc2NyaXB0aW9uIHJkZjphYm91dD0iIiB4bWxuczpkYz0naHR0cDovL3B1cmwub3JnL2RjL2VsZW1lbnRzLzEuMS8nIGRjOmZvcm1hdD0nYXBwbGljYXRpb24vcGRmJz48ZGM6dGl0bGU+PHJkZjpBbHQ+PHJkZjpsaSB4bWw6bGFuZz0neC1kZWZhdWx0Jz5VbnRpdGxlZDwvcmRmOmxpPjwvcmRmOkFsdD48L2RjOnRpdGxlPjwvcmRmOkRlc2NyaXB0aW9uPgo8L3JkZjpSREY+CjwveDp4bXBtZXRhPgogICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAKICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgCjw/eHBhY2tldCBlbmQ9J3cnPz4KZW5kc3RyZWFtCmVuZG9iagoyIDAgb2JqCjw8L1Byb2R1Y2VyKFwzNTRDXDI2MFwyNDBCJ340ZVwyNDZcMzY3XDMwM1wwMDVcMjM3XDMyNVwyNjNEXDM1NWBcbnZcMjQ2KQovQ3JlYXRpb25EYXRlKFwzNTdcKVwzMTZcMjYwN3kgdSNcMzQzXDI0NVwyMDdcXFwzMzZcMjIyXDI0NVZcMzYzbVwwMzBoXDI0NlwyNDApCi9Nb2REYXRlKFwzNTdcKVwzMTZcMjYwN3kgdSNcMzQzXDI0NVwyMDdcXFwzMzZcMjIyXDI0NVZcMzYzbVwwMzBoXDI0NlwyNDApPj5lbmRvYmoKMTAgMCBvYmoKPDwvRmlsdGVyIC9TdGFuZGFyZCAvViAxIC9MZW5ndGggNDAgL1IgMyAvUCA0Mjk0OTY3MjkyIC9PICjX0YUCikil98yZmhb7xDWsEq9pq23tABpHfGKiz8R0zikKL1UgKPdCnK2EbWzJ9mBcbgHB//u6XCi/Tl5OdYpBZABOVv/6AQgpPj4KZW5kb2JqCnhyZWYKMCAxMQowMDAwMDAwMDAwIDY1NTM1IGYgCjAwMDAwMDA1MzEgMDAwMDAgbiAKMDAwMDAwMTk0NiAwMDAwMCBuIAowMDAwMDAwNDcyIDAwMDAwIG4gCjAwMDAwMDAzMzEgMDAwMDAgbiAKMDAwMDAwMDEzOSAwMDAwMCBuIAowMDAwMDAwMzEyIDAwMDAwIG4gCjAwMDAwMDA2MjQgMDAwMDAgbiAKMDAwMDAwMDU5NSAwMDAwMCBuIAowMDAwMDAwNjg4IDAwMDAwIG4gCjAwMDAwMDIxOTAgMDAwMDAgbiAKdHJhaWxlcgo8PCAvU2l6ZSAxMSAvUm9vdCAxIDAgUiAvSW5mbyAyIDAgUgovSUQgWzw0NjkwRENDNUM5OUIxNjJDMTIxM0M4OEVFOEMzOEU3Nz48NDY5MERDQzVDOTlCMTYyQzEyMTNDODhFRThDMzhFNzc+XQovRW5jcnlwdCAxMCAwIFIgPj4Kc3RhcnR4cmVmCjIzNDEKJSVFT0YK";
    fs::write(
        &pdf,
        base64::engine::general_purpose::STANDARD
            .decode(ENC_PDF_B64)
            .unwrap(),
    )
    .unwrap();

    let err = render_pdf(&pdf, Some("1"), &PdfReadSettings::default(), None, None)
        .await
        .unwrap_err();
    assert!(err.contains("密码") && err.contains("解密"), "{err}");

    let bin = temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    std::os::unix::fs::symlink(real_tool_on_path("pdfinfo"), bin.join("pdfinfo")).unwrap();
    let marker = temp.path().join("pdftoppm-called");
    write_command(
        &bin,
        "pdftoppm",
        &format!("touch '{}'\nexit 1", marker.display()),
    );
    let err2 = render_pdf(
        &pdf,
        Some("1"),
        &PdfReadSettings::default(),
        None,
        Some(bin.as_os_str()),
    )
    .await
    .unwrap_err();
    assert!(err2.contains("密码") && err2.contains("解密"), "{err2}");
    assert!(
        !marker.exists(),
        "pdftoppm must not run for real encrypted PDF"
    );
}

#[tokio::test]
async fn restricted_pdf_renderer_uses_backend_bytes() {
    use kiana_tools::read::{ReadOperations, ReadToolOptions, ToolOperationError};
    use std::sync::Arc;

    struct Restricted;
    #[async_trait::async_trait]
    impl ReadOperations for Restricted {
        fn allow_direct_pdf_read(&self) -> bool {
            false
        }
        async fn access(&self, _: &Path) -> Result<(), ToolOperationError> {
            Ok(())
        }
        async fn read_file(&self, _: &Path) -> Result<Vec<u8>, ToolOperationError> {
            Ok(b"not a PDF".to_vec())
        }
    }
    let dir = tempdir().unwrap();
    write_pdf(&dir.path().join("source.pdf"), 1);
    let tool = create_read_tool_definition(
        dir.path().to_string_lossy(),
        Some(ReadToolOptions {
            operations: Some(Arc::new(Restricted)),
            ..ReadToolOptions::default()
        }),
    );
    for params in [
        json!({"path":"source.pdf"}),
        json!({"path":"source.pdf", "pages":"1", "pdfImage":true}),
    ] {
        let result = execute(&tool, params, &TestContext::new(dir.path()))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert!(text_output(&result).contains("not a valid PDF"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_pdf_image_reads_only_selected_chart_page() {
    use base64::Engine as _;
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("charts.pdf");
    let title = "BT /F1 12 Tf 72 720 Td (Quarterly revenue by region) Tj ET";
    let red_high = "1 0 0 rg 72 100 50 300 re f 0 0 1 rg 150 100 50 120 re f";
    let blue_high = "1 0 0 rg 72 100 50 120 re f 0 0 1 rg 150 100 50 300 re f";
    write_stream_pdf(
        &pdf,
        &[
            format!("{title} {red_high}"),
            format!("{title} {blue_high}"),
            title.to_owned(),
            red_high.to_owned(),
            format!("{title} q 100 0 0 100 72 100 cm BI /W 1 /H 1 /BPC 8 /CS /RGB ID abc EI Q"),
        ],
    );
    let tool = create_read_tool_definition(temp.path().to_string_lossy(), None);
    let ctx = TestContext::new(temp.path());
    for page in ["1", "2", "3", "5"] {
        let default = execute(&tool, json!({"path":"charts.pdf", "pages":page}), &ctx)
            .await
            .unwrap();
        assert_eq!(texts_and_images(&default.content).1, 0);
        assert!(text_output(&default).contains("Quarterly revenue by region"));
        assert!(text_output(&default).contains("may omit charts"));
    }
    let scan = execute(&tool, json!({"path":"charts.pdf", "pages":"4"}), &ctx)
        .await
        .unwrap();
    assert_eq!(texts_and_images(&scan.content).1, 1);
    let mut rendered = Vec::new();
    for page in 1..=2 {
        let result = execute(
            &tool,
            json!({"path":"charts.pdf", "pages":page.to_string(), "pdfImage":true}),
            &ctx,
        )
        .await
        .unwrap();
        assert_ne!(result.is_error, Some(true));
        assert!(text_output(&result).contains(&format!("pages {page}-{page} of 5")));
        let images: Vec<_> = result
            .content
            .iter()
            .filter_map(|block| match block {
                UserContentBlock::Image(image) => Some(&image.data),
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 1);
        let prefix = temp.path().join(format!("expected{page}"));
        let status = std::process::Command::new(real_tool_on_path("pdftoppm"))
            .args([
                "-png",
                "-scale-to",
                "2000",
                "-f",
                &page.to_string(),
                "-l",
                &page.to_string(),
            ])
            .arg(&pdf)
            .arg(&prefix)
            .status()
            .unwrap();
        assert!(status.success());
        let bytes = fs::read(temp.path().join(format!("expected{page}-{page}.png"))).unwrap();
        assert_eq!(
            *images[0],
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        rendered.push(String::clone(images[0]));
    }
    assert_ne!(rendered[0], rendered[1]);
    let embedded = execute(
        &tool,
        json!({"path":"charts.pdf", "pages":"5", "pdfImage":true}),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(texts_and_images(&embedded.content).1, 1);
    let excessive = execute(
        &tool,
        json!({"path":"charts.pdf", "pages":"1-21", "pdfImage":true}),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(excessive.is_error, Some(true));
    assert!(text_output(&excessive).contains("maximum of 20 pages"));
    let missing_pages = execute(&tool, json!({"path":"charts.pdf", "pdfImage":true}), &ctx)
        .await
        .unwrap();
    assert_eq!(missing_pages.is_error, Some(true));
    let outside = execute(
        &tool,
        json!({"path":"charts.pdf", "pages":"6", "pdfImage":true}),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(outside.is_error, Some(true));
    assert!(text_output(&outside).contains("5-page PDF"));
}

#[cfg(unix)]
#[tokio::test]
async fn explicit_pdf_image_respects_configured_payload_limit() {
    use kiana_tools::read::ReadToolOptions;
    let temp = tempdir().unwrap();
    write_font_pdf(
        &temp.path().join("limited.pdf"),
        &["A sufficiently long first page title."],
    );
    let tool = create_read_tool_definition(
        temp.path().to_string_lossy(),
        Some(ReadToolOptions {
            resize_options: Some(kiana_ai::types::ModelImageResizeOptions {
                max_bytes: Some(8),
                ..Default::default()
            }),
            ..ReadToolOptions::default()
        }),
    );
    let ctx = TestContext::new(temp.path());
    let result = execute(
        &tool,
        json!({"path":"limited.pdf","pages":"1","pdfImage":true}),
        &ctx,
    )
    .await
    .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(text_output(&result).contains("PDF page PNG exceeds 6 bytes"));
    assert_eq!(texts_and_images(&result.content).1, 0);
    let default = execute(&tool, json!({"path":"limited.pdf","pages":"1"}), &ctx)
        .await
        .unwrap();
    assert!(text_output(&default).contains("first page title"));
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_interrupts_page_png_stream() {
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;
    let temp = tempdir().unwrap();
    let pdf = temp.path().join("stream.pdf");
    write_pdf(&pdf, 1);
    write_command(temp.path(), "pdfinfo", "printf 'Pages: 1\n'");
    write_command(
        temp.path(),
        "pdftoppm",
        r#": > "$9.started"
exec /bin/sleep 60"#,
    );
    let token = CancellationToken::new();
    let settings = PdfReadSettings::default();
    let cancel = async {
        while !temp.path().join("stream.pdf.started").exists() {
            tokio::task::yield_now().await;
        }
        token.cancel();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            render_pdf(
                &pdf,
                Some("1"),
                &settings,
                Some(&token),
                Some(temp.path().as_os_str())
            ),
            cancel
        )
    })
    .await
    .expect("PDF image stream must respond to cancellation");
    assert_eq!(result.unwrap_err(), "PDF read cancelled");
}
