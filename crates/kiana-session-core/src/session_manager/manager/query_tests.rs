//! Compare cached append paths with the full projection after state changes.

use super::*;
use crate::session_manager::{
    ContextEditEntry, ContextEditType, SessionMessageEntry, SessionMessageType,
};
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{AssistantMessage, Message};

fn assistant(timestamp: i64) -> AgentMessage {
    AgentMessage::Standard(Message::Assistant(AssistantMessage {
        provider: "fixture".to_owned(),
        model: format!("model-{timestamp}"),
        timestamp,
        ..Default::default()
    }))
}

fn uncached(manager: &SessionManager) -> SessionProjection {
    build_indexed_session_projection(
        || manager.entries_ref().next_back(),
        manager.leaf_selection(),
        &manager.by_id,
    )
}

fn message_entry(manager: &SessionManager, id: &str, timestamp: i64) -> SessionEntry {
    SessionEntry::Message(SessionMessageEntry {
        kind: SessionMessageType::Marker,
        id: id.to_owned(),
        parent_id: manager.leaf_parent_id(),
        timestamp: String::new(),
        message: assistant(timestamp),
        raw_message: None,
    })
}

#[test]
fn extends_only_the_unshared_projection_after_message_append() {
    let mut manager = SessionManager::in_memory(".", None, None).expect("session");
    manager.append_message(assistant(1)).expect("first message");
    drop(manager.build_session_projection_shared());

    manager
        .append_message(assistant(2))
        .expect("second message");
    let reused = manager
        .cached_projection()
        .expect("append extended the cache");
    assert_eq!(*reused, uncached(&manager));

    manager.append_message(assistant(3)).expect("third message");
    assert!(manager.cached_projection().is_none());
    assert_eq!(reused.messages.len(), 2);
    assert_eq!(
        *manager.build_session_projection_shared(),
        uncached(&manager)
    );
}

#[test]
fn extending_a_projection_respects_compaction_branch_and_prior_edits() {
    let mut manager = SessionManager::in_memory(".", None, None).expect("session");
    let first = manager.append_message(assistant(1)).expect("first message");
    manager
        .append_compaction("summary", None, 10.0, None, None, None)
        .expect("compaction");
    let before = manager.build_session_projection_shared();
    let previous = (*before).clone();
    drop(before);
    manager
        .append_message(assistant(2))
        .expect("after compaction");
    let after = manager
        .cached_projection()
        .expect("extended after compaction");
    assert_eq!(*after, uncached(&manager));
    assert_eq!(after.messages.len(), previous.messages.len() + 1);

    manager.branch(&first).expect("select original branch");
    assert!(manager.cached_projection().is_none());
    let edit = ContextEditEntry {
        kind: ContextEditType::Marker,
        id: "edit-future-message".to_owned(),
        parent_id: Some(first),
        timestamp: String::new(),
        target_id: "future-message".to_owned(),
        replacement: None,
        raw_entry: None,
    };
    // Simulate a historical edit loaded from a file that predates its target.
    manager
        .append_entry(SessionEntry::ContextEdit(edit))
        .expect("edit");
    drop(manager.build_session_projection_shared());
    manager
        .append_entry(message_entry(&manager, "future-message", 3))
        .expect("append its target");
    let edited = manager
        .cached_projection()
        .expect("extended selected branch");
    assert_eq!(*edited, uncached(&manager));
    assert_eq!(edited.messages.len(), 1);
    assert_eq!(after.messages.len(), previous.messages.len() + 1);
}

#[test]
fn refresh_and_failed_append_preserve_the_correct_projection() {
    let temp = tempfile::tempdir().expect("temporary session directory");
    let dir = temp.path().to_str().expect("UTF-8 directory");
    let mut manager = SessionManager::create(dir, Some(dir), None).expect("session");
    manager.append_message(assistant(1)).expect("first message");
    let path = manager
        .get_session_file()
        .expect("persisted file")
        .to_owned();
    let original = manager.build_session_projection_shared();

    let mut second = SessionManager::open(&path, None, None).expect("other handle");
    second.append_message(assistant(2)).expect("other write");
    manager
        .append_message(assistant(3))
        .expect("refresh and append");
    assert_eq!(
        *manager.build_session_projection_shared(),
        uncached(&manager)
    );
    assert_eq!(manager.build_session_projection_shared().messages.len(), 3);
    assert_eq!(original.messages.len(), 1);

    // Simulate the file disappearing after the writer refreshed its identity.
    std::fs::remove_file(&path).expect("remove journal");
    let pending = message_entry(&manager, "failed-message", 4);
    assert!(manager.append_entry(pending).is_err());
    assert_eq!(
        *manager.build_session_projection_shared(),
        uncached(&manager)
    );
    assert_eq!(manager.build_session_projection_shared().messages.len(), 3);
    assert!(!std::path::Path::new(&path).exists());
}
