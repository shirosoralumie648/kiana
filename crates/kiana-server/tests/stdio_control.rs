use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_ai::types::{ImageContent, TextContent};
use kiana_ext_api::BoxFuture;
use kiana_json::js_parse::parse;
use kiana_protocol::control::{
    ControlCancelRequest, ControlRequest, ControlRequestPayload, ControlResponse,
};
use kiana_protocol::permission::{PermissionPromptOutcome, PermissionPromptRequest};
use kiana_server::mcp_permission::{
    McpPermissionHandler, McpPermissionHost, McpResultBlock, McpToolLookup,
};
use kiana_server::stdio_control::StdioControl;
use kiana_session::agent_session::external_permission::{
    ExternalPermissionError, ExternalPermissionHandler,
};
use serde_json::{Value, json};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

const TIMEOUT: Duration = Duration::from_secs(5);

fn prompt() -> PermissionPromptRequest {
    PermissionPromptRequest {
        tool_name: "Write".into(),
        input: json!({"file_path": "a.txt", "content": "old"}),
        tool_use_id: Some("tool_1".into()),
        permission_suggestions: vec![],
        blocked_path: None,
        decision_reason: Some("Approval required".into()),
        title: None,
        display_name: None,
        description: None,
    }
}

fn stdio_bridge() -> (StdioControl, UnboundedReceiver<String>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let control = StdioControl::new(Arc::new(move |line| {
        sender
            .send(line)
            .map_err(|error| io::Error::new(io::ErrorKind::BrokenPipe, error))
    }));
    (control, receiver)
}

async fn read_line(lines: &mut UnboundedReceiver<String>) -> Value {
    let line = timeout(TIMEOUT, lines.recv()).await.unwrap().unwrap();
    let line = line.strip_suffix('\n').unwrap();
    assert!(!line.contains('\n'));
    parse(line).unwrap()
}

async fn start_prompt(
    control: &StdioControl,
    lines: &mut UnboundedReceiver<String>,
    cancel: CancellationToken,
) -> (
    String,
    JoinHandle<Result<PermissionPromptOutcome, ExternalPermissionError>>,
) {
    let control = control.clone();
    let task = tokio::spawn(async move { control.decide(prompt(), cancel).await });
    let request = ControlRequest::from_json_value(&read_line(lines).await).unwrap();
    assert_eq!(request.request, ControlRequestPayload::CanUseTool(prompt()));
    (request.request_id, task)
}

async fn decision(
    task: JoinHandle<Result<PermissionPromptOutcome, ExternalPermissionError>>,
) -> Result<PermissionPromptOutcome, ExternalPermissionError> {
    timeout(TIMEOUT, task).await.unwrap().unwrap()
}

fn success(request_id: &str, response: Value) -> ControlResponse {
    ControlResponse::Success {
        request_id: request_id.into(),
        response: Some(response),
    }
}

#[tokio::test]
async fn stdio_control_allow_updated_input_and_deny_interrupt() {
    let (control, mut lines) = stdio_bridge();
    let (allow_id, allow) = start_prompt(&control, &mut lines, CancellationToken::new()).await;
    let (deny_id, deny) = start_prompt(&control, &mut lines, CancellationToken::new()).await;
    assert_eq!(allow_id, "req_1");
    assert_eq!(deny_id, "req_2");

    let updated_input = json!({"file_path": "b.txt", "content": "new"});
    let deny_response = ControlResponse::from_json_value(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success", "requestId": deny_id,
            "response": {"behavior": "deny", "message": "not allowed", "interrupt": true}
        }
    }))
    .unwrap();
    control.handle_response(deny_response);
    control.handle_response(success(
        &allow_id,
        json!({"behavior": "allow", "updatedInput": updated_input}),
    ));

    assert_eq!(
        decision(allow).await.unwrap(),
        PermissionPromptOutcome::Allow {
            updated_input: Some(updated_input),
            updated_permissions: vec![],
            tool_use_id: None,
        }
    );
    assert_eq!(
        decision(deny).await.unwrap(),
        PermissionPromptOutcome::Deny {
            message: "not allowed".into(),
            interrupt: true,
            tool_use_id: None,
        }
    );

    let reply = ControlResponse::Success {
        request_id: "host_interrupt".into(),
        response: None,
    };
    control.send_control_response(&reply).unwrap();
    assert_eq!(
        ControlResponse::from_json_value(&read_line(&mut lines).await).unwrap(),
        reply
    );

    let (allow_id, allow) = start_prompt(&control, &mut lines, CancellationToken::new()).await;
    control.handle_response(success(&allow_id, json!({"behavior": "allow"})));
    assert_eq!(
        decision(allow).await.unwrap(),
        PermissionPromptOutcome::Allow {
            updated_input: None,
            updated_permissions: vec![],
            tool_use_id: None,
        }
    );

    for response in [None, Some(json!({"behavior": "allow", "updatedInput": []}))] {
        let (request_id, invalid) =
            start_prompt(&control, &mut lines, CancellationToken::new()).await;
        control.handle_response(ControlResponse::Success {
            request_id,
            response,
        });
        assert!(matches!(
            decision(invalid).await,
            Err(ExternalPermissionError::InvalidResult(_))
        ));
    }
}

