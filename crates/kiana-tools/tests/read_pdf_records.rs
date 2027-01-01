#![cfg(unix)]

use crate::file_tools_test_support;

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use file_tools_test_support::{TestContext, execute, image_blocks, text_output};
use kiana_tools::read::{clear_pdf_records, create_read_tool_definition};
use serde_json::{Value, json};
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

fn write_command(dir: &Path, name: &str, script: &str) {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

const PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAX+XDSwAAAABJRU5ErkJggg==";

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

fn write_pdfinfo(dir: &Path, pages: usize) {
    write_command(
        dir,
        "pdfinfo",
        &format!("printf 'Pages:           {pages}\n'"),
    );
}

fn write_pdftotext(dir: &Path, pages: &[&str]) {
    let cases: String = pages
        .iter()
        .enumerate()
        .map(|(index, page)| format!("    {}) printf '%s\\f' '{page}' ;;\n", index + 1))
        .collect();
    let script = format!(
        "first=1\nlast={}\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    -f) first=$2; shift 2 ;;\n    -l) last=$2; shift 2 ;;\n    *) shift ;;\n  esac\ndone\npage=$first\nwhile [ \"$page\" -le \"$last\" ]; do\n  case \"$page\" in\n{cases}  esac\n  page=$((page + 1))\ndone",
        pages.len()
    );
    write_command(dir, "pdftotext", &script);
}

fn run_child(child_env: &str, test: &str, root: &Path) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(child_env, "1")
        .env("PATH", root)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn sidecar_records(sidecar: &Path) -> Vec<Value> {
    fs::read_to_string(sidecar)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn text_pages() -> [&'static str; 3] {
    [
        "Alpha page one content with enough words here.",
        "Beta page two content with enough words here.",
        "Gamma page three content with enough words here.",
    ]
}

#[tokio::test]
async fn pdf_read_records_summary_reuse_stale_and_clear() {
    const CHILD: &str = "KIANA_TEST_READ_PDF_RECORDS_SUMMARY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = tempdir().unwrap();
        write_pdf(&temp.path().join("doc.pdf"), 3);
        write_pdfinfo(temp.path(), 3);
        write_pdftotext(temp.path(), &text_pages());
        fake_renderer(temp.path());
        run_child(
            CHILD,
            test_name!("pdf_read_records_summary_reuse_stale_and_clear"),
            temp.path(),
        );
        return;
    }

    let root = std::env::current_dir().unwrap();
    let session_dir = root.join("sessions");
    let context = TestContext::with_persistent_session(&root, &session_dir);
    let tool = create_read_tool_definition(root.to_string_lossy(), None);
    let session_file = context
        .session_manager()
        .get_session_file()
        .unwrap()
        .to_string();
    let sidecar = Path::new(&session_file).with_extension("pdf-reads.jsonl");

    let result = execute(&tool, json!({"path": "doc.pdf", "pages": "1-2"}), &context)
        .await
        .unwrap();
    assert_eq!(result.is_error, None);
    assert_eq!(result.content.len(), 2);
    let text = text_output(&result);
    assert!(
        text.contains("Read PDF pages 1-2 of 3 as text (2 pages)."),
        "{text}"
    );
    assert!(
        text.contains("Alpha page one content with enough words here."),
        "{text}"
    );
    assert!(
        text.contains("Beta page two content with enough words here."),
        "{text}"
    );
    assert!(text.contains("PDF 资料记录："), "{text}");
    assert!(text.contains("maxPages=20，inlinePages=10"), "{text}");
    assert!(
        text.contains("已渲染页（已渲染不代表已理解）：第 1 页 片段 p1-1；第 2 页 片段 p2-1"),
        "{text}"
    );
    assert!(
        text.contains("未选页：3；需要时用 pages 参数选择这些页。"),
        "{text}"
    );
    assert!(text.contains("不提取高亮颜色/坐标"), "{text}");
    let pdf = &result.details["pdf"];
    assert_eq!(pdf["pages"]["1"]["status"], "rendered");
    assert_eq!(pdf["pages"]["1"]["mode"], "text");
    assert_eq!(pdf["pages"]["1"]["fragmentIds"], json!(["p1-1"]));
    assert_eq!(pdf["pages"]["3"]["status"], "not_selected");
    assert_eq!(pdf["stalePrevious"], false);
    assert_eq!(pdf["version"]["pages"], 3);
    let file = pdf["file"].as_str().unwrap().to_string();
    assert!(file.ends_with("doc.pdf"), "{file}");

    assert!(sidecar.exists());
    let mode = fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let before = fs::read_to_string(&sidecar).unwrap();
    let records = sidecar_records(&sidecar);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["type"], "read");
    assert_eq!(records[0]["stale"], false);
    assert_eq!(records[0]["file"], file.as_str());
    assert_eq!(records[0]["pages"]["1"]["fragments"][0]["id"], "p1-1");
    assert_eq!(
        records[0]["pages"]["1"]["fragments"][0]["text"],
        "Alpha page one content with enough words here."
    );
    assert_eq!(records[0]["pages"]["3"]["status"], "not_selected");

    let repeated = execute(&tool, json!({"path": "doc.pdf", "pages": "1-2"}), &context)
        .await
        .unwrap();
    assert_eq!(repeated.is_error, None);
    let text = text_output(&repeated);
    assert!(
        text.contains("已有资料记录（同一文件版本）：第 1 页 片段 p1-1；第 2 页 片段 p2-1"),
        "{text}"
    );
    assert_eq!(repeated.details["pdf"]["stalePrevious"], false);
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), before);

    let image = execute(
        &tool,
        json!({"path": "doc.pdf", "pages": "1", "pdfImage": true}),
        &context,
    )
    .await
    .unwrap();
    assert_eq!(image.is_error, None);
    assert!(text_output(&image).contains("第 1 页 原图，已有片段 p1-1"));
    assert_eq!(image.details["pdf"]["pages"]["1"]["mode"], "image");
    assert_eq!(
        image.details["pdf"]["pages"]["1"]["fragmentIds"],
        json!(["p1-1"])
    );

    let pdf_path = root.join("doc.pdf");
    let mut bytes = fs::read(&pdf_path).unwrap();
    bytes.extend_from_slice(b"\n% revised version\n");
    fs::write(&pdf_path, &bytes).unwrap();
    write_pdftotext(
        &root,
        &[
            "Revised page one content with enough new words here.",
            "Beta page two content with enough words here.",
            "Gamma page three content with enough words here.",
        ],
    );
    let changed = execute(&tool, json!({"path": "doc.pdf", "pages": "1"}), &context)
        .await
        .unwrap();
    assert_eq!(changed.is_error, None);
    let text = text_output(&changed);
    assert!(text.contains("Revised page one content"), "{text}");
    assert!(!text.contains("Alpha page one content"), "{text}");
    assert!(
        text.contains("文件已换版，旧引用失效，请重新读取；旧版本记录已标记 stale 并保留。"),
        "{text}"
    );
    assert!(
        text.contains("已渲染页（已渲染不代表已理解）：第 1 页 片段 p1-1"),
        "{text}"
    );
    assert!(
        text.contains("未选页：2-3；需要时用 pages 参数选择这些页。"),
        "{text}"
    );
    assert_eq!(changed.details["pdf"]["stalePrevious"], true);
    assert_eq!(changed.details["pdf"]["stale"], false);
    assert_eq!(
        changed.details["pdf"]["pages"]["1"]["fragmentIds"],
        json!(["p1-1"])
    );

    let records = sidecar_records(&sidecar);
    let stale: Vec<&Value> = records
        .iter()
        .filter(|record| record.get("type").and_then(Value::as_str) == Some("stale"))
        .collect();
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0]["stale"], true);
    assert_eq!(stale[0]["staleReason"], "file_changed");
    assert_eq!(
        stale[0]["pages"]["1"]["fragments"][0]["text"],
        "Alpha page one content with enough words here."
    );
    let reads: Vec<&Value> = records
        .iter()
        .filter(|record| record.get("type").and_then(Value::as_str) == Some("read"))
        .collect();
    assert_eq!(reads.len(), 3);
    assert_eq!(reads[1]["pages"]["1"]["mode"], "image");
    assert_eq!(
        reads[1]["pages"]["1"]["fragments"],
        reads[0]["pages"]["1"]["fragments"]
    );
    assert_eq!(reads[1]["version"], reads[0]["version"]);
    assert_eq!(
        reads[0]["pages"]["1"]["fragments"][0]["text"],
        "Alpha page one content with enough words here."
    );
    assert_eq!(
        reads[2]["pages"]["1"]["fragments"][0]["text"],
        "Revised page one content with enough new words here."
    );
    assert_ne!(reads[0]["version"]["hash"], reads[2]["version"]["hash"]);

    let before_again = fs::read_to_string(&sidecar).unwrap();
    let repeated_new = execute(&tool, json!({"path": "doc.pdf", "pages": "1"}), &context)
        .await
        .unwrap();
    assert_eq!(repeated_new.is_error, None);
    let text = text_output(&repeated_new);
    assert!(
        text.contains("已有资料记录（同一文件版本）：第 1 页 片段 p1-1"),
        "{text}"
    );
    assert!(!text.contains("文件已换版"), "{text}");
    assert_eq!(repeated_new.details["pdf"]["stalePrevious"], false);
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), before_again);

    let pdf_bytes = fs::read(&pdf_path).unwrap();
    clear_pdf_records(Path::new(&session_file), Some(Path::new(&file))).unwrap();
    assert!(sidecar_records(&sidecar).is_empty());
    assert_eq!(fs::read(&pdf_path).unwrap(), pdf_bytes);

    let again = execute(&tool, json!({"path": "doc.pdf", "pages": "1"}), &context)
        .await
        .unwrap();
    assert_eq!(again.is_error, None);
    assert_eq!(sidecar_records(&sidecar).len(), 1);
    clear_pdf_records(Path::new(&session_file), None).unwrap();
    assert!(sidecar_records(&sidecar).is_empty());
    assert_eq!(fs::read(&pdf_path).unwrap(), pdf_bytes);
}

