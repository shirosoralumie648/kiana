//! 验证会话设置通过工具注册表传到内建 bash 的输出预算。

use crate::common;

use common::{HarnessOptions, create_harness, run, settings_from_json};
use kiana_ai::types::UserContentBlock;
use kiana_policy::PermissionMode;
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn session_shell_settings_limit_builtin_bash_output() {
    run(async {
        // 预算包装需要会话的产物目录，因此为测试会话提供临时目录。
        let temp = tempfile::tempdir().expect("session directory");
        let dir = temp.path().to_str().expect("UTF-8 session directory");
        let manager = SessionManager::create(dir, Some(dir), None).expect("session manager");
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            settings: Some(settings_from_json(json!({
                "shell": {"maxOutputChars": 1000, "persistCwd": true, "snapshot": {"enabled": false}}
            }))),
            initial_active_tool_names: Some(vec!["bash".into()]),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);

        let bash = session
            .state()
            .tools
            .into_iter()
            .find(|tool| tool.name == "bash")
            .expect("bash tool");
        let result = bash
            .execute
            .execute("shell-output-budget", json!({"command": "seq 1 5000"}), None, None)
            .await
            .expect("run bash");
        let [UserContentBlock::Text(output)] = result.content.as_slice() else {
            panic!("Expected bash output, got {:?}", result.content);
        };
        assert!(output.text.contains("<persisted-output>"));
        assert!(output.text.chars().count() <= 1_000 + 512);
        assert_eq!(result.details["truncation"]["truncated"], true);
        assert!(result.details["artifact"].is_object());
        let structured_content = result.structured_content.expect("structured bash output");
        assert_eq!(structured_content["exit_code"], 0);
        session.dispose();
    })
    .await;
}
