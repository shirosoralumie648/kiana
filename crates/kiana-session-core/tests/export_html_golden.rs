//! 自包含 HTML 和解码后的 JSON 载荷基线。
//!
//! 两个固定会话夹具覆盖浏览器资产、真实模板拼接与 JS 数字格式。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use kiana_session_core::export::index::{
    ExportError, ExportOptions, ExportSessionState, ExportToolInfo, export_from_file,
    export_session_to_html,
};
use kiana_session_core::session_manager::SessionManager;

const GOLDEN_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/golden-session.jsonl"
);
const USAGE_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/golden-usage-session.jsonl"
);
const EXPECTED_PAYLOAD: &str = include_str!("golden/golden-session.payload.json");
const EXPECTED_USAGE_PAYLOAD: &str = include_str!("golden/golden-usage.payload.json");

/// 进程 cwd 是全局状态；只有默认输出文件名的测试会临时切目录。
static CWD_LOCK: Mutex<()> = Mutex::new(());

fn export(fixture: &str, output: &Path, theme_name: Option<&str>) -> Result<String, ExportError> {
    export_from_file(
        fixture,
        Some(ExportOptions {
            output_path: Some(output.to_string_lossy().into_owned()),
            theme_name: theme_name.map(str::to_string),
            ..Default::default()
        }),
    )
}

fn payload_of(html: &str) -> String {
    let marker = "<script id=\"session-data\" type=\"application/json\">";
    let start = html.find(marker).expect("payload marker") + marker.len();
    let end = html[start..].find("</script>").expect("payload end") + start;
    String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(&html[start..end])
            .expect("base64"),
    )
    .expect("utf8 payload")
}

#[test]
fn export_legacy_session_migrates_payload_without_rewriting_source() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("legacy.jsonl");
    let original = std::fs::read(GOLDEN_FIXTURE).expect("fixture");
    std::fs::write(&source, &original).expect("write fixture");
    let html_path = export(
        source.to_str().expect("utf8 path"),
        &dir.path().join("out.html"),
        Some("dark"),
    )
    .expect("export");
    let html = std::fs::read_to_string(html_path).expect("html");
    assert_eq!(payload_of(&html), EXPECTED_PAYLOAD);
    assert_eq!(std::fs::read(&source).expect("source"), original);
}

#[test]
fn golden_session_html_matches_embedded_palette_and_payload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let explicit = dir.path().join("explicit.html");
    let path = export(GOLDEN_FIXTURE, &explicit, Some("dark")).expect("export");
    let html = std::fs::read_to_string(&path).expect("read html");

    // 默认主题与显式 dark 使用同一内嵌配色。
    let current = dir.path().join("current.html");
    let path = export(GOLDEN_FIXTURE, &current, None).expect("export");
    let current_html = std::fs::read_to_string(&path).expect("read html");
    assert_eq!(html, current_html);
    assert!(html.contains("--body-bg: var(--exportPageBg)"));

    // 单独验证 base64 载荷：在 v4 头部下保持其余 TS 载荷逐字节一致。
    let payload = payload_of(&html);
    assert_eq!(payload, EXPECTED_PAYLOAD);
    // 未提供 AgentState / toolRenderer 时三个键整体省略。
    assert!(!payload.contains("\"systemPrompt\""));
    assert!(!payload.contains("\"tools\""));
    assert!(!payload.contains("\"renderedTools\""));
    // JS 数字格式：0.001 / 0.002 / 0.003，整数 0 不写成 0.0。
    assert!(payload.contains(
        "\"cost\":{\"input\":0.001,\"output\":0.002,\"cacheRead\":0,\"cacheWrite\":0,\"total\":0.003}"
    ));
}

