use super::*;
use kiana_session_core::session_manager::SessionManager;

#[test]
fn focus_marker_round_trips_through_the_session_file() {
    let temp = tempfile::tempdir().expect("temp");
    let cwd = temp.path().to_string_lossy().into_owned();
    let mut manager = SessionManager::create(&cwd, Some(&cwd), None).expect("create");
    let file = manager
        .get_session_file()
        .expect("session file")
        .to_string();
    // 只有会话里已经有对话内容时才会真正创建文件（TS 的 `hasConversation` 门控）；
    // 先写一条消息，再写 focus 标记。
    manager
        .append_message(kiana_agent_core::types::AgentMessage::Standard(
            kiana_ai::types::Message::User(kiana_ai::types::UserMessage {
                role: kiana_ai::types::UserRole::User,
                content: kiana_ai::types::UserContent::Text("hello".to_string()),
                timestamp: 1,
            }),
        ))
        .expect("message");
    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(focus_marker_data(Some(WorkId(7)))),
        )
        .expect("append focus");
    drop(manager);

    let manager = SessionManager::open(&file, None, None).expect("reopen");
    assert_eq!(
        active_work_from_entries(&manager.get_entries()),
        Some(WorkId(7))
    );
}

#[test]
fn clearing_the_focus_marker_and_corrupt_data_fail_closed() {
    let mut manager =
        SessionManager::in_memory("/tmp", None, None).expect("create in-memory session");
    let absent = active_work_from_entries(&manager.get_entries());
    assert!(absent.is_none());

    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(focus_marker_data(Some(WorkId(3)))),
        )
        .expect("focus");
    manager
        .append_custom_entry(ACTIVE_WORK_CUSTOM_TYPE, Some(focus_marker_data(None)))
        .expect("clear");
    assert!(active_work_from_entries(&manager.get_entries()).is_none());

    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(serde_json::json!({"workId": "nope"})),
        )
        .expect("corrupt");
    assert!(
        active_work_from_entries(&manager.get_entries()).is_none(),
        "corrupt focus data must fail closed, not keep a stale Work"
    );
}

fn user_message(text: &str, timestamp: i64) -> AgentMessage {
    use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_string()),
        timestamp,
    }))
}

fn manager_with(entries: &[(Option<WorkId>, &str)]) -> (SessionManager, SessionProjection) {
    let mut manager =
        SessionManager::in_memory("/tmp", None, None).expect("create in-memory session");
    for (index, (focus, text)) in entries.iter().enumerate() {
        if let Some(focus) = focus {
            manager
                .append_custom_entry(
                    ACTIVE_WORK_CUSTOM_TYPE,
                    Some(focus_marker_data(Some(*focus))),
                )
                .expect("focus");
        }
        manager
            .append_message(user_message(text, index as i64 + 1))
            .expect("message");
    }
    let projection = manager.build_session_projection();
    (manager, projection)
}

fn header(work_id: i64, owner: &str, created_by: &str) -> WorkScopeHeader {
    WorkScopeHeader {
        work_id: WorkId(work_id),
        work_uid: format!("uid-{work_id}"),
        owner_conversation_id: owner.to_string(),
        detached: false,
        created_by: created_by.to_string(),
    }
}

