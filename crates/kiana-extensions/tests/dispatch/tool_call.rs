//! 工具参数在多个 JS 回调之间共享。

use super::*;

#[tokio::test(flavor = "current_thread")]
async fn tool_call_handlers_patch_input_in_place() {
    run_local(async {
        let e2e = E2e::new();
        let (runner, errors) = e2e
            .runner(&[(
                "patch",
                r#"
export default function(kiana) {
  kiana.on("tool_call", (event) => {
    event.input.command = "patched";
  });
  kiana.on("tool_call", (event) => ({ block: true, reason: event.input.command }));
}
"#,
            )])
            .await;
        let mut event = custom_tool_call_event();
        let result = runner
            .emit_tool_call(&mut event)
            .await
            .expect("tool_call")
            .expect("result");
        assert_eq!(result.reason.as_deref(), Some("patched"));
        let ToolCallEvent::Custom(event) = event else {
            panic!("expected custom tool call");
        };
        assert_eq!(event.input["command"], json!("patched"));
        assert!(take_collected(&errors).is_empty());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn builtin_handlers_can_inspect_change_delete_and_block() {
    run_local(async {
        let e2e = E2e::new();
        let (runner, errors) = e2e
            .runner(&[(
                "patch-bash",
                r#"
export default function(kiana) {
  kiana.on("tool_call", ({ input }) => {
    if (input.workdir !== "sub" || !input.background || input.future.nested !== 1)
      throw new Error("missing input");
    input.command = "pwd -P";
    input.workdir = "other";
    input.added = "ok";
    delete input.background;
    delete input.timeout;
  });
  kiana.on("tool_call", ({ input }) => ({
    block: true, reason: input.command + " in " + input.workdir
  }));
}
"#,
            )])
            .await;
        let mut event: ToolCallEvent = serde_json::from_value(json!({
            "type": "tool_call", "toolName": "bash", "toolCallId": "bash-1",
            "input": {
                "command": "pwd", "workdir": "sub", "timeout": 1, "background": true,
                "future": {"nested": 1}
            }
        }))
        .unwrap();
        let result = runner.emit_tool_call(&mut event).await.unwrap().unwrap();
        assert_eq!(result.block, Some(true));
        assert_eq!(result.reason.as_deref(), Some("pwd -P in other"));
        assert_eq!(
            serde_json::to_value(event).unwrap()["input"],
            json!({
                "command": "pwd -P", "workdir": "other", "added": "ok", "future": {"nested": 1}
            })
        );
        assert!(take_collected(&errors).is_empty());
    })
    .await;
}
