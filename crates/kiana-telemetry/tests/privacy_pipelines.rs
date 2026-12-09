use kiana_telemetry::privacy_pipelines::{
    PrivacyRedactor, PrivacyTier, SanitizedRecord, TelemetryPipeline, TelemetryRecord,
    is_pipeline_enabled,
};
use serde_json::{Value, json};

const PIPELINES: [TelemetryPipeline; 4] = [
    TelemetryPipeline::ProductMetrics,
    TelemetryPipeline::CrashDiagnostics,
    TelemetryPipeline::UsageBilling,
    TelemetryPipeline::AgentAudit,
];
const MATRIX: [(PrivacyTier, [bool; 4]); 4] = [
    (PrivacyTier::Off, [false, false, false, false]),
    (PrivacyTier::Essential, [false, true, true, false]),
    (PrivacyTier::Diagnostics, [true, true, true, false]),
    (PrivacyTier::Full, [true, true, true, true]),
];

fn event(pipeline: TelemetryPipeline, name: &str, properties: Value) -> TelemetryRecord {
    let Value::Object(properties) = properties else {
        panic!("telemetry test properties must be an object");
    };
    TelemetryRecord {
        pipeline,
        name: name.into(),
        properties,
    }
}

#[test]
fn pipeline_matrix_also_controls_export_admission() {
    for (tier, expected) in MATRIX {
        for (pipeline, enabled) in PIPELINES.into_iter().zip(expected) {
            let record = event(pipeline, "event", json!({}));
            assert_eq!(is_pipeline_enabled(tier, pipeline), enabled);
            assert_eq!(
                PrivacyRedactor::prepare_for_export(tier, &record, false).is_some(),
                enabled,
                "{tier:?} / {pipeline:?}"
            );
        }
    }
}

#[test]
fn default_essential_exports_only_typed_summary_fields() {
    let tier = PrivacyTier::default();
    assert_eq!(tier, PrivacyTier::Essential);
    let properties = json!({
        "errorCode": "E_TIMEOUT",
        "version": "1.2.3-beta.1",
        "platform": "linux-x64",
        "inputTokens": 70,
        "outputTokens": 12,
        "cachedTokens": 2,
        "totalTokens": 82,
        "promptTokens": "text in a whitelisted numeric field",
        "completionTokens": -1,
        "prompt": "raw prompt",
        "sourceCode": "fn secret() {}",
        "toolParameters": {"path": "/home/alice/source.rs"},
        "userId": "alice",
        "notes": {"version": "raw nested payload"}
    });
    for (pipeline, name) in [
        (TelemetryPipeline::CrashDiagnostics, "crash_diagnostics"),
        (TelemetryPipeline::UsageBilling, "usage_billing"),
    ] {
        let record = event(pipeline, "private_prompt", properties.clone());
        let export = PrivacyRedactor::prepare_for_export(tier, &record, false).unwrap();
        assert_eq!(
            export.as_value(),
            &json!({
                "pipeline": name,
                "name": name,
                "properties": {
                    "errorCode": "E_TIMEOUT", "version": "1.2.3-beta.1", "platform": "linux-x64",
                    "inputTokens": 70, "outputTokens": 12, "cachedTokens": 2, "totalTokens": 82
                }
            })
        );
        assert_eq!(record.properties["prompt"], "raw prompt");
    }
}

#[test]
fn enabled_billing_stays_aggregated_and_summary_labels_are_scrubbed() {
    let billing = event(
        TelemetryPipeline::UsageBilling,
        "associated session ID",
        json!({
            "version": "sk-test-secret", "platform": "/home/alice/platform",
            "errorCode": {"raw": "arbitrary code"}, "requests": [12, 9],
            "outputTokens": 21, "inputTokens": 1.5, "userId": "associated user ID"
        }),
    );
    for tier in [
        PrivacyTier::Essential,
        PrivacyTier::Diagnostics,
        PrivacyTier::Full,
    ] {
        let output = PrivacyRedactor::prepare_for_export(tier, &billing, false).unwrap();
        assert_eq!(
            output.as_value(),
            &json!({
                "pipeline": "usage_billing", "name": "usage_billing",
                "properties": {"version": "[REDACTED]", "outputTokens": 21}
            })
        );
    }
}

#[test]
fn ephemeral_guest_uses_off_semantics_at_every_tier() {
    for (tier, _) in MATRIX {
        for pipeline in PIPELINES {
            let record = event(
                pipeline,
                "guest",
                json!({"userId": "guest-123", "totalTokens": 7}),
            );
            assert!(
                PrivacyRedactor::prepare_for_export(tier, &record, true).is_none(),
                "{tier:?} / {pipeline:?}"
            );
        }
    }
}

