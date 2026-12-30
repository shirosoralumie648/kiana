use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::AgentToolResult;
use kiana_ai::types::UserContentBlock;
use kiana_coding_agent::ide::protocol::NotificationSink;
use kiana_coding_agent::ide::{
    DiscoveredIde, IdeConnector, IdeError, IdeRuntime, IdeTransport, ide_tools_extension,
};
use kiana_core::event_bus::create_event_bus;
use kiana_ext_api::types::{Extension, InlineExtension};
use kiana_session::integrations::ide::IdeIntegration;
use kiana_tools::definition::wrap_tool_definition;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

struct FakeDiagnostics {
    response: Result<Value, IdeError>,
    params: Mutex<Vec<Value>>,
}

struct Connector(Arc<FakeDiagnostics>);

#[async_trait]
impl IdeConnector for Connector {
    async fn connect(
        &self,
        _ide: &DiscoveredIde,
        _notifications: NotificationSink,
    ) -> Result<Arc<dyn IdeTransport>, IdeError> {
        Ok(self.0.clone())
    }
}

#[async_trait]
impl IdeTransport for FakeDiagnostics {
    async fn request(&self, method: &str, params: Value, _: Duration) -> Result<Value, IdeError> {
        match method {
            "initialize" => Ok(json!({"protocolVersion": "2024-11-05"})),
            "ide/getDiagnostics" => {
                self.params.lock().unwrap().push(params);
                self.response.clone()
            }
            _ => panic!("unexpected request: {method}"),
        }
    }

    async fn notify(&self, _: &str, _: Value) -> Result<(), IdeError> {
        Ok(())
    }
}

struct Fixture {
    dir: TempDir,
    runtime: Arc<IdeRuntime>,
    fake: Arc<FakeDiagnostics>,
}

impl Fixture {
    async fn new(response: Result<Value, IdeError>, connected: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeDiagnostics {
            response,
            params: Mutex::default(),
        });
        let runtime = Arc::new(IdeRuntime::with_connector(
            dir.path(),
            "/project",
            Default::default(),
            Arc::new(Connector(fake.clone())),
        ));
        if connected {
            let lock = json!({"workspacePath": "/project", "pid": std::process::id()});
            std::fs::write(dir.path().join("10001.lock"), kiana_json::stringify(&lock)).unwrap();
            runtime.connect(&CancellationToken::new()).await.unwrap();
        }
        Self { dir, runtime, fake }
    }

    async fn extension(&self, enabled: bool) -> Extension {
        let InlineExtension::Named { factory, .. } =
            ide_tools_extension(self.runtime.clone(), enabled, 4000)
        else {
            panic!("expected named extension");
        };
        kiana_extensions::loader::load_extension_from_factory(
            factory,
            &self.dir.path().to_string_lossy(),
            create_event_bus(),
            kiana_extensions::loader::create_extension_runtime(),
            Some("<inline:ide-tools>"),
        )
        .await
        .unwrap()
    }

    async fn call(&self, params: Value) -> AgentToolResult {
        let mut extension = self.extension(true).await;
        let definition = extension
            .tools
            .shift_remove("ide_diagnostics")
            .unwrap()
            .definition;
        let tool = wrap_tool_definition(definition, None);
        tool.execute
            .execute("ide-test", params, None, None)
            .await
            .unwrap()
    }
}

fn text(result: &AgentToolResult) -> &str {
    let [UserContentBlock::Text(block)] = result.content.as_slice() else {
        panic!("expected one text block");
    };
    &block.text
}

fn diagnostic(message: &str, severity: &str) -> Value {
    json!({
        "message": message, "severity": severity, "source": "rustc", "code": "dead_code",
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}},
    })
}

#[tokio::test]
async fn diagnostics_formats_summary_and_passes_uri() {
    let uri = "file:///project/a.rs";
    let diagnostics = [
        diagnostic("unused", "Warning"),
        diagnostic("error", "Error"),
        diagnostic("info", "Information"),
        diagnostic("hint", "Hint"),
    ];
    let files = json!([{"uri": uri, "diagnostics": diagnostics}]);
    let fixture = Fixture::new(Ok(files.clone()), true).await;
    let params = json!({"uri": uri});
    let result = fixture.call(params.clone()).await;
    assert_eq!(&*fixture.fake.params.lock().unwrap(), &[params]);
    assert_eq!(result.details["files"], files);
    assert_eq!(result.is_error, None);
    assert_eq!(
        text(&result),
        concat!(
            "a.rs:\n  ⚠ [Line 1:1] unused [dead_code] (rustc)",
            "\n  ✗ [Line 1:1] error [dead_code] (rustc)",
            "\n  ℹ [Line 1:1] info [dead_code] (rustc)",
            "\n  • [Line 1:1] hint [dead_code] (rustc)",
        )
    );
}