#[tokio::test]
async fn pdf_read_records_scanned_page_keeps_image_and_page() {
    const CHILD: &str = "KIANA_TEST_READ_PDF_RECORDS_SCANNED_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = tempdir().unwrap();
        write_pdf(&temp.path().join("mixed.pdf"), 3);
        write_pdfinfo(temp.path(), 3);
        write_pdftotext(
            temp.path(),
            &[
                "Alpha page one content with enough words here.",
                "",
                "Gamma page three content with enough words here.",
            ],
        );
        fake_renderer(temp.path());
        run_child(
            CHILD,
            test_name!("pdf_read_records_scanned_page_keeps_image_and_page"),
            temp.path(),
        );
        return;
    }

    let root = std::env::current_dir().unwrap();
    let session_dir = root.join("sessions");
    let context = TestContext::with_persistent_session(&root, &session_dir);
    let tool = create_read_tool_definition(root.to_string_lossy(), None);
    let session_file = context
        .session_manager()
        .get_session_file()
        .unwrap()
        .to_string();
    let sidecar = Path::new(&session_file).with_extension("pdf-reads.jsonl");
    let result = execute(
        &tool,
        json!({"path": "mixed.pdf", "pages": "1-3"}),
        &context,
    )
    .await
    .unwrap();
    assert_eq!(result.is_error, None);
    let images = image_blocks(&result);
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].mime_type, "image/png");
    assert_eq!(images[0].data, PNG_BASE64);
    let text = text_output(&result);
    assert!(text.contains("--- Page 1 ---"), "{text}");
    assert!(text.contains("--- Page 3 ---"), "{text}");
    assert!(
        text.contains("第 2 页 图片/扫描页（原图已保留，未提取文字与高亮样式）"),
        "{text}"
    );
    assert!(text.contains("扫描/图片页只保留页码和原图"), "{text}");
    let pdf = &result.details["pdf"];
    assert_eq!(pdf["pages"]["1"]["mode"], "text");
    assert_eq!(pdf["pages"]["2"]["status"], "rendered");
    assert_eq!(pdf["pages"]["2"]["mode"], "image");
    assert_eq!(pdf["pages"]["3"]["mode"], "text");
    assert!(pdf["pages"]["2"].get("fragmentIds").is_none());
    let records = sidecar_records(&sidecar);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["pages"]["2"]["status"], "rendered");
    assert_eq!(records[0]["pages"]["2"]["mode"], "image");
    assert!(records[0]["pages"]["2"]["digest"].is_string());
}

