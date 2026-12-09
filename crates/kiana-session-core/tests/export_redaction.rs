use base64::Engine as _;
use kiana_ai::types::{JsonValue, UserContentBlock};
use kiana_session_core::export::{
    ExportOptions, ExportSessionState, ExportToolInfo, RedactPolicy, RenderedToolResult,
    ToolHtmlRenderer, export_from_file, export_session_to_html,
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

const SESSION: &str = r#"{"type":"session","version":3,"id":"redaction","timestamp":"2026-01-01T00:00:00.000Z","cwd":"/home/example-user/workspace","extension":{"passwd":"nested-only-secret","ghp_keyForMap":"safe-key-value"}}
{"type":"message","id":"s1","parentId":null,"timestamp":"2026-01-01T00:00:00.000Z","message":{"role":"system","content":"history-prompt-marker","sections":{"rules":"section-marker"},"toolsAdded":[{"name":"tool-added-marker"}],"timestamp":1}}
{"type":"message","id":"u1","parentId":"s1","timestamp":"2026-01-01T00:00:00.000Z","message":{"role":"user","content":[{"type":"text","text":"Safe text. sk-project123 ghp_sample123 AKIA9999999999999999; Authorization: Bearer short-token\nJSON: {\"password\":\"quoted \\\"password\\\" value\"}\n-----BEGIN OPENSSH PRIVATE KEY-----\nprivate-body-marker\n-----END OPENSSH PRIVATE KEY-----\n![image](data:image/png;base64,INLINEIMAGEBYTES)"},{"type":"image","mimeType":"image/png","data":"IMAGEBYTES"}],"timestamp":2}}
{"type":"message","id":"a1","parentId":"u1","timestamp":"2026-01-01T00:00:00.000Z","message":{"role":"assistant","content":[{"type":"text","text":"Safe assistant."},{"type":"toolCall","id":"call-1","name":"custom","arguments":{"password":{"hidden":"tool-argument-marker"},"unrelated":"unrelated-tool-argument"}}],"timestamp":3}}
{"type":"message","id":"t1","parentId":"a1","timestamp":"2026-01-01T00:00:00.000Z","message":{"role":"toolResult","toolCallId":"call-1","toolName":"custom","content":[{"type":"text","text":"tool-result-marker Bearer another-secret"}],"details":{"items":[{"apiKey":"short-json-key"}]},"timestamp":4}}
{"type":"compaction","id":"last","parentId":"t1","timestamp":"2026-01-01T00:00:00.000Z","summary":"summary","firstKeptEntryId":"u1","tokensBefore":32,"systemMessage":{"role":"system","content":"snapshot-prompt-marker","timestamp":5}}
"#;

fn decode_payload(output: &str) -> (String, JsonValue) {
    let html = std::fs::read_to_string(output).expect("read export");
    let (_, rest) = html
        .split_once("<script id=\"session-data\" type=\"application/json\">")
        .expect("payload script");
    let (base64, _) = rest.split_once("</script>").expect("payload end");
    let payload = base64::engine::general_purpose::STANDARD
        .decode(base64)
        .expect("decode payload");
    let payload = String::from_utf8(payload).expect("UTF-8");
    let structured = serde_json::from_str(&payload).expect("JSON payload");
    (payload, structured)
}

#[test]
fn secrets_redacts_raw_session_recursively_without_masking_cwd() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("input.jsonl");
    std::fs::write(&input, SESSION).expect("write fixture");
    let output = export_from_file(
        input.to_str().expect("UTF-8 path"),
        Some(ExportOptions {
            output_path: Some(
                dir.path()
                    .join("export.html")
                    .to_string_lossy()
                    .into_owned(),
            ),
            theme_name: Some("dark".into()),
            redact: RedactPolicy::Secrets,
            ..Default::default()
        }),
    )
    .expect("export");
    let (raw, payload) = decode_payload(&output);
    for secret in [
        "nested-only-secret",
        "ghp_keyForMap",
        "sk-project123",
        "ghp_sample123",
        "AKIA9999999999999999",
        "short-token",
        "quoted ",
        "private-body-marker",
        "OPENSSH PRIVATE KEY",
        "tool-argument-marker",
        "another-secret",
        "short-json-key",
    ] {
        assert!(!raw.contains(secret), "export contained {secret}");
    }
    assert!(raw.contains("[REDACTED"));
    assert!(raw.contains("Safe text."));
    assert!(raw.contains("unrelated-tool-argument"));
    assert!(raw.contains("safe-key-value"));
    assert_eq!(payload["header"]["cwd"], "/home/example-user/workspace");
    assert_eq!(payload["leafId"], "last");
    assert_eq!(std::fs::read_to_string(input).expect("read input"), SESSION);
}

