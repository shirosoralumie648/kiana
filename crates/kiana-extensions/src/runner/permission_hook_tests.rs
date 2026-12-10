use std::rc::Rc;

use super::*;

/// S0-E：扩展直连执行（`ctx.tools[i].execute`）在调用工具前必须运行会话安装的
/// 权限钩子；钩子返回原因时执行被拒绝。
#[tokio::test(flavor = "current_thread")]
async fn tool_permission_hook_denies_before_execution() {
    let check: ToolPermissionCheck = Rc::new(|name, args, _cwd| {
        Box::pin(async move {
            (name == "bash").then(|| {
                format!(
                    "Permission denied: {}",
                    args.get("command")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                )
            })
        })
    });
    let denied = check_tool_permission(
        Some(&check),
        "bash",
        &serde_json::json!({"command": "pwd"}),
        None,
    )
    .expect("hook installed");
    assert_eq!(denied.await.as_deref(), Some("Permission denied: pwd"));
    let allowed = check_tool_permission(
        Some(&check),
        "read",
        &serde_json::json!({"path": "x"}),
        None,
    )
    .expect("hook installed");
    assert!(allowed.await.is_none(), "other tools are not denied");
    assert!(check_tool_permission(None, "bash", &serde_json::json!({}), None).is_none());
}