#[test]
fn resolve_scope_applies_focus_and_excludes_other_work() {
    let (manager, projection) = manager_with(&[
        (None, "baseline"),
        (Some(WorkId(1)), "alpha"),
        (Some(WorkId(2)), "bravo"),
        (Some(WorkId(1)), "alpha again"),
    ]);
    let headers = vec![header(1, "session", "user"), header(2, "session", "user")];
    let input = WorkScopeInput {
        active_work: Some(WorkId(1)),
        legacy_enabled: false,
        allow_degraded: false,
        ledger_present: true,
        ledger_error: None,
        headers: &headers,
        conversation_id: "session",
        focus_history: true,
        work_enabled: true,
    };
    let scoped = resolve_scope(&projection, &manager.get_entries(), &input).expect("scope");
    let text = format!("{:?}", scoped.messages);
    assert!(text.contains("baseline"));
    assert!(text.contains("alpha"));
    assert!(text.contains("alpha again"));
    assert!(!text.contains("bravo"));
    assert_eq!(scoped.status, ScopeStatus::Applied);
    assert_eq!(scoped.work_uid.as_deref(), Some("uid-1"));
    assert!(scoped.focus_applied);

    // Checkpoint/compaction can remove messages from the model projection;
    // the authorized original history must still isolate the two Works.
    let mut trimmed = manager.build_session_projection();
    trimmed
        .entries
        .retain(|entry| !format!("{:?}", entry.source_entry).contains("alpha"));
    let scoped = resolve_scope(&trimmed, &manager.get_entries(), &input).expect("trimmed scope");
    let branch = manager.get_entries();
    let history = projection::scoped_history(&branch, &scoped);
    assert!(!history.is_empty());
    for &entry in &history {
        assert!(branch.iter().any(|original| std::ptr::eq(original, entry)));
    }
    let text = format!("{history:?}");
    assert!(text.contains("alpha"));
    assert!(!text.contains("bravo"));
}

#[test]
fn resolve_scope_survives_a_marker_that_is_pruned_from_the_projection() {
    let (manager, mut projection) = manager_with(&[
        (None, "baseline"),
        (Some(WorkId(1)), "alpha"),
        (Some(WorkId(2)), "bravo"),
    ]);
    // 模拟压缩：标记条目不在投影里，但仍在分支历史中。
    projection
        .entries
        .retain(|entry| focus_work_id(&entry.source_entry).is_none());
    let headers = vec![header(1, "session", "user"), header(2, "session", "user")];
    let input = WorkScopeInput {
        active_work: Some(WorkId(1)),
        legacy_enabled: false,
        allow_degraded: false,
        ledger_present: true,
        ledger_error: None,
        headers: &headers,
        conversation_id: "session",
        focus_history: true,
        work_enabled: true,
    };
    let scoped = resolve_scope(&projection, &manager.get_entries(), &input)
        .expect("history keeps the ownership");
    let text = format!("{:?}", scoped.messages);
    assert!(text.contains("alpha"));
    assert!(!text.contains("bravo"));
    assert_eq!(scoped.status, ScopeStatus::Applied);
}

#[test]
fn work_focus_required_when_a_user_work_exists_without_focus() {
    let (manager, projection) = manager_with(&[(None, "chat")]);
    let headers = vec![header(5, "session", "user")];
    let input = WorkScopeInput {
        active_work: None,
        legacy_enabled: false,
        allow_degraded: false,
        ledger_present: true,
        ledger_error: None,
        headers: &headers,
        conversation_id: "session",
        focus_history: false,
        work_enabled: true,
    };
    let error =
        resolve_scope(&projection, &manager.get_entries(), &input).expect_err("WorkFocusRequired");
    assert_eq!(error.name(), "WorkFocusRequired");
    assert!(error.to_string().contains("[\"5\"]"), "{error}");
}

#[test]
fn delegate_created_works_do_not_require_focus() {
    let (manager, projection) = manager_with(&[(None, "chat")]);
    let headers = vec![header(5, "session", "delegate")];
    let input = WorkScopeInput {
        active_work: None,
        legacy_enabled: false,
        allow_degraded: false,
        ledger_present: true,
        ledger_error: None,
        headers: &headers,
        conversation_id: "session",
        focus_history: false,
        work_enabled: false,
    };
    let scoped = resolve_scope(&projection, &manager.get_entries(), &input).expect("legacy");
    assert_eq!(scoped.status, ScopeStatus::LegacyChat);
}

