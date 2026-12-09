mod common;

use kiana_ai::types::{ImageContent, ImageKind};
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

fn mode(runtime: kiana_session::agent_session_runtime::AgentSessionRuntime) -> InteractiveMode {
    kiana_tui::theme::init_theme(Some("dark"), false);
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            ..Default::default()
        },
    )
}

#[tokio::test]
async fn pop_all_orders_and_positions_cursor() {
    common::run_local(async {
        let host = common::runtime_host(Default::default()).await;
        let mut mode = mode(host.runtime);
        let session = mode.session();
        session.steer("A".to_owned(), None, None).await.unwrap();
        session.steer("B".to_owned(), None, None).await.unwrap();
        session.follow_up("C".to_owned(), None, None).await.unwrap();
        mode.test_set_editor_text("D");
        assert_eq!(mode.test_restore_queued_messages_to_editor(false), 3);
        assert_eq!(mode.test_editor_text(), "A\n\nB\n\nC\n\nD");
        assert_eq!(mode.test_editor_cursor(), (4, 1));
        assert_eq!(session.queued_user_messages(), (Vec::new(), Vec::new()));
        assert_eq!(mode.test_restore_queued_messages_to_editor(false), 0);
        assert_eq!(mode.test_editor_text(), "A\n\nB\n\nC\n\nD");
    })
    .await;
}

#[tokio::test]
async fn attachments_roundtrip() {
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions {
            agent_settings: Some(serde_json::json!({"ui":{"paste":{"maxLines":3}}})),
            ..Default::default()
        })
        .await;
        let mut mode = mode(host.runtime);
        mode.init().await;
        let image = ImageContent {
            kind_image: ImageKind::Image,
            mime_type: "image/png".to_owned(),
            data: "aW1hZ2U=".to_owned(),
        };
        let text = "[Image #1]\n\nfirst\nsecond\nthird\nfourth";
        mode.session()
            .steer(text.to_owned(), Some(vec![image.clone()]), None)
            .await
            .unwrap();
        assert_eq!(mode.test_restore_queued_messages_to_editor(false), 1);
        let draft = mode.test_editor_text();
        assert!(
            draft.contains("[Image #1]") && draft.contains("[paste #"),
            "{draft}"
        );
        mode.test_send_to_active_editor("\r");
        let (submitted, images) = mode.test_get_user_input_with_images().await;
        assert_eq!(submitted, text);
        assert_eq!(images, [image]);
    })
    .await;
}

#[tokio::test]
async fn compaction_queue_drained_in_enqueue_order() {
    common::run_local(async {
        let host = common::runtime_host(Default::default()).await;
        let mut mode = mode(host.runtime);
        mode.test_queue_compaction_message("follow-up first", true);
        mode.test_queue_compaction_message("steer second", false);
        assert_eq!(mode.test_restore_queued_messages_to_editor(false), 2);
        assert_eq!(mode.test_editor_text(), "follow-up first\n\nsteer second");
        assert!(mode.test_compaction_queue_texts().is_empty());
        mode.test_flush_compaction_queue(false).await;
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test]
async fn empty_queue_is_noop() {
    common::run_local(async {
        let host = common::runtime_host(Default::default()).await;
        let mut mode = mode(host.runtime);
        mode.test_set_editor_text("draft");
        assert_eq!(mode.test_restore_queued_messages_to_editor(false), 0);
        assert_eq!(mode.test_editor_text(), "draft");
        assert_eq!(mode.test_editor_cursor(), (0, 5));
    })
    .await;
}