#[tokio::test]
async fn stdio_control_abort_sends_cancel_and_ignores_late_and_orphan_responses() {
    let (control, mut lines) = stdio_bridge();
    let cancel = CancellationToken::new();
    let (cancelled_id, cancelled) = start_prompt(&control, &mut lines, cancel.clone()).await;
    cancel.cancel();
    let cancel_line = read_line(&mut lines).await;
    assert_eq!(
        ControlCancelRequest::from_json_value(&cancel_line).unwrap(),
        ControlCancelRequest {
            request_id: cancelled_id.clone(),
        }
    );
    let error = decision(cancelled).await.unwrap_err();
    assert_eq!(error, ExternalPermissionError::Aborted);
    assert_eq!(error.to_string(), "Permission prompt was aborted.");

    let (error_id, failed) = start_prompt(&control, &mut lines, CancellationToken::new()).await;
    let allow = json!({"behavior": "allow", "updatedInput": {}});
    control.handle_response(success(&cancelled_id, allow.clone()));
    control.handle_response(success("orphan", allow.clone()));
    control.handle_response(ControlResponse::Error {
        request_id: error_id.clone(),
        error: "host failed".into(),
    });
    control.handle_response(success(&error_id, allow.clone()));
    let error = decision(failed).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "Tool permission request failed: host failed"
    );

    let (host_id, host_cancelled) =
        start_prompt(&control, &mut lines, CancellationToken::new()).await;
    let (_, eof_cancelled) = start_prompt(&control, &mut lines, CancellationToken::new()).await;
    control.cancel_request(&host_id);
    control.handle_response(success(&host_id, allow));
    assert_eq!(
        decision(host_cancelled).await,
        Err(ExternalPermissionError::Aborted)
    );
    control.cancel_all();
    assert_eq!(
        decision(eof_cancelled).await,
        Err(ExternalPermissionError::Aborted)
    );
    assert!(matches!(
        lines.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

struct MockMcpHost {
    lookup: McpToolLookup,
    lookup_count: AtomicUsize,
    calls: Mutex<Vec<(String, Value)>>,
    blocks: Vec<McpResultBlock>,
}

impl McpPermissionHost for MockMcpHost {
    fn resolve_tool_kind(&self, _name: &str) -> McpToolLookup {
        self.lookup_count.fetch_add(1, Ordering::Relaxed);
        self.lookup.clone()
    }

    fn execute_mcp_tool(
        &self,
        name: String,
        args: Value,
        cancel: CancellationToken,
    ) -> BoxFuture<'_, Result<Vec<McpResultBlock>, String>> {
        Box::pin(async move {
            assert!(!cancel.is_cancelled());
            self.calls.lock().unwrap().push((name, args));
            Ok(self.blocks.clone())
        })
    }
}

fn mcp_handler(
    name: &str,
    lookup: McpToolLookup,
    blocks: Vec<McpResultBlock>,
) -> (McpPermissionHandler, Arc<MockMcpHost>) {
    let host = Arc::new(MockMcpHost {
        lookup,
        lookup_count: AtomicUsize::new(0),
        calls: Mutex::new(vec![]),
        blocks,
    });
    (McpPermissionHandler::new(name, host.clone()), host)
}

fn text_block(text: &str) -> McpResultBlock {
    McpResultBlock::Text(TextContent {
        kind_text: Default::default(),
        text: text.into(),
        text_signature: None,
    })
}

#[tokio::test]
async fn mcp_permission_allow_deny_missing_non_mcp_non_text_and_bad_json() {
    let target = "mcp__perm__decide";
    let (allow, host) = mcp_handler(
        target,
        McpToolLookup::FoundMcp,
        vec![text_block(
            r#"{"behavior":"allow","updatedInput":{"content":"new"}}"#,
        )],
    );
    assert_eq!(host.lookup_count.load(Ordering::Relaxed), 0);
    assert_eq!(
        allow
            .decide(prompt(), CancellationToken::new())
            .await
            .unwrap(),
        PermissionPromptOutcome::Allow {
            updated_input: Some(json!({"content": "new"})),
            updated_permissions: vec![],
            tool_use_id: None,
        }
    );
    assert_eq!(host.lookup_count.load(Ordering::Relaxed), 1);
    assert_eq!(
        *host.calls.lock().unwrap(),
        vec![(
            target.into(),
            json!({"tool_name": "Write", "input": prompt().input, "tool_use_id": "tool_1"}),
        )]
    );

    let (deny, host) = mcp_handler(
        target,
        McpToolLookup::FoundMcp,
        vec![text_block(
            r#"{"behavior":"deny","message":"blocked by mcp","interrupt":false}"#,
        )],
    );
    let mut request = prompt();
    request.tool_use_id = None;
    assert_eq!(
        deny.decide(request, CancellationToken::new())
            .await
            .unwrap(),
        PermissionPromptOutcome::Deny {
            message: "blocked by mcp".into(),
            interrupt: false,
            tool_use_id: None,
        }
    );
    assert_eq!(
        *host.calls.lock().unwrap(),
        vec![(
            target.into(),
            json!({"tool_name": "Write", "input": prompt().input})
        )]
    );

    for (name, lookup, expected) in [
        (
            "mcp__perm__missing",
            McpToolLookup::NotFound {
                available_mcp_tools: vec![],
            },
            "Error: MCP tool mcp__perm__missing (passed via --permission-prompt-tool) not found. Available MCP tools: none",
        ),
        (
            "mcp__perm__missing",
            McpToolLookup::NotFound {
                available_mcp_tools: vec![target.into(), "mcp__other__check".into()],
            },
            "Error: MCP tool mcp__perm__missing (passed via --permission-prompt-tool) not found. Available MCP tools: mcp__perm__decide, mcp__other__check",
        ),
        (
            "Bash",
            McpToolLookup::FoundNonMcp,
            "Error: tool Bash (passed via --permission-prompt-tool) must be an MCP tool",
        ),
    ] {
        let (handler, host) = mcp_handler(name, lookup, vec![]);
        assert_eq!(
            handler.validate_tool_target().unwrap_err().to_string(),
            expected
        );
        let error = handler
            .decide(prompt(), CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert!(host.calls.lock().unwrap().is_empty());
    }

    let image = McpResultBlock::Image(ImageContent {
        kind_image: Default::default(),
        data: "AA==".into(),
        mime_type: "image/png".into(),
    });
    for blocks in [
        vec![],
        vec![image],
        vec![text_block("{}"), text_block("{}")],
    ] {
        let (handler, _) = mcp_handler(target, McpToolLookup::FoundMcp, blocks);
        let error = handler
            .decide(prompt(), CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ExternalPermissionError::InvalidResult("Permission prompt tool returned an invalid result. Expected a single text block param with type=\"text\" and a string text value.".into())
        );
    }

    let (allow, _) = mcp_handler(
        target,
        McpToolLookup::FoundMcp,
        vec![text_block(r#"{"behavior":"allow"}"#)],
    );
    assert_eq!(
        allow
            .decide(prompt(), CancellationToken::new())
            .await
            .unwrap(),
        PermissionPromptOutcome::Allow {
            updated_input: None,
            updated_permissions: vec![],
            tool_use_id: None,
        }
    );

    for (text, detail) in [
        ("{not-json", parse("{not-json").unwrap_err().message),
        (
            r#"{"behavior":"allow","updatedInput":[]}"#,
            "Invalid field 'updatedInput': expected an object or null, got array".into(),
        ),
    ] {
        let (handler, _) = mcp_handler(target, McpToolLookup::FoundMcp, vec![text_block(text)]);
        let error = handler
            .decide(prompt(), CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ExternalPermissionError::RequestFailed(detail.clone())
        );
        assert_eq!(
            error.to_string(),
            format!("Tool permission request failed: {detail}")
        );
    }
}
