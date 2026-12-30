//! Custom tool HTML in the exported session payload.

use base64::Engine as _;
use kiana_ai::types::JsonValue;
use kiana_session_core::export::{
    ExportOptions, RenderedToolResult, ToolHtmlRenderer, export_session_to_html,
};
use kiana_session_core::session_manager::SessionManager;

const TOOL_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/tool-calls-session.jsonl"
);

#[derive(Default)]
struct RecordingRenderer {
    calls: Vec<(String, String)>,
    results: Vec<(String, String)>,
}

impl ToolHtmlRenderer for RecordingRenderer {
    fn render_call(
        &mut self,
        tool_call_id: &str,
        tool_name: &str,
        args: &JsonValue,
    ) -> Option<String> {
        self.calls
            .push((tool_call_id.to_string(), tool_name.to_string()));
        Some(format!("CALL:{tool_call_id}:{}", args["x"]))
    }

    fn render_result(
        &mut self,
        tool_call_id: &str,
        tool_name: &str,
        _result: &[kiana_ai::types::UserContentBlock],
        _details: &JsonValue,
        is_error: bool,
    ) -> Option<RenderedToolResult> {
        self.results
            .push((tool_call_id.to_string(), tool_name.to_string()));
        assert!(!is_error);
        Some(RenderedToolResult {
            collapsed: Some(format!("C:{tool_call_id}")),
            expanded: format!("E:{tool_call_id}"),
        })
    }
}

