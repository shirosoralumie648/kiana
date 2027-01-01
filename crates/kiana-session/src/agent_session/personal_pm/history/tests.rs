use super::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, faux_assistant_message};
use kiana_ai::types::{
    ImageContent, Message, StopReason, TextContent, TextKind, UserContent, UserContentBlock,
    UserMessage, UserRole,
};

fn manager_with_assistant(reply: kiana_ai::types::AssistantMessage) -> SessionManager {
    let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
    manager
        .append_message(AgentMessage::Standard(Message::Assistant(reply)))
        .unwrap();
    manager
}

#[test]
fn desk_reply_explains_provider_failure_instead_of_generic_fallback() {
    let reply = faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some("401 invalid api key".into()),
            ..Default::default()
        },
    );
    let manager = manager_with_assistant(reply);
    let error = desk_reply(&manager, None).unwrap_err();
    assert!(error.contains("密钥"), "{error}");
    assert!(!error.contains("没有收到完整答复"), "{error}");
}

#[test]
fn desk_reply_returns_complete_text_and_abort_reason() {
    let ok = manager_with_assistant(faux_assistant_message("完整答复", Default::default()));
    assert_eq!(desk_reply(&ok, None).unwrap(), "完整答复");

    let aborted = manager_with_assistant(faux_assistant_message(
        "半截话",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Aborted),
            ..Default::default()
        },
    ));
    let error = desk_reply(&aborted, None).unwrap_err();
    assert!(error.contains("停止"), "{error}");
}

#[test]
fn user_text_keeps_text_alongside_image_blocks_for_desk_recall() {
    let msg = AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Blocks(vec![
            UserContentBlock::Text(TextContent {
                kind_text: TextKind::default(),
                text: "先看这张图 ".to_owned(),
                text_signature: None,
            }),
            UserContentBlock::Image(ImageContent {
                kind_image: Default::default(),
                data: "aGVsbG8=".to_owned(),
                mime_type: "image/png".to_owned(),
            }),
            UserContentBlock::Text(TextContent {
                kind_text: TextKind::default(),
                text: "请描述".to_owned(),
                text_signature: None,
            }),
        ]),
        timestamp: 1,
    }));
    assert_eq!(user_text(&msg).as_deref(), Some("先看这张图 请描述"));

    let only_image = AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Blocks(vec![UserContentBlock::Image(ImageContent {
            kind_image: Default::default(),
            data: "aGVsbG8=".to_owned(),
            mime_type: "image/png".to_owned(),
        })]),
        timestamp: 2,
    }));
    assert_eq!(user_text(&only_image), None);
}

#[test]
fn current_message_returns_the_users_message_id_and_timestamp_before_the_anchor() {
    use crate::personal_home::portfolio::{DeskView, message_time};
    let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
    let user = |text: &str| {
        AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.to_owned()),
            timestamp: 1,
        }))
    };
    let first = manager.append_message(user("请修好登录")).unwrap();
    let anchor = manager
        .append_message(AgentMessage::Standard(Message::Assistant(
            faux_assistant_message("好的", Default::default()),
        )))
        .unwrap();
    let second = manager.append_message(user("请修好登录")).unwrap();
    assert_ne!(first, second);
    let recall = |anchor: Option<String>, query: Option<&str>| Recall {
        view: DeskView {
            scope: None,
            facts: false,
            topic: None,
            review: false,
        },
        origin: None,
        anchor,
        session: "session".into(),
        run: 0,
        query: query.map(std::sync::Arc::from),
        steering: vec![],
        attachment: None,
        guide: None,
        proposal: None,
        device: None,
    };
    let (id, timestamp) =
        current_message(&manager, &recall(Some(anchor.clone()), Some("请修好登录"))).unwrap();
    assert_eq!(id, second);
    assert!(message_time(&timestamp) > 0, "{timestamp}");
    assert!(current_message(&manager, &recall(Some(second), Some("请修好登录"))).is_none());
    assert!(current_message(&manager, &recall(Some(anchor), None)).is_none());
}