#[derive(Default)]
struct TestRenderer(usize);

impl ToolHtmlRenderer for TestRenderer {
    fn render_call(&mut self, _: &str, _: &str, _: &JsonValue) -> Option<String> {
        self.0 += 1;
        Some("<div class=\"ansi-line\">Bearer renderer-token</div>".to_owned())
    }

    fn render_result(
        &mut self,
        _: &str,
        _: &str,
        _: &[UserContentBlock],
        _: &JsonValue,
        _: bool,
    ) -> Option<RenderedToolResult> {
        self.0 += 1;
        Some(RenderedToolResult {
            collapsed: None,
            expanded: "<div class=\"ansi-line\">password=renderer-result</div>".to_owned(),
        })
    }
}

fn live_export(options: ExportOptions<'_>) -> (String, JsonValue) {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("input.jsonl");
    std::fs::write(&input, SESSION).expect("write fixture");
    let manager = SessionManager::open(input.to_str().expect("UTF-8 path"), None, None)
        .expect("open session");
    let state = ExportSessionState {
        system_prompt: Some("runtime-prompt-marker sk-runtimeKey".into()),
        tools: Some(vec![ExportToolInfo {
            name: "runtime-tool".into(),
            description: "Bearer description-key".into(),
            parameters: json!({ "secret": 123456, "notes": ["safe-schema-note"] }),
        }]),
    };
    let output = export_session_to_html(
        &manager,
        Some(&state),
        Some(ExportOptions {
            output_path: Some(
                dir.path()
                    .join("export.html")
                    .to_string_lossy()
                    .into_owned(),
            ),
            theme_name: Some("dark".into()),
            ..options
        }),
    )
    .expect("export");
    decode_payload(&output)
}

#[test]
fn full_sanitize_masks_home_and_scrubs_live_metadata_and_rendered_output() {
    let mut renderer = TestRenderer::default();
    let (raw, payload) = live_export(ExportOptions {
        redact: RedactPolicy::FullSanitize,
        tool_renderer: Some(&mut renderer),
        ..Default::default()
    });
    for secret in [
        "example-user",
        "sk-runtimeKey",
        "description-key",
        "123456",
        "renderer-token",
        "renderer-result",
    ] {
        assert!(!raw.contains(secret), "export contained {secret}");
    }
    assert_eq!(payload["header"]["cwd"], "~/workspace");
    assert_eq!(renderer.0, 2);
    assert_eq!(
        payload["renderedTools"]["call-1"]["callHtml"],
        "<div class=\"ansi-line\">[REDACTED]</div>"
    );
    assert!(raw.contains("runtime-prompt-marker"));
    assert!(raw.contains("safe-schema-note"));
}

#[test]
fn filters_sensitive_metadata_and_images_without_disconnecting_branch() {
    let mut renderer = TestRenderer::default();
    let (raw, payload) = live_export(ExportOptions {
        include_system_prompt: false,
        include_tools: false,
        strip_images: true,
        tool_renderer: Some(&mut renderer),
        ..Default::default()
    });
    for value in [
        "systemPrompt",
        "systemMessage",
        "runtime-prompt-marker",
        "history-prompt-marker",
        "section-marker",
        "snapshot-prompt-marker",
        "runtime-tool",
        "tool-added-marker",
        "tool-argument-marker",
        "tool-result-marker",
        "renderedTools",
        "IMAGEBYTES",
    ] {
        assert!(!raw.contains(value), "export contained {value}");
    }
    assert_eq!(renderer.0, 0);
    assert_eq!(payload["leafId"], "last");
    assert_eq!(payload["entries"][1]["parentId"], "s1");
    assert_eq!(payload["entries"][3]["id"], "t1");
    assert_eq!(payload["entries"][4]["parentId"], "t1");
    assert_eq!(
        payload["entries"][1]["message"]["content"]
            .as_array()
            .expect("user content")
            .len(),
        1
    );
    assert!(raw.contains("Safe assistant."));
}