#[test]
fn enabled_detail_pipelines_scrub_secrets_and_paths_recursively() {
    let raw = json!({
        "message": [
            "Authorization: Bearer opaque/security.string==",
            "Bearer with-a-token", "Bearer /token-prefix/private", "Basic dXNlcjpwYXNz",
            "OPENAI_API_KEY=inline-secret",
            "api key='other secret'", r#"api_key="opaque\"hidden credential""#,
            "sk-proj-fake_value_123", "ghp_fake_value_123", "AKIAABCDEFGHIJKLMNOP",
            "github_pat_fake_value_123", "xoxb-fake_value_123",
            "stack:/home/alice/secret.rs:17", r"C:\Users\Alice\Private Folder\env.txt:18",
            "\"/Users/Alice/O'Brien (private)/notes.txt\"", "'/var/private/secret file.txt'",
            "/home/alice/private(notes)/secret-name", r"C:\Users\Alice\Private[Folder]\secret-name",
            r"\\?\C:\Users\Alice\private.txt", r"\\?\UNC\host\share\secret.txt",
            r#""/home/alice/a\"b.txt""#,
            r"\\host\share\secret.log", "file:///tmp/private/file.txt",
            "path=%2Fhome%2Falice%2Fhidden.txt&mode=test", "路径：/home/alice/隐藏.txt",
            "see https://example.test/v1 and relative app/file.ts", "1 / 2"
        ],
        "/home/alice/hidden-property": ["X-Api-Key", "unstructured header secret"],
        "nested": {"customProviderApiKey": "raw value", "hasValue": true, "outputTokens": 2},
        "ghp_key_example": "ordinary value"
    });
    for (tier, pipeline) in [
        (PrivacyTier::Diagnostics, TelemetryPipeline::ProductMetrics),
        (
            PrivacyTier::Diagnostics,
            TelemetryPipeline::CrashDiagnostics,
        ),
        (PrivacyTier::Full, TelemetryPipeline::AgentAudit),
    ] {
        let record = event(pipeline, "read /Users/alice/private", raw.clone());
        let output = PrivacyRedactor::prepare_for_export(tier, &record, false).unwrap();
        let value = output.as_value();
        assert_eq!(value["name"], "read <local-path>");
        assert_eq!(
            value["properties"]["message"],
            json!([
                "Authorization: [REDACTED]",
                "Bearer [REDACTED]",
                "Bearer [REDACTED]",
                "Basic [REDACTED]",
                "OPENAI_API_KEY=[REDACTED]",
                "api key=[REDACTED]",
                "api_key=[REDACTED]",
                "[REDACTED]",
                "[REDACTED]",
                "[REDACTED]",
                "[REDACTED]",
                "[REDACTED]",
                "stack:<local-path>:17",
                "<local-path>:18",
                "\"<local-path>\"",
                "'<local-path>'",
                "<local-path>",
                "<local-path>",
                "<local-path>",
                "<local-path>",
                "\"<local-path>\"",
                "<local-path>",
                "<local-path>",
                "path=<local-path>&mode=test",
                "路径：<local-path>",
                "see https://example.test/v1 and relative app/file.ts",
                "1 / 2"
            ])
        );
        assert_eq!(
            value["properties"]["<local-path>"],
            json!(["X-Api-Key", "[REDACTED]"])
        );
        assert_eq!(value["properties"]["[REDACTED]"], "ordinary value");
        assert_eq!(
            value["properties"]["nested"],
            json!({
                "customProviderApiKey": "[REDACTED]", "hasValue": true, "outputTokens": 2
            })
        );
    }
}

#[test]
fn local_path_redaction_keeps_slash_commands_api_routes_and_error_context() {
    let cases = [
        (
            "Run /help or /compact then /plan.",
            "Run /help or /compact then /plan.",
        ),
        ("/doctor", "/doctor"),
        ("`/trace`", "`/trace`"),
        ("\"/help path/to/docs\"", "\"/help path/to/docs\""),
        (
            "POST /v1/messages returned 429; retry later",
            "POST /v1/messages returned 429; retry later",
        ),
        (
            "GET /api/team/items and /V2/list",
            "GET /api/team/items and /V2/list",
        ),
        (
            "POST %2Fv1%2Ftraces returned 404",
            "POST %2Fv1%2Ftraces returned 404",
        ),
        (
            "Open /home/alice/work/main.rs:17:9 then /plan.",
            "Open <local-path>:17:9 then /plan.",
        ),
        (
            "The files /tmp/first.log /opt/second.log are missing",
            "The files <local-path> <local-path> are missing",
        ),
        (
            r"Open C:\Users\Alice\Private Folder\env.txt:18 and retry.",
            "Open <local-path>:18 and retry.",
        ),
        (
            "读取 /Users/Alice/工作目录/日志.txt，随后运行 /help",
            "读取 <local-path>，随后运行 /help",
        ),
        (
            "Couldn't open (/custom/team/report.json). See /doctor.",
            "Couldn't open (<local-path>). See /doctor.",
        ),
        (
            "Failed to read '/home/alice/private notes' before /plan",
            "Failed to read '<local-path>' before /plan",
        ),
    ];
    for (input, expected) in cases {
        let record = event(TelemetryPipeline::AgentAudit, input, json!({}));
        let output =
            PrivacyRedactor::prepare_for_export(PrivacyTier::Full, &record, false).unwrap();
        assert_eq!(output.as_value()["name"], expected, "{input}");
    }
}

#[test]
fn export_json_uses_javascript_key_order_number_and_string_encoding() {
    let record = event(
        TelemetryPipeline::AgentAudit,
        "雪\n\"audit\"",
        json!({"10": 1.0, "text": "\t甲\\乙", "2": 1e-7, "0": -0.0}),
    );
    let output: SanitizedRecord =
        PrivacyRedactor::prepare_for_export(PrivacyTier::Full, &record, false).unwrap();
    let json = output.to_json();
    assert_eq!(json, kiana_json::js_object::stringify(output.as_value()));
    assert_eq!(
        json,
        r#"{"pipeline":"agent_audit","name":"雪\n\"audit\"","properties":{"0":0,"2":1e-7,"10":1,"text":"\t甲\\乙"}}"#
    );
}