fn decode_payload(path: &str) -> String {
    let html = std::fs::read_to_string(path).expect("read html");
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
fn pre_render_skips_template_rendered_tools_and_merges_results() {
    let dir = tempfile::tempdir().expect("tempdir");
    let manager = SessionManager::open_read_only(TOOL_FIXTURE, None, None).expect("open");
    let output = dir.path().join("tools.html");
    let mut renderer = RecordingRenderer::default();
    let path = export_session_to_html(
        &manager,
        None,
        Some(ExportOptions {
            output_path: Some(output.to_string_lossy().into_owned()),
            theme_name: Some("dark".to_string()),
            tool_renderer: Some(&mut renderer),
            ..Default::default()
        }),
    )
    .expect("export");

    // bash 由模板内联渲染：call 与 result 都不调用渲染器。
    assert_eq!(
        renderer.calls,
        vec![("call-custom".to_string(), "custom".to_string())]
    );
    assert_eq!(
        renderer.results,
        vec![("call-custom".to_string(), "custom".to_string())]
    );

    let payload = decode_payload(&path);
    assert!(payload.contains(
        "\"renderedTools\":{\"call-custom\":{\"callHtml\":\"CALL:call-custom:1\",\"resultHtmlCollapsed\":\"C:call-custom\",\"resultHtmlExpanded\":\"E:call-custom\"}}"
    ));
    assert!(!payload.contains("\"call-bash\":{"));
    // 插入序：renderedTools 位于 leafId 之后、作为最后一个键。
    assert!(
        payload.find("\"leafId\":\"t2\"").unwrap() < payload.find("\"renderedTools\"").unwrap()
    );
}

#[test]
fn empty_rendered_tools_key_is_omitted() {
    struct NothingRenderer;
    impl ToolHtmlRenderer for NothingRenderer {
        fn render_call(&mut self, _id: &str, _name: &str, _args: &JsonValue) -> Option<String> {
            None
        }
        fn render_result(
            &mut self,
            _id: &str,
            _name: &str,
            _result: &[kiana_ai::types::UserContentBlock],
            _details: &JsonValue,
            _is_error: bool,
        ) -> Option<RenderedToolResult> {
            None
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let manager = SessionManager::open_read_only(TOOL_FIXTURE, None, None).expect("open");
    let output = dir.path().join("nothing.html");
    let mut renderer = NothingRenderer;
    let path = export_session_to_html(
        &manager,
        None,
        Some(ExportOptions {
            output_path: Some(output.to_string_lossy().into_owned()),
            theme_name: Some("dark".to_string()),
            tool_renderer: Some(&mut renderer),
            ..Default::default()
        }),
    )
    .expect("export");
    let payload = decode_payload(&path);
    assert!(!payload.contains("\"renderedTools\""));
}

#[test]
fn empty_call_html_is_not_recorded() {
    struct EmptyCallRenderer;
    impl ToolHtmlRenderer for EmptyCallRenderer {
        fn render_call(&mut self, _id: &str, _name: &str, _args: &JsonValue) -> Option<String> {
            Some(String::new())
        }
        fn render_result(
            &mut self,
            _id: &str,
            _name: &str,
            _result: &[kiana_ai::types::UserContentBlock],
            _details: &JsonValue,
            _is_error: bool,
        ) -> Option<RenderedToolResult> {
            None
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let manager = SessionManager::open_read_only(TOOL_FIXTURE, None, None).expect("open");
    let output = dir.path().join("empty-call.html");
    let mut renderer = EmptyCallRenderer;
    let path = export_session_to_html(
        &manager,
        None,
        Some(ExportOptions {
            output_path: Some(output.to_string_lossy().into_owned()),
            theme_name: Some("dark".to_string()),
            tool_renderer: Some(&mut renderer),
            ..Default::default()
        }),
    )
    .expect("export");
    let payload = decode_payload(&path);
    assert!(!payload.contains("\"renderedTools\""));
}

/// TS 的 `renderedTools` 是普通对象：读取 `Object.prototype` 的成员得到真值
/// （`existing` 成立），而给 `__proto__` 赋值只改原型、不产生自有可枚举键。
/// 用伪造的 toolCallId 复刻该行为（真实 provider 的 id 不会与这些名字冲突）。
#[test]
fn rendered_tools_follow_js_object_prototype_semantics() {
    fn assistant_entry(
        entry_id: &str,
        parent_id: Option<&str>,
        call_id: &str,
        tool_name: &str,
    ) -> String {
        let parent = parent_id.map_or_else(|| "null".to_string(), |parent| format!("\"{parent}\""));
        format!(
            "{{\"type\":\"message\",\"id\":\"{entry_id}\",\"parentId\":{parent},\"timestamp\":\"1970-01-01T00:00:00.001Z\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"toolCall\",\"id\":\"{call_id}\",\"name\":\"{tool_name}\",\"arguments\":{{\"x\":1}}}}],\"api\":\"anthropic-messages\",\"provider\":\"anthropic\",\"model\":\"test\",\"usage\":{{\"input\":1,\"output\":2,\"cacheRead\":0,\"cacheWrite\":0,\"totalTokens\":3,\"cost\":{{\"input\":0.001,\"output\":0.002,\"cacheRead\":0,\"cacheWrite\":0,\"total\":0.003}}}},\"stopReason\":\"toolUse\",\"timestamp\":1}}}}"
        )
    }

    fn tool_result_entry(
        entry_id: &str,
        parent_id: &str,
        call_id: &str,
        tool_name: &str,
    ) -> String {
        format!(
            "{{\"type\":\"message\",\"id\":\"{entry_id}\",\"parentId\":\"{parent_id}\",\"timestamp\":\"1970-01-01T00:00:00.002Z\",\"message\":{{\"role\":\"toolResult\",\"toolCallId\":\"{call_id}\",\"toolName\":\"{tool_name}\",\"content\":[{{\"type\":\"text\",\"text\":\"res\"}}],\"isError\":false,\"timestamp\":2}}}}"
        )
    }

    let cases: [(&str, &str); 7] = [
        ("hasOwnProperty", "bash"),
        ("constructor", "custom"),
        ("__proto__", "custom"),
        ("toString", "bash"),
        ("valueOf", "custom"),
        ("toLocaleString", "custom"),
        ("normal", "custom"),
    ];
    let mut lines = vec![
        "{\"type\":\"session\",\"version\":3,\"id\":\"proto-test\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"cwd\":\"/tmp/kiana-proto\"}".to_string(),
    ];
    let mut parent_id: Option<String> = None;
    for (index, (call_id, tool_name)) in cases.iter().enumerate() {
        let assistant_id = format!("a{}", index + 1);
        let result_id = format!("t{}", index + 1);
        lines.push(assistant_entry(
            &assistant_id,
            parent_id.as_deref(),
            call_id,
            tool_name,
        ));
        lines.push(tool_result_entry(
            &result_id,
            &assistant_id,
            call_id,
            tool_name,
        ));
        parent_id = Some(result_id);
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let session_path = dir.path().join("proto-session.jsonl");
    std::fs::write(&session_path, lines.join("\n") + "\n").expect("write fixture");
    let manager = SessionManager::open(session_path.to_str().unwrap(), None, None).expect("open");
    let output = dir.path().join("proto.html");
    let mut renderer = RecordingRenderer::default();
    let path = export_session_to_html(
        &manager,
        None,
        Some(ExportOptions {
            output_path: Some(output.to_string_lossy().into_owned()),
            theme_name: Some("dark".to_string()),
            tool_renderer: Some(&mut renderer),
            ..Default::default()
        }),
    )
    .expect("export");

    // 模板内联渲染的工具（bash）在 toolCall 阶段跳过；但 `hasOwnProperty`/`toString`
    // 命中 Object.prototype，算作真值 existing，toolResult 阶段仍调用 renderResult。
    assert_eq!(
        renderer.calls,
        vec![
            ("constructor".to_string(), "custom".to_string()),
            ("__proto__".to_string(), "custom".to_string()),
            ("valueOf".to_string(), "custom".to_string()),
            ("toLocaleString".to_string(), "custom".to_string()),
            ("normal".to_string(), "custom".to_string()),
        ]
    );
    assert_eq!(
        renderer.results,
        vec![
            ("hasOwnProperty".to_string(), "bash".to_string()),
            ("constructor".to_string(), "custom".to_string()),
            ("__proto__".to_string(), "custom".to_string()),
            ("toString".to_string(), "bash".to_string()),
            ("valueOf".to_string(), "custom".to_string()),
            ("toLocaleString".to_string(), "custom".to_string()),
            ("normal".to_string(), "custom".to_string()),
        ]
    );

    let payload = decode_payload(&path);
    let rendered = &payload[payload.find("\"renderedTools\":").expect("renderedTools")..];
    assert_eq!(
        rendered,
        concat!(
            "\"renderedTools\":{",
            "\"hasOwnProperty\":{\"resultHtmlCollapsed\":\"C:hasOwnProperty\",\"resultHtmlExpanded\":\"E:hasOwnProperty\"},",
            "\"constructor\":{\"callHtml\":\"CALL:constructor:1\",\"resultHtmlCollapsed\":\"C:constructor\",\"resultHtmlExpanded\":\"E:constructor\"},",
            "\"toString\":{\"resultHtmlCollapsed\":\"C:toString\",\"resultHtmlExpanded\":\"E:toString\"},",
            "\"valueOf\":{\"callHtml\":\"CALL:valueOf:1\",\"resultHtmlCollapsed\":\"C:valueOf\",\"resultHtmlExpanded\":\"E:valueOf\"},",
            "\"toLocaleString\":{\"callHtml\":\"CALL:toLocaleString:1\",\"resultHtmlCollapsed\":\"C:toLocaleString\",\"resultHtmlExpanded\":\"E:toLocaleString\"},",
            "\"normal\":{\"callHtml\":\"CALL:normal:1\",\"resultHtmlCollapsed\":\"C:normal\",\"resultHtmlExpanded\":\"E:normal\"}",
            "}}"
        )
    );
    // `__proto__` 赋值只改原型：不出现在自有键里。
    assert!(!rendered.contains("__proto__"));
}