#[tokio::test]
async fn diagnostics_defaults_to_all_files_and_limits_summary_to_twenty() {
    let files = (0..25)
        .map(|i| {
            json!({
                "uri": format!("file:///project/f{i}.rs"),
                "diagnostics": [diagnostic("unused", "Warning")],
            })
        })
        .collect::<Vec<_>>();
    let fixture = Fixture::new(Ok(json!(files)), true).await;
    let result = fixture.call(json!({})).await;
    assert_eq!(&*fixture.fake.params.lock().unwrap(), &[json!({})]);
    let summary = text(&result);
    assert_eq!(
        summary
            .lines()
            .filter(|line| line.ends_with(".rs:"))
            .count(),
        20
    );
    assert!(summary.contains("f19.rs:"));
    assert!(!summary.contains("f20.rs:"));
    assert!(summary.ends_with("…[truncated]"));
    assert_eq!(result.details["files"].as_array().unwrap().len(), 25);
}

#[tokio::test]
async fn diagnostics_disconnected_is_not_registered_until_connected() {
    let fixture = Fixture::new(Ok(json!([])), false).await;
    let extension = fixture.extension(true).await;
    assert!(!extension.tools.contains_key("ide_diagnostics"));
}

#[tokio::test]
async fn diagnostics_connected_registers_the_tool() {
    let fixture = Fixture::new(Ok(json!([])), true).await;
    let extension = fixture.extension(true).await;
    assert!(extension.tools.contains_key("ide_diagnostics"));
}

#[tokio::test]
async fn diagnostics_parameters_have_non_empty_descriptions() {
    let fixture = Fixture::new(Ok(json!([])), true).await;
    let extension = fixture.extension(true).await;
    let parameters = &extension.tools["ide_diagnostics"].definition.parameters;
    let properties = parameters
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties");
    assert!(properties.contains_key("uri"));
    for (name, property) in properties {
        let description = property
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !description.trim().is_empty(),
            "ide_diagnostics.{name} is missing a non-empty description"
        );
    }
}

#[tokio::test]
async fn diagnostics_disconnected_after_registration_is_a_tool_error_with_guidance() {
    let fixture = Fixture::new(Ok(json!([])), true).await;
    let mut extension = fixture.extension(true).await;
    fixture.runtime.disconnect().await.unwrap();
    let definition = extension
        .tools
        .shift_remove("ide_diagnostics")
        .unwrap()
        .definition;
    let tool = wrap_tool_definition(definition, None);
    let result = tool
        .execute
        .execute("ide-test", json!({}), None, None)
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert!(text(&result).contains("IDE not connected"));
    assert!(text(&result).contains("Launch an IDE with the Kiana/Claude extension"));
    assert!(fixture.fake.params.lock().unwrap().is_empty());
}

#[tokio::test]
async fn diagnostics_rejects_malformed_json_and_invalid_shape() {
    for response in [
        Err(IdeError::InvalidResponse("expected value".into())),
        Ok(json!([{"uri": "file:///project/a.rs", "diagnostics": [{"message": "missing range"}]}])),
    ] {
        let fixture = Fixture::new(response, true).await;
        let result = fixture.call(json!({})).await;
        assert_eq!(result.is_error, Some(true));
        assert_eq!(text(&result), "IDE returned invalid diagnostics");
    }
}

#[tokio::test]
async fn diagnostics_summary_has_exact_character_limit_and_complete_details() {
    let files = json!([{
        "uri": "file:///project/a.rs",
        "diagnostics": vec![diagnostic("未使用的局部变量", "Warning"); 500],
    }]);
    let fixture = Fixture::new(Ok(files.clone()), true).await;
    let result = fixture.call(json!({})).await;
    assert_eq!(text(&result).chars().count(), 4000);
    assert!(text(&result).ends_with("…[truncated]"));
    assert_eq!(result.details["files"], files);
}

#[tokio::test]
async fn diagnostics_disabled_does_not_register_tool() {
    let fixture = Fixture::new(Ok(json!([])), false).await;
    let extension = fixture.extension(false).await;
    assert!(!extension.tools.contains_key("ide_diagnostics"));
}