#[test]
fn golden_usage_and_model_change_survive_with_js_number_formatting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let output = dir.path().join("usage.html");
    let path = export(USAGE_FIXTURE, &output, Some("dark")).expect("export");
    let html = std::fs::read_to_string(&path).expect("read html");

    let payload = payload_of(&html);
    assert_eq!(payload, EXPECTED_USAGE_PAYLOAD);
    // `usage` 条目：0 与小数都按 JS 规则输出。
    assert!(payload.contains(
        "\"type\":\"usage\",\"id\":\"u1\",\"parentId\":\"e1\",\"timestamp\":\"1970-01-01T00:00:00.003Z\",\"kind\":\"cache_warm\",\"provider\":\"anthropic\",\"model\":\"test-model\",\"usage\":{\"input\":0,\"output\":0,\"cacheRead\":0,\"cacheWrite\":10,\"totalTokens\":10,\"cost\":{\"input\":0,\"output\":0,\"cacheRead\":0,\"cacheWrite\":0.125,\"total\":0.125}}"
    ));
    assert!(payload.contains(
        "\"type\":\"model_change\",\"id\":\"m1\",\"parentId\":null,\"timestamp\":\"1970-01-01T00:00:00.001Z\",\"provider\":\"anthropic\",\"modelId\":\"test-model\""
    ));
    assert!(!payload.contains(":0.0,"));
    assert!(!payload.contains(":0.0}"));
}

#[test]
fn export_options_from_output_path_matches_legacy_overload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let output = dir.path().join("legacy.html");
    let path = export_from_file(
        GOLDEN_FIXTURE,
        Some(ExportOptions::from(output.to_string_lossy().into_owned())),
    )
    .expect("export");
    assert_eq!(PathBuf::from(&path), output);
    let from_str = dir.path().join("legacy2.html");
    let from_str_text = from_str.to_string_lossy().into_owned();
    let path2 = export_from_file(
        GOLDEN_FIXTURE,
        Some(ExportOptions::from(from_str_text.as_str())),
    )
    .expect("export");
    assert_eq!(PathBuf::from(&path2), from_str);
}

#[test]
fn missing_file_reports_verbatim_message() {
    let missing = "/definitely/not/here/session.jsonl";
    let error = export(missing, Path::new("/tmp/unused.html"), Some("dark")).expect_err("missing");
    assert!(matches!(error, ExportError::FileNotFound { .. }));
    assert_eq!(error.to_string(), format!("File not found: {missing}"));
}

#[test]
fn in_memory_session_and_empty_session_errors_are_verbatim() {
    let manager = SessionManager::in_memory("/tmp", None, None).expect("in memory");
    let error = export_session_to_html(&manager, None, None).expect_err("in-memory");
    assert_eq!(error.to_string(), "Cannot export in-memory session to HTML");

    // 文件被删除 → Nothing to export yet。
    let dir = tempfile::tempdir().expect("tempdir");
    let session_path = dir.path().join("session.jsonl");
    std::fs::copy(GOLDEN_FIXTURE, &session_path).expect("copy");
    let manager = SessionManager::open(session_path.to_str().unwrap(), None, None).expect("open");
    std::fs::remove_file(&session_path).expect("remove");
    let error = export_session_to_html(&manager, None, None).expect_err("missing session file");
    assert_eq!(
        error.to_string(),
        "Nothing to export yet - start a conversation first"
    );
}

#[test]
fn unknown_theme_propagates_theme_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let output = dir.path().join("bad-theme.html");
    let error = export(GOLDEN_FIXTURE, &output, Some("no-such-theme")).expect_err("bad theme");
    assert!(error.to_string().contains("no-such-theme"));
    assert!(!output.exists(), "failed export must not write a file");
}

#[test]
fn output_path_is_normalized_but_not_resolved() {
    let dir = tempfile::tempdir().expect("tempdir");
    // `normalizePath` 不解析 `..`：返回值与传入字符串相同。
    let raw = format!("{}/sub/../out.html", dir.path().display());
    std::fs::create_dir(dir.path().join("sub")).expect("mkdir");
    let path = export(GOLDEN_FIXTURE, Path::new(&raw), Some("dark")).expect("export");
    assert_eq!(path, raw);
    assert!(Path::new(&path).exists());
}