#[test]
fn legacy_opt_in_bypasses_focus_required() {
    let (manager, projection) = manager_with(&[(None, "chat")]);
    let headers = vec![header(5, "session", "user")];
    let input = WorkScopeInput {
        active_work: None,
        legacy_enabled: true,
        allow_degraded: false,
        ledger_present: true,
        ledger_error: None,
        headers: &headers,
        conversation_id: "session",
        focus_history: false,
        work_enabled: true,
    };
    let scoped = resolve_scope(&projection, &manager.get_entries(), &input).expect("legacy");
    assert_eq!(scoped.status, ScopeStatus::LegacyChat);
    assert!(!scoped.focus_applied);
}

#[test]
fn unavailable_scope_fails_closed_unless_explicitly_degraded() {
    let (manager, projection) = manager_with(&[(Some(WorkId(9)), "chat")]);
    let input = WorkScopeInput {
        active_work: Some(WorkId(9)),
        legacy_enabled: false,
        allow_degraded: false,
        ledger_present: true,
        ledger_error: None,
        headers: &[],
        conversation_id: "session",
        focus_history: true,
        work_enabled: true,
    };
    let error = resolve_scope(&projection, &manager.get_entries(), &input)
        .expect_err("missing header must fail closed");
    assert_eq!(error.name(), "ContextScopeUnavailable");

    let mut allowed = input.clone();
    allowed.allow_degraded = true;
    let scoped = resolve_scope(&projection, &manager.get_entries(), &allowed).expect("degraded");
    assert_eq!(scoped.status, ScopeStatus::Degraded);
    assert!(!scoped.focus_applied);
    assert!(scoped.degraded_reason.is_some());
}

#[test]
fn wire_digest_matches_the_dispatch_shape_and_is_sensitive() {
    use kiana_ai::types::{Message, Tool};
    let user = Message::User(kiana_ai::types::UserMessage {
        role: kiana_ai::types::UserRole::User,
        content: kiana_ai::types::UserContent::Text("hello".to_string()),
        timestamp: 1,
    });
    let system = Message::System(kiana_ai::types::SystemMessage {
        role: kiana_ai::types::SystemRole::System,
        content: kiana_ai::types::SystemContent::Text("sys".to_string()),
        sections: None,
        tools_added: Some(vec![Tool {
            name: "read".to_string(),
            description: String::new(),
            parameters: serde_json::json!({"type": "object"}),
            constrained_sampling: None,
        }]),
        tools_removed: None,
        timestamp: 0,
    });
    let messages = vec![system.clone(), user.clone()];
    let first = wire_digest(&messages);
    assert_eq!(first, wire_digest(&messages));
    assert_ne!(first, wire_digest(&[user]));
    let mut changed = messages.clone();
    changed.push(Message::User(kiana_ai::types::UserMessage {
        role: kiana_ai::types::UserRole::User,
        content: kiana_ai::types::UserContent::Text("world".to_string()),
        timestamp: 2,
    }));
    assert_ne!(first, wire_digest(&changed));
}

#[test]
fn project_request_digest_is_stable_and_sensitive() {
    use kiana_agent_core::types::AgentMessage;
    use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};

    fn user(text: &str, timestamp: i64) -> AgentMessage {
        AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.to_string()),
            timestamp,
        }))
    }

    let messages = vec![user("hello", 1)];
    let tools = vec!["read".to_string()];
    let first = request_digest(&messages, &tools);
    assert_eq!(first, request_digest(&messages, &tools));
    let mut changed = messages.clone();
    changed.push(user("world", 2));
    assert_ne!(first, request_digest(&changed, &tools));
}

