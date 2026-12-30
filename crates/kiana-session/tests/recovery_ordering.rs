//! I-02：执行所有权必须先于 canonical 恢复修复。
//!
//! 场景：另一个存活进程持有同会话的 execution claim。本进程打开会话时：
//! - 必须得到 `execution_refusal`；
//! - 不得 `RecoveryPlan::apply`（不写合成 failed tool result / turn marker）；
//! - 会话文件必须逐字节不变。
//!
//! 证据对应 `EVIDENCE-MATRIX.md` DUR-02 / REC-01。

use crate::common;

use std::sync::Arc;

use common::*;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, Message, StopReason, ToolCall,
    ToolCallKind, Usage, UsageCost, UserContent, UserMessage, UserRole,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::execution::{AcquireResult, ExecutionController, FileExecutionStore};
use kiana_session_core::session_manager::SessionManager;

fn usage() -> Usage {
    Usage {
        input: 1,
        output: 1,
        cache_read: 0,
        cache_write: 0,
        cache_write1h: None,
        reasoning: None,
        total_tokens: 2,
        cost: UsageCost::default(),
        cache_read_evidence: None,
        web_search_requests: 0,
    }
}

fn user_message(text: &str, timestamp: i64) -> kiana_agent_core::AgentMessage {
    kiana_agent_core::AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_string()),
        timestamp,
    }))
}

fn assistant_with_call(timestamp: i64) -> kiana_agent_core::AgentMessage {
    let arguments: kiana_ai::types::JsonObject = [(
        "path".to_string(),
        serde_json::Value::String("file.txt".to_string()),
    )]
    .into_iter()
    .collect();
    kiana_agent_core::AgentMessage::Standard(Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content: vec![AssistantContentBlock::ToolCall(ToolCall {
            kind_tool_call: ToolCallKind::ToolCall,
            id: "call-1".to_string(),
            name: "write".to_string(),
            arguments,
            thought_signature: None,
            namespace: None,
            arguments_error: None,
        })],
        api: "anthropic-messages".to_string(),
        provider: "anthropic".to_string(),
        model: "test".to_string(),
        usage: usage(),
        stop_reason: StopReason::ToolUse,
        timestamp,
        ..Default::default()
    }))
}

#[tokio::test]
async fn live_execution_claim_blocks_recovery_writes() {
    run(async {
        let state_dir = tempfile::tempdir().expect("state dir");
        let session_dir = state_dir.path().join("session");
        std::fs::create_dir_all(&session_dir).unwrap();
        let session_dir = session_dir.to_string_lossy().into_owned();

        let mut manager = SessionManager::create(&session_dir, Some(&session_dir), None).unwrap();
        manager
            .append_message(user_message("run the tool", 1))
            .unwrap();
        manager.append_message(assistant_with_call(2)).unwrap();
        let session_file = manager.get_session_file().unwrap().to_string();
        let session_id = manager.get_session_id().to_string();
        let before = std::fs::read(&session_file).unwrap();
        let before_entries = manager.get_branch(None).len();

        // 另一个“存活进程”持有 claim：pid/starttime 都指向当前测试进程，因此
        // `claim_is_live` 为真；`begin_session` 必须拒绝本会话。
        let execution_dir = state_dir.path().join("executions");
        let controller = ExecutionController::new(Arc::new(FileExecutionStore::new(execution_dir)));
        let AcquireResult::Acquired(_other_lease) = controller
            .acquire(&session_id, "other-process")
            .expect("acquire other claim")
        else {
            panic!("expected the first claim to be acquired");
        };

        let options = ContinuityOptions {
            state_dir: state_dir.path().to_path_buf(),
            execution: true,
            checkpoints: false,
            background: false,
            work: false,
            acceptance: false,
            ..ContinuityOptions::new(state_dir.path())
        };
        let harness = create_harness(HarnessOptions {
            session_manager: Some(manager),
            continuity: Some(options),
            ..Default::default()
        })
        .await;

        assert!(
            harness.session.execution_refusal().is_some(),
            "a live claim must produce an execution refusal"
        );
        assert_eq!(
            std::fs::read(&session_file).unwrap(),
            before,
            "refused recovery must not write the session file"
        );
        assert_eq!(
            harness.session.session_manager().get_branch(None).len(),
            before_entries,
            "refused recovery must not append synthetic tool results or markers"
        );
        // 即使宿主误调用，也不能在别人的会话里重放。
        let replayed = harness
            .session
            .resume_recovery_continuation()
            .await
            .expect("replay must not error");
        assert!(!replayed, "refused session must not replay");
        harness.cleanup();
    })
    .await;
}