#[test]
fn missing_output_directory_is_not_created() {
    let dir = tempfile::tempdir().expect("tempdir");
    let output = dir.path().join("missing-dir").join("out.html");
    let error = export(GOLDEN_FIXTURE, &output, Some("dark")).expect_err("write failure");
    // TS 的 `writeFileSync` 抛 Node 文案（errno + syscall + 引号路径），CLI 原样打印。
    assert!(matches!(error, ExportError::Io(_)));
    assert_eq!(
        error.to_string(),
        format!(
            "ENOENT: no such file or directory, open '{}'",
            output.display()
        )
    );
    assert!(!output.exists());
}

#[test]
fn writing_to_a_directory_reports_node_eisdir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error = export(GOLDEN_FIXTURE, dir.path(), Some("dark")).expect_err("write failure");
    assert!(matches!(error, ExportError::Io(_)));
    assert_eq!(
        error.to_string(),
        format!(
            "EISDIR: illegal operation on a directory, open '{}'",
            dir.path().display()
        )
    );
}

#[test]
fn default_output_name_uses_session_basename_in_cwd() {
    let _guard = CWD_LOCK.lock().expect("cwd lock");
    let dir = tempfile::tempdir().expect("tempdir");
    let previous = std::env::current_dir().expect("cwd");
    std::env::set_current_dir(dir.path()).expect("chdir");
    let result = export_from_file(
        GOLDEN_FIXTURE,
        Some(ExportOptions {
            output_path: None,
            theme_name: Some("dark".to_string()),
            ..Default::default()
        }),
    );
    let restore = std::env::set_current_dir(&previous);
    restore.expect("restore cwd");

    let path = result.expect("export");
    assert_eq!(path, "kiana-session-golden-session.html");
    let html = std::fs::read_to_string(dir.path().join(&path)).expect("default output exists");
    assert_eq!(payload_of(&html), EXPECTED_PAYLOAD);
}

#[test]
fn agent_state_adds_system_prompt_and_tools_in_key_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = dir.path().join("legacy.jsonl");
    let original = std::fs::read(GOLDEN_FIXTURE).expect("fixture");
    std::fs::write(&source, &original).expect("write fixture");
    let manager = SessionManager::open_read_only(source.to_str().expect("utf8 path"), None, None)
        .expect("open");
    assert!(manager.needs_migration());
    let state = ExportSessionState {
        system_prompt: Some("You are a helpful assistant.".to_string()),
        tools: Some(vec![ExportToolInfo {
            name: "read".to_string(),
            description: "Read a file".to_string(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        }]),
    };
    let output = dir.path().join("state.html");
    let path = export_session_to_html(
        &manager,
        Some(&state),
        Some(ExportOptions {
            output_path: Some(output.to_string_lossy().into_owned()),
            theme_name: Some("dark".to_string()),
            ..Default::default()
        }),
    )
    .expect("export");
    let html = std::fs::read_to_string(path).expect("read html");
    let payload = payload_of(&html);
    let leaf = payload.find("\"leafId\":\"e2\"").expect("leafId");
    let system_prompt = payload.find("\"systemPrompt\":").expect("systemPrompt");
    let tools = payload.find("\"tools\":").expect("tools");
    assert!(leaf < system_prompt && system_prompt < tools);
    assert!(payload.contains("\"systemPrompt\":\"You are a helpful assistant.\""));
    assert!(payload.contains(
        "\"tools\":[{\"name\":\"read\",\"description\":\"Read a file\",\"parameters\":{\"type\":\"object\",\"properties\":{}}}]"
    ));
    assert!(!payload.contains("\"renderedTools\""));
    assert_eq!(std::fs::read(&source).expect("source"), original);
    // 目录里只应有旧会话和导出的 HTML，不应产生迁移备份或写锁。
    assert_eq!(std::fs::read_dir(dir.path()).expect("files").count(), 2);
}
