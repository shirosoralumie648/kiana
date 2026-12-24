//! I-02：InterruptedPrompt 重放的两阶段标记。
//!
//! 关键回归：只有 `kiana.recovery-replay-intent`（计划重放）时，重启后仍必须重放；
//! 旧实现把“已重放”标记写在请求之前，任何失败都会永久抑制重放。成功重放后才写
//! `kiana.recovery-replay`（dispatched），且重试不会重复写 intent。

use crate::common;

use common::*;
use kiana_session_core::session_manager::{ReadonlySessionManager, SessionEntry, SessionManager};

const INTENT: &str = "kiana.recovery-replay-intent";
const DISPATCHED: &str = "kiana.recovery-replay";

fn count_custom(manager: &dyn ReadonlySessionManager, custom_type: &str) -> usize {
    manager
        .get_branch(None)
        .iter()
        .filter(|entry| match entry {
            SessionEntry::Custom(custom) => custom.custom_type == custom_type,
            _ => false,
        })
        .count()
}

fn count_users(manager: &dyn ReadonlySessionManager) -> usize {
    manager
        .get_branch(None)
        .iter()
        .filter(|entry| match entry {
            SessionEntry::Message(message) => message.message.role() == "user",
            _ => false,
        })
        .count()
}

#[tokio::test]
async fn intent_alone_does_not_suppress_replay_and_success_writes_dispatched() {
    run(async {
        let workspace = tempfile::tempdir().expect("workspace");
        let session_dir = workspace.path().join("session");
        std::fs::create_dir_all(&session_dir).unwrap();
        let session_dir_string = session_dir.to_string_lossy().into_owned();
        let mut manager =
            SessionManager::create(&session_dir_string, Some(&session_dir_string), None).unwrap();
        let user_id = manager.append_message(user_msg("finish the task")).unwrap();
        // 模拟上次进程已经写下 intent、但在真正派发前退出。
        manager
            .append_custom_entry(INTENT, Some(serde_json::Value::String(user_id.clone())))
            .unwrap();
        let users_before = count_users(&manager);

        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![faux_text_response("finished")]);
        assert!(
            harness
                .session
                .resume_recovery_continuation()
                .await
                .expect("replay"),
            "an intent without dispatched must still be replayable"
        );

        let manager = harness.session.session_manager();
        assert_eq!(
            count_custom(manager.as_ref(), INTENT),
            1,
            "retry must not duplicate the intent"
        );
        assert_eq!(
            count_custom(manager.as_ref(), DISPATCHED),
            1,
            "successful replay must persist exactly one dispatched marker"
        );
        assert_eq!(
            count_users(manager.as_ref()),
            users_before,
            "replay must not add a canonical user entry"
        );
        harness.cleanup();
    })
    .await;
}
