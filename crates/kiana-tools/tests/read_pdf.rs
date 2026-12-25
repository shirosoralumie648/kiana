use crate::file_tools_test_support;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use file_tools_test_support::{TestContext, execute, text_output};
use kiana_ai::types::UserContentBlock;
use kiana_tools::pdf::read_pdf_pages as render_pdf;
use kiana_tools::pdf::{PageRange, PdfReadSettings, parse_pdf_page_range};
use kiana_tools::read::create_read_tool_definition;
use serde_json::json;
use tempfile::tempdir;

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
[ "$1 $2 $3 $4 $6" = "-png -r 150 -f -l" ]
page=$5
while [ "$page" -le "$7" ]; do
    printf '{png}' > "$9-$page.png"
    page=$((page + 1))
done"#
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