#[tokio::test]
async fn pdf_read_records_failure_keeps_failed_and_unselected_pages() {
    const CHILD: &str = "KIANA_TEST_READ_PDF_RECORDS_FAILURE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = tempdir().unwrap();
        write_pdf(&temp.path().join("broken.pdf"), 3);
        write_pdfinfo(temp.path(), 3);
        write_command(temp.path(), "pdftotext", "echo 'text boom' >&2\nexit 1");
        write_command(temp.path(), "pdftoppm", "echo 'render boom' >&2\nexit 1");
        run_child(
            CHILD,
            test_name!("pdf_read_records_failure_keeps_failed_and_unselected_pages"),
            temp.path(),
        );
        return;
    }

    let root = std::env::current_dir().unwrap();
    let session_dir = root.join("sessions");
    let context = TestContext::with_persistent_session(&root, &session_dir);
    let tool = create_read_tool_definition(root.to_string_lossy(), None);
    let session_file = context
        .session_manager()
        .get_session_file()
        .unwrap()
        .to_string();
    let sidecar = Path::new(&session_file).with_extension("pdf-reads.jsonl");
    let result = execute(&tool, json!({"path": "broken.pdf", "pages": "1"}), &context)
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.details["code"], "pdf_read_failed");
    let text = text_output(&result);
    assert!(text.contains("pdftoppm failed"), "{text}");
    assert!(text.contains("render boom"), "{text}");
    let records = sidecar_records(&sidecar);
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record["type"], "failure");
    assert_eq!(record["version"]["pages"], 3);
    assert!(
        record["error"]
            .as_str()
            .unwrap()
            .contains("pdftoppm failed")
    );
    assert_eq!(record["pages"]["1"]["status"], "failed");
    assert!(
        record["pages"]["1"]["reason"]
            .as_str()
            .unwrap()
            .contains("pdftoppm failed")
    );
    assert_eq!(record["pages"]["2"]["status"], "not_selected");
    assert_eq!(record["pages"]["3"]["status"], "not_selected");

    // The first page was assembled but never delivered when the second failed.
    write_pdftotext(&root, &["A sufficiently long first page title.", "", ""]);
    let mixed = execute(&tool, json!({"path":"broken.pdf", "pages":"1-2"}), &context)
        .await
        .unwrap();
    assert_eq!(mixed.is_error, Some(true));
    assert!(!text_output(&mixed).contains("first page title"));
    let records = sidecar_records(&sidecar);
    let failed = records.last().unwrap();
    assert_eq!(failed["pages"]["1"]["status"], "failed");
    assert_eq!(failed["pages"]["2"]["status"], "failed");
    assert_eq!(failed["pages"]["3"]["status"], "not_selected");
    assert!(failed["pages"]["1"].get("fragments").is_none());
}

