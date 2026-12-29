//! 验收 1：`kiana-test-support` 的临时项目 + 假模型回一句，会话落盘后断言文件里有这条消息。

use kiana_test_support::temp::TempProject;

use crate::session_support;

#[tokio::test]
async fn temp_project_and_faux_model_write_the_session_file() {
    session_support::run(async {
        let project = TempProject::new();
        let raw = session_support::test_support_prompt(&project, "你好").await;
        assert!(raw.contains("回复：你好"), "会话文件：{raw}");
    })
    .await;
}
