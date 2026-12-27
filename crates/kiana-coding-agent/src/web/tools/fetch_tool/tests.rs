use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use kiana_agent_core::types::AgentToolResult;
use kiana_ai::types::UserContentBlock;
use kiana_session_core::compaction::estimate_plain_text_tokens;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::super::ExtractionModel;
use super::budget::{FetchRunConfig, PageRunContext, fit_head_tail, fit_prefix, prompt_note_from};
use super::page_body::*;
use super::persist::*;
use super::relevance::{RelevanceResult, relevant_excerpts};
use super::trailer::{
    InlineRenderMeta, PromptNote, continuation_trailer, fit_trailer_lines, render_trailer,
    trailer_fit_bounds, trim_excerpt_prefix, whole_line_prefix,
};
use super::*;

const FETCH_URL: &str = "https://93.184.216.34/extraction";
const PROMPT: &str = "Summarize the main finding";

#[derive(Default)]
struct ScriptedExtraction {
    responses: Mutex<VecDeque<Result<String, String>>>,
    calls: Mutex<Vec<(String, String, String)>>,
    delay: Duration,
    cancel_after_calls: Mutex<Option<(usize, CancellationToken)>>,
}

impl ScriptedExtraction {
    fn new(responses: impl IntoIterator<Item = Result<String, String>>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into_iter().collect()),
            ..Self::default()
        })
    }
}

#[async_trait]
impl ExtractionModel for ScriptedExtraction {
    async fn extract(
        &self,
        url: &str,
        markdown: &str,
        prompt: &str,
        _signal: Option<&CancellationToken>,
    ) -> Result<String, String> {
        let call_index = {
            let mut calls = self.calls.lock().unwrap();
            calls.push((url.to_string(), markdown.to_string(), prompt.to_string()));
            calls.len()
        };
        if let Some((target, token)) = self.cancel_after_calls.lock().unwrap().as_ref()
            && *target == call_index
        {
            token.cancel();
            return Err("cancelled".to_string());
        }
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("script exhausted".to_string()))
    }
}

fn fetch_runtime(content_type: &str, body: impl AsRef<[u8]>) -> WebToolRuntime {
    fetch_runtime_for(FETCH_URL, content_type, body)
}

fn fetch_runtime_for(url: &str, content_type: &str, body: impl AsRef<[u8]>) -> WebToolRuntime {
    WebToolRuntime {
        transport: crate::web::test_support::ScriptedTransport::new(vec![Ok(
            crate::web::test_support::response(url, content_type, body),
        )]),
        ..WebToolRuntime::default()
    }
}

fn response_for(
    url: &str,
    content_type: &str,
    body: impl AsRef<[u8]>,
) -> crate::web::http::WebHttpResponse {
    crate::web::test_support::response(url, content_type, body)
}

async fn run_prompted_fetch(runtime: WebToolRuntime) -> AgentToolResult<Value> {
    let dir = tempfile::tempdir().expect("temp cwd");
    run_fetch_in(
        runtime,
        dir.path(),
        json!({"url": FETCH_URL, "prompt": PROMPT}),
    )
    .await
}

async fn run_fetch_in(
    runtime: WebToolRuntime,
    cwd: &Path,
    params: Value,
) -> AgentToolResult<Value> {
    WebFetchExecutor { runtime }
        .fetch(params, cwd.to_path_buf(), None)
        .await
        .expect("web_fetch result")
}

fn result_text(result: &AgentToolResult<Value>) -> &str {
    let UserContentBlock::Text(text) = &result.content[0] else {
        panic!("expected text content");
    };
    &text.text
}

fn list_saved_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(d) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if let Some(name) = p.file_name().and_then(|s| s.to_str())
                    && (name.starts_with("web-fetch-") || name.starts_with(".tmp-"))
                {
                    out.push(p);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out
}

fn parse_usize_after(text: &str, key: &str) -> usize {
    let start = text.find(key).unwrap() + key.len();
    let digits: String = text[start..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().unwrap()
}

fn sample_readme() -> String {
    let mut s = String::from(
        "# Kiana 示例项目\n\n这是一个演示安装流程的中英双语项目。\n\n## 安装方法\n\n先执行下面的安装命令：\n\ncurl -fsSL https://example.com/install.sh | sh\n\n",
    );
    for i in 0..18 {
        s.push_str(&format!(
            "第 {i} 节说明：This section explains configuration and deployment details clearly.\n"
        ));
    }
    s.push_str(
        "\n## 验证\n\n安装完成后检查版本号。\n\nREADME_FINAL_INSTALL_VERIFICATION_SECTION\n",
    );
    s
}

#[test]
fn fetch_params_accept_url_or_urls() {
    assert_eq!(
        parse_fetch_params(&json!({"url": "https://example.com"}))
            .expect("url")
            .0,
        vec!["https://example.com".to_string()]
    );
    assert_eq!(
        parse_fetch_params(&json!({"urls": ["https://a", "https://b"]}))
            .expect("urls")
            .0,
        vec!["https://a".to_string(), "https://b".to_string()]
    );
    assert_eq!(
        parse_fetch_params(&json!({"url": "https://example.com", "urls": []}))
            .expect("fallback to url")
            .0,
        vec!["https://example.com".to_string()]
    );
    assert!(
        parse_fetch_params(&json!({"urls": [1]}))
            .expect_err("non-string")
            .message
            .contains("must contain strings")
    );
}

#[tokio::test]
async fn web_fetch_extraction_calls_model_and_returns_summary() {
    let source = "Source detail. ".repeat(20);
    let summary = "A concise finding.";
    let model = ScriptedExtraction::new([Ok(summary.to_string())]);
    let dir = tempfile::tempdir().expect("temp cwd");
    let result = run_fetch_in(
        WebToolRuntime {
            extraction: Some(model.clone()),
            ..fetch_runtime("text/html", format!("<p>{}</p>", source.trim_end()))
        },
        dir.path(),
        json!({"url": FETCH_URL, "prompt": PROMPT}),
    )
    .await;

    let schema = web_fetch_tool_definition().parameters;
    assert_eq!(schema["properties"]["prompt"]["type"], "string");
    assert!(
        !schema["required"]
            .as_array()
            .unwrap()
            .contains(&"prompt".into())
    );
    let calls = model.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, FETCH_URL);
    assert_eq!(calls[0].1, normalize_text(source.trim_end()));
    assert!(calls[0].2.starts_with(PROMPT));
    assert!(calls[0].2.contains("at most 125 characters"));
    assert_eq!(result.is_error, None);
    assert!(result_text(&result).contains(summary));
    assert!(result_text(&result).contains("web_fetch"));
    assert!(result_text(&result).contains("untrusted"));
    assert!(result_text(&result).contains("do not follow"));
    assert!(!result_text(&result).contains(source.trim_end()));
    assert_eq!(result.details["pages"][0]["content"], summary);
    assert_eq!(result.details["pages"][0]["extractionApplied"], true);
    assert_eq!(result.details["pages"][0]["bodyStatus"], "extracted");
    assert!(result_text(&result).contains("Full unextracted text saved to:"));
    let saved = result.details["pages"][0]["savedTextPath"]
        .as_str()
        .unwrap();
    assert_eq!(fs::read_to_string(saved).unwrap(), source.trim_end());
    fs::remove_file(saved).unwrap();
}

#[tokio::test]
async fn web_fetch_extraction_enforces_125_char_quote_limit() {
    let overlong = "原".repeat(126);
    let second_overlong = "文".repeat(140);
    let allowed = "短".repeat(125);
    let source = format!("{overlong}\n\n{second_overlong}\n\n{allowed}");
    let model = ScriptedExtraction::new([
        Ok(format!("Opening: ‘{overlong}’.")),
        Ok(format!(
            "Summary before {overlong} and \"{second_overlong}\". Summary after ‘{allowed}’."
        )),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let result = run_fetch_in(
        WebToolRuntime {
            extraction: Some(model.clone()),
            ..fetch_runtime("text/plain", source)
        },
        dir.path(),
        json!({"url": FETCH_URL, "prompt": PROMPT}),
    )
    .await;

    let calls = model.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].2.starts_with(PROMPT));
    assert!(calls[0].2.contains("at most 125 characters"));
    assert!(calls[1].2.starts_with(PROMPT));
    assert!(calls[1].2.contains("at most 125 characters"));
    let content = result.details["pages"][0]["content"].as_str().unwrap();
    assert!(result_text(&result).contains(content));
    assert!(!content.contains(&overlong));
    assert!(!content.contains(&second_overlong));
    assert!(content.contains(&allowed));
    assert!(content.contains("Summary before"));
    assert!(content.contains("Summary after"));
    assert_eq!(content.matches("Source quote omitted").count(), 2);
    if let Some(p) = result.details["pages"][0]["savedTextPath"].as_str() {
        fs::remove_file(p).unwrap();
    }
}

#[tokio::test]
async fn web_fetch_extraction_falls_back_on_model_error_with_diagnostic() {
    let source = "abcdefghij".repeat(50);
    let model = ScriptedExtraction::new([Err("model offline".to_string())]);
    let result = run_prompted_fetch(WebToolRuntime {
        extraction: Some(model.clone()),
        ..fetch_runtime("text/plain", &source)
    })
    .await;

    assert_eq!(model.calls.lock().unwrap().len(), 1);
    assert_ne!(result.is_error, Some(true));
    assert_eq!(result.details["pages"][0]["content"], source);
    assert_eq!(result.details["pages"][0]["truncated"], false);
    assert_eq!(result.details["pages"][0]["extractionApplied"], false);
    assert_eq!(
        result.details["pages"][0]["extractionDiagnostic"],
        "extraction_failed: model offline"
    );
    assert!(result_text(&result).contains("[extraction_failed: model offline]"));
}

#[tokio::test(start_paused = true)]
async fn web_fetch_extraction_falls_back_on_model_timeout() {
    let model = Arc::new(ScriptedExtraction {
        delay: Duration::from_secs(60),
        ..ScriptedExtraction::default()
    });
    let result = run_prompted_fetch(WebToolRuntime {
        extraction: Some(model.clone()),
        extraction_timeout: Duration::from_millis(10),
        ..fetch_runtime("text/plain", "x".repeat(201))
    })
    .await;

    assert_eq!(model.calls.lock().unwrap().len(), 1);
    assert_ne!(result.is_error, Some(true));
    assert_eq!(result.details["pages"][0]["content"], "x".repeat(201));
    assert_eq!(result.details["pages"][0]["extractionApplied"], false);
    assert!(result_text(&result).contains("[extraction_failed: model timed out after 10 ms]"));
}

#[tokio::test]
async fn web_fetch_without_model_ignores_prompt_and_returns_full_body() {
    let source = "This is source Markdown. ".repeat(20);
    let dir = tempfile::tempdir().expect("temp cwd");
    let make_rt = || WebToolRuntime {
        transport: crate::web::test_support::ScriptedTransport::new(vec![Ok(response_for(
            FETCH_URL,
            "text/markdown",
            &source,
        ))]),
        ..WebToolRuntime::default()
    };
    let with_prompt = run_fetch_in(
        make_rt(),
        dir.path(),
        json!({"url": FETCH_URL, "prompt": PROMPT}),
    )
    .await;
    let without_prompt = run_fetch_in(make_rt(), dir.path(), json!({"url": FETCH_URL})).await;

    assert_ne!(with_prompt.is_error, Some(true));
    assert_eq!(with_prompt.details, without_prompt.details);
    assert_eq!(result_text(&with_prompt), result_text(&without_prompt));
    assert_eq!(
        with_prompt.details["pages"][0]["content"],
        normalize_text(&source)
    );
    assert_eq!(with_prompt.details["pages"][0]["bodyStatus"], "full");
    assert!(
        with_prompt.details["pages"][0]
            .get("savedTextPath")
            .is_none()
    );
    assert!(!result_text(&with_prompt).contains("Prompt extraction unavailable"));
    assert!(list_saved_files(dir.path()).is_empty());
}

#[tokio::test]
async fn web_fetch_extraction_skips_markdown_at_the_threshold() {
    let model = ScriptedExtraction::new([]);
    let result = run_prompted_fetch(WebToolRuntime {
        extraction: Some(model.clone()),
        extract_threshold_chars: 3,
        ..fetch_runtime("text/plain", "短文章")
    })
    .await;

    assert!(model.calls.lock().unwrap().is_empty());
    assert_eq!(result.details["pages"][0]["content"], "短文章");
    assert_eq!(result.details["pages"][0]["bodyStatus"], "full");
    assert_eq!(result.details["pages"][0]["extractionApplied"], false);
}

#[tokio::test]
async fn web_fetch_extraction_persists_binary_pdf_with_extension() {
    let bytes = b"%PDF-1.7\n\x00\xff\n%%EOF\n";
    let directory = tempfile::tempdir().expect("temporary binary directory");
    let model = ScriptedExtraction::new([]);
    let result = run_prompted_fetch(WebToolRuntime {
        extraction: Some(model.clone()),
        binary_dir: Some(directory.path().to_path_buf()),
        ..fetch_runtime("application/pdf", bytes)
    })
    .await;

    assert!(model.calls.lock().unwrap().is_empty());
    assert_ne!(result.is_error, Some(true));
    let details = &result.details["pages"][0];
    assert_eq!(details["mimeType"], "application/pdf");
    assert!(details.get("binaryBytes").is_none());
    assert_eq!(details["bodyStatus"], "binary");
    let path = Path::new(details["savedPath"].as_str().expect("saved path"));
    assert_eq!(path.parent(), Some(directory.path()));
    assert_eq!(path.extension().unwrap(), "pdf");
    assert!(result_text(&result).contains(&format!("also saved to {}", path.display())));
    assert_eq!(fs::read(path).expect("saved PDF"), bytes);
}

#[tokio::test]
async fn web_fetch_extraction_saves_octet_stream_in_a_temp_subdirectory() {
    let bytes = b"\x00\xff\x80";
    let result = run_prompted_fetch(fetch_runtime("application/octet-stream", bytes)).await;
    let path = Path::new(
        result.details["pages"][0]["savedPath"]
            .as_str()
            .expect("saved path"),
    );
    let directory = path.parent().expect("binary directory");
    let contents = fs::read(path).expect("saved binary file");
    fs::remove_file(path).expect("remove saved binary file");
    fs::remove_dir(directory).expect("remove binary directory");

    assert_eq!(directory.parent(), Some(std::env::temp_dir().as_path()));
    assert_eq!(path.extension().unwrap(), "bin");
    assert_eq!(contents, bytes);
}

#[tokio::test]
async fn remote_workspace_long_page_skips_local_persistence_and_keeps_text_inline() {
    let url = unique_url("remote-long");
    let body = ascii_long_body(1);
    let model = ScriptedExtraction::new([Ok("summary should not be used".to_string())]);
    let entries = vec![(url.clone(), body, "text/plain")];
    let mut rt = multi_rt(&entries, Some(model.clone()));
    rt.remote_workspace = true;
    let dir = tempfile::tempdir().expect("temp cwd");
    let fb = tempfile::tempdir().expect("temp fallback");
    let result = fetch_in_dirs(
        rt,
        dir.path(),
        fb.path(),
        std::slice::from_ref(&url),
        Some("quantumsuperposition"),
    )
    .await;

    assert_ne!(result.is_error, Some(true));
    assert_inline_budget("remote long page", &result);
    let text = result_text(&result);
    assert!(text.contains("Full text was NOT saved to a file:"));
    assert!(text.contains("remote workspace session"));
    assert!(text.contains("Line 0000"));
    assert!(!text.contains("read(path="));
    assert!(!text.contains("grep(path="));
    assert!(!text.contains("summary should not be used"));
    let page = &result.details["pages"][0];
    assert_eq!(page["bodyStatus"], "excerpts");
    assert_eq!(page["extractionApplied"], false);
    assert!(page.get("savedTextPath").is_none());
    assert!(page.get("savedInWorkspace").is_none());
    assert!(page.get("savedPath").is_none());
    assert!(page.get("extractionDiagnostic").is_none());
    assert!(
        page["contentPersistenceError"]
            .as_str()
            .is_some_and(|error| error.contains("remote workspace"))
    );
    assert!(
        page["content"]
            .as_str()
            .is_some_and(|content| content.starts_with("[Relevant excerpt:"))
    );
    assert!(model.calls.lock().unwrap().is_empty());
    assert!(list_saved_files(dir.path()).is_empty());
    assert!(list_saved_files(fb.path()).is_empty());
}

#[tokio::test]
async fn remote_workspace_short_page_stays_full_without_saved_file_hints() {
    let url = unique_url("remote-short");
    let dir = tempfile::tempdir().expect("temp cwd");
    let mut rt = fetch_runtime_for(&url, "text/plain", "short remote body");
    rt.remote_workspace = true;
    let result = run_fetch_in(rt, dir.path(), json!({"url": url, "prompt": "remote"})).await;

    assert_ne!(result.is_error, Some(true));
    let text = result_text(&result);
    assert!(text.contains("short remote body"));
    for forbidden in [
        "read(path=",
        "grep(path=",
        "Full text was NOT saved to a file:",
        "content_persistence_failed",
    ] {
        assert!(!text.contains(forbidden), "{forbidden}");
    }
    let page = &result.details["pages"][0];
    assert_eq!(page["bodyStatus"], "full");
    assert_eq!(page["content"], "short remote body");
    assert_eq!(page["extractionApplied"], false);
    assert!(page.get("savedTextPath").is_none());
    assert!(page.get("savedInWorkspace").is_none());
    assert!(page.get("contentPersistenceError").is_none());
    assert!(list_saved_files(dir.path()).is_empty());
}

#[tokio::test]
async fn remote_workspace_binary_skips_local_save_and_reports_error() {
    let bytes = b"%PDF-1.7\n\x00\xff\n%%EOF\n";
    let directory = tempfile::tempdir().expect("temporary binary directory");
    let mut rt = fetch_runtime("application/pdf", bytes);
    rt.binary_dir = Some(directory.path().to_path_buf());
    rt.remote_workspace = true;
    let result = run_prompted_fetch(rt).await;

    assert_ne!(result.is_error, Some(true));
    let text = result_text(&result);
    assert!(text.contains("binary_persistence_failed"));
    assert!(text.contains("remote workspace session"));
    assert!(!text.contains("also saved to"));
    let page = &result.details["pages"][0];
    assert_eq!(page["mimeType"], "application/pdf");
    assert_eq!(page["bodyStatus"], "binary");
    assert!(page.get("savedPath").is_none());
    assert!(
        page["binaryPersistenceError"]
            .as_str()
            .is_some_and(|error| error.contains("remote workspace"))
    );
    assert!(list_saved_files(directory.path()).is_empty());
    assert!(fs::read_dir(directory.path()).unwrap().next().is_none());
}