#[tokio::test]
async fn pdf_read_in_memory_session_skips_sidecar_and_summary() {
    const CHILD: &str = "KIANA_TEST_READ_PDF_RECORDS_MEMORY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = tempdir().unwrap();
        write_pdf(&temp.path().join("doc.pdf"), 3);
        write_pdfinfo(temp.path(), 3);
        write_pdftotext(temp.path(), &text_pages());
        fake_renderer(temp.path());
        run_child(
            CHILD,
            test_name!("pdf_read_in_memory_session_skips_sidecar_and_summary"),
            temp.path(),
        );
        return;
    }

    let root = std::env::current_dir().unwrap();
    let context = TestContext::new(root.as_path());
    let tool = create_read_tool_definition(root.to_string_lossy(), None);
    let result = execute(&tool, json!({"path": "doc.pdf", "pages": "1-2"}), &context)
        .await
        .unwrap();
    assert_eq!(result.is_error, None);
    assert_eq!(result.content.len(), 1);
    assert!(result.details.is_null());
    let text = text_output(&result);
    assert!(
        text.starts_with("Read PDF pages 1-2 of 3 as text (2 pages)."),
        "{text}"
    );
    assert!(!text.contains("PDF 资料记录"), "{text}");
    let sidecars: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".pdf-reads.jsonl"))
        })
        .collect();
    assert!(sidecars.is_empty(), "unexpected sidecars: {sidecars:?}");
}
