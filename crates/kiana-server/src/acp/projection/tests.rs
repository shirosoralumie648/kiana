use super::*;

#[test]
fn message_start_clears_leftover_snapshots() {
    let mut state = MessageProjection::default();
    state.message_id = Some("message-1".to_string());
    state.streamed_text.insert(0);
    state.streamed_thinking.insert(0);
    state.snapshots.insert(
        "tool-1".to_string(),
        vec![FileSnapshot {
            path: PathBuf::from("/tmp/example.txt"),
            old_text: Some("old".to_string()),
        }],
    );

    state.begin_message();

    assert!(state.message_id.is_none());
    assert!(state.streamed_text.is_empty());
    assert!(state.streamed_thinking.is_empty());
    assert!(state.snapshots.is_empty());
}