#[test]
fn system_messages_stay_isolated_across_works_and_unfocused_mode() {
    use kiana_ai::types::{Message, SystemContent, SystemMessage, SystemRole};

    fn system_message(text: &str, timestamp: i64) -> AgentMessage {
        AgentMessage::Standard(Message::System(SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text(text.to_string()),
            sections: None,
            tools_added: None,
            tools_removed: None,
            timestamp,
        }))
    }

    let mut manager =
        SessionManager::in_memory("/tmp", None, None).expect("create in-memory session");
    // Baseline (pre-focus) system + user messages: shared across all scopes.
    manager
        .append_message(system_message("SYS_BASELINE", 1))
        .unwrap();
    manager
        .append_message(user_message("USER_BASELINE", 2))
        .unwrap();

    // Work 1 segment (with Work-1-owned SystemMessage).
    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(serde_json::json!({"workId": "1", "engineFocus": true})),
        )
        .unwrap();
    manager
        .append_message(system_message("SYS_WORK_1", 3))
        .unwrap();
    manager
        .append_message(user_message("USER_WORK_1", 4))
        .unwrap();

    // Work 2 segment (with Work-2-owned SystemMessage).
    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(serde_json::json!({"workId": "2", "engineFocus": true})),
        )
        .unwrap();
    manager
        .append_message(system_message("SYS_WORK_2", 5))
        .unwrap();
    manager
        .append_message(user_message("USER_WORK_2", 6))
        .unwrap();

    // Unfocused (Agents mode) segment after engine unfocus.
    manager
        .append_custom_entry(
            ACTIVE_WORK_CUSTOM_TYPE,
            Some(serde_json::json!({"workId": null, "engineFocus": true})),
        )
        .unwrap();
    manager
        .append_message(system_message("SYS_AGENTS", 7))
        .unwrap();
    manager
        .append_message(user_message("USER_AGENTS", 8))
        .unwrap();

    let projection = manager.build_session_projection();
    let history = manager.get_entries();
    let headers = vec![header(1, "session", "user"), header(2, "session", "user")];

    // 1. Unfocused Agents mode: keeps Baseline + Agents, excludes Work 1 and Work 2 SystemMessages!
    let unfocused = resolve_scope(
        &projection,
        &history,
        &WorkScopeInput {
            active_work: None,
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: true,
            work_enabled: true,
        },
    )
    .expect("unfocused scope");
    assert_eq!(unfocused.status, ScopeStatus::Unfocused);
    let unfocused_text = format!("{:?}", unfocused.messages);
    assert!(unfocused_text.contains("SYS_BASELINE"));
    assert!(unfocused_text.contains("SYS_AGENTS"));
    assert!(!unfocused_text.contains("SYS_WORK_1"));
    assert!(!unfocused_text.contains("SYS_WORK_2"));

    // 2. Focus Work 1: keeps Baseline + Work 1, excludes Work 2 and Agents SystemMessages!
    let work1 = resolve_scope(
        &projection,
        &history,
        &WorkScopeInput {
            active_work: Some(WorkId(1)),
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: true,
            work_enabled: true,
        },
    )
    .expect("work 1 scope");
    let work1_text = format!("{:?}", work1.messages);
    assert!(work1_text.contains("SYS_BASELINE"));
    assert!(work1_text.contains("SYS_WORK_1"));
    assert!(!work1_text.contains("SYS_WORK_2"));
    assert!(!work1_text.contains("SYS_AGENTS"));
    assert!(!work1_text.contains("USER_AGENTS"));

    // 3. Focus Work 2: keeps Baseline + Work 2, excludes Work 1 and Agents SystemMessages!
    let work2 = resolve_scope(
        &projection,
        &history,
        &WorkScopeInput {
            active_work: Some(WorkId(2)),
            legacy_enabled: false,
            allow_degraded: false,
            ledger_present: true,
            ledger_error: None,
            headers: &headers,
            conversation_id: "session",
            focus_history: true,
            work_enabled: true,
        },
    )
    .expect("work 2 scope");
    let work2_text = format!("{:?}", work2.messages);
    assert!(work2_text.contains("SYS_BASELINE"));
    assert!(work2_text.contains("SYS_WORK_2"));
    assert!(!work2_text.contains("SYS_WORK_1"));
    assert!(!work2_text.contains("SYS_AGENTS"));
}