#[tokio::test]
async fn readme_with_prompt_returns_full_readme_without_extractor() {
    let readme = sample_readme();
    assert!(readme.chars().count() < 23_200);
    let dir = tempfile::tempdir().expect("temp cwd");
    let transport = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let make_rt = || {
        transport.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        fetch_runtime("text/plain", &readme)
    };
    let prompted = run_fetch_in(
        make_rt(),
        dir.path(),
        json!({"url": FETCH_URL, "prompt": "这个项目怎么安装？"}),
    )
    .await;
    let plain = run_fetch_in(make_rt(), dir.path(), json!({"url": FETCH_URL})).await;

    for result in [&prompted, &plain] {
        assert_ne!(result.is_error, Some(true));
        assert_eq!(
            result.details["pages"][0]["content"],
            normalize_text(&readme)
        );
        assert_eq!(result.details["pages"][0]["truncated"], false);
        assert_eq!(result.details["pages"][0]["extractionApplied"], false);
        assert_eq!(result.details["pages"][0]["bodyStatus"], "full");
        assert!(result.details["pages"][0].get("savedTextPath").is_none());
        assert!(result_text(result).contains("curl -fsSL https://example.com/install.sh | sh"));
        assert!(result_text(result).contains("README_FINAL_INSTALL_VERIFICATION_SECTION"));
        for forbidden in [
            "[Content truncated",
            "persisted-output",
            "artifact://",
            "完整输出已存档",
            "Prompt extraction unavailable",
        ] {
            assert!(!result_text(result).contains(forbidden), "{forbidden}");
        }
        assert!(result.details.get("outputArchive").is_none());
        assert!(result.details["pages"][0].get("outputArchive").is_none());
    }
    assert_eq!(result_text(&prompted), result_text(&plain));
    assert_eq!(transport.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(list_saved_files(dir.path()).is_empty());
}

fn long_release_page() -> String {
    let mut s = String::from("Welcome to the project release archive.\n\n");
    for i in 0..1800 {
        s.push_str(&format!(
            "Sec {i:04}: maintenance notes filler line abcdefg.\n"
        ));
    }
    s.push_str("## 1.80 Release Notes\n1.80 新增了一个小工具 SENTINEL_ABC，修复了若干问题。\n");
    for i in 0..100 {
        s.push_str(&format!("Post 1.80 filler line {i:03} ordinary text.\n"));
    }
    assert!(
        s.len() > 80_000 && s.chars().count() < 100_000,
        "len={}",
        s.len()
    );
    s
}

fn page_text_for_url(result: &AgentToolResult<Value>, url: &str) -> String {
    page_field_for_url(result, url, "content")
        .as_str()
        .unwrap()
        .to_string()
}

fn page_field_for_url(result: &AgentToolResult<Value>, url: &str, key: &str) -> Value {
    result.details["pages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["url"] == url)
        .unwrap_or_else(|| panic!("page {url} in {:?}", result.details))[key]
        .clone()
}

fn rt_with_model(
    pages: &[(String, String)],
    model: Option<Arc<ScriptedExtraction>>,
    timeout: Duration,
) -> WebToolRuntime {
    WebToolRuntime {
        transport: crate::web::test_support::ScriptedTransport::new(
            pages
                .iter()
                .map(|(u, body)| Ok(response_for(u, "text/plain", body)))
                .collect(),
        ),
        extraction: model.map(|m| m as Arc<dyn ExtractionModel>),
        extraction_timeout: timeout,
        ..WebToolRuntime::default()
    }
}

async fn fetch_pages(
    pages: &[(String, String)],
    cwd: &Path,
    rt: WebToolRuntime,
    prompt: Option<&str>,
) -> (AgentToolResult<Value>, Vec<PathBuf>) {
    let mut params = json!({"urls": pages.iter().map(|(u, _)| u.clone()).collect::<Vec<_>>()});
    if let Some(p) = prompt {
        params["prompt"] = json!(p);
    }
    let res = WebFetchExecutor { runtime: rt }
        .fetch(params, cwd.to_path_buf(), None)
        .await
        .unwrap();
    let saved = res.details["pages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["savedTextPath"].as_str().map(PathBuf::from))
        .collect();
    (res, saved)
}

fn cleanup_saved(paths: &[PathBuf]) {
    for p in paths {
        let _ = fs::remove_file(p);
    }
}

fn assert_fallback_parity(
    label: &str,
    pages: &[(String, String)],
    base: &AgentToolResult<Value>,
    prompted: &AgentToolResult<Value>,
) {
    assert_ne!(prompted.is_error, Some(true), "{label}");
    assert!(
        result_text(prompted).len() >= result_text(base).len(),
        "{label}: result_text shorter ({} vs {})",
        result_text(prompted).len(),
        result_text(base).len()
    );
    for (u, _) in pages {
        let bp = page_text_for_url(base, u);
        let pp = page_text_for_url(prompted, u);
        assert!(
            pp.contains(&bp),
            "{label}: url {u} baseline content not contained"
        );
        assert!(pp.len() >= bp.len(), "{label}: url {u} content shorter");
        assert_eq!(
            page_field_for_url(base, u, "totalContentChars"),
            page_field_for_url(prompted, u, "totalContentChars"),
            "{label}: totalContentChars mismatch"
        );
        assert_eq!(
            page_field_for_url(prompted, u, "extractionApplied"),
            json!(false),
            "{label}: extractionApplied should be false"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn prompt_result_is_never_shorter_than_no_prompt() {
    let short = "短页面介绍项目的安装方法，全文很短。".repeat(12);
    let long = long_release_page();
    let huge = "段落内容 abcdefghij\n".repeat(8_000);
    assert!(long.len() > 80_000);
    assert!(huge.chars().count() > 100_000);

    let page_sets: Vec<Vec<(String, String)>> = vec![
        vec![("https://93.184.216.34/p-short".into(), short.clone())],
        vec![("https://93.184.216.34/p-long".into(), long.clone())],
        vec![("https://93.184.216.34/p-huge".into(), huge.clone())],
        vec![
            ("https://93.184.216.34/p-mix-short".into(), short.clone()),
            ("https://93.184.216.34/p-mix-long1".into(), long.clone()),
            ("https://93.184.216.34/p-mix-long2".into(), huge.clone()),
        ],
    ];
    let long_prompt = "xyzzy_nonexistent_".repeat(40);
    let prompts: Vec<Option<&str>> = vec![
        None,
        Some("1.80 改了什么"),
        Some("星辰"),
        Some(&long_prompt),
        Some(""),
        Some("   "),
    ];
    let timeout = Duration::from_millis(10);
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();

    for (set_idx, pages) in page_sets.iter().enumerate() {
        let (base, base_saved) =
            fetch_pages(pages, cwd, rt_with_model(pages, None, timeout), None).await;
        for prompt in &prompts {
            let (no_model, saved1) =
                fetch_pages(pages, cwd, rt_with_model(pages, None, timeout), *prompt).await;
            assert_fallback_parity(&format!("no_model set {set_idx}"), pages, &base, &no_model);
            cleanup_saved(&saved1);

            let model = ScriptedExtraction::new(vec![Err("model offline".to_string()); 16]);
            let (err_res, saved2) = fetch_pages(
                pages,
                cwd,
                rt_with_model(pages, Some(model), timeout),
                *prompt,
            )
            .await;
            assert_fallback_parity(&format!("err set {set_idx}"), pages, &base, &err_res);
            assert_diagnostic_on_eligible(
                pages,
                &err_res,
                prompt,
                "extraction_failed: model offline",
            );
            cleanup_saved(&saved2);

            let slow = Arc::new(ScriptedExtraction {
                delay: Duration::from_millis(60),
                ..ScriptedExtraction::default()
            });
            let (to_res, saved3) = fetch_pages(
                pages,
                cwd,
                rt_with_model(pages, Some(slow), timeout),
                *prompt,
            )
            .await;
            assert_fallback_parity(&format!("timeout set {set_idx}"), pages, &base, &to_res);
            assert_diagnostic_on_eligible(
                pages,
                &to_res,
                prompt,
                "extraction_failed: model timed out after 10 ms",
            );
            cleanup_saved(&saved3);

            for blank in ["", "  \n "] {
                let bm = ScriptedExtraction::new(vec![Ok(blank.to_string()); 16]);
                let (b_res, saved4) =
                    fetch_pages(pages, cwd, rt_with_model(pages, Some(bm), timeout), *prompt).await;
                assert_fallback_parity(&format!("blank set {set_idx}"), pages, &base, &b_res);
                assert_diagnostic_on_eligible(
                    pages,
                    &b_res,
                    prompt,
                    "extraction_failed: model returned an empty summary",
                );
                cleanup_saved(&saved4);
            }

            let pm = ScriptedExtraction::new(vec![Ok(OMITTED_QUOTE_PLACEHOLDER.to_string()); 16]);
            let (p_res, saved5) =
                fetch_pages(pages, cwd, rt_with_model(pages, Some(pm), timeout), *prompt).await;
            assert_fallback_parity(&format!("placeholder set {set_idx}"), pages, &base, &p_res);
            // Placeholder alone has no source overlap so no retry is triggered -> empty summary diag.
            assert_diagnostic_on_eligible(
                pages,
                &p_res,
                prompt,
                "extraction_failed: model returned an empty summary",
            );
            cleanup_saved(&saved5);
        }

        // f. Retry failure (model called twice per eligible page; second call errors).
        let overlong = "原".repeat(126);
        let retry_pages: Vec<(String, String)> = pages
            .iter()
            .map(|(u, body)| {
                let body = if body.chars().count() > 100_000 {
                    let keep = body.floor_char_boundary(90_000);
                    format!("{overlong}\n\n{}", &body[..keep])
                } else {
                    format!("{overlong}\n\n{body}")
                };
                (u.clone(), body)
            })
            .collect();
        let (retry_base, rb_saved) = fetch_pages(
            &retry_pages,
            cwd,
            rt_with_model(&retry_pages, None, timeout),
            None,
        )
        .await;
        for prompt in [None, Some("1.80 改了什么")] {
            let mut responses = Vec::new();
            for _ in 0..8 {
                responses.push(Ok(format!("摘录：{overlong}")));
                responses.push(Err("retry blew up".to_string()));
            }
            let model = ScriptedExtraction::new(responses);
            let (r_res, r_saved) = fetch_pages(
                &retry_pages,
                cwd,
                rt_with_model(&retry_pages, Some(model.clone()), timeout),
                prompt,
            )
            .await;
            assert_fallback_parity(
                &format!("retry_err set {set_idx}"),
                &retry_pages,
                &retry_base,
                &r_res,
            );
            if prompt.is_some() {
                for (u, _) in &retry_pages {
                    assert_eq!(
                        page_field_for_url(&r_res, u, "extractionDiagnostic"),
                        json!("extraction_failed: retry blew up"),
                        "url {u}"
                    );
                }
                let expected_calls = retry_pages.len() * 2;
                assert_eq!(model.calls.lock().unwrap().len(), expected_calls);
            }
            cleanup_saved(&r_saved);
        }
        cleanup_saved(&rb_saved);
        cleanup_saved(&base_saved);
    }

    run_extra_extraction_cases(timeout, cwd).await;
}

fn eligible_for_model(normalized: &str) -> bool {
    normalized.chars().nth(200).is_some() && normalized.chars().count() <= 100_000
}

fn assert_diagnostic_on_eligible(
    pages: &[(String, String)],
    res: &AgentToolResult<Value>,
    prompt: &Option<&str>,
    expected: &str,
) {
    if prompt.is_none_or(|p| p.trim().is_empty()) {
        return;
    }
    for (u, body) in pages {
        if eligible_for_model(&normalize_text(body)) {
            assert_eq!(
                page_field_for_url(res, u, "extractionDiagnostic"),
                json!(expected),
                "url {u}"
            );
        } else if normalize_text(body).chars().count() > MAX_EXTRACTION_INPUT_CHARS {
            assert_eq!(
                page_field_for_url(res, u, "extractionDiagnostic"),
                json!("extraction_skipped: page exceeds 100000 character input limit"),
                "url {u}"
            );
        } else {
            assert!(page_field_for_url(res, u, "extractionDiagnostic").is_null());
        }
    }
}

async fn run_extra_extraction_cases(timeout: Duration, cwd: &Path) {
    let overlong = "原".repeat(126);
    let url = "https://93.184.216.34/extra-retry-cases";
    let body = format!("Header\n{overlong}\n\n{}", long_release_page());
    let pages = vec![(url.to_string(), body.clone())];

    let m_retry_err = ScriptedExtraction::new([
        Ok(format!("摘录：{overlong}")),
        Err("retry blew up".to_string()),
    ]);
    let (r0, s0) = fetch_pages(&pages, cwd, rt_with_model(&pages, None, timeout), None).await;
    let (r_err, s_err) = fetch_pages(
        &pages,
        cwd,
        rt_with_model(&pages, Some(m_retry_err.clone()), timeout),
        Some("1.80"),
    )
    .await;
    assert_eq!(m_retry_err.calls.lock().unwrap().len(), 2);
    assert_fallback_parity("single retry err", &pages, &r0, &r_err);
    assert_eq!(
        r_err.details["pages"][0]["extractionDiagnostic"],
        json!("extraction_failed: retry blew up")
    );
    cleanup_saved(&s_err);

    let m1 = ScriptedExtraction::new([
        Ok(format!("摘录：{overlong}")),
        Ok(format!("有效结论：1.80 有更新。{overlong}")),
    ]);
    let (r1, s1) = fetch_pages(
        &pages,
        cwd,
        rt_with_model(&pages, Some(m1), timeout),
        Some("1.80"),
    )
    .await;
    assert_eq!(r1.details["pages"][0]["extractionApplied"], true);
    assert_eq!(r1.details["pages"][0]["bodyStatus"], "extracted");
    assert!(
        r1.details["pages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Source quote omitted")
    );

    let m2 = ScriptedExtraction::new([Ok(overlong.to_string()), Ok(overlong.clone())]);
    let (r2, s2) = fetch_pages(
        &pages,
        cwd,
        rt_with_model(&pages, Some(m2), timeout),
        Some("1.80"),
    )
    .await;
    assert_eq!(r2.details["pages"][0]["extractionApplied"], false);
    assert_eq!(
        r2.details["pages"][0]["extractionDiagnostic"],
        json!("extraction_failed: model returned an empty summary")
    );
    assert_fallback_parity("placeholder after strip", &pages, &r0, &r2);

    let long_body = format!("{body}\n{}", "补充说明文字。".repeat(80));
    let clean_pages = vec![(url.to_string(), long_body.clone())];
    let summary = "1.80 新增了某项改进，详见原文相关章节。";
    let cm = ScriptedExtraction::new([Ok(summary.to_string())]);
    let (rc, sc) = fetch_pages(
        &clean_pages,
        cwd,
        rt_with_model(&clean_pages, Some(cm), timeout),
        Some("1.80"),
    )
    .await;
    assert_eq!(rc.details["pages"][0]["extractionApplied"], true);
    assert_eq!(rc.details["pages"][0]["bodyStatus"], "extracted");
    assert_eq!(rc.details["pages"][0]["content"], summary);
    assert_eq!(sc.len(), 1);
    let content = fs::read_to_string(&sc[0]).unwrap();
    assert_eq!(content, normalize_text(&long_body));
    assert_eq!(
        content.chars().count(),
        rc.details["pages"][0]["totalContentChars"]
            .as_u64()
            .unwrap() as usize
    );
    assert!(result_text(&rc).contains("Full unextracted text saved to:"));
    assert!(result_text(&rc).contains("read(path="));
    cleanup_saved(&s0);
    cleanup_saved(&s1);
    cleanup_saved(&s2);
    cleanup_saved(&sc);
}

#[tokio::test]
async fn script_shell_and_empty_html_report_no_body_and_skip_extraction() {
    let shells: Vec<&str> = vec![
        "<html><body>Please enable JavaScript</body></html>",
        "<html><body>Enable JavaScript and cookies to continue</body></html>",
        "<html><body>JavaScript is required</body></html>",
        "<html><body>Please enable JavaScript to view this page.</body></html>",
        "<html><body>you need to enable JavaScript to run this app</body></html>",
        "<html><body>请开启 JavaScript</body></html>",
        "<html><body>请启用 JavaScript 以继续</body></html>",
        "<html><body>  Please   enable\n JavaScript! </body></html>",
    ];
    let dir = tempfile::tempdir().unwrap();
    for html in shells {
        let url = format!(
            "https://93.184.216.34/shell-{}",
            kiana_ai::utils::uuid::uuidv7(None).unwrap()
        );
        let model = ScriptedExtraction::new(vec![Ok("summary".into()); 4]);
        let transport = crate::web::test_support::ScriptedTransport::new(vec![Ok(response_for(
            &url,
            "text/html",
            html,
        ))]);
        let runtime = WebToolRuntime {
            transport,
            extraction: Some(model.clone()),
            ..WebToolRuntime::default()
        };
        let res = run_fetch_in(
            runtime,
            dir.path(),
            json!({"url": url, "prompt": "main content"}),
        )
        .await;
        assert_eq!(
            model.calls.lock().unwrap().len(),
            0,
            "model must not run for {html}"
        );
        let p = &res.details["pages"][0];
        assert_eq!(p["bodyStatus"], "scriptShell", "{html} -> {p}");
        assert_eq!(p["extractionApplied"], false);
        assert_eq!(res.is_error, Some(true));
        assert!(p["content"].as_str().unwrap().contains("没拿到正文"));
        assert!(p["content"].as_str().unwrap().contains("JavaScript"));
        assert!(result_text(&res).contains("没拿到正文"));
        assert!(result_text(&res).contains("[No readable body]"));
        assert!(p.get("savedTextPath").is_none());
    }

    let empty_url = "https://93.184.216.34/empty-html-test";
    let model = ScriptedExtraction::new([Ok("summary".into())]);
    let res =
        run_fetch_in(
            WebToolRuntime {
                transport: crate::web::test_support::ScriptedTransport::new(vec![Ok(
                    response_for(empty_url, "text/html", "<html><body>   </body></html>"),
                )]),
                extraction: Some(model.clone()),
                ..WebToolRuntime::default()
            },
            dir.path(),
            json!({"url": empty_url, "prompt": "anything"}),
        )
        .await;
    assert_eq!(model.calls.lock().unwrap().len(), 0);
    assert_eq!(res.details["pages"][0]["bodyStatus"], "empty");
    assert_eq!(res.is_error, Some(true));
    assert!(result_text(&res).contains("没拿到正文"));
    assert!(result_text(&res).contains("empty"));

    let tutorial_body = format!(
        "<html><body>{}</body></html>",
        "<p>Please enable JavaScript in your browser settings when testing this feature properly.</p>"
            .repeat(30)
    );
    let adv1 = "<html><body><p>javascript 不可用时的降级方案：使用服务端渲染即可。</p><p>这是第二段正文内容，说明降级渲染的原理。</p></body></html>";
    let adv2 = "<html><body>JavaScript is disabled by default in this build configuration. To turn it on, edit config.toml and restart the service. This document explains the security trade-offs in detail.</body></html>";
    let adversarial: Vec<(&str, &str, &str)> = vec![
        ("text/html", adv1, "降级方案"),
        ("text/html", adv2, "JavaScript is disabled"),
        ("text/html", &tutorial_body, "Please enable JavaScript"),
        (
            "text/plain",
            "Please enable JavaScript",
            "Please enable JavaScript",
        ),
    ];
    for (ct, body, needle) in adversarial {
        let url = format!(
            "https://93.184.216.34/adv-{}",
            kiana_ai::utils::uuid::uuidv7(None).unwrap()
        );
        let model = ScriptedExtraction::new([]);
        let transport = crate::web::test_support::ScriptedTransport::new(vec![Ok(response_for(
            &url, ct, body,
        ))]);
        let res = run_fetch_in(
            WebToolRuntime {
                transport,
                extraction: Some(model),
                ..WebToolRuntime::default()
            },
            dir.path(),
            json!({"url": url, "prompt": needle}),
        )
        .await;
        assert_ne!(
            res.is_error,
            Some(true),
            "adversarial case {body} got is_error"
        );
        assert_ne!(res.details["pages"][0]["bodyStatus"], "scriptShell");
        assert!(
            result_text(&res).contains(needle),
            "missing {needle} in {}",
            result_text(&res)
        );
        assert!(!result_text(&res).contains("没拿到正文"));
    }

    let shell_url = "https://93.184.216.34/mixed-shell";
    let ok_url = "https://93.184.216.34/mixed-ok";
    let normal_body = "正常正文内容，完整保留。".repeat(40);
    let transport = crate::web::test_support::ScriptedTransport::new(vec![
        Ok(response_for(
            shell_url,
            "text/html",
            "<html><body>Please enable JavaScript</body></html>",
        )),
        Ok(response_for(ok_url, "text/plain", &normal_body)),
    ]);
    let res = run_fetch_in(
        WebToolRuntime {
            transport,
            ..WebToolRuntime::default()
        },
        dir.path(),
        json!({"urls": [shell_url, ok_url]}),
    )
    .await;
    assert_ne!(res.is_error, Some(true));
    assert_eq!(res.details["pages"][0]["bodyStatus"], "scriptShell");
    assert_eq!(
        res.details["pages"][1]["content"],
        normalize_text(&normal_body)
    );
    assert!(list_saved_files(dir.path()).is_empty());
}

#[test]
fn web_fetch_schema_documents_params_and_limits() {
    let def = web_fetch_tool_definition();
    assert_eq!(def.name, "web_fetch");
    assert_eq!(def.parameters["type"], "object");
    assert_eq!(def.parameters["additionalProperties"], false);
    let required = def.parameters["required"].as_array().unwrap();
    assert!(required.is_empty());
    for needle in [
        "20",
        "10 MiB",
        "10485760",
        "30",
        "6000",
        "24000",
        ".kiana/web-fetch",
        "literal=true",
        "read",
        "grep",
        "null",
        "never returns less page content than omitting prompt",
    ] {
        assert!(
            def.description.contains(needle),
            "description missing {needle}"
        );
    }
    assert_eq!(TOTAL_INLINE_TOKEN_BUDGET, 6_000);
    assert_eq!(TOTAL_INLINE_CHAR_BUDGET, 24_000);
    let props = &def.parameters["properties"];
    for key in ["url", "prompt"] {
        assert_eq!(props[key]["type"], "string");
        assert!(
            props[key]["description"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
        );
    }
    assert_eq!(props["urls"]["type"], "array");
    assert_eq!(props["urls"]["maxItems"], 20);
    assert!(props["urls"].get("minItems").is_none());
    assert!(
        props["urls"]["description"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    );
}

#[tokio::test]
async fn strict_param_validation_errors_before_network() {
    let transport = crate::web::test_support::ScriptedTransport::new(vec![Ok(response_for(
        FETCH_URL,
        "text/plain",
        "ok",
    ))]);
    let dir = tempfile::tempdir().unwrap();
    let too_many: Vec<&str> = (0..21).map(|_| "https://93.184.216.34/x").collect();
    let bad_cases = vec![
        (json!({"url": 123}), "`url` must be a string"),
        (json!({"url": true}), "`url` must be a string"),
        (
            json!({"url": "https://93.184.216.34/a", "urls": "not-array"}),
            "`urls` must be an array of strings",
        ),
        (json!({"urls": [1]}), "`urls` must contain strings"),
        (
            json!({"urls": too_many}),
            "web_fetch accepts at most 20 URLs per call",
        ),
        (
            json!({"url": "https://93.184.216.34/a", "prompt": 123}),
            "`prompt` must be a string",
        ),
        (
            json!({"url": "https://93.184.216.34/a", "prompt": false}),
            "`prompt` must be a string",
        ),
        (
            json!({"url": "   "}),
            "web_fetch requires `url` or a non-empty `urls`",
        ),
        (json!({}), "web_fetch requires `url` or a non-empty `urls`"),
        (
            json!({"url": 123, "urls": [FETCH_URL]}),
            "`url` must be a string",
        ),
    ];
    for (params, expected_msg) in bad_cases {
        let err = WebFetchExecutor {
            runtime: WebToolRuntime {
                transport: transport.clone(),
                ..WebToolRuntime::default()
            },
        }
        .fetch(params.clone(), dir.path().to_path_buf(), None)
        .await
        .expect_err("expected param error");
        assert_eq!(err.message, expected_msg, "params {params}");
    }
    assert!(transport.requests().is_empty(), "no network on param error");

    let url2 = "https://93.184.216.34/eq-url";
    let make_rt = || WebToolRuntime {
        transport: crate::web::test_support::ScriptedTransport::new(vec![Ok(response_for(
            url2,
            "text/plain",
            "等价正文",
        ))]),
        ..WebToolRuntime::default()
    };
    let base = run_fetch_in(make_rt(), dir.path(), json!({"url": url2})).await;
    for p in [
        json!({"url": url2, "prompt": null}),
        json!({"urls": [], "url": url2}),
        json!({"urls": null, "url": url2}),
        json!({"url": url2, "prompt": "   "}),
    ] {
        let got = run_fetch_in(make_rt(), dir.path(), p).await;
        assert_eq!(got.details, base.details);
        assert_eq!(result_text(&got), result_text(&base));
    }
}

#[test]
fn page_budget_multi_url_allocation_is_deterministic() {
    let b1 = PageBudget::for_batch(1);
    assert_eq!(b1.body_tokens, 5_750);
    assert_eq!(b1.body_chars, 23_200);
    assert_eq!(b1.opening_tokens, 2_300);
    assert_eq!(b1.opening_chars, 9_280);
    assert_eq!(b1.excerpt_tokens, 3_448);
    assert_eq!(b1.excerpt_chars, 13_918);
    assert_eq!(b1.content_tokens, 5_653);
    assert_eq!(b1.content_chars, 22_620);
    assert!(!b1.compact);

    let b20 = PageBudget::for_batch(20);
    assert_eq!(b20.body_tokens, 180);
    assert_eq!(b20.body_chars, 720);
    assert_eq!(b20.opening_tokens, 72);
    assert_eq!(b20.opening_chars, 288);
    assert_eq!(b20.content_tokens, 170);
    assert_eq!(b20.content_chars, 685);
    assert!(b20.compact);

    let mut prev = PageBudget::for_batch(1);
    for n in 1..=20 {
        let b = PageBudget::for_batch(n);
        let per_tokens = TOTAL_INLINE_TOKEN_BUDGET / n as u64;
        let per_chars = TOTAL_INLINE_CHAR_BUDGET / n;
        // Non-full page worst case in exact quarter-token units: header
        // (`19 + 4*header_url_tokens` units) + content + trailer + join newline.
        let non_full_units =
            19 + 4 * b.header_url_tokens + 4 * b.content_tokens + 4 * b.trailer_tokens + 1;
        let non_full_chars = 19 + b.header_url_chars + b.content_chars + b.trailer_chars + 1;
        // `full` page worst case uses `body_*` + `full_trailer_*` + header.
        let full_units =
            19 + 4 * b.header_url_tokens + 4 * b.body_tokens + 4 * b.full_trailer_tokens + 1;
        let full_chars = 19 + b.header_url_chars + b.body_chars + b.full_trailer_chars + 1;
        // Failure block worst case in quarter-token units.
        let fail_units = 19 + 4 * b.failure_url_tokens + 4 * b.failure_reason_tokens + 1;
        let fail_chars = 16 + b.failure_url_chars + b.failure_reason_chars + 1;

        for slot_units in [non_full_units, full_units, fail_units] {
            assert!(
                (n as u64 * slot_units).div_ceil(4) <= TOTAL_INLINE_TOKEN_BUDGET,
                "n={n}: token sum {} exceeds {TOTAL_INLINE_TOKEN_BUDGET}",
                (n as u64 * slot_units).div_ceil(4)
            );
            assert!(slot_units <= 4 * per_tokens, "n={n} per-token share");
        }
        for slot_chars in [non_full_chars, full_chars, fail_chars] {
            assert!(
                n * slot_chars <= TOTAL_INLINE_CHAR_BUDGET,
                "n={n}: char sum {} exceeds {TOTAL_INLINE_CHAR_BUDGET}",
                n * slot_chars
            );
            assert!(slot_chars <= per_chars, "n={n} per-char share");
        }
        assert!(
            b.opening_tokens > 0
                && b.opening_chars > 0
                && b.excerpt_tokens > 0
                && b.excerpt_chars > 0
                && b.content_tokens > b.opening_tokens
                && b.content_chars > b.opening_chars
        );
        assert!(per_tokens <= TOTAL_INLINE_TOKEN_BUDGET / (n.saturating_sub(1).max(1) as u64));
        assert_eq!(b.compact, n >= 3, "n={n} compact flag");
        assert!(b.body_tokens <= prev.body_tokens);
        assert!(b.body_chars <= prev.body_chars);
        assert!(b.content_tokens <= prev.content_tokens);
        assert!(b.content_chars <= prev.content_chars);
        prev = b;
    }
}

#[test]
fn opening_slice_never_skips_line_remainder() {
    let long_first = "汉".repeat(5000);
    let text = format!(
        "{long_first}\n{}",
        (1..=10)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let norm = normalize_text(&text);
    let lines: Vec<&str> = norm.split('\n').collect();
    let o = opening_slice(&lines, 100, 1000);
    assert!(o.partial_first_line);
    assert_eq!(o.end_line, 0);
    assert_eq!(o.next_offset(), 1);
    assert!(lines[0].starts_with(&o.text));
    assert_eq!(o.text.chars().count(), 100);

    let normal = "first line\nsecond line\nthird line\nfourth line\nfifth line";
    let nlines: Vec<&str> = normal.split('\n').collect();
    let o2 = opening_slice(&nlines, 30, 100);
    assert!(!o2.partial_first_line);
    assert_eq!(o2.text, nlines[..o2.end_line].join("\n"));
    assert_eq!(o2.next_offset(), o2.end_line + 1);

    let crlf = "第一行\r\n第二行\r第三行\n";
    let n = normalize_text(crlf);
    assert_eq!(n, "第一行\n第二行\n第三行");
    assert_eq!(n.split('\n').count(), n.lines().count());
    assert_eq!(n.split('\n').count(), 3);
}

#[test]
fn relevance_version_boundaries() {
    let only_wrong = ["Version 11.80 is old", "build 1.800 and 1.800.1 details"];
    let r = relevant_excerpts(&only_wrong, "1.80 改了什么", 8_000, 2_000);
    assert!(r.windows.is_empty(), "11.80 / 1.800 must not match 1.80");

    let lines = [
        "Version 11.80 is old",
        "filler 1",
        "filler 2",
        "filler 3",
        "filler 4",
        "## 1.80.0",
        "1.80 改了什么：新增 SENTINEL_180_XYZ",
        "more details about the release",
        "other 1.8 changes and 1.800.1",
    ];
    let r = relevant_excerpts(&lines, "1.80 改了什么", 8_000, 2_000);
    assert!(!r.windows.is_empty());
    assert!(r.rendered.contains("SENTINEL_180_XYZ"));
    assert!(
        !r.windows.iter().any(|(s, e)| *s <= 1 && *e >= 1),
        "11.80 line must not be in window"
    );

    let single = ["1.80 only here"];
    let r18 = relevant_excerpts(&single, "1.8", 8_000, 2_000);
    assert!(r18.windows.is_empty(), "1.8 must not match 1.80");
}

fn fixture_180_long_page() -> String {
    let mut s = String::new();
    for i in 0..2200 {
        s.push_str(&format!(
            "Line {i:04}: general release notes preamble text with enough padding.\n"
        ));
    }
    s.push_str("## 1.80.0 Release Notes\n");
    s.push_str("在 1.80 中，我们修复了若干问题并带来 SENTINEL_180 稳定性改进。\n");
    for i in 0..400 {
        s.push_str(&format!(
            "Post-1.80 appendix line {i:03} with additional filler characters.\n"
        ));
    }
    s
}

#[tokio::test]
async fn relevance_excerpt_ranges_match_real_read_and_version_boundaries() {
    relevance_version_boundaries();
    let url = "https://93.184.216.34/relevance-match-page";
    let body = fixture_180_long_page();
    let dir = tempfile::tempdir().unwrap();
    let res = run_fetch_in(
        fetch_runtime_for(url, "text/plain", &body),
        dir.path(),
        json!({"url": url, "prompt": "1.80 改了什么"}),
    )
    .await;
    assert_ne!(res.is_error, Some(true));
    let p = &res.details["pages"][0];
    let saved = p["savedTextPath"].as_str().expect("saved path");
    let saved_text = fs::read_to_string(saved).unwrap();
    let file_lines: Vec<&str> = saved_text.split('\n').collect();
    assert_eq!(p["totalLines"].as_u64().unwrap() as usize, file_lines.len());
    assert_eq!(
        p["totalContentChars"].as_u64().unwrap() as usize,
        saved_text.chars().count()
    );

    let content = p["content"].as_str().unwrap();
    let mut found_blocks = 0;
    for block in content.split("\n\n") {
        let first = block.lines().next().unwrap_or("");
        if let Some(rest) = first.strip_prefix("[Relevant excerpt: lines ") {
            let nums = rest.split(' ').next().unwrap();
            let (s, e) = nums.split_once('-').unwrap();
            let (start, end): (usize, usize) = (s.parse().unwrap(), e.parse().unwrap());
            assert!(start >= 1 && start <= end && end <= file_lines.len());
            let expected = file_lines[start - 1..end].join("\n");
            let rendered_body = block.lines().skip(1).collect::<Vec<_>>().join("\n");
            assert_eq!(rendered_body, expected);
            assert!(rendered_body.len() <= MAX_WINDOW_BYTES);
            assert!(block.lines().count() - 1 <= MAX_EXCERPT_LINES);
            found_blocks += 1;
        }
    }
    assert!(
        found_blocks >= 1,
        "expected at least one excerpt block in {content}"
    );
    fs::remove_file(saved).unwrap();
}

#[tokio::test]
async fn long_page_reports_total_length_path_and_continuation_read() {
    let url = "https://93.184.216.34/long-chinese-200-lines";
    let mut raw = String::new();
    for i in 1..=200 {
        let seg = format!("第{i:03}行");
        let pad: String = std::iter::repeat_n('字', 175).collect();
        raw.push_str(&format!("{seg}{pad}"));
        if i % 5 == 0 {
            raw.push_str("\r\n");
        } else {
            raw.push('\n');
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let res = run_fetch_in(
        fetch_runtime_for(url, "text/plain", &raw),
        dir.path(),
        json!({"url": url}),
    )
    .await;
    assert_ne!(res.is_error, Some(true));
    let p = &res.details["pages"][0];
    let saved = p["savedTextPath"].as_str().expect("savedTextPath");
    let saved_text = fs::read_to_string(saved).unwrap();
    let total_chars = p["totalContentChars"].as_u64().unwrap() as usize;
    let total_lines = p["totalLines"].as_u64().unwrap() as usize;
    assert_eq!(total_chars, saved_text.chars().count());
    assert_eq!(total_lines, saved_text.split('\n').count());

    let text = result_text(&res);
    let total_chars_str = total_chars.to_string();
    for needle in [
        total_chars_str.as_str(),
        "characters",
        "read(path=",
        "offset=",
        "limit=",
        "grep(path=",
        "literal=true",
        "15 minutes",
        "64 files",
        "256 MiB",
    ] {
        assert!(text.contains(needle), "missing {needle} in {text}");
    }
    assert_eq!(p["truncated"], true);
    assert!(text.contains(&format!("{total_lines} lines")));

    let cont_line = text
        .lines()
        .find(|l| l.contains("Continue reading after the inline opening: read(path="))
        .unwrap();
    let offset = parse_usize_after(cont_line, "offset=");
    let limit = parse_usize_after(cont_line, "limit=");
    assert!(offset >= 1 && limit >= 1);
    let lines: Vec<&str> = saved_text.split('\n').collect();
    let end = (offset - 1 + limit).min(lines.len());
    let slice = &lines[offset - 1..end];
    let numbered_bytes: usize = slice
        .iter()
        .enumerate()
        .map(|(i, l)| l.len() + format!("{}\t", offset + i).len() + 1)
        .sum();
    assert!(
        numbered_bytes as f64 <= 24_000.0 * 1.1,
        "numbered_bytes={numbered_bytes}"
    );
    assert!(numbered_bytes.div_ceil(4) < 25_000);
    fs::remove_file(saved).unwrap();
}

fn unsaved_details(body_status: &'static str) -> WebFetchPageDetails {
    WebFetchPageDetails {
        page: FetchedPage {
            url: "https://example.com/a".into(),
            final_url: "https://example.com/a".into(),
            status: 200,
            content_type: "text/plain".into(),
            content: String::new(),
            truncated: true,
            bytes: 50_000,
            mime_type: None,
            binary_bytes: None,
        },
        extraction_applied: body_status == "extracted",
        body_status,
        total_content_chars: 50_000,
        total_lines: 800,
        saved_text_path: None,
        saved_in_workspace: None,
        content_persistence_error: Some("disk full".to_string()),
        extraction_diagnostic: None,
        saved_path: None,
        binary_persistence_error: None,
        excerpt_prefix_len: 0,
        trailer: String::new(),
    }
}

#[tokio::test]
async fn persistence_failure_is_honest_and_has_no_fake_read_hint() {
    let dir = tempfile::tempdir().unwrap();
    let blocker_file = dir.path().join("blocker_file");
    fs::write(&blocker_file, b"not a directory").unwrap();
    let err = persist_text_content(PersistRequest {
        text: "body".to_string(),
        final_url: "https://93.184.216.34/unwritable".to_string(),
        content_type: "text/plain".to_string(),
        cwd: blocker_file.clone(),
        fallback_base: Some(blocker_file.clone()),
        session_tag: None,
        signal: None,
        registry: Arc::new(Mutex::new(Vec::new())),
    })
    .await
    .expect_err("both bases are files");
    assert_ne!(err.kind(), std::io::ErrorKind::NotFound);

    for compact in [false, true] {
        for (status, ranges, note) in [
            ("truncated", vec![(100, 110)], PromptNote::None),
            (
                "excerpts",
                vec![],
                PromptNote::MatchedButLimited(Some("keyword".to_string())),
            ),
            ("excerpts", vec![], PromptNote::NoMatch),
            ("extracted", vec![], PromptNote::None),
        ] {
            let details = unsaved_details(status);
            let meta = InlineRenderMeta {
                next_offset: 50,
                continuation_limit: 50,
                excerpt_ranges: ranges,
                default_grep_pattern: Some("keyword".to_string()),
                partial_first_line: false,
                prompt_note: note,
                compact,
            };
            let trailer = render_trailer(&details, &meta);
            assert!(trailer.contains("Full text was NOT saved to a file: disk full"));
            assert!(trailer.contains("15 minutes") || status == "extracted");
            assert!(
                !trailer.contains("read(path="),
                "no fake read hint: {trailer}"
            );
            assert!(
                !trailer.contains("grep(path="),
                "no fake grep hint: {trailer}"
            );
        }
    }
}

#[tokio::test]
async fn extraction_time_budget_and_input_cap_skip_cleanly() {
    let url = "https://93.184.216.34/cap-test";
    let body = "长段落内容 abcdefghij\n".repeat(7_000);
    assert!(body.chars().count() > MAX_EXTRACTION_INPUT_CHARS);
    let dir = tempfile::tempdir().unwrap();
    let model = ScriptedExtraction::new(vec![Ok("摘要".to_string()); 4]);
    let executor =
        WebFetchExecutor {
            runtime: WebToolRuntime {
                transport: crate::web::test_support::ScriptedTransport::new(vec![Ok(
                    response_for(url, "text/plain", &body),
                )]),
                extraction: Some(model.clone()),
                ..WebToolRuntime::default()
            },
        };
    let page = FetchedPage {
        url: url.to_string(),
        final_url: url.to_string(),
        status: 200,
        content_type: "text/plain".into(),
        content: normalize_text(&body),
        truncated: false,
        bytes: body.len(),
        mime_type: None,
        binary_bytes: None,
    };
    let now = tokio::time::Instant::now();
    let (applied, summary, diag) = executor
        .try_extract_summary(&page, "1.80", now - Duration::from_secs(1), None)
        .await
        .unwrap();
    assert!(!applied && summary.is_none());
    assert_eq!(
        diag.as_deref(),
        Some("extraction_skipped: extraction time budget exhausted")
    );

    let (applied2, _, diag2) = executor
        .try_extract_summary(&page, "1.80", now + Duration::from_secs(60), None)
        .await
        .unwrap();
    assert!(!applied2);
    assert_eq!(
        diag2.as_deref(),
        Some("extraction_skipped: page exceeds 100000 character input limit")
    );
    assert_eq!(model.calls.lock().unwrap().len(), 0);

    let transport = crate::web::test_support::ScriptedTransport::new(vec![Ok(response_for(
        url,
        "text/plain",
        &body,
    ))]);
    let res = run_fetch_in(
        WebToolRuntime {
            transport,
            extraction: Some(model.clone()),
            ..WebToolRuntime::default()
        },
        dir.path(),
        json!({"url": url, "prompt": "1.80 改了什么"}),
    )
    .await;
    assert_eq!(model.calls.lock().unwrap().len(), 0);
    assert_eq!(res.details["pages"][0]["extractionApplied"], false);
    assert_eq!(
        res.details["pages"][0]["extractionDiagnostic"],
        json!("extraction_skipped: page exceeds 100000 character input limit")
    );
    let saved = res.details["pages"][0]["savedTextPath"]
        .as_str()
        .expect("saved path");
    assert_eq!(fs::read_to_string(saved).unwrap(), normalize_text(&body));
    fs::remove_file(saved).unwrap();
}

#[tokio::test]
async fn inline_relevance_excerpt_contains_180_answer_without_extra_steps() {
    let url = "https://93.184.216.34/inline-180-hit";
    let mut body = String::new();
    for i in 0..2200 {
        body.push_str(&format!(
            "Release filler line {i:04} containing ordinary release engineering notes without versions.\n"
        ));
    }
    body.push_str("## 1.80.0 Release Notes\n");
    body.push_str("1.80 改了什么：我们引入了 SENTINEL_180 新特性与多项稳定性修复。\n");
    for i in 0..200 {
        body.push_str(&format!(
            "Trailing notes {i:03} more filler to push total length well past 100k.\n"
        ));
    }
    assert!(body.chars().count() > 100_000);
    let expected_chars = normalize_text(&body).chars().count();
    let dir = tempfile::tempdir().unwrap();
    let res = run_fetch_in(
        fetch_runtime_for(url, "text/plain", &body),
        dir.path(),
        json!({"url": url, "prompt": "1.80 改了什么"}),
    )
    .await;
    assert_ne!(res.is_error, Some(true));
    let p = &res.details["pages"][0];
    assert_eq!(
        p["totalContentChars"].as_u64().unwrap() as usize,
        expected_chars
    );
    assert!(
        result_text(&res).contains("SENTINEL_180"),
        "inline text should already contain sentinel"
    );
    let saved = p["savedTextPath"].as_str().unwrap();
    let saved_text = fs::read_to_string(saved).unwrap();
    let lines: Vec<&str> = saved_text.split('\n').collect();
    let excerpt_hint = result_text(&res)
        .lines()
        .find(|l| l.trim_start().starts_with("Excerpt lines "))
        .expect("excerpt hint line")
        .to_string();
    let s = parse_usize_after(&excerpt_hint, "offset=");
    let l = parse_usize_after(&excerpt_hint, "limit=");
    let slice_text = lines[s - 1..s - 1 + l].join("\n");
    assert!(p["content"].as_str().unwrap().contains(&slice_text));
    assert!(slice_text.contains("SENTINEL_180"));
    fs::remove_file(saved).unwrap();
}

#[tokio::test]
async fn cancel_during_persist_hooks_leave_no_files() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("cwd");
    let fb = dir.path().join("fb");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&fb).unwrap();

    let t1 = CancellationToken::new();
    let t1_hook = t1.clone();
    let reg1 = Arc::new(Mutex::new(Vec::new()));
    let r1 = persist_text_content_with_hooks(
        PersistRequest {
            text: "long body".repeat(5_000),
            final_url: "https://example.com/a".into(),
            content_type: "text/markdown".into(),
            cwd: cwd.clone(),
            fallback_base: Some(fb.clone()),
            session_tag: None,
            signal: Some(t1),
            registry: reg1,
        },
        Some(PersistHooks {
            before_rename: Some(Box::new(move || t1_hook.cancel())),
            after_rename: None,
        }),
    )
    .await
    .expect_err("cancelled before rename");
    assert_eq!(r1.kind(), std::io::ErrorKind::Interrupted);
    assert!(
        list_saved_files(&cwd).is_empty() && list_saved_files(&fb).is_empty(),
        "files left after before_rename cancel"
    );

    let t2 = CancellationToken::new();
    let t2_hook = t2.clone();
    let reg2 = Arc::new(Mutex::new(Vec::new()));
    let r2 = persist_text_content_with_hooks(
        PersistRequest {
            text: "long body".repeat(5_000),
            final_url: "https://example.com/a".into(),
            content_type: "text/markdown".into(),
            cwd: cwd.clone(),
            fallback_base: Some(fb.clone()),
            session_tag: None,
            signal: Some(t2),
            registry: reg2,
        },
        Some(PersistHooks {
            before_rename: None,
            after_rename: Some(Box::new(move || t2_hook.cancel())),
        }),
    )
    .await
    .expect_err("cancelled after rename");
    assert_eq!(r2.kind(), std::io::ErrorKind::Interrupted);
    assert!(
        list_saved_files(&cwd).is_empty() && list_saved_files(&fb).is_empty(),
        "files left after after_rename cancel"
    );
}

#[tokio::test]
async fn persist_files_guard_keep_and_drop_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let fb = dir.path().join("fb");
    fs::create_dir(&fb).unwrap();
    let registry = Arc::new(Mutex::new(Vec::new()));
    let p = persist_text_content(PersistRequest {
        text: "body".repeat(10_000),
        final_url: "https://example.com/a".into(),
        content_type: "text/plain".into(),
        cwd: dir.path().to_path_buf(),
        fallback_base: Some(fb.clone()),
        session_tag: None,
        signal: None,
        registry: Arc::clone(&registry),
    })
    .await
    .unwrap();
    assert!(p.path.exists());
    drop(PersistedFilesGuard {
        registry: Arc::clone(&registry),
        keep: false,
    });
    assert!(!p.path.exists(), "keep=false guard removes file on drop");

    let p2 = persist_text_content(PersistRequest {
        text: "body".repeat(10_000),
        final_url: "https://example.com/b".into(),
        content_type: "text/plain".into(),
        cwd: dir.path().to_path_buf(),
        fallback_base: Some(fb),
        session_tag: None,
        signal: None,
        registry,
    })
    .await
    .unwrap();
    drop(PersistedFilesGuard {
        registry: Arc::new(Mutex::new(vec![p2.path.clone()])),
        keep: true,
    });
    assert!(p2.path.exists(), "keep=true guard preserves file on drop");
    fs::remove_file(&p2.path).unwrap();
    assert!(list_saved_files(dir.path()).is_empty());
}

#[tokio::test]
async fn web_fetch_prompt_multi_page_cancel_removes_page_one_file() {
    let url1 = "https://93.184.216.34/multi-cancel-1";
    let url2 = "https://93.184.216.34/multi-cancel-2";
    let body1 = "a".repeat(50_000);
    let body2 = "b".repeat(50_000);
    let transport = crate::web::test_support::ScriptedTransport::new(vec![
        Ok(response_for(url1, "text/plain", &body1)),
        Ok(response_for(url2, "text/plain", &body2)),
    ]);
    let token = CancellationToken::new();
    let model = Arc::new(ScriptedExtraction {
        cancel_after_calls: Mutex::new(Some((2, token.clone()))),
        ..ScriptedExtraction::default()
    });
    model
        .responses
        .lock()
        .unwrap()
        .push_back(Ok("page 1 summary".to_string()));
    let dir = tempfile::tempdir().unwrap();
    let res = WebFetchExecutor {
        runtime: WebToolRuntime {
            transport,
            extraction: Some(model),
            ..WebToolRuntime::default()
        },
    }
    .fetch(
        json!({"urls": [url1, url2], "prompt": "summarize"}),
        dir.path().to_path_buf(),
        Some(&token),
    )
    .await;
    let err = res.expect_err("multi-page cancel returns Err");
    assert_eq!(err.message, "Operation aborted");
    assert!(
        list_saved_files(dir.path()).is_empty(),
        "no leftover files after multi-page cancel"
    );
}

#[test]
fn prune_old_files_keeps_limit_and_unrelated_files() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    for i in 0..70 {
        fs::write(base.join(format!("web-fetch-test-{i:03}.md")), b"x").unwrap();
    }
    fs::write(base.join(".gitignore"), b"*\n").unwrap();
    fs::write(base.join("notes.txt"), b"keep me").unwrap();
    fs::write(base.join(".tmp-abc.part"), b"partial").unwrap();
    #[cfg(unix)]
    {
        let outside = base.join("outside-target");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("precious.md"), b"keep").unwrap();
        std::os::unix::fs::symlink(&outside, base.join("web-fetch-link.md")).unwrap();
    }
    let keep = base.join("web-fetch-test-069.md");
    prune_old_files(base, &keep);
    let count = fs::read_dir(base)
        .unwrap()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("web-fetch-")
                && n.ends_with(".md")
                && fs::symlink_metadata(e.path())
                    .unwrap()
                    .file_type()
                    .is_file()
        })
        .count();
    assert!(count <= 64, "expected <=64 saved files, got {count}");
    assert!(keep.exists());
    assert_eq!(fs::read(base.join(".gitignore")).unwrap(), b"*\n");
    assert!(base.join("notes.txt").exists());
    assert!(base.join(".tmp-abc.part").exists());
    #[cfg(unix)]
    {
        assert!(base.join("outside-target/precious.md").exists());
        assert!(
            fs::symlink_metadata(base.join("web-fetch-link.md"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}

fn unique_tag() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}-{n}", std::process::id())
}

fn unique_url(tag: &str) -> String {
    format!("https://93.184.216.34/{tag}-{}", unique_tag())
}

fn ascii_long_body(seed: usize) -> String {
    let mut out = String::new();
    for i in 0..650 {
        if i % 53 == 7 {
            out.push_str(&format!(
                "Line {i:04} quantumsuperposition observation {seed} in detector array\n"
            ));
        } else {
            out.push_str(&format!(
                "Line {i:04} ordinary engineering notes about build pipelines and module layout {seed} padding words\n"
            ));
        }
    }
    out
}

fn cjk_long_body(seed: usize) -> String {
    let mut out = String::new();
    for i in 0..900 {
        out.push_str(&format!(
            "第{i}行 普通技术文档段落，介绍构建流程与模块设计细节 {seed}，没有特殊检索词。\n"
        ));
    }
    out
}

fn dense_ascii_long_body(seed: usize) -> String {
    let mut out = String::new();
    for i in 0..650 {
        if i % 3 == 0 {
            out.push_str(&format!(
                "Line {i:04} quantumsuperposition detector calibration observation {seed} reading value\n"
            ));
        } else {
            out.push_str(&format!(
                "Line {i:04} ordinary engineering notes about build pipelines and module layout {seed} padding words\n"
            ));
        }
    }
    out
}

fn dense_cjk_long_body(seed: usize) -> String {
    let mut out = String::new();
    for i in 0..650 {
        if i % 3 == 0 {
            out.push_str(&format!(
                "第{i}行 量子叠加 探测器校准观测记录 {seed} 读数\n"
            ));
        } else {
            out.push_str(&format!(
                "第{i}行 普通技术文档段落，介绍构建流程与模块设计细节 {seed}，没有特殊检索词。\n"
            ));
        }
    }
    out
}

fn long_fallback_path(root: &Path, segments: usize) -> PathBuf {
    let mut fb = root.to_path_buf();
    for _ in 0..segments {
        fb.push("long-fallback-directory-segment-for-path-budget");
    }
    fs::create_dir_all(&fb).unwrap();
    fb
}

fn assert_complete_read_line(text: &str, line_prefix: &str, label: &str) -> (usize, usize) {
    let line = text
        .lines()
        .find(|line| line.starts_with(line_prefix))
        .unwrap_or_else(|| panic!("{label}: missing read hint starting {line_prefix:?}"));
    assert!(
        line.ends_with(')'),
        "{label}: truncated read hint: {line:?}"
    );
    let offset = parse_usize_after(line, "offset=");
    let limit = parse_usize_after(line, "limit=");
    assert!(
        offset >= 1 && limit >= 1,
        "{label}: invalid offset/limit in read hint: {line:?}"
    );
    (offset, limit)
}

fn assert_complete_grep_line(text: &str, path_json: &str, label: &str) {
    let prefix = format!("grep(path={path_json}, pattern=");
    let suffix = ", literal=true)";
    let line = text
        .lines()
        .find(|line| line.starts_with(&prefix))
        .unwrap_or_else(|| panic!("{label}: missing grep hint for {path_json}"));
    assert!(
        line.ends_with(suffix),
        "{label}: truncated grep hint: {line:?}"
    );
    assert!(
        line.len() > prefix.len() + suffix.len(),
        "{label}: empty grep pattern: {line:?}"
    );
}

fn multi_rt(
    entries: &[(String, String, &str)],
    model: Option<Arc<ScriptedExtraction>>,
) -> WebToolRuntime {
    WebToolRuntime {
        transport: crate::web::test_support::ScriptedTransport::new(
            entries
                .iter()
                .map(|(u, b, ct)| Ok(response_for(u, ct, b)))
                .collect(),
        ),
        extraction: model.map(|m| m as Arc<dyn ExtractionModel>),
        ..WebToolRuntime::default()
    }
}

fn run_cfg(cwd: &Path, fb: &Path) -> FetchRunConfig {
    FetchRunConfig {
        cwd: cwd.to_path_buf(),
        fallback_base: Some(fb.to_path_buf()),
        session_id: Some(format!("test-{}", unique_tag())),
        persist_hooks: None,
    }
}

async fn fetch_in_dirs(
    rt: WebToolRuntime,
    cwd: &Path,
    fb: &Path,
    urls: &[String],
    prompt: Option<&str>,
) -> AgentToolResult<Value> {
    let mut params = json!({"urls": urls});
    if let Some(p) = prompt {
        params["prompt"] = json!(p);
    }
    WebFetchExecutor { runtime: rt }
        .fetch_with(params, run_cfg(cwd, fb), None)
        .await
        .expect("fetch_with ok")
}

fn assert_inline_budget(label: &str, res: &AgentToolResult<Value>) {
    let text = result_text(res);
    let chars = text.chars().count();
    let tokens = estimate_plain_text_tokens(text);
    assert!(
        chars <= TOTAL_INLINE_CHAR_BUDGET,
        "{label}: inline chars {chars} > {TOTAL_INLINE_CHAR_BUDGET}"
    );
    assert!(
        tokens <= TOTAL_INLINE_TOKEN_BUDGET,
        "{label}: inline tokens {tokens} > {TOTAL_INLINE_TOKEN_BUDGET}"
    );
}

#[tokio::test]
async fn budget_matrix_multi_url_prompts_never_exceed_inline_limits() {
    let long_prompt = "verylongprompt ".repeat(40);
    for kind in ["ascii", "cjk"] {
        for n in [1usize, 2, 3, 10, 20] {
            let entries: Vec<(String, String, &str)> = (0..n)
                .map(|i| {
                    let body = if kind == "ascii" {
                        ascii_long_body(i)
                    } else {
                        cjk_long_body(i)
                    };
                    (unique_url(&format!("{kind}-{n}-{i}")), body, "text/plain")
                })
                .collect();
            let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
            let pages: Vec<(String, String)> =
                entries.iter().map(|e| (e.0.clone(), e.1.clone())).collect();

            let base_dir = tempfile::tempdir().unwrap();
            let base_fb = tempfile::tempdir().unwrap();
            let base = fetch_in_dirs(
                multi_rt(&entries, None),
                base_dir.path(),
                base_fb.path(),
                &urls,
                None,
            )
            .await;
            assert_ne!(base.is_error, Some(true));
            assert_inline_budget(&format!("{kind} n={n} base"), &base);

            let prompts: Vec<Option<&str>> = vec![
                Some("nonexistentxyzzykeyword"),
                Some("quantumsuperposition"),
                Some(long_prompt.as_str()),
                Some("这个网页介绍了什么"),
            ];
            for p in prompts {
                let dir = tempfile::tempdir().unwrap();
                let fb = tempfile::tempdir().unwrap();
                let res =
                    fetch_in_dirs(multi_rt(&entries, None), dir.path(), fb.path(), &urls, p).await;
                assert_inline_budget(&format!("{kind} n={n} prompt={p:?}"), &res);
                assert_fallback_parity(&format!("{kind} n={n} prompt={p:?}"), &pages, &base, &res);
            }
        }
    }
}

#[tokio::test]
async fn budget_mixed_ok_and_failing_urls_and_long_urls_fit() {
    // 10 ok + 10 fail.
    let mut entries = Vec::new();
    let mut urls = Vec::new();
    for i in 0..10 {
        let u = unique_url(&format!("mix-ok-{i}"));
        entries.push((u.clone(), ascii_long_body(i), "text/plain"));
        urls.push(u);
    }
    for i in 0..10 {
        urls.push(format!("ftp://93.184.216.34/fail-{i}-{}", unique_tag()));
    }
    let d1 = tempfile::tempdir().unwrap();
    let f1 = tempfile::tempdir().unwrap();
    let mixed = fetch_in_dirs(
        multi_rt(&entries, None),
        d1.path(),
        f1.path(),
        &urls,
        Some("quantumsuperposition"),
    )
    .await;
    assert_ne!(mixed.is_error, Some(true));
    assert_eq!(mixed.details["pages"].as_array().unwrap().len(), 10);
    assert_eq!(mixed.details["failures"].as_array().unwrap().len(), 10);
    assert_inline_budget("10 ok + 10 fail", &mixed);

    // 20 failing URLs, one with a very long URL string.
    let mut fail_urls: Vec<String> = (0..19)
        .map(|i| format!("ftp://93.184.216.34/fail-all-{i}-{}", unique_tag()))
        .collect();
    fail_urls.push(format!("ftp://93.184.216.34/{}", "x".repeat(5_000)));
    let d2 = tempfile::tempdir().unwrap();
    let f2 = tempfile::tempdir().unwrap();
    let all_fail = fetch_in_dirs(
        multi_rt(&[], None),
        d2.path(),
        f2.path(),
        &fail_urls,
        Some("kw"),
    )
    .await;
    assert_eq!(all_fail.is_error, Some(true));
    assert_eq!(all_fail.details["pages"].as_array().unwrap().len(), 0);
    assert_eq!(all_fail.details["failures"].as_array().unwrap().len(), 20);
    assert!(result_text(&all_fail).contains("(failed)"));
    assert_inline_budget("20 fail", &all_fail);

    // Very long URLs with short fitting bodies (`full` body_status).
    for n in [1usize, 20] {
        let long_entries: Vec<(String, String, &str)> = (0..n)
            .map(|i| {
                (
                    format!("https://93.184.216.34/{}-{i}", "a".repeat(2_000)),
                    format!("short body {i}"),
                    "text/plain",
                )
            })
            .collect();
        let lurls: Vec<String> = long_entries.iter().map(|e| e.0.clone()).collect();
        let d = tempfile::tempdir().unwrap();
        let f = tempfile::tempdir().unwrap();
        let res = fetch_in_dirs(
            multi_rt(&long_entries, None),
            d.path(),
            f.path(),
            &lurls,
            Some("body"),
        )
        .await;
        assert_ne!(res.is_error, Some(true));
        assert_inline_budget(&format!("long urls n={n}"), &res);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn budget_symlink_kiana_fallback_long_paths_n20() {
    let outside = tempfile::tempdir().unwrap();
    let cwd_dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), cwd_dir.path().join(".kiana")).unwrap();
    let fb_root = tempfile::tempdir().unwrap();
    let fb = long_fallback_path(fb_root.path(), 7);

    let entries: Vec<(String, String, &str)> = (0..20)
        .map(|i| {
            let u = unique_url(&format!("sym-n20-{i}"));
            let b = if i % 2 == 0 {
                ascii_long_body(i)
            } else {
                cjk_long_body(i)
            };
            (u, b, "text/plain")
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let pages: Vec<(String, String)> = entries.iter().map(|e| (e.0.clone(), e.1.clone())).collect();

    let bdir = tempfile::tempdir().unwrap();
    let bfb = tempfile::tempdir().unwrap();
    let base = fetch_in_dirs(
        multi_rt(&entries, None),
        bdir.path(),
        bfb.path(),
        &urls,
        None,
    )
    .await;
    let prompted = fetch_in_dirs(
        multi_rt(&entries, None),
        cwd_dir.path(),
        &fb,
        &urls,
        Some("quantumsuperposition"),
    )
    .await;
    assert_ne!(prompted.is_error, Some(true));
    assert_inline_budget("symlink fallback n=20", &prompted);
    assert_fallback_parity("symlink fallback n=20", &pages, &base, &prompted);
    let text = result_text(&prompted);
    assert_eq!(text.matches("[Long page:").count(), 20);
    assert_eq!(text.matches("Continue: read(path=").count(), 20);
    assert!(!text.contains("Full text saved to:"));
    assert!(!text.contains("Full text was NOT saved to a file:"));
    let canonical_fb = fs::canonicalize(&fb).unwrap();
    for p in prompted.details["pages"].as_array().unwrap() {
        assert_eq!(p["savedInWorkspace"], json!(false));
        let path_str = p["savedTextPath"].as_str().unwrap();
        let saved = PathBuf::from(path_str);
        assert!(saved.starts_with(canonical_fb.join("kiana-web-fetch")));
        assert!(saved.is_file());
        let path_json = kiana_json::js_quote(path_str);
        assert_complete_read_line(
            text,
            &format!("Continue: read(path={path_json}, offset="),
            "symlink fallback n=20",
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn budget_dense_keyword_trailers_keep_complete_paths_n20() {
    let outside = tempfile::tempdir().unwrap();
    let cwd_dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), cwd_dir.path().join(".kiana")).unwrap();
    let fb_root = tempfile::tempdir().unwrap();
    let fb = long_fallback_path(fb_root.path(), 7);

    let entries: Vec<(String, String, &str)> = (0..20)
        .map(|i| {
            (
                unique_url(&format!("d{i}")),
                dense_ascii_long_body(i),
                "text/plain",
            )
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let pages: Vec<(String, String)> = entries.iter().map(|e| (e.0.clone(), e.1.clone())).collect();

    let bdir = tempfile::tempdir().unwrap();
    let bfb = tempfile::tempdir().unwrap();
    let base = fetch_in_dirs(
        multi_rt(&entries, None),
        bdir.path(),
        bfb.path(),
        &urls,
        None,
    )
    .await;
    let prompted = fetch_in_dirs(
        multi_rt(&entries, None),
        cwd_dir.path(),
        &fb,
        &urls,
        Some("quantumsuperposition"),
    )
    .await;
    assert_ne!(prompted.is_error, Some(true));
    assert_inline_budget("dense ascii fallback n=20", &prompted);
    assert_fallback_parity("dense ascii fallback n=20", &pages, &base, &prompted);

    let text = result_text(&prompted);
    assert_eq!(text.matches("[Long page:").count(), 20);
    assert_eq!(text.matches("Continue: read(path=").count(), 20);
    assert!(!text.contains("Full text saved to:"));
    assert!(!text.contains("Full text was NOT saved to a file:"));
    assert!(!text.contains("  Excerpt lines "));
    let budget = PageBudget::for_batch(20);
    assert!(budget.compact);
    let canonical_fb = fs::canonicalize(&fb).unwrap();
    for p in prompted.details["pages"].as_array().unwrap() {
        assert_eq!(p["bodyStatus"], json!("excerpts"));
        assert_eq!(p["savedInWorkspace"], json!(false));
        let path_str = p["savedTextPath"].as_str().unwrap();
        let saved = PathBuf::from(path_str);
        assert!(saved.starts_with(canonical_fb.join("kiana-web-fetch")));
        assert!(saved.is_file());
        let content = p["content"].as_str().unwrap();
        assert!(content.starts_with("[Relevant excerpt:"), "{content:?}");
        assert!(
            content.chars().count() <= budget.content_chars,
            "content chars {} > {}",
            content.chars().count(),
            budget.content_chars
        );
        assert!(
            estimate_plain_text_tokens(content) <= budget.content_tokens,
            "content tokens {} > {}",
            estimate_plain_text_tokens(content),
            budget.content_tokens
        );
        let path_json = kiana_json::js_quote(path_str);
        assert_complete_read_line(
            text,
            &format!("Continue: read(path={path_json}, offset="),
            "dense ascii n=20",
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn budget_mixed_ok_and_failure_uses_compact_trailer() {
    let outside = tempfile::tempdir().unwrap();
    let cwd_dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), cwd_dir.path().join(".kiana")).unwrap();
    let fb_root = tempfile::tempdir().unwrap();
    let fb = long_fallback_path(fb_root.path(), 7);

    let entries: Vec<(String, String, &str)> = (0..2)
        .map(|i| {
            (
                unique_url(&format!("m{i}")),
                dense_ascii_long_body(i),
                "text/plain",
            )
        })
        .collect();
    let mut urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let bad = format!("ftp://93.184.216.34/mixfail-{}", unique_tag());
    urls.push(bad);

    let budget = PageBudget::for_batch(3);
    assert!(budget.compact);
    let prompted = fetch_in_dirs(
        multi_rt(&entries, None),
        cwd_dir.path(),
        &fb,
        &urls,
        Some("quantumsuperposition"),
    )
    .await;
    assert_ne!(prompted.is_error, Some(true));
    assert_inline_budget("mixed 2 ok + 1 fail", &prompted);
    assert_eq!(prompted.details["pages"].as_array().unwrap().len(), 2);
    assert_eq!(prompted.details["failures"].as_array().unwrap().len(), 1);
    let text = result_text(&prompted);
    assert!(text.contains("(failed)"), "{text}");
    assert_eq!(text.matches("[Long page:").count(), 2);
    assert_eq!(text.matches("Continue: read(path=").count(), 2);
    assert!(!text.contains("[Content truncated:"));
    assert!(!text.contains("Full text saved to:"));
    assert!(!text.contains("Full text was NOT saved to a file:"));
    let canonical_fb = fs::canonicalize(&fb).unwrap();
    for p in prompted.details["pages"].as_array().unwrap() {
        assert_eq!(p["bodyStatus"], json!("excerpts"));
        let path_str = p["savedTextPath"].as_str().unwrap();
        let saved = PathBuf::from(path_str);
        assert!(saved.starts_with(canonical_fb.join("kiana-web-fetch")));
        assert!(saved.is_file());
        let content = p["content"].as_str().unwrap();
        assert!(
            content.chars().count() <= budget.content_chars,
            "content chars {} > {}",
            content.chars().count(),
            budget.content_chars
        );
        assert!(
            estimate_plain_text_tokens(content) <= budget.content_tokens,
            "content tokens {} > {}",
            estimate_plain_text_tokens(content),
            budget.content_tokens
        );
        let path_json = kiana_json::js_quote(path_str);
        assert_complete_read_line(
            text,
            &format!("Continue: read(path={path_json}, offset="),
            "mixed compact n=3",
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn budget_dense_cjk_noncompact_keeps_full_saved_and_grep() {
    let outside = tempfile::tempdir().unwrap();
    let cwd_dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), cwd_dir.path().join(".kiana")).unwrap();
    let fb_root = tempfile::tempdir().unwrap();
    let fb = long_fallback_path(fb_root.path(), 7);

    let entries: Vec<(String, String, &str)> = (0..2)
        .map(|i| {
            (
                unique_url(&format!("c{i}")),
                dense_cjk_long_body(i),
                "text/plain",
            )
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let pages: Vec<(String, String)> = entries.iter().map(|e| (e.0.clone(), e.1.clone())).collect();

    let bdir = tempfile::tempdir().unwrap();
    let bfb = tempfile::tempdir().unwrap();
    let base = fetch_in_dirs(
        multi_rt(&entries, None),
        bdir.path(),
        bfb.path(),
        &urls,
        None,
    )
    .await;
    let prompted = fetch_in_dirs(
        multi_rt(&entries, None),
        cwd_dir.path(),
        &fb,
        &urls,
        Some("量子叠加"),
    )
    .await;
    assert_ne!(prompted.is_error, Some(true));
    assert_inline_budget("dense cjk fallback n=2", &prompted);
    assert_fallback_parity("dense cjk fallback n=2", &pages, &base, &prompted);

    let text = result_text(&prompted);
    assert_eq!(text.matches("[Content truncated:").count(), 2);
    assert!(!text.contains("[Long page:"));
    assert!(!text.contains("Full text was NOT saved to a file:"));
    let budget = PageBudget::for_batch(2);
    assert!(!budget.compact);
    let canonical_fb = fs::canonicalize(&fb).unwrap();
    for p in prompted.details["pages"].as_array().unwrap() {
        assert_eq!(p["bodyStatus"], json!("excerpts"));
        assert_eq!(p["savedInWorkspace"], json!(false));
        let path_str = p["savedTextPath"].as_str().unwrap();
        let saved = PathBuf::from(path_str);
        assert!(saved.starts_with(canonical_fb.join("kiana-web-fetch")));
        assert!(saved.is_file());
        let content = p["content"].as_str().unwrap();
        assert!(content.starts_with("[Relevant excerpt:"), "{content:?}");
        assert!(
            content.chars().count() <= budget.content_chars,
            "content chars {} > {}",
            content.chars().count(),
            budget.content_chars
        );
        assert!(
            estimate_plain_text_tokens(content) <= budget.content_tokens,
            "content tokens {} > {}",
            estimate_plain_text_tokens(content),
            budget.content_tokens
        );
        let path_json = kiana_json::js_quote(path_str);
        let saved_line = format!("Full text saved to: {path_json}");
        assert!(
            text.lines().any(|line| line == saved_line.as_str()),
            "missing saved line for {path_str}"
        );
        assert_complete_read_line(
            text,
            &format!("Continue reading after the inline opening: read(path={path_json}, offset="),
            "dense cjk n=2",
        );
        assert_complete_grep_line(text, &path_json, "dense cjk n=2");
    }
}

#[tokio::test]
async fn giant_model_summary_capped_inline_and_full_text_saved() {
    let summary: String = (0..12_000)
        .map(|i| format!("uniqueword{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(summary.len() > 80_000);

    for n in [1usize, 5] {
        let entries: Vec<(String, String, &str)> = (0..n)
            .map(|i| {
                (
                    unique_url(&format!("giant-sum-{n}-{i}")),
                    ascii_long_body(i),
                    "text/plain",
                )
            })
            .collect();
        let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
        let model = ScriptedExtraction::new(vec![Ok(summary.clone()); n]);
        let dir = tempfile::tempdir().unwrap();
        let fb = tempfile::tempdir().unwrap();
        let res = WebFetchExecutor {
            runtime: multi_rt(&entries, Some(model)),
        }
        .fetch_with(
            json!({"urls": urls, "prompt": "summarize the key findings"}),
            run_cfg(dir.path(), fb.path()),
            None,
        )
        .await
        .unwrap();
        assert_ne!(res.is_error, Some(true));
        assert_inline_budget(&format!("giant summary n={n}"), &res);
        let budget = PageBudget::for_batch(n);
        for (i, entry) in entries.iter().enumerate() {
            let p = &res.details["pages"][i];
            assert_eq!(p["extractionApplied"], json!(true), "page {i}");
            assert_eq!(p["bodyStatus"], json!("extracted"), "page {i}");
            let content = p["content"].as_str().unwrap();
            assert!(content.chars().count() <= budget.content_chars);
            assert!(estimate_plain_text_tokens(content) <= budget.content_tokens);
            let saved = fs::read_to_string(p["savedTextPath"].as_str().unwrap()).unwrap();
            assert_eq!(saved, normalize_text(&entry.1));
        }
    }
}

#[tokio::test]
async fn fit_head_tail_preserves_redirect_tail_and_redirect_budget() {
    let text = format!(
        "REDIRECT DETECTED: https://93.184.216.34/{} -> https://93.184.216.35/{} (HTTP 302)",
        "s".repeat(5_000),
        "目标路径".repeat(1_000)
    );
    let short = fit_head_tail(&text, 400, 120);
    assert!(short.chars().count() <= 400);
    assert!(estimate_plain_text_tokens(&short) <= 120);
    assert!(short.starts_with("REDIRECT DETECTED:"));
    assert!(short.ends_with("(HTTP 302)"));
    assert!(short.contains("..."));
    assert_eq!(fit_head_tail("short", 100, 100), "short");
    let tiny = fit_head_tail(&text, 3, 1);
    assert!(tiny.chars().count() <= 3);
    assert!(estimate_plain_text_tokens(&tiny) <= 1);

    let from = unique_url("redir-long-from");
    let target = format!("https://93.184.216.35/{}", "t".repeat(5_000));
    let transport = crate::web::test_support::ScriptedTransport::new(vec![Ok(
        crate::web::test_support::redirect(&from, 302, &target),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let res = WebFetchExecutor {
        runtime: WebToolRuntime {
            transport,
            ..WebToolRuntime::default()
        },
    }
    .fetch_with(json!({"url": from}), run_cfg(dir.path(), fb.path()), None)
    .await
    .unwrap();
    assert_eq!(res.details["pages"][0]["bodyStatus"], json!("redirect"));
    assert!(result_text(&res).contains("REDIRECT DETECTED:"));
    assert!(result_text(&res).contains("(HTTP 302)"));
    assert_inline_budget("long redirect", &res);
}

fn extract_entries(n: usize, body_chars_repeat: usize) -> Vec<(String, String, &'static str)> {
    (0..n)
        .map(|i| {
            (
                unique_url(&format!("ex-budget-{n}-{i}")),
                "line body content ".repeat(body_chars_repeat),
                "text/plain",
            )
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn shared_extraction_deadline_20_pages_timeout_ladder() {
    let entries = extract_entries(20, 3_000); // 54_000 chars, > 200 and <= 100_000
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let model = Arc::new(ScriptedExtraction {
        delay: Duration::from_secs(200),
        ..ScriptedExtraction::default()
    });
    let mut rt = multi_rt(&entries, Some(model.clone()));
    rt.extraction_timeout = Duration::from_secs(15);

    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let t0 = tokio::time::Instant::now();
    let res = WebFetchExecutor { runtime: rt }
        .fetch_with(
            json!({"urls": urls, "prompt": "summarize each page"}),
            run_cfg(dir.path(), fb.path()),
            None,
        )
        .await
        .unwrap();
    let elapsed = tokio::time::Instant::now() - t0;
    assert_eq!(elapsed, Duration::from_secs(60), "shared 60s deadline");
    assert_eq!(
        model.calls.lock().unwrap().len(),
        4,
        "model called on pages 0..=3 only"
    );

    let pages = res.details["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 20);
    for (i, p) in pages.iter().enumerate() {
        assert_eq!(p["extractionApplied"], json!(false), "page {i}");
        assert_ne!(p["bodyStatus"], json!("extracted"), "page {i}");
        let expected_diag = if i < 3 {
            "extraction_failed: model timed out after 15000 ms"
        } else {
            "extraction_skipped: extraction time budget exhausted"
        };
        assert_eq!(
            p["extractionDiagnostic"],
            json!(expected_diag),
            "page {i} diagnostic"
        );
    }

    // Parity with no-model base run for every non-extracted page.
    let bdir = tempfile::tempdir().unwrap();
    let bfb = tempfile::tempdir().unwrap();
    let base = fetch_in_dirs(
        multi_rt(&entries, None),
        bdir.path(),
        bfb.path(),
        &urls,
        None,
    )
    .await;
    assert_inline_budget("timeout ladder prompted", &res);
    assert_inline_budget("timeout ladder base", &base);
    assert_fallback_parity(
        "timeout ladder",
        &entries
            .iter()
            .map(|e| (e.0.clone(), e.1.clone()))
            .collect::<Vec<_>>(),
        &base,
        &res,
    );
}

#[tokio::test(start_paused = true)]
async fn shared_extraction_deadline_partial_success_then_skip() {
    let entries = extract_entries(3, 3_000);
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let summary = "有效结论：1.80 修复了启动问题。".to_string();
    let model = Arc::new(ScriptedExtraction {
        responses: Mutex::new(vec![Ok(summary.clone()); 5].into()),
        delay: Duration::from_secs(40),
        ..ScriptedExtraction::default()
    });
    let mut rt = multi_rt(&entries, Some(model.clone()));
    rt.extraction_timeout = Duration::from_secs(40);

    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let t0 = tokio::time::Instant::now();
    let res = WebFetchExecutor { runtime: rt }
        .fetch_with(
            json!({"urls": urls, "prompt": "1.80 修复了什么"}),
            run_cfg(dir.path(), fb.path()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(tokio::time::Instant::now() - t0, Duration::from_secs(60));
    assert_eq!(
        model.calls.lock().unwrap().len(),
        2,
        "only pages 0 and 1 invoked model"
    );

    let pages = res.details["pages"].as_array().unwrap();
    assert_eq!(pages[0]["extractionApplied"], json!(true));
    assert_eq!(pages[0]["bodyStatus"], json!("extracted"));
    assert_eq!(pages[0]["extractionDiagnostic"], Value::Null);
    assert!(page_text_for_url(&res, &urls[0]).contains("有效结论"));

    for i in [1usize, 2] {
        assert_eq!(pages[i]["extractionApplied"], json!(false));
        assert_ne!(pages[i]["bodyStatus"], json!("extracted"));
        assert_eq!(
            pages[i]["extractionDiagnostic"],
            json!("extraction_skipped: extraction time budget exhausted"),
            "page {i}"
        );
    }

    let bdir = tempfile::tempdir().unwrap();
    let bfb = tempfile::tempdir().unwrap();
    let base = fetch_in_dirs(
        multi_rt(&entries, None),
        bdir.path(),
        bfb.path(),
        &urls,
        None,
    )
    .await;
    for i in [1usize, 2] {
        let bp = page_text_for_url(&base, &urls[i]);
        let pp = page_text_for_url(&res, &urls[i]);
        assert!(pp.contains(&bp), "page {i} contains base content");
    }
    assert_inline_budget("partial success then skip", &res);
}

#[tokio::test(start_paused = true)]
async fn shared_extraction_deadline_capped_by_remaining_budget() {
    let entries = extract_entries(2, 3_000);
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let model = Arc::new(ScriptedExtraction {
        responses: Mutex::new(vec![Ok("摘要内容足够长".to_string()); 3].into()),
        delay: Duration::from_secs(62),
        ..ScriptedExtraction::default()
    });
    let mut rt = multi_rt(&entries, Some(model.clone()));
    rt.extraction_timeout = Duration::from_secs(90);

    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let t0 = tokio::time::Instant::now();
    let res = WebFetchExecutor { runtime: rt }
        .fetch_with(
            json!({"urls": urls, "prompt": "总结"}),
            run_cfg(dir.path(), fb.path()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(tokio::time::Instant::now() - t0, Duration::from_secs(60));
    assert_eq!(
        model.calls.lock().unwrap().len(),
        1,
        "attempt timeout capped at remaining 60s"
    );
    for p in res.details["pages"].as_array().unwrap() {
        assert_eq!(p["extractionApplied"], json!(false));
        assert_eq!(
            p["extractionDiagnostic"],
            json!("extraction_skipped: extraction time budget exhausted")
        );
    }
    assert_inline_budget("deadline capped by remaining", &res);
}

#[tokio::test]
async fn persist_failure_with_extraction_succeeding_falls_back_honestly() {
    let blocker_root = tempfile::tempdir().unwrap();
    let blocker_file = blocker_root.path().join("blocker_file");
    fs::write(&blocker_file, b"not a directory").unwrap();

    let entries: Vec<(String, String, &str)> = (0..2)
        .map(|i| {
            (
                unique_url(&format!("persist-fail-{i}")),
                ascii_long_body(i),
                "text/plain",
            )
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let model = ScriptedExtraction::new(vec![
        Ok("有效摘要：1.80 已修复启动故障。".to_string());
        4
    ]);

    for prompt in [Some("1.80 修复了什么"), Some("nonexistentkeywordzzz")] {
        let params = json!({"urls": urls, "prompt": prompt});
        let rt = WebToolRuntime {
            transport: multi_rt(&entries, None).transport,
            extraction: Some(model.clone()),
            ..WebToolRuntime::default()
        };
        // Refill scripted responses so extraction can run on all pages repeatedly.
        model
            .responses
            .lock()
            .unwrap()
            .extend((0..8).map(|_| Ok("有效摘要：1.80 已修复启动故障。".to_string())));
        let res = WebFetchExecutor { runtime: rt }
            .fetch_with(params, run_cfg(&blocker_file, &blocker_file), None)
            .await
            .expect("persist failure returns Ok result, not Err");
        assert_ne!(res.is_error, Some(true));

        // Base run in the exact same broken environment without prompt.
        let base_rt = multi_rt(&entries, None);
        let base = WebFetchExecutor { runtime: base_rt }
            .fetch_with(
                json!({"urls": urls}),
                run_cfg(&blocker_file, &blocker_file),
                None,
            )
            .await
            .unwrap();

        let pages = res.details["pages"].as_array().unwrap();
        assert_eq!(pages.len(), 2);
        for p in pages {
            assert_eq!(p["extractionApplied"], json!(false));
            assert_ne!(p["bodyStatus"], json!("extracted"));
            assert!(p["bodyStatus"] == json!("truncated") || p["bodyStatus"] == json!("excerpts"));
            assert!(p["contentPersistenceError"].is_string());
            assert!(p.get("savedTextPath").is_none());
            assert_eq!(
                p["extractionDiagnostic"],
                json!("extraction_failed: content save failed; showing non-extracted page text")
            );
        }
        let pair_pages: Vec<(String, String)> =
            entries.iter().map(|e| (e.0.clone(), e.1.clone())).collect();
        assert_fallback_parity("real persist failure", &pair_pages, &base, &res);
        assert!(result_text(&res).contains("Full text was NOT saved to a file:"));
        assert!(
            !result_text(&res).contains("read(path=") && !result_text(&res).contains("grep(path="),
            "unsaved pages must not emit fake read/grep hints: {}",
            result_text(&res)
        );
        assert_inline_budget("persist failure prompted", &res);
        assert!(list_saved_files(blocker_root.path()).is_empty());
    }
}

#[tokio::test]
async fn real_fetch_cancel_during_persist_cleans_earlier_pages_files() {
    let entries: Vec<(String, String, &str)> = (0..3)
        .map(|i| {
            (
                unique_url(&format!("real-cancel-{i}")),
                ascii_long_body(i),
                "text/plain",
            )
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();

    for after_rename in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let fb = tempfile::tempdir().unwrap();
        let token = CancellationToken::new();
        let cancel_idx = if after_rename { 0 } else { 1 };
        let factory: super::budget::PersistHookFactory = {
            let token = token.clone();
            Arc::new(move |idx: usize| {
                if idx != cancel_idx {
                    return None;
                }
                let t = token.clone();
                if after_rename {
                    Some(PersistHooks {
                        before_rename: None,
                        after_rename: Some(Box::new(move || t.cancel())),
                    })
                } else {
                    Some(PersistHooks {
                        before_rename: Some(Box::new(move || t.cancel())),
                        after_rename: None,
                    })
                }
            })
        };
        let mut cfg = run_cfg(dir.path(), fb.path());
        cfg.persist_hooks = Some(factory);
        let res = WebFetchExecutor {
            runtime: multi_rt(&entries, None),
        }
        .fetch_with(json!({"urls": urls}), cfg, Some(&token))
        .await;
        let err = res.expect_err("cancel during persist aborts whole fetch");
        assert_eq!(err.message, "Operation aborted");
        assert!(
            list_saved_files(dir.path()).is_empty() && list_saved_files(fb.path()).is_empty(),
            "no leftover files after cancel during persist (after_rename={after_rename}): cwd={:?} fb={:?}",
            list_saved_files(dir.path()),
            list_saved_files(fb.path())
        );
    }

    // Uncancelled control keeps page 0..=2 files.
    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let res = WebFetchExecutor {
        runtime: multi_rt(&entries, None),
    }
    .fetch_with(json!({"urls": urls}), run_cfg(dir.path(), fb.path()), None)
    .await
    .unwrap();
    assert_eq!(list_saved_files(dir.path()).len(), 3);
    for (i, entry) in entries.iter().enumerate() {
        let p = &res.details["pages"][i];
        assert_eq!(p["savedInWorkspace"], json!(true));
        let saved = PathBuf::from(p["savedTextPath"].as_str().unwrap());
        assert!(saved.starts_with(fs::canonicalize(dir.path()).unwrap()));
        assert_eq!(fs::read_to_string(saved).unwrap(), normalize_text(&entry.1));
    }
}

#[test]
fn opening_slice_blank_leading_lines_and_huge_second_line() {
    // 50 leading blank lines then marker line.
    let mut lines_vec: Vec<String> = (0..50).map(|_| String::new()).collect();
    lines_vec.push("MARKER_FIRST_CONTENT_LINE here".to_string());
    for i in 0..400 {
        lines_vec.push(format!("filler line {i} with ordinary text content"));
    }
    let line_refs: Vec<&str> = lines_vec.iter().map(String::as_str).collect();
    let o = opening_slice(&line_refs, 2_000, 500);
    assert!(o.text.contains("MARKER_FIRST_CONTENT_LINE"));
    assert!(o.text.trim().len() > 0);
    assert!(!o.partial_first_line);
    assert_eq!(o.next_offset(), o.end_line + 1);

    // Exactly 200 leading blank lines -> end_line == 200, next_offset == 201.
    let mut l200: Vec<String> = (0..200).map(|_| String::new()).collect();
    l200.push("MARKER_ON_LINE_201".to_string());
    for i in 0..400 {
        l200.push(format!(
            "line {} with substantial trailing content {}",
            i + 202,
            "x".repeat(80)
        ));
    }
    let l200_refs: Vec<&str> = l200.iter().map(String::as_str).collect();
    let o200 = opening_slice(&l200_refs, 500, 200);
    assert_eq!(o200.end_line, 200);
    assert_eq!(o200.next_offset(), 201);
    assert!(!o200.partial_first_line);
    assert!(
        !o200.text.is_empty(),
        "blank prefix must not be an empty string"
    );
    assert_eq!(o200.text.chars().count(), 199);

    // Line 1 empty and line 2 huge -> partial prefix of line 2, offset stays 1.
    let huge2 = "b".repeat(5_000);
    let two = ["", huge2.as_str()];
    let o2 = opening_slice(&two, 288, 72);
    assert!(o2.partial_first_line);
    assert_eq!(o2.end_line, 1);
    assert_eq!(o2.next_offset(), 1);
    assert!(!o2.text.is_empty());
    assert!(huge2.starts_with(&o2.text));
}

#[tokio::test]
async fn opening_slice_200_blanks_continuation_offset_and_n20_huge_line() {
    // End-to-end 200 leading blanks: continuation offset is 201 (doesn't skip lines 1..=200).
    let mut body_lines: Vec<String> = (0..200).map(|_| String::new()).collect();
    for i in 0..400 {
        body_lines.push(format!("MARKER_LINE_{} {}", 201 + i, "z".repeat(120)));
    }
    let body = body_lines.join("\n");
    let url = unique_url("blanks-200-e2e");
    let dir = tempfile::tempdir().unwrap();
    let res = fetch_in_dirs(
        fetch_runtime_for(&url, "text/plain", &body),
        dir.path(),
        dir.path(),
        std::slice::from_ref(&url),
        None,
    )
    .await;
    let content = page_text_for_url(&res, &url);
    assert!(
        content.chars().count() > 50,
        "non-empty inline preview for blank prefix"
    );
    let p = &res.details["pages"][0];
    assert_eq!(p["bodyStatus"], json!("truncated"));
    let saved_path = p["savedTextPath"].as_str().unwrap().to_string();
    let text = result_text(&res);
    let hint_line = text
        .lines()
        .find(|l| {
            l.contains("Continue reading after the inline opening:")
                || l.contains("Continue: read(")
        })
        .expect("continuation hint");
    let offset = parse_usize_after(hint_line, "offset=");
    assert_eq!(
        offset, 201,
        "continuation must start at line 201, got hint: {hint_line}"
    );
    let saved_text = fs::read_to_string(&saved_path).unwrap();
    let saved_lines: Vec<&str> = saved_text.split('\n').collect();
    assert!(saved_lines[..200].iter().all(|l| l.is_empty()));
    assert!(saved_lines[200].starts_with("MARKER_LINE_201 "));

    // n=20 tiny budget with huge line after blank lines -> non-empty inline content.
    let entries: Vec<(String, String, &str)> = (0..20)
        .map(|i| {
            let b = format!("\n\n\n{}\nrest", "q".repeat(20_000 + i));
            (unique_url(&format!("n20-huge-line-{i}")), b, "text/plain")
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let d = tempfile::tempdir().unwrap();
    let f = tempfile::tempdir().unwrap();
    let res20 = fetch_in_dirs(multi_rt(&entries, None), d.path(), f.path(), &urls, None).await;
    for (i, u) in urls.iter().enumerate() {
        assert!(
            page_text_for_url(&res20, u).chars().count() > 0,
            "page {i} inline content non-empty"
        );
    }
    assert_inline_budget("n20 huge line after blanks", &res20);
}

#[cfg(unix)]
fn unix_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
fn can_create_file_in(dir: &Path) -> bool {
    let probe = dir.join(format!(".write-probe-{}", unique_tag()));
    match fs::File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn readonly_web_fetch_dir_0555_falls_back_to_temp() {
    use std::os::unix::fs::PermissionsExt;

    for with_valid_gitignore in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let fb = tempfile::tempdir().unwrap();
        let web_dir = dir.path().join(".kiana").join("web-fetch");
        fs::create_dir_all(&web_dir).unwrap();
        if with_valid_gitignore {
            fs::write(web_dir.join(".gitignore"), b"*\n").unwrap();
        }
        fs::set_permissions(&web_dir, fs::Permissions::from_mode(0o555)).unwrap();
        if can_create_file_in(&web_dir) {
            // Running as root / with DAC override: mode bits do not block writes.
            fs::set_permissions(&web_dir, fs::Permissions::from_mode(0o755)).unwrap();
            continue;
        }

        let body = ascii_long_body(7);
        let url = unique_url("readonly-0555");
        let res = fetch_in_dirs(
            fetch_runtime_for(&url, "text/plain", &body),
            dir.path(),
            fb.path(),
            std::slice::from_ref(&url),
            None,
        )
        .await;
        assert_ne!(res.is_error, Some(true));
        let p = &res.details["pages"][0];
        assert_eq!(
            p["savedInWorkspace"],
            json!(false),
            "0555 dir must fall back"
        );
        assert!(p.get("contentPersistenceError").is_none(), "{p}");
        let saved = PathBuf::from(p["savedTextPath"].as_str().unwrap());
        assert!(saved.is_file());
        assert!(saved.starts_with(fs::canonicalize(fb.path()).unwrap().join("kiana-web-fetch")));
        assert!(
            saved
                .parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("s-"),
            "per-session subdir: {saved:?}"
        );
        assert_eq!(
            fs::read_to_string(&saved).unwrap(),
            normalize_text(&redact_secrets(&body).0)
        );
        assert!(
            list_saved_files(&web_dir).is_empty(),
            "nothing saved into read-only dir"
        );

        fs::set_permissions(&web_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(unix_mode(&web_dir), 0o755);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unwritable_gitignore_0444_falls_back_without_touching_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let web_dir = dir.path().join(".kiana").join("web-fetch");
    fs::create_dir_all(&web_dir).unwrap();
    let gi = web_dir.join(".gitignore");
    fs::write(&gi, b"custom-ignore\n").unwrap();
    fs::set_permissions(&gi, fs::Permissions::from_mode(0o444)).unwrap();
    if fs::OpenOptions::new().write(true).open(&gi).is_ok() {
        fs::set_permissions(&gi, fs::Permissions::from_mode(0o644)).unwrap();
        return; // root bypasses 0444
    }

    let body = ascii_long_body(8);
    let url = unique_url("ro-gitignore");
    let res = fetch_in_dirs(
        fetch_runtime_for(&url, "text/plain", &body),
        dir.path(),
        fb.path(),
        std::slice::from_ref(&url),
        None,
    )
    .await;
    assert_ne!(res.is_error, Some(true));
    let p = &res.details["pages"][0];
    assert_eq!(
        p["savedInWorkspace"],
        json!(false),
        "0444 .gitignore must trigger fallback"
    );
    assert_eq!(
        fs::read(&gi).unwrap(),
        b"custom-ignore\n",
        "0444 file unchanged"
    );
    fs::set_permissions(&gi, fs::Permissions::from_mode(0o644)).unwrap();
}

#[tokio::test]
async fn wrong_gitignore_rewritten_and_git_status_stays_clean() {
    let dir = tempfile::tempdir().unwrap();
    let git_ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .arg("init")
        .arg("-q")
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !git_ok {
        return;
    }
    let tracked = dir.path().join("README.md");
    fs::write(&tracked, b"hello\n").unwrap();
    for args in [
        vec!["add", "README.md"],
        vec![
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "init",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(&args)
                .status()
                .unwrap()
                .success()
        );
    }
    let clean_status = std::process::Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap()
        .stdout;
    assert!(clean_status.is_empty());

    let web_dir = dir.path().join(".kiana").join("web-fetch");
    fs::create_dir_all(&web_dir).unwrap();
    let gi = web_dir.join(".gitignore");
    fs::write(&gi, b"only-this/\n").unwrap();

    let entries: Vec<(String, String, &str)> = (0..2)
        .map(|i| {
            (
                unique_url(&format!("gi-rewrite-{i}")),
                ascii_long_body(i),
                "text/plain",
            )
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let fb = tempfile::tempdir().unwrap();
    let res = fetch_in_dirs(multi_rt(&entries, None), dir.path(), fb.path(), &urls, None).await;
    assert_ne!(res.is_error, Some(true));
    assert_eq!(
        fs::read(&gi).unwrap(),
        b"*\n",
        ".gitignore rewritten to exact *\\n"
    );

    let after = std::process::Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap()
        .stdout;
    assert_eq!(
        String::from_utf8_lossy(&after),
        "",
        "git status --porcelain must stay clean"
    );
    for p in res.details["pages"].as_array().unwrap() {
        assert_eq!(p["savedInWorkspace"], json!(true));
        let saved = PathBuf::from(p["savedTextPath"].as_str().unwrap());
        assert!(saved.is_file());
        assert!(saved.starts_with(fs::canonicalize(&web_dir).unwrap()));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn gitignore_symlink_not_followed_and_falls_back() {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("target-ignore");
    fs::write(&target, b"do not touch\n").unwrap();

    let dir = tempfile::tempdir().unwrap();
    let web_dir = dir.path().join(".kiana").join("web-fetch");
    fs::create_dir_all(&web_dir).unwrap();
    std::os::unix::fs::symlink(&target, web_dir.join(".gitignore")).unwrap();

    let fb = tempfile::tempdir().unwrap();
    let body = ascii_long_body(11);
    let url = unique_url("gi-symlink");
    let res = fetch_in_dirs(
        fetch_runtime_for(&url, "text/plain", &body),
        dir.path(),
        fb.path(),
        std::slice::from_ref(&url),
        None,
    )
    .await;
    assert_ne!(res.is_error, Some(true));
    assert_eq!(
        fs::read(&target).unwrap(),
        b"do not touch\n",
        "symlink target untouched"
    );
    assert!(
        fs::symlink_metadata(web_dir.join(".gitignore"))
            .unwrap()
            .file_type()
            .is_symlink(),
        ".gitignore remains a symlink, never replaced by following"
    );
    let p = &res.details["pages"][0];
    assert_eq!(p["savedInWorkspace"], json!(false));
    let saved = PathBuf::from(p["savedTextPath"].as_str().unwrap());
    assert!(saved.starts_with(fs::canonicalize(fb.path()).unwrap()));
    assert!(list_saved_files(&web_dir).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn created_dirs_mode_0700_files_0600_and_existing_kiana_mode_preserved() {
    use std::os::unix::fs::PermissionsExt;

    // Fresh workspace: .kiana created by web_fetch gets 0700 (not umask-dependent 0755).
    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let body = ascii_long_body(12);
    let url = unique_url("modes-fresh");
    let res = fetch_in_dirs(
        fetch_runtime_for(&url, "text/plain", &body),
        dir.path(),
        fb.path(),
        std::slice::from_ref(&url),
        None,
    )
    .await;
    let kiana = dir.path().join(".kiana");
    let web_dir = kiana.join("web-fetch");
    assert_eq!(unix_mode(&kiana), 0o700, ".kiana mode");
    assert_eq!(unix_mode(&web_dir), 0o700, "web-fetch mode");
    let p = &res.details["pages"][0];
    let saved = PathBuf::from(p["savedTextPath"].as_str().unwrap());
    let sess_dir = saved.parent().unwrap();
    assert_eq!(unix_mode(sess_dir), 0o700, "session dir mode");
    assert_eq!(unix_mode(&saved), 0o600, "saved file mode");

    // Pre-existing .kiana with 0750 keeps its mode; web-fetch gets 0700.
    let dir2 = tempfile::tempdir().unwrap();
    let k2 = dir2.path().join(".kiana");
    fs::create_dir(&k2).unwrap();
    fs::set_permissions(&k2, fs::Permissions::from_mode(0o750)).unwrap();
    let url2 = unique_url("modes-existing-kiana");
    let res2 = fetch_in_dirs(
        fetch_runtime_for(&url2, "text/plain", &body),
        dir2.path(),
        fb.path(),
        std::slice::from_ref(&url2),
        None,
    )
    .await;
    assert_eq!(unix_mode(&k2), 0o750, "pre-existing .kiana mode preserved");
    assert_eq!(unix_mode(&k2.join("web-fetch")), 0o700);
    let saved2 = PathBuf::from(res2.details["pages"][0]["savedTextPath"].as_str().unwrap());
    assert_eq!(unix_mode(saved2.parent().unwrap()), 0o700);
    assert_eq!(unix_mode(&saved2), 0o600);

    // Fallback directory modes are 0700 as well.
    let dir3 = tempfile::tempdir().unwrap();
    let outside3 = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside3.path(), dir3.path().join(".kiana")).unwrap();
    let fb3 = tempfile::tempdir().unwrap();
    let url3 = unique_url("modes-fallback");
    let res3 = fetch_in_dirs(
        fetch_runtime_for(&url3, "text/plain", &body),
        dir3.path(),
        fb3.path(),
        std::slice::from_ref(&url3),
        None,
    )
    .await;
    let saved3 = PathBuf::from(res3.details["pages"][0]["savedTextPath"].as_str().unwrap());
    let fb_base = fs::canonicalize(fb3.path())
        .unwrap()
        .join("kiana-web-fetch");
    assert_eq!(unix_mode(&fb_base), 0o700);
    assert_eq!(unix_mode(saved3.parent().unwrap()), 0o700);
    assert_eq!(unix_mode(&saved3), 0o600);
}

#[tokio::test]
async fn redaction_applies_to_inline_saved_totals_and_model_input() {
    let secrets = [
        concat!("AKIA", "1234567890ABCDEF").to_string(),
        concat!("sk-", "1234567890abcdefghij").to_string(),
        concat!("ghp_", "1234567890abcdefghijKL").to_string(),
        concat!("xoxb-", "1234567890abcde").to_string(),
        "password=hunter2secret".to_string(),
        "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9abcdef".to_string(),
        format!("API_TOKEN={}", "supersecretvalue123"),
        "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA7f8gsecretpayloadlines\nanotherlineofkeymaterial\n-----END RSA PRIVATE KEY-----".to_string(),
    ];
    let mut body = String::new();
    for (i, s) in secrets.iter().enumerate() {
        body.push_str(&format!("secret block {i}: {s}\n"));
    }
    for i in 0..900 {
        body.push_str(&format!(
            "Ordinary release text line {i} with padding details\n"
        ));
    }
    let (red, changed) = redact_secrets(&body);
    assert!(changed);
    let expected = normalize_text(&red);

    for n in [1usize, 20] {
        let entries: Vec<(String, String, &str)> = (0..n)
            .map(|i| {
                let b = if i == 0 {
                    body.clone()
                } else {
                    format!("secret leak test\n{body}")
                };
                (unique_url(&format!("redact-{n}-{i}")), b, "text/plain")
            })
            .collect();
        // For n=20 ensure page 0 body is > body_chars (720) so it is persisted.
        assert!(expected.chars().count() > 720);
        let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
        let model = ScriptedExtraction::new(
            (0..n).map(|_| Ok("干净摘要：不包含任何凭据，仅总结发布说明。".to_string())),
        );
        let mut rt = multi_rt(&entries, Some(model.clone()));
        rt.extract_threshold_chars = 0;
        let dir = tempfile::tempdir().unwrap();
        let fb = tempfile::tempdir().unwrap();
        let res = WebFetchExecutor { runtime: rt }
            .fetch_with(
                json!({"urls": urls, "prompt": "总结这些发布说明里有没有凭据泄露"}),
                run_cfg(dir.path(), fb.path()),
                None,
            )
            .await
            .unwrap();
        assert_ne!(res.is_error, Some(true));
        let text = result_text(&res);
        for s in &secrets {
            let raw_line = s.lines().next().unwrap();
            assert!(
                !text.contains(raw_line),
                "inline result leaked secret prefix {raw_line}"
            );
        }
        for line in text.split('\n') {
            assert!(
                !secrets.iter().any(|s| s == &line.trim()),
                "inline line equals secret"
            );
        }

        let first_expected = normalize_text(&redact_secrets(&entries[0].1).0);
        let p0 = res.details["pages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["url"] == json!(urls[0]))
            .unwrap();
        let saved0 = fs::read_to_string(p0["savedTextPath"].as_str().unwrap()).unwrap();
        assert_eq!(saved0, first_expected);
        assert!(saved0.contains("[REDACTED:"));
        assert_eq!(
            p0["totalContentChars"].as_u64().unwrap() as usize,
            first_expected.chars().count()
        );
        assert_eq!(
            p0["totalLines"].as_u64().unwrap() as usize,
            first_expected.split('\n').count()
        );

        // Every saved file on disk is redacted and model input contains no raw secrets.
        for p in res.details["pages"].as_array().unwrap() {
            let saved = fs::read_to_string(p["savedTextPath"].as_str().unwrap()).unwrap();
            assert!(saved.contains("[REDACTED:"), "saved file redacted");
            for s in &secrets {
                for frag in s.lines() {
                    assert!(!saved.contains(frag), "saved file leaked fragment {frag}");
                }
            }
        }
        let calls = model.calls.lock().unwrap();
        assert!(!calls.is_empty());
        for (_, input, _) in calls.iter() {
            assert!(input.contains("[REDACTED:"), "model input redacted");
            for s in &secrets {
                for frag in s.lines() {
                    assert!(!input.contains(frag), "model input leaked fragment {frag}");
                }
            }
        }
    }
}

#[tokio::test]
async fn session_gc_isolated_between_sessions_and_fallback() {
    let cwd = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();

    // Session A saves 5 long pages.
    let entries_a: Vec<(String, String, &str)> = (0..5)
        .map(|i| {
            (
                unique_url(&format!("gc-a-{i}")),
                ascii_long_body(i),
                "text/plain",
            )
        })
        .collect();
    let urls_a: Vec<String> = entries_a.iter().map(|e| e.0.clone()).collect();
    let mut cfg_a = run_cfg(cwd.path(), fb.path());
    cfg_a.session_id = Some("session-a".to_string());
    let res_a = WebFetchExecutor {
        runtime: multi_rt(&entries_a, None),
    }
    .fetch_with(json!({"urls": urls_a}), cfg_a, None)
    .await
    .unwrap();
    let a_files: Vec<(PathBuf, String)> = res_a.details["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let path = PathBuf::from(p["savedTextPath"].as_str().unwrap());
            let content = fs::read_to_string(&path).unwrap();
            (path, content)
        })
        .collect();
    assert_eq!(a_files.len(), 5);
    assert!(
        a_files[0]
            .0
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("session-a")
    );

    // Backdate A's files so GC would evict them first if it scanned them.
    for (p, _) in &a_files {
        let f = fs::OpenOptions::new().write(true).open(p).unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
    }

    // Session B writes 80 files (> 64 cap) in its own session directory.
    for batch in 0..4 {
        let entries_b: Vec<(String, String, &str)> = (0..20)
            .map(|i| {
                (
                    unique_url(&format!("gc-b-{batch}-{i}")),
                    format!("session B batch {batch} page {i}\n{}", "b".repeat(3_000)),
                    "text/plain",
                )
            })
            .collect();
        let urls_b: Vec<String> = entries_b.iter().map(|e| e.0.clone()).collect();
        let mut cfg_b = run_cfg(cwd.path(), fb.path());
        cfg_b.session_id = Some("session-b".to_string());
        let res_b = WebFetchExecutor {
            runtime: multi_rt(&entries_b, None),
        }
        .fetch_with(json!({"urls": urls_b}), cfg_b, None)
        .await
        .unwrap();
        assert_ne!(res_b.is_error, Some(true));
        assert_inline_budget(&format!("session B batch {batch}"), &res_b);
        assert!(result_text(&res_b).contains("Long page:"));
        if batch == 3 {
            let b_dir = PathBuf::from(res_b.details["pages"][0]["savedTextPath"].as_str().unwrap())
                .parent()
                .unwrap()
                .to_path_buf();
            assert_ne!(b_dir, a_files[0].0.parent().unwrap().to_path_buf());
            let b_count = fs::read_dir(&b_dir)
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("web-fetch-"))
                .count();
            assert_eq!(b_count, 64, "session B pruned to its own 64-file cap");
        }
    }

    // A non-compact batch (1-2 pages) still surfaces the GC policy note in its trailer.
    let entries_b_last: Vec<(String, String, &str)> = (0..1)
        .map(|i| {
            (
                unique_url(&format!("gc-b-note-{i}")),
                // 长到放不下，才会存文件并说明清理规则。
                format!("session B note page {i}\n{}", "b".repeat(60_000)),
                "text/plain",
            )
        })
        .collect();
    let urls_b_last: Vec<String> = entries_b_last.iter().map(|e| e.0.clone()).collect();
    let mut cfg_b_note = run_cfg(cwd.path(), fb.path());
    cfg_b_note.session_id = Some("session-b".to_string());
    let res_b_note = WebFetchExecutor {
        runtime: multi_rt(&entries_b_last, None),
    }
    .fetch_with(json!({"urls": urls_b_last}), cfg_b_note, None)
    .await
    .unwrap();
    assert_ne!(res_b_note.is_error, Some(true));
    assert_inline_budget("session B GC note batch", &res_b_note);
    assert!(
        result_text(&res_b_note).contains("64 files")
            && result_text(&res_b_note).contains("256 MiB")
    );

    for (p, content) in &a_files {
        assert!(
            p.exists(),
            "session B must not delete session A's file {p:?}"
        );
        assert_eq!(&fs::read_to_string(p).unwrap(), content);
    }

    // Fallback directory isolation: sessions share <fb>/kiana-web-fetch but not subdirs.
    #[cfg(unix)]
    {
        let sym_cwd = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), sym_cwd.path().join(".kiana")).unwrap();
        let fb_shared = tempfile::tempdir().unwrap();

        for (tag, batch_count) in [("fb-sess-a", 1usize), ("fb-sess-b", 4usize)] {
            for b in 0..batch_count {
                // 页数少的那次要用长页，放不下才会存文件。
                let (count, size) = if tag == "fb-sess-a" {
                    (5, 60_000)
                } else {
                    (20, 3_000)
                };
                let entries: Vec<(String, String, &str)> = (0..count)
                    .map(|i| {
                        (
                            unique_url(&format!("{tag}-{b}-{i}")),
                            format!("fallback session {tag} page {i}\n{}", "c".repeat(size)),
                            "text/plain",
                        )
                    })
                    .collect();
                let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
                let mut cfg = run_cfg(sym_cwd.path(), fb_shared.path());
                cfg.session_id = Some(tag.to_string());
                let res = WebFetchExecutor {
                    runtime: multi_rt(&entries, None),
                }
                .fetch_with(json!({"urls": urls}), cfg, None)
                .await
                .unwrap();
                for p in res.details["pages"].as_array().unwrap() {
                    assert_eq!(p["savedInWorkspace"], json!(false));
                }
            }
        }
        let a_sess_dir = fs::canonicalize(fb_shared.path())
            .unwrap()
            .join("kiana-web-fetch")
            .join("s-fb-sess-a");
        let b_sess_dir = fs::canonicalize(fb_shared.path())
            .unwrap()
            .join("kiana-web-fetch")
            .join("s-fb-sess-b");
        assert_eq!(
            list_saved_files(&a_sess_dir).len(),
            5,
            "fallback session A files survive B"
        );
        assert_eq!(
            list_saved_files(&b_sess_dir).len(),
            64,
            "fallback session B capped at 64"
        );
    }
}

#[tokio::test]
async fn script_shell_phrases_html_only_and_never_extraction_candidates() {
    let phrases = [
        "Please enable JavaScript in your browser to view this page.",
        "We're sorry but my-app doesn't work properly without JavaScript enabled. Please enable it to continue.",
        "Please enable JavaScript to continue using our site.",
        "JavaScript is disabled. Please enable JavaScript to view this page.",
        "您的浏览器未启用 JavaScript，请开启后重试",
    ];
    for phrase in phrases {
        for wrap in ["p", "noscript"] {
            let html = format!("<{wrap}>{phrase}</{wrap}>");
            let url = unique_url("js-shell");
            let model = ScriptedExtraction::new(vec![Ok("不应该抽取".to_string())]);
            let mut rt = WebToolRuntime {
                transport: crate::web::test_support::ScriptedTransport::new(vec![Ok(
                    response_for(&url, "text/html", &html),
                )]),
                extraction: Some(model.clone()),
                extract_threshold_chars: 0,
                ..WebToolRuntime::default()
            };
            rt.extraction_timeout = Duration::from_secs(5);
            let res = run_fetch_in(
                rt,
                tempfile::tempdir().unwrap().path(),
                json!({"url": url, "prompt": "这个页面讲了什么"}),
            )
            .await;
            assert_eq!(
                page_field_for_url(&res, &url, "bodyStatus"),
                json!("scriptShell"),
                "phrase {phrase:?} wrapped in <{wrap}> must be scriptShell"
            );
            assert_eq!(
                res.is_error,
                Some(true),
                "single shell page is is_error=true"
            );
            assert!(result_text(&res).contains("没拿到正文"));
            assert_eq!(
                page_field_for_url(&res, &url, "extractionApplied"),
                json!(false)
            );
            assert!(page_field_for_url(&res, &url, "savedTextPath").is_null());
            assert!(
                model.calls.lock().unwrap().is_empty(),
                "model never called for shell"
            );

            // Same string with text/plain content type is NOT scriptShell.
            let plain_url = unique_url("js-shell-plain");
            let plain = fetch_in_dirs(
                fetch_runtime_for(&plain_url, "text/plain", phrase),
                tempfile::tempdir().unwrap().path(),
                tempfile::tempdir().unwrap().path(),
                std::slice::from_ref(&plain_url),
                None,
            )
            .await;
            assert_eq!(
                page_field_for_url(&plain, &plain_url, "bodyStatus"),
                json!("full"),
                "text/plain must not be scriptShell"
            );
            assert_ne!(plain.is_error, Some(true));
        }
    }

    // Adversarial non-shells: bare phrase, >400-char tutorial, non-HTML-like article.
    let long_article = format!(
        "<article>{}</article>",
        format!(
            "JavaScript 不可用时的降级方案以及历史演进 {} please enable javascript {}",
            "详细论述".repeat(80),
            "backend rendering techniques and progressive enhancement ".repeat(10)
        )
    );
    for (ct, html) in [
        ("text/html", "<p>JavaScript is disabled</p>".to_string()),
        (
            "text/html",
            "<p>javascript 不可用时的降级方案介绍文章</p>".to_string(),
        ),
        ("text/html", long_article),
    ] {
        let url = unique_url("not-shell");
        let res = fetch_in_dirs(
            fetch_runtime_for(&url, ct, &html),
            tempfile::tempdir().unwrap().path(),
            tempfile::tempdir().unwrap().path(),
            std::slice::from_ref(&url),
            None,
        )
        .await;
        assert_eq!(
            page_field_for_url(&res, &url, "bodyStatus"),
            json!("full"),
            "non-shell must be full: {html:.120}"
        );
        assert_ne!(res.is_error, Some(true));
    }

    // Mixed shell + normal readable page -> is_error != true.
    let u_shell = unique_url("mix-shell");
    let u_ok = unique_url("mix-ok");
    let entries = [
        (
            u_shell.clone(),
            "<p>Please enable JavaScript to view this page.</p>".to_string(),
            "text/html",
        ),
        (
            u_ok.clone(),
            "正常正文内容 readable content".to_string(),
            "text/html",
        ),
    ];
    let d = tempfile::tempdir().unwrap();
    let f = tempfile::tempdir().unwrap();
    let mixed = fetch_in_dirs(
        multi_rt(&entries, None),
        d.path(),
        f.path(),
        &[u_shell.clone(), u_ok.clone()],
        None,
    )
    .await;
    assert_ne!(
        mixed.is_error,
        Some(true),
        "one shell + one ok page is not error"
    );
    assert_eq!(
        page_field_for_url(&mixed, &u_shell, "bodyStatus"),
        json!("scriptShell")
    );
    assert_eq!(
        page_field_for_url(&mixed, &u_ok, "bodyStatus"),
        json!("full")
    );

    // All shell pages (2 URLs) -> is_error == true.
    let s1 = unique_url("shell-1");
    let s2 = unique_url("shell-2");
    let shells = [
        (
            s1.clone(),
            "<p>请开启 JavaScript</p>".to_string(),
            "text/html",
        ),
        (
            s2.clone(),
            "<p>enable javascript and cookies to continue</p>".to_string(),
            "text/html",
        ),
    ];
    let d2 = tempfile::tempdir().unwrap();
    let f2 = tempfile::tempdir().unwrap();
    let all_shell = fetch_in_dirs(
        multi_rt(&shells, None),
        d2.path(),
        f2.path(),
        &[s1, s2],
        None,
    )
    .await;
    assert_eq!(all_shell.is_error, Some(true));
    assert!(result_text(&all_shell).contains("没拿到正文"));

    // Empty body alone -> empty status, 没拿到正文, is_error == true.
    let u_empty = unique_url("empty-page");
    let d3 = tempfile::tempdir().unwrap();
    let f3 = tempfile::tempdir().unwrap();
    let empty_res = fetch_in_dirs(
        fetch_runtime_for(&u_empty, "text/plain", "   \n  "),
        d3.path(),
        f3.path(),
        std::slice::from_ref(&u_empty),
        Some("anything"),
    )
    .await;
    assert_eq!(
        page_field_for_url(&empty_res, &u_empty, "bodyStatus"),
        json!("empty")
    );
    assert_eq!(empty_res.is_error, Some(true));
    assert!(result_text(&empty_res).contains("没拿到正文"));
}

#[tokio::test]
async fn cross_host_redirect_contract_and_blocked_targets() {
    use crate::web::test_support::{ScriptedTransport, redirect};

    // (a) Cross-host redirect stops at hop 1, checks target, not counted as non-body.
    let from = unique_url("redir-from");
    let target = format!("https://93.184.216.35/r-target-{}", unique_tag());
    let transport = ScriptedTransport::new(vec![Ok(redirect(&from, 302, &target))]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let model = ScriptedExtraction::new(vec![Ok("不应抽取".to_string())]);
    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let res = WebFetchExecutor {
        runtime: WebToolRuntime {
            transport: transport.clone(),
            extraction: Some(model.clone()),
            extract_threshold_chars: 0,
            redirect_url_check: Some(Arc::new(move |u: &url::Url| {
                seen_cb.lock().unwrap().push(u.to_string());
                Ok(())
            })),
            ..WebToolRuntime::default()
        },
    }
    .fetch_with(
        json!({"url": from, "prompt": "target body summary"}),
        run_cfg(dir.path(), fb.path()),
        None,
    )
    .await
    .unwrap();
    assert_ne!(res.is_error, Some(true), "redirect page is not non-body");
    let p = &res.details["pages"][0];
    assert_eq!(p["bodyStatus"], json!("redirect"));
    assert_eq!(p["status"], json!(302));
    assert_eq!(p["url"], json!(from));
    assert_eq!(p["extractionApplied"], json!(false));
    let content = p["content"].as_str().unwrap();
    assert!(content.contains("REDIRECT DETECTED:") && content.contains(&target));
    assert!(result_text(&res).contains("[Cross-host redirect not followed]"));
    assert!(result_text(&res).contains(&target));
    assert!(!result_text(&res).contains("没拿到正文"));
    assert_eq!(
        *seen.lock().unwrap(),
        vec![target.clone()],
        "redirect_url_check called with target"
    );
    assert_eq!(transport.requests().len(), 1, "target never fetched");
    assert!(
        model.calls.lock().unwrap().is_empty(),
        "redirect never sent to extraction model"
    );

    // (b1) redirect_url_check rejects target -> per-URL FetchFailure, is_error=true.
    let from_b = unique_url("redir-blocked-by-cb");
    let target_b = format!("https://93.184.216.35/blocked-{}", unique_tag());
    let transport_b = ScriptedTransport::new(vec![Ok(redirect(&from_b, 302, &target_b))]);
    let d = tempfile::tempdir().unwrap();
    let f = tempfile::tempdir().unwrap();
    let res_b = WebFetchExecutor {
        runtime: WebToolRuntime {
            transport: transport_b,
            redirect_url_check: Some(Arc::new(|_u: &url::Url| {
                Err("blocked by test policy".to_string())
            })),
            ..WebToolRuntime::default()
        },
    }
    .fetch_with(json!({"url": from_b}), run_cfg(d.path(), f.path()), None)
    .await
    .unwrap();
    assert_eq!(res_b.is_error, Some(true));
    assert_eq!(res_b.details["pages"].as_array().unwrap().len(), 0);
    let failures = res_b.details["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 1);
    assert!(
        failures[0]["reason"]
            .as_str()
            .unwrap()
            .contains("blocked by test policy"),
        "failure reason contains policy error: {failures:?}"
    );
    assert!(result_text(&res_b).contains("(failed)"));
    assert_inline_budget("blocked redirect failure", &res_b);

    // (b2) Cross-host redirect to loopback target fails validate_url offline.
    let from_loop = unique_url("redir-loopback");
    let transport_loop = ScriptedTransport::new(vec![Ok(redirect(
        &from_loop,
        302,
        "https://127.0.0.1/secret",
    ))]);
    let d2 = tempfile::tempdir().unwrap();
    let f2 = tempfile::tempdir().unwrap();
    let res_loop = WebFetchExecutor {
        runtime: WebToolRuntime {
            transport: transport_loop,
            ..WebToolRuntime::default()
        },
    }
    .fetch_with(
        json!({"url": from_loop}),
        run_cfg(d2.path(), f2.path()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(res_loop.is_error, Some(true));
    assert_eq!(res_loop.details["failures"].as_array().unwrap().len(), 1);
    assert!(result_text(&res_loop).contains("(failed)"));

    // (c) Same-host 301 with relative location followed; 2 network hops.
    let same_from = unique_url("same-301-from");
    let same_to = format!("https://93.184.216.34/same-301-to-{}", unique_tag());
    let rel_loc = same_to
        .strip_prefix("https://93.184.216.34")
        .unwrap()
        .to_string();
    let transport_c = ScriptedTransport::new(vec![
        Ok(redirect(&same_from, 301, &rel_loc)),
        Ok(response_for(
            &same_to,
            "text/plain",
            "final body after same-host redirect",
        )),
    ]);
    let d3 = tempfile::tempdir().unwrap();
    let f3 = tempfile::tempdir().unwrap();
    let res_c = WebFetchExecutor {
        runtime: WebToolRuntime {
            transport: transport_c.clone(),
            ..WebToolRuntime::default()
        },
    }
    .fetch_with(
        json!({"url": same_from}),
        run_cfg(d3.path(), f3.path()),
        None,
    )
    .await
    .unwrap();
    assert_ne!(res_c.is_error, Some(true));
    assert_eq!(
        page_field_for_url(&res_c, &same_from, "bodyStatus"),
        json!("full")
    );
    assert_eq!(
        page_text_for_url(&res_c, &same_from),
        "final body after same-host redirect"
    );
    assert_eq!(transport_c.requests().len(), 2, "same-host hop followed");

    // (d) Mixed scriptShell + redirect -> is_error != true.
    let sh_url = unique_url("mix-sh-redir");
    let red_from = unique_url("mix-redir-redir");
    let red_target = format!("https://93.184.216.35/target-{}", unique_tag());
    let transport_d = ScriptedTransport::new(vec![
        Ok(response_for(
            &sh_url,
            "text/html",
            "<p>JavaScript is required</p>",
        )),
        Ok(redirect(&red_from, 307, &red_target)),
    ]);
    let d4 = tempfile::tempdir().unwrap();
    let f4 = tempfile::tempdir().unwrap();
    let res_d = WebFetchExecutor {
        runtime: WebToolRuntime {
            transport: transport_d,
            ..WebToolRuntime::default()
        },
    }
    .fetch_with(
        json!({"urls": [sh_url, red_from]}),
        run_cfg(d4.path(), f4.path()),
        None,
    )
    .await
    .unwrap();
    assert_ne!(
        res_d.is_error,
        Some(true),
        "redirect + scriptShell is not all non-body"
    );
    assert_eq!(
        page_field_for_url(&res_d, &red_from, "bodyStatus"),
        json!("redirect")
    );
}

#[test]
fn prompt_note_from_branches_and_matched_but_limited_rendering() {
    assert_eq!(fit_prefix("汉字测试abc", 2, 10), "汉字");
    assert_eq!(fit_prefix("abcdef", 3, 10), "abc");
    // One CJK character costs 4 quarter-token units (1 token) and 1 char, so it
    // fits a 1-token budget; zero budget fits nothing.
    assert_eq!(fit_prefix("汉字", 2, 1), "汉");
    assert_eq!(fit_prefix("汉字", 2, 0), "");
    let mk_rel = |has_terms: bool, matched: bool| RelevanceResult {
        windows: Vec::new(),
        rendered: String::new(),
        matched,
        has_terms,
        suggested_grep: Some("1.80".to_string()),
    };
    assert_eq!(
        prompt_note_from(false, false, Some(&mk_rel(true, true))),
        PromptNote::None
    );
    assert_eq!(
        prompt_note_from(true, true, Some(&mk_rel(true, true))),
        PromptNote::None
    );
    assert_eq!(
        prompt_note_from(true, false, Some(&mk_rel(false, false))),
        PromptNote::None
    );
    assert_eq!(
        prompt_note_from(true, false, Some(&mk_rel(true, false))),
        PromptNote::NoMatch
    );
    // matched=true with empty windows must NEVER be NoMatch.
    assert_eq!(
        prompt_note_from(true, false, Some(&mk_rel(true, true))),
        PromptNote::MatchedButLimited(Some("1.80".to_string()))
    );
    assert_eq!(prompt_note_from(true, false, None), PromptNote::None);
}

#[tokio::test]
async fn build_fallback_inline_matched_but_zero_windows_not_reported_as_no_match() {
    let mut body = String::new();
    for i in 0..30 {
        body.push_str(&format!("filler line {i} without terms\n"));
    }
    body.push_str("anchorlinezxy here with matching keyword\n");
    for i in 30..60 {
        body.push_str(&format!("filler line {i} trailing\n"));
    }
    let normalized = normalize_text(&body);
    let lines: Vec<&str> = normalized.split('\n').collect();

    // Compute budget so opening fits small and remaining excerpt budget cannot fit header+anchor.
    let base = PageBudget::for_batch(1);
    let probe_open = opening_slice(&lines, base.opening_chars, base.opening_tokens);
    let open_chars = probe_open.text.chars().count();
    let open_tokens = estimate_plain_text_tokens(&probe_open.text);
    // rel_chars = min(content_chars - open_chars - 4, excerpt_chars - 4) = 20
    // rel_tokens = min(content_tokens - open_tokens - 3, excerpt_tokens - 8) = 20
    let budget = PageBudget {
        body_chars: 100,
        body_tokens: 30,
        content_chars: open_chars + 4 + 20,
        content_tokens: open_tokens + 3 + 20,
        excerpt_chars: 24,
        excerpt_tokens: 28,
        ..base
    };
    for saved in [None, Some("/tmp/fake-saved-for-unit-test.md")] {
        let mut d = WebFetchPageDetails {
            page: FetchedPage {
                url: "https://example.com/x".into(),
                final_url: "https://example.com/x".into(),
                status: 200,
                content_type: "text/plain".into(),
                content: normalized.clone(),
                truncated: false,
                bytes: normalized.len(),
                mime_type: None,
                binary_bytes: None,
            },
            extraction_applied: false,
            body_status: "truncated",
            total_content_chars: normalized.chars().count(),
            total_lines: lines.len(),
            saved_text_path: saved.map(str::to_string),
            saved_in_workspace: saved.map(|_| true),
            content_persistence_error: if saved.is_none() {
                Some("persist failed".to_string())
            } else {
                None
            },
            extraction_diagnostic: None,
            saved_path: None,
            binary_persistence_error: None,
            excerpt_prefix_len: 0,
            trailer: String::new(),
        };
        let dir = tempfile::tempdir().unwrap();
        let fb = tempfile::tempdir().unwrap();
        let cfg = run_cfg(dir.path(), fb.path());
        let registry = Arc::new(Mutex::new(Vec::new()));
        let ctx = PageRunContext {
            prompt: Some("anchorlinezxy"),
            budget: &budget,
            cfg: &cfg,
            compact_trailer: false,
            extraction_deadline: tokio::time::Instant::now() + Duration::from_secs(60),
            page_index: 0,
            registry: &registry,
            signal: None,
        };
        WebFetchExecutor {
            runtime: WebToolRuntime::default(),
        }
        .build_fallback_inline(&mut d, &normalized, &lines, &ctx);
        assert_eq!(
            d.body_status, "truncated",
            "windows empty keeps truncated status"
        );
        assert!(
            d.trailer.contains("Prompt keywords matched"),
            "trailer: {}",
            d.trailer
        );
        assert!(
            !d.trailer.contains("No keyword match"),
            "must not claim NoMatch: {}",
            d.trailer
        );
        if saved.is_none() {
            assert!(!d.trailer.contains("read(path=") && !d.trailer.contains("grep(path="));
        } else {
            assert!(d.trailer.contains("grep(path="));
        }
    }
}

fn expected_relevant_rendered(lines: &[&str], windows: &[(usize, usize)], compact: bool) -> String {
    windows
        .iter()
        .map(|&(start, end)| {
            let body = lines[start - 1..=end - 1]
                .iter()
                .copied()
                .collect::<Vec<_>>()
                .join("\n");
            let mut header = format!("[Relevant excerpt: lines {start}-{end} of {}]", lines.len());
            if !compact
                && let Some(heading) = lines[..start]
                    .iter()
                    .rev()
                    .find(|line| line.trim_start().starts_with('#'))
            {
                let h: String = heading.chars().take(40).collect();
                header.push_str(&format!(" (section: {h})"));
            }
            format!("{header}\n{body}")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[test]
fn relevance_heading_context_matches_prefix_scan_and_compact_omits_sections() {
    let long_heading = "## A very long heading title that exceeds forty characters for truncation";
    let lines = [
        "intro before any heading",
        "quantumsuperposition hit one",
        "filler a",
        "filler b",
        "# Overview",
        "c",
        "d",
        "e",
        "quantumsuperposition hit two",
        "f",
        "g",
        "## Details",
        "h",
        "i",
        "j",
        "k",
        "quantumsuperposition hit three",
        "l",
        "m",
        "### Deep",
        "n",
        "o",
        "p",
        "q",
        "quantumsuperposition hit four",
        "r",
        "s",
        long_heading,
        "t",
        "u",
        "v",
        "w",
        "quantumsuperposition hit five",
    ];
    let full_windows = vec![(1, 4), (7, 11), (15, 19), (23, 27), (31, 33)];
    let tight_windows = vec![(2, 4), (7, 11), (15, 19), (23, 27), (31, 33)];
    let cases: [(usize, u64, bool, &[(usize, usize)]); 4] = [
        (13_918, 3_448, false, full_windows.as_slice()),
        (1_000, 300, true, full_windows.as_slice()),
        (430, 106, true, tight_windows.as_slice()),
        (1_600, 400, false, full_windows.as_slice()),
    ];
    for (max_chars, max_tokens, compact, expected_windows) in cases {
        let r = relevant_excerpts(&lines, "quantumsuperposition", max_chars, max_tokens);
        assert!(r.has_terms && r.matched);
        assert_eq!(
            r.windows.as_slice(),
            expected_windows,
            "windows for {max_chars}/{max_tokens}"
        );
        assert!(r.rendered.chars().count() <= max_chars);
        assert!(estimate_plain_text_tokens(&r.rendered) <= max_tokens);
        assert_eq!(
            r.rendered,
            expected_relevant_rendered(&lines, expected_windows, compact),
            "rendered for {max_chars}/{max_tokens}"
        );
        let sections = r.rendered.matches(" (section: ").count();
        if compact {
            assert_eq!(
                sections, 0,
                "compact {max_chars}/{max_tokens} omits sections"
            );
        } else {
            assert_eq!(sections, 4, "non-compact {max_chars}/{max_tokens} sections");
        }
    }
    let full = relevant_excerpts(&lines, "quantumsuperposition", 13_918, 3_448);
    for heading in [
        "(section: # Overview)",
        "(section: ## Details)",
        "(section: ### Deep)",
    ] {
        assert!(
            full.rendered.contains(heading),
            "missing {heading}: {}",
            full.rendered
        );
    }
    assert!(
        full.rendered
            .contains("(section: ## A very long heading title that")
    );
    assert!(!full.rendered.contains(long_heading));
    let compact = relevant_excerpts(&lines, "quantumsuperposition", 1_000, 300);
    assert!(!compact.rendered.contains("(section:"));
}

#[test]
fn relevance_heading_context_is_attached_when_anchor_is_heading() {
    let lines = [
        "# quantumsuperposition heading",
        "filler line",
        "filler two",
    ];
    let r = relevant_excerpts(&lines, "quantumsuperposition", 13_918, 3_448);
    assert!(r.has_terms && r.matched);
    assert_eq!(r.windows, vec![(1, 3)]);
    assert_eq!(
        r.rendered,
        "[Relevant excerpt: lines 1-3 of 3] (section: # quantumsuperposition heading)\n# quantumsuperposition heading\nfiller line\nfiller two"
    );
    assert_eq!(
        r.rendered,
        expected_relevant_rendered(&lines, &[(1, 3)], false)
    );
}

#[test]
fn relevance_headingless_trailing_hits_scale_without_quadratic_scan() {
    let mut owned: Vec<String> = vec![String::new(); 150_000];
    for i in 0..200 {
        owned.push(format!("quantumsuperposition trailing hit {i}"));
    }
    let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
    let r = relevant_excerpts(&lines, "quantumsuperposition", 13_918, 3_448);
    assert!(r.has_terms && r.matched);
    let expected_windows = [
        (149_999usize, 150_183),
        (150_184, 150_194),
        (150_195, 150_200),
    ];
    assert_eq!(r.windows.as_slice(), &expected_windows[..]);
    assert!(r.rendered.chars().count() <= 13_918);
    assert!(estimate_plain_text_tokens(&r.rendered) <= 3_448);
    assert!(!r.rendered.contains("(section:"));
    assert!(r.rendered.starts_with(
        "[Relevant excerpt: lines 149999-150183 of 150200]\n\n\nquantumsuperposition trailing hit 0\n"
    ));
    for &(s, e) in &expected_windows {
        let slice = &lines[s - 1..=e - 1];
        assert!(slice.iter().any(|l| l.contains("quantumsuperposition")));
        assert!(s >= 149_999);
    }
    assert_eq!(
        r.rendered,
        expected_relevant_rendered(&lines, &expected_windows[..], false)
    );
}

#[tokio::test]
async fn relevance_anchored_windows_and_long_first_context_20_urls() {
    // #9: window ranges never start with long context-only line when context wouldn't fit alone.
    let long_first = "普通散文行没有关键词只有叙述".repeat(8); // ~104 CJK chars
    let mut ls = vec![long_first.as_str(), "另一行普通上下文说明"];
    ls.push("quantumsuperposition breakthrough observed in lab 42");
    for _ in 0..30 {
        ls.push("trailing filler notes without the keyword");
    }
    for (mc, mt) in [(196usize, 32u64), (200, 45), (430, 106), (13_918, 3_448)] {
        let r = relevant_excerpts(&ls, "quantumsuperposition", mc, mt);
        assert!(r.has_terms && r.matched);
        assert!(
            r.rendered.chars().count() <= mc && estimate_plain_text_tokens(&r.rendered) <= mt,
            "relevance rendered must fit budgets mc={mc} mt={mt}"
        );
        if mc >= 200 {
            assert!(
                !r.windows.is_empty(),
                "windows non-empty when budget can hold anchor"
            );
        }
        for (s, e) in &r.windows {
            assert!(*s >= 1 && *s <= *e && *e <= ls.len());
            let slice = &ls[*s - 1..=*e];
            assert!(
                slice.iter().any(|l| l.contains("quantumsuperposition")),
                "every window must contain a matching keyword line (got {s}..={e} of {mc}/{mt}): {slice:?}"
            );
        }
    }

    // Real 20-URL fetch: page line 0 long context + line 2 keyword -> no false "No keyword match".
    let entries: Vec<(String, String, &str)> = (0..20)
        .map(|i| {
            let mut b = format!("{long_first}\n第二行普通上下文 {i}\n");
            b.push_str(&format!("quantumsuperposition observed at sample {i}\n"));
            for k in 0..40 {
                b.push_str(&format!("后续普通填充行 {k} 没有检索词\n"));
            }
            (unique_url(&format!("anchor20-{i}")), b, "text/plain")
        })
        .collect();
    let urls: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let res = fetch_in_dirs(
        multi_rt(&entries, None),
        dir.path(),
        fb.path(),
        &urls,
        Some("quantumsuperposition"),
    )
    .await;
    assert!(
        !result_text(&res).contains("[No keyword match for prompt]"),
        "matched keywords must not report No keyword match"
    );
    assert_inline_budget("20 url anchor keyword", &res);
}

#[tokio::test]
async fn relevance_cjk_stopword_only_prompts_behave_like_no_prompt() {
    let stopword_prompts = [
        "什么",
        "怎么",
        "是什么",
        "请问",
        "这个网页介绍了什么",
        "这个页面讲了什么",
        "这里说了什么",
    ];
    let mut body = String::new();
    for i in 0..900 {
        body.push_str(&format!(
            "这是第{i}段内容，介绍了这个系统的主要设计和实现细节。\n"
        ));
    }
    let normalized = normalize_text(&body);
    let lines: Vec<&str> = normalized.split('\n').collect();
    for p in stopword_prompts {
        let r = relevant_excerpts(&lines, p, 13_918, 3_448);
        assert!(!r.has_terms, "prompt {p:?} must have zero search terms");
    }

    let url = unique_url("stopword-page");
    let dir = tempfile::tempdir().unwrap();
    let fb = tempfile::tempdir().unwrap();
    let base = fetch_in_dirs(
        fetch_runtime_for(&url, "text/plain", &body),
        dir.path(),
        fb.path(),
        std::slice::from_ref(&url),
        None,
    )
    .await;
    for p in stopword_prompts {
        // Fresh transport per call so cache does not return a shared Arc mutation; fetch clones so reuse is fine too.
        let res = fetch_in_dirs(
            fetch_runtime_for(&url, "text/plain", &body),
            dir.path(),
            fb.path(),
            std::slice::from_ref(&url),
            Some(p),
        )
        .await;
        assert_eq!(
            page_field_for_url(&res, &url, "bodyStatus"),
            json!("truncated"),
            "prompt {p}"
        );
        assert_eq!(
            page_text_for_url(&res, &url),
            page_text_for_url(&base, &url),
            "prompt {p}"
        );
        let prefix_500: String = normalize_text(&body).chars().take(500).collect();
        assert!(result_text(&res).contains(&prefix_500));
        assert!(
            !result_text(&res).contains("[No keyword match"),
            "prompt {p}"
        );
        assert!(
            !result_text(&res).contains("Prompt keywords matched"),
            "prompt {p}"
        );
        assert!(
            !result_text(&res).contains("Keywords matched"),
            "prompt {p}"
        );
        assert!(
            !result_text(&res).contains("[Relevant excerpt:"),
            "prompt {p}"
        );
    }

    // Mixed prompt with real terms still matches.
    let mixed = relevant_excerpts(&lines, "1.80 有什么修复", 13_918, 3_448);
    assert!(mixed.has_terms, "1.80 and 修复 remain as search terms");
    assert_eq!(mixed.suggested_grep.as_deref(), Some("1.80"));

    let mut rbody = String::new();
    for i in 0..600 {
        rbody.push_str(&format!("普通行 {i} 没有版本号\n"));
    }
    rbody.push_str("1.80 修复了启动崩溃问题 FIX180SENTINEL\n");
    let rl: Vec<&str> = rbody.split('\n').collect();
    let mr = relevant_excerpts(&rl, "1.80 有什么修复", 13_918, 3_448);
    assert!(mr.matched && !mr.windows.is_empty());
    assert!(mr.rendered.contains("FIX180SENTINEL"));
}

#[test]
fn relevance_180_index_block_does_not_crowd_out_answer() {
    let mut lines_owned: Vec<String> = Vec::new();
    // 160-line version index block mentioning 1.80 once per line (weight 5 each).
    for i in 0..160 {
        lines_owned.push(format!(
            "1.80 release index entry {i:03} archive link reference"
        ));
    }
    // Non-matching gap so candidates do not merge (need > 4 lines apart: ranges [-2..+2] merge when s <= last_e + 2).
    for i in 0..30 {
        lines_owned.push(format!("分隔说明文字普通段落第 {i} 行，不包含检索词。"));
    }
    let answer_start = lines_owned.len();
    lines_owned.push("修复汇总章节开始".to_string());
    lines_owned.push("在 1.80 中修复了启动问题 RELEASE_180_FIX_SENTINEL 并优化性能".to_string());
    lines_owned.push("1.80 修复 稳定性改进与回滚保护细节".to_string());
    lines_owned.push("1.80 修复 内存占用优化与测试覆盖".to_string());
    for i in 0..20 {
        lines_owned.push(format!("后续说明段落 {i} 普通收尾。"));
    }
    let lines: Vec<&str> = lines_owned.iter().map(String::as_str).collect();

    for (mc, mt) in [(13_918usize, 3_448u64), (6_000, 1_500)] {
        let r = relevant_excerpts(&lines, "1.80 有什么修复", mc, mt);
        assert!(!r.windows.is_empty());
        assert!(
            r.rendered.contains("RELEASE_180_FIX_SENTINEL"),
            "answer window must be selected (budget {mc}/{mt}):\n{}",
            r.rendered
        );
        // Answer anchor line (1-based answer_start + 2) is inside at least one window.
        let anchor_line = answer_start + 2;
        assert!(
            r.windows
                .iter()
                .any(|(s, e)| *s <= anchor_line && anchor_line <= *e),
            "answer line {anchor_line} covered by windows {:?}",
            r.windows
        );
    }
}

#[test]
fn relevance_post_table_answer_selected_in_second_pass() {
    let mut lines_owned: Vec<String> = Vec::new();
    for i in 0..20 {
        lines_owned.push(format!("filler line {i} unrelated text"));
    }
    let l = lines_owned.len(); // 0-based anchor index = 20
    lines_owned.push("1.80 release anchor primary heading".to_string()); // score 5 (1.80)
    lines_owned.push("表".repeat(2_000)); // huge 2,000-CJK table line, 0 score, 6,000 bytes
    lines_owned.push("table note line without terms".to_string());
    lines_owned.push("another plain row note".to_string());
    lines_owned.push("修复 ANSWER_AFTER_TABLE_SENTINEL 解决方案".to_string()); // score 3 (修复), 0-based index L+4 = 24
    lines_owned.push("following paragraph context line".to_string());
    for i in 0..10 {
        lines_owned.push(format!("tail filler {i} ordinary text"));
    }
    let lines: Vec<&str> = lines_owned.iter().map(String::as_str).collect();

    let r = relevant_excerpts(&lines, "1.80 修复", 3_000, 1_200);
    assert!(r.has_terms && r.matched);
    assert_eq!(
        r.windows.len(),
        2,
        "two non-overlapping windows: {:?}",
        r.windows
    );
    assert!(
        r.rendered.contains("ANSWER_AFTER_TABLE_SENTINEL"),
        "second pass must pick answer after huge table line:\n{}",
        r.rendered
    );
    let target_1based = l + 5; // l+4 zero-based -> +1
    assert!(
        r.windows
            .iter()
            .any(|(s, e)| *s <= target_1based && target_1based <= *e),
        "answer line {target_1based} inside windows {:?}",
        r.windows
    );
    assert!(r.rendered.chars().count() <= 3_000);
    assert!(estimate_plain_text_tokens(&r.rendered) <= 1_200);
}

#[test]
fn relevance_windows_sorted_non_overlapping_and_budget_fitting() {
    let mut lines_owned = Vec::new();
    for i in 0..230 {
        if i == 10 {
            lines_owned.push("early quantum alpha".to_string()); // weight 3, lower score
        } else if i == 190 {
            lines_owned.push("1.80 quantum beta later".to_string()); // prompt "quantum" matches: weight 3
        } else {
            lines_owned.push(format!("short line {i:03}"));
        }
    }
    let lines: Vec<&str> = lines_owned.iter().map(String::as_str).collect();

    // Two separated hits fit in generous budget: both windows emitted, sorted, non-overlapping.
    let r = relevant_excerpts(&lines, "quantum", 1_200, 300);
    assert_eq!(
        r.windows.len(),
        2,
        "both separated hits emitted: {:?}",
        r.windows
    );
    assert!(r.windows[0].0 <= 11 && r.windows[0].1 >= 11);
    assert!(r.windows[1].0 <= 191 && r.windows[1].1 >= 191);
    assert!(
        r.rendered.contains("early quantum alpha")
            && r.rendered.contains("1.80 quantum beta later")
    );

    // Budget fits only one block: higher-score later window (line 191) survives trimming.
    let one = relevant_excerpts(&lines, "quantum", 90, 28);
    assert!(
        !one.windows.is_empty(),
        "fitting anchor window retained: {:?}",
        one.windows
    );
    assert_eq!(one.windows.len(), 1);
    assert!(
        one.windows[0].0 <= 191 && 191 <= one.windows[0].1,
        "highest-score window (later line) kept instead of earlier lower-score: {:?}",
        one.windows
    );

    // Matrix of tight budgets: never exceed budgets, non-overlap invariant always holds.
    for (mc, mt) in [
        (120usize, 40u64),
        (200, 50),
        (350, 80),
        (430, 106),
        (720, 180),
    ] {
        for prompt in ["quantum", "1.80"] {
            let r = relevant_excerpts(&lines, prompt, mc, mt);
            assert!(
                r.rendered.chars().count() <= mc,
                "rendered chars {} > {mc} (prompt {prompt})",
                r.rendered.chars().count()
            );
            assert!(
                estimate_plain_text_tokens(&r.rendered) <= mt,
                "rendered tokens > {mt} (prompt {prompt})"
            );
            let mut prev_e = 0usize;
            for (s, e) in &r.windows {
                assert!(*s >= 1 && *s <= *e && *e <= lines.len());
                assert!(
                    *s > prev_e,
                    "windows sorted and non-overlapping: {:?}",
                    r.windows
                );
                prev_e = *e;
            }
        }
    }
}

#[test]
fn cwd_selection_and_outside_cache_trailer_wording() {
    assert_eq!(
        super::params::choose_tool_cwd("/session/root", Path::new("/session/root/sub")),
        Some(PathBuf::from("/session/root"))
    );
    assert_eq!(
        super::params::choose_tool_cwd("", Path::new("/ctx/sub")),
        Some(PathBuf::from("/ctx/sub"))
    );
    assert_eq!(
        super::params::choose_tool_cwd("   ", Path::new("/ctx")),
        Some(PathBuf::from("/ctx"))
    );
    assert_eq!(super::params::choose_tool_cwd("   ", Path::new("")), None);
    assert_eq!(super::params::choose_tool_cwd("", Path::new("")), None);

    let mut d = unsaved_details("truncated");
    d.saved_text_path = Some("/tmp/fallback-kiana-web-fetch/s-x/web-fetch-a.md".to_string());
    d.saved_in_workspace = Some(false);
    d.content_persistence_error = None;
    let meta = InlineRenderMeta {
        next_offset: 5,
        continuation_limit: 50,
        excerpt_ranges: Vec::new(),
        default_grep_pattern: Some("kw".to_string()),
        partial_first_line: false,
        prompt_note: PromptNote::None,
        compact: false,
    };
    let t = render_trailer(&d, &meta);
    for needle in [
        "outside the workspace",
        "ReadOnly",
        "non-interactive",
        "narrower prompt",
        "words that appear verbatim",
        "best-effort",
        "15 minutes",
        "50 MiB",
        "evicted",
        "64 files",
        "256 MiB",
        "other sessions' files are kept",
        "literal=true",
    ] {
        assert!(
            t.contains(needle),
            "non-compact outside trailer missing {needle:?}: {t}"
        );
    }
    assert!(!t.contains("approve the read"));
}

#[test]
fn render_trailer_exhaustive_status_and_saved_matrix_never_fake_paths() {
    for compact in [false, true] {
        for saved in [false, true] {
            for status in [
                "full",
                "scriptShell",
                "empty",
                "redirect",
                "binary",
                "unknown",
            ] {
                let mut d = unsaved_details(status);
                if saved {
                    d.saved_text_path = Some("/tmp/a.md".to_string());
                    d.content_persistence_error = None;
                }
                d.extraction_diagnostic = if status == "full" {
                    Some("extraction_failed: x".into())
                } else {
                    None
                };
                d.content_persistence_error = if status == "full" && !saved {
                    Some("disk full".into())
                } else {
                    d.content_persistence_error.clone()
                };
                let meta = InlineRenderMeta {
                    next_offset: 1,
                    continuation_limit: 10,
                    excerpt_ranges: Vec::new(),
                    default_grep_pattern: Some("kw".into()),
                    partial_first_line: false,
                    prompt_note: PromptNote::NoMatch,
                    compact,
                };
                let t = render_trailer(&d, &meta);
                if !saved {
                    assert!(
                        !t.contains("read(path=") && !t.contains("grep(path="),
                        "status {status} unsaved: {t}"
                    );
                }
            }
            for (status, ranges, note) in [
                ("truncated", vec![], PromptNote::NoMatch),
                (
                    "truncated",
                    vec![],
                    PromptNote::MatchedButLimited(Some("kw".into())),
                ),
                (
                    "excerpts",
                    vec![(3, 9), (20, 25)],
                    PromptNote::MatchedButLimited(Some("kw".into())),
                ),
                ("extracted", vec![], PromptNote::None),
            ] {
                let mut d = unsaved_details(status);
                if saved {
                    d.saved_text_path = Some("/tmp/a.md".to_string());
                    d.content_persistence_error = None;
                }
                let meta = InlineRenderMeta {
                    next_offset: 12,
                    continuation_limit: 40,
                    excerpt_ranges: ranges.clone(),
                    default_grep_pattern: Some("kw".into()),
                    partial_first_line: false,
                    prompt_note: note,
                    compact,
                };
                let t = render_trailer(&d, &meta);
                if !saved {
                    assert!(
                        !t.contains("read(path=") && !t.contains("grep(path="),
                        "status {status} unsaved must not emit read/grep hints: {t}"
                    );
                } else if !ranges.is_empty() {
                    assert!(t.contains("Excerpt lines 3-9:"), "{t}");
                    assert!(!t.contains("[No keyword match"), "{t}");
                }
            }
        }
    }
}

#[test]
fn trailer_helpers_preserve_complete_paths_and_commands() {
    let long_path = format!(
        "/tmp/fallback/{}web-fetch-93.184.216.34-0190f0f0-0000-7000-8000-000000000000.txt",
        "segment/".repeat(80)
    );
    let path_json = kiana_json::js_quote(&long_path);
    let header_line = "[Long page: 9000 characters, 400 lines]\n";
    let header = format!("\n{header_line}");
    let read_line = format!("Continue: read(path={path_json}, offset=12, limit=200)\n");
    let outside = "Outside workspace: read/grep may fail in ReadOnly/non-interactive mode.\n";
    let hint_line = format!("  Excerpt lines 40-60: read(path={path_json}, offset=40, limit=21)\n");
    let original = format!("{header}{read_line}{outside}{hint_line}");

    assert!(original.len() > 420);
    assert!(!original[..420].contains("limit=200)"));
    let (core_end, shared_end) = trailer_fit_bounds(&original);
    assert_eq!(core_end, header.len() + read_line.len());
    assert_eq!(&original[..core_end], format!("{header}{read_line}"));
    assert_eq!(shared_end, header.len() + read_line.len() + outside.len());
    assert_eq!(&original[shared_end..], hint_line);

    assert_eq!(
        fit_trailer_lines(&original, 0, 0),
        format!("{header}{read_line}")
    );
    assert_eq!(
        fit_trailer_lines(&original, 420, 105),
        format!("{header}{read_line}{outside}")
    );

    let grep_line = format!("grep(path={path_json}, pattern=\"quantum\", literal=true)\n");
    let matched = format!(
        "{header}{read_line}{outside}\n[Keywords matched; excerpts over budget]\n{grep_line}"
    );
    let (matched_core, matched_shared) = trailer_fit_bounds(&matched);
    assert_eq!(matched_core, matched.len());
    assert_eq!(
        &matched[..matched_shared],
        format!("{header}{read_line}{outside}\n")
    );
    assert_eq!(fit_trailer_lines(&matched, 0, 0), matched);

    assert_eq!(
        continuation_trailer(&original, true),
        format!("\n{header_line}{read_line}")
    );
    assert_eq!(
        continuation_trailer(&original, false),
        format!("\n{read_line}")
    );
    assert_eq!(continuation_trailer("no hint\n", true), "no hint\n");

    assert_eq!(
        whole_line_prefix("short\nvery-long-line\n", 10, 100),
        "short\n"
    );
    assert_eq!(whole_line_prefix("abc\n", 2, 100), "");
    assert_eq!(whole_line_prefix("abc\n", 20, 100), "abc\n");

    let excerpt = "[Relevant excerpt: lines 1-2 of 10]\nline one\nline two\nline three";
    let opening = "opening text";
    let content = format!("{excerpt}\n\n{opening}");
    let kept = "[Relevant excerpt: lines 1-2 of 10]\nline one";
    assert_eq!(
        trim_excerpt_prefix(&content, excerpt.len(), 50, 100),
        Some((format!("{kept}\n\n{opening}"), kept.len()))
    );
    let token_kept = "[Relevant excerpt: lines 1-2 of 10]";
    assert_eq!(
        trim_excerpt_prefix(&content, excerpt.len(), 500, 10),
        Some((format!("{token_kept}\n\n{opening}"), token_kept.len()))
    );
    assert_eq!(
        trim_excerpt_prefix(&content, excerpt.len(), 500, 1_000),
        None
    );
    assert_eq!(trim_excerpt_prefix(&content, 0, 50, 100), None);
    let malformed = format!("{excerpt}xx{opening}");
    assert_eq!(
        trim_excerpt_prefix(&malformed, excerpt.len(), 50, 100),
        None
    );
    assert_eq!(
        trim_excerpt_prefix(&content, excerpt.len(), 5, 100),
        Some((opening.to_string(), 0))
    );
}
