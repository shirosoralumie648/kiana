//! `test/suite/agent-session-runtime.test.ts`：AgentSessionRuntime 的特征测试。
#![allow(clippy::arc_with_non_send_sync)]

use crate::common;
use crate::session_support;

use std::sync::{Arc, Mutex};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::Message;
use kiana_ext_api::events::{
    ExtensionEvent, ExtensionEventKind, ExtensionEventResult, ForkPosition, MessageEndEvent,
    MessageEndEventResult, SessionBeforeForkEvent, SessionBeforeSwitchEvent, SessionShutdownEvent,
    SessionStartEvent,
};
use kiana_ext_api::events::{ExtensionHandler, SessionEvent};
use kiana_session::agent_session::PromptOptions;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntimeError, ForkSessionOptions, NewSessionOptionsInput, SwitchSessionOptions,
};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use kiana_session_core::session_writer_lease::{DEFAULT_TAKEOVER_TIMEOUT, SessionWriterLease};
use serde_json::json;

use kiana_policy::PermissionMode;
use session_support::{
    RuntimeHost, RuntimeHostOptions, install_engine, message_text, run, runtime_host,
};

/// 事件记录器（`session_before_switch` / `session_before_fork` / `session_shutdown` / `session_start`）。
#[derive(Clone, Default)]
struct RecordedEvents(Arc<Mutex<Vec<ExtensionEvent>>>);

impl RecordedEvents {
    fn push(&self, event: ExtensionEvent) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(event);
    }

    fn drain(&self) -> Vec<ExtensionEvent> {
        std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

fn recording_factory(
    events: RecordedEvents,
    cancel: Arc<Mutex<Option<String>>>,
) -> kiana_ext_api::types::ExtensionFactory {
    Arc::new(move |kiana| {
        let start_events = events.clone();
        let _ = kiana.on(
            ExtensionEventKind::SessionStart,
            ExtensionHandler::Standard(Arc::new(move |event, _ctx| {
                let events = start_events.clone();
                Box::pin(async move {
                    events.push(event);
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(None)
                })
            })),
        );
        let switch_events = events.clone();
        let switch_cancel = Arc::clone(&cancel);
        let _ = kiana.on(
            ExtensionEventKind::SessionBeforeSwitch,
            ExtensionHandler::Standard(Arc::new(move |event, _ctx| {
                let events = switch_events.clone();
                let cancel = Arc::clone(&switch_cancel);
                Box::pin(async move {
                    let reason = match &event {
                        ExtensionEvent::Session(SessionEvent::BeforeSwitch(event)) => {
                            Some(event.reason)
                        }
                        _ => None,
                    };
                    events.push(event);
                    let should_cancel = match reason {
                        Some(kiana_ext_api::events::SessionBeforeSwitchReason::New) => {
                            cancel.lock().unwrap().as_deref() == Some("new")
                        }
                        Some(kiana_ext_api::events::SessionBeforeSwitchReason::Resume) => {
                            cancel.lock().unwrap().as_deref() == Some("resume")
                        }
                        _ => false,
                    };
                    if should_cancel {
                        Ok(Some(ExtensionEventResult::SessionBeforeSwitch(
                            kiana_ext_api::events::SessionBeforeSwitchResult { cancel: Some(true) },
                        )))
                    } else {
                        Ok(None)
                    }
                })
            })),
        );
        let shutdown_events = events.clone();
        let _ = kiana.on(
            ExtensionEventKind::SessionShutdown,
            ExtensionHandler::Standard(Arc::new(move |event, _ctx| {
                let events = shutdown_events.clone();
                Box::pin(async move {
                    events.push(event);
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(None)
                })
            })),
        );
        let fork_events = events.clone();
        let fork_cancel = Arc::clone(&cancel);
        let _ = kiana.on(
            ExtensionEventKind::SessionBeforeFork,
            ExtensionHandler::Standard(Arc::new(move |event, _ctx| {
                let events = fork_events.clone();
                let cancel = Arc::clone(&fork_cancel);
                Box::pin(async move {
                    events.push(event);
                    if cancel.lock().unwrap().as_deref() == Some("fork") {
                        *cancel.lock().unwrap() = None;
                        return Ok(Some(ExtensionEventResult::SessionBeforeFork(
                            kiana_ext_api::events::SessionBeforeForkResult {
                                cancel: Some(true),
                                skip_conversation_restore: None,
                            },
                        )));
                    }
                    Ok(None)
                })
            })),
        );
        Box::pin(async {})
    })
}

fn event_summary(event: &ExtensionEvent) -> serde_json::Value {
    match event {
        ExtensionEvent::Session(SessionEvent::Start(SessionStartEvent {
            reason,
            previous_session_file,
            ..
        })) => json!({
            "type": "session_start",
            "reason": reason,
            "previousSessionFile": previous_session_file,
        }),
        ExtensionEvent::Session(SessionEvent::BeforeSwitch(SessionBeforeSwitchEvent {
            reason,
            target_session_file,
            ..
        })) => json!({
            "type": "session_before_switch",
            "reason": reason,
            "targetSessionFile": target_session_file,
        }),
        ExtensionEvent::Session(SessionEvent::Shutdown(SessionShutdownEvent {
            reason,
            target_session_file,
            ..
        })) => json!({
            "type": "session_shutdown",
            "reason": reason,
            "targetSessionFile": target_session_file,
        }),
        ExtensionEvent::Session(SessionEvent::BeforeFork(SessionBeforeForkEvent {
            entry_id,
            position,
            ..
        })) => json!({
            "type": "session_before_fork",
            "entryId": entry_id,
            "position": position,
        }),
        _ => json!({ "type": "other" }),
    }
}

fn summaries(events: &[ExtensionEvent]) -> Vec<serde_json::Value> {
    events.iter().map(event_summary).collect()
}

#[tokio::test]
async fn persists_message_end_assistant_replacements_to_the_session_manager() {
    run(async {
        let factory: kiana_ext_api::types::ExtensionFactory = Arc::new(|kiana| {
            let _ = kiana.on(
                ExtensionEventKind::MessageEnd,
                ExtensionHandler::Standard(Arc::new(|event, _ctx| {
                    Box::pin(async move {
                        let ExtensionEvent::MessageEnd(MessageEndEvent { message, .. }) = event
                        else {
                            return Ok(None);
                        };
                        let AgentMessage::Standard(Message::Assistant(mut assistant)) = message
                        else {
                            return Ok(None);
                        };
                        assistant.usage.cost.total = 0.123;
                        Ok(Some(ExtensionEventResult::MessageEnd(
                            MessageEndEventResult {
                                message: Some(AgentMessage::Standard(Message::Assistant(
                                    assistant,
                                ))),
                            },
                        )))
                    })
                })),
            );
            Box::pin(async {})
        });
        let host = runtime_host(RuntimeHostOptions {
            extension_factory: Some(factory),
            ..Default::default()
        })
        .await;
        let session = host.runtime.session();
        session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let assistant = session
            .messages()
            .into_iter()
            .find_map(|message| match message {
                AgentMessage::Standard(Message::Assistant(assistant)) => Some(assistant),
                _ => None,
            })
            .expect("assistant message");
        assert_eq!(assistant.usage.cost.total, 0.123);
        let persisted = session
            .session_manager()
            .get_entries()
            .into_iter()
            .find_map(|entry| match entry {
                kiana_session_core::session_manager::SessionEntry::Message(entry) => {
                    match entry.message {
                        AgentMessage::Standard(Message::Assistant(assistant)) => Some(assistant),
                        _ => None,
                    }
                }
                _ => None,
            })
            .expect("persisted assistant");
        assert_eq!(persisted.usage.cost.total, 0.123);
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn preserves_an_existing_session_when_importing_a_file_with_the_same_name() {
    run(async {
        let host = runtime_host(RuntimeHostOptions::default()).await;
        let session_dir = host.runtime.session().session_manager().get_session_dir().to_string();
        let import_dir = host.temp_dir.path().join("import");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        std::fs::create_dir_all(&import_dir).expect("import dir");
        let stored_path = std::path::Path::new(&session_dir).join("collision.jsonl");
        let import_path = import_dir.join("collision.jsonl");
        let stored = format!(
            "{}\n",
            json!({"type":"session","version":3,"id":"stored","timestamp":"2026-01-01T00:00:00.000Z","cwd":host.cwd})
        );
        let imported = format!(
            "{}\n",
            json!({"type":"session","version":3,"id":"imported","timestamp":"2026-01-01T00:00:00.000Z","cwd":host.cwd})
        );
        std::fs::write(&stored_path, &stored).expect("stored session");
        std::fs::write(&import_path, &imported).expect("import session");

        host.runtime
            .import_from_jsonl(import_path.to_str().unwrap(), None)
            .await
            .expect("import");

        assert_eq!(std::fs::read_to_string(&stored_path).expect("read"), stored);
        let session_file = host.runtime.session().session_file().expect("session file");
        assert_ne!(session_file, stored_path.to_string_lossy());
        assert!(
            std::fs::read_to_string(&session_file)
                .expect("read imported")
                .contains("\"id\":\"imported\"")
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn missing_import_cwd_leaves_no_copy_and_retry_uses_the_original_name() {
    run(async {
        let host = runtime_host(RuntimeHostOptions::default()).await;
        host.runtime
            .session()
            .prompt("current session".to_string(), PromptOptions::default())
            .await
            .expect("current prompt");
        let current_session_id = host.runtime.session().session_id();
        let session_dir = host
            .runtime
            .session()
            .session_manager()
            .get_session_dir()
            .to_string();
        let source = host.temp_dir.path().join("missing-cwd.jsonl");
        let missing_cwd = host.temp_dir.path().join("removed-project");
        std::fs::write(
            &source,
            format!(
                "{}\n",
                json!({
                    "type": "session",
                    "version": 3,
                    "id": "missing-cwd",
                    "timestamp": "2026-01-01T00:00:00.000Z",
                    "cwd": missing_cwd,
                })
            ),
        )
        .expect("source session");
        let destination = std::path::Path::new(&session_dir).join("missing-cwd.jsonl");

        let error = host
            .runtime
            .import_from_jsonl(source.to_str().unwrap(), None)
            .await
            .expect_err("missing cwd prompts the user before import");
        assert!(matches!(
            error,
            AgentSessionRuntimeError::MissingSessionCwd(_)
        ));
        assert!(!destination.exists(), "cancel leaves no stored copy");
        assert_eq!(host.runtime.session().session_id(), current_session_id);
        host.runtime
            .session()
            .prompt("still usable".to_string(), PromptOptions::default())
            .await
            .expect("prompt after cancelled import");

        host.runtime
            .import_from_jsonl(source.to_str().unwrap(), Some(&host.cwd))
            .await
            .expect("retry in current cwd");
        assert_eq!(
            host.runtime.session().session_file().as_deref(),
            Some(destination.to_str().unwrap())
        );
        assert!(destination.exists());
        assert!(
            !std::path::Path::new(&session_dir)
                .join("missing-cwd-1.jsonl")
                .exists(),
            "retry does not create an unused suffixed copy"
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn import_maps_copyfile_failures_to_node_error_text() {
    run(async {
        let temp = tempfile::tempdir().expect("temp");
        let session_dir = temp.path().join("sessions");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        let cwd = temp.path().join("project");
        std::fs::create_dir_all(&cwd).expect("cwd");
        let session_manager = SessionManager::create(
            cwd.to_str().unwrap(),
            Some(session_dir.to_str().unwrap()),
            None,
        )
        .expect("session manager");
        let host = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.to_string_lossy().into_owned()),
            session_manager: Some(session_manager),
            ..Default::default()
        })
        .await;
        let normalized_session_dir = host
            .runtime
            .session()
            .session_manager()
            .get_session_dir()
            .to_string();
        let source = temp.path().join("a-directory");
        std::fs::create_dir_all(&source).expect("source dir");
        let destination = std::path::Path::new(&normalized_session_dir).join("a-directory");

        let error = host
            .runtime
            .import_from_jsonl(source.to_str().unwrap(), None)
            .await
            .expect_err("copying a directory must fail");
        assert_eq!(
            error.to_string(),
            format!(
                "EISDIR: illegal operation on a directory, copyfile '{}' -> '{}'",
                source.display(),
                destination.display()
            )
        );
        host.dispose().await;
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn import_preserves_the_source_file_permissions() {
    use std::os::unix::fs::PermissionsExt;

    run(async {
        let temp = tempfile::tempdir().expect("temp");
        let session_dir = temp.path().join("sessions");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        let cwd = temp.path().join("project");
        std::fs::create_dir_all(&cwd).expect("cwd");
        let cwd_string = cwd.to_string_lossy().into_owned();
        let session_manager =
            SessionManager::create(&cwd_string, Some(session_dir.to_str().unwrap()), None)
                .expect("session manager");
        let host = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd_string.clone()),
            session_manager: Some(session_manager),
            ..Default::default()
        })
        .await;

        let import_dir = temp.path().join("import-src");
        std::fs::create_dir_all(&import_dir).expect("import dir");
        let mut source_manager =
            SessionManager::create(&cwd_string, Some(import_dir.to_str().unwrap()), None)
                .expect("source manager");
        source_manager
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text("hi".to_string()),
                    timestamp: 0,
                },
            )))
            .expect("append");
        let source_file = source_manager.get_session_file().expect("source file");
        std::fs::set_permissions(source_file, std::fs::Permissions::from_mode(0o700))
            .expect("chmod source");

        host.runtime
            .import_from_jsonl(source_file, None)
            .await
            .expect("import");
        let destination = host.runtime.session().session_file().expect("session file");
        let mode = std::fs::metadata(&destination)
            .expect("destination metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "copyFileSync preserves the source mode");
        host.dispose().await;
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn import_maps_mkdir_failures_to_node_error_text() {
    use std::os::unix::fs::PermissionsExt;

    run(async {
        let temp = tempfile::tempdir().expect("temp");
        let readonly_parent = temp.path().join("readonly");
        std::fs::create_dir_all(&readonly_parent).expect("readonly parent");
        let session_dir = readonly_parent.join("sessions");
        std::fs::create_dir_all(&session_dir).expect("session dir");
        let cwd = temp.path().join("project");
        std::fs::create_dir_all(&cwd).expect("cwd");
        let session_manager = SessionManager::create(
            cwd.to_str().unwrap(),
            Some(session_dir.to_str().unwrap()),
            None,
        )
        .expect("session manager");
        let host = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.to_string_lossy().into_owned()),
            session_manager: Some(session_manager),
            ..Default::default()
        })
        .await;
        let normalized_session_dir = host
            .runtime
            .session()
            .session_manager()
            .get_session_dir()
            .to_string();
        // 会话目录在 apply/newSession 前不存在时才走 `mkdirSync(dir, { recursive: true })`。
        std::fs::remove_dir_all(&normalized_session_dir).expect("remove session dir");
        std::fs::set_permissions(&readonly_parent, std::fs::Permissions::from_mode(0o500))
            .expect("chmod readonly");
        // 以 root 运行时 chmod 不生效（测试机通常不是 root）；此时跳过错误断言。
        let privileged = std::fs::create_dir(readonly_parent.join("probe")).is_ok();
        if privileged {
            let _ = std::fs::remove_dir(readonly_parent.join("probe"));
            std::fs::set_permissions(&readonly_parent, std::fs::Permissions::from_mode(0o700))
                .expect("restore");
            host.dispose().await;
            return;
        }
        let import_dir = temp.path().join("import");
        std::fs::create_dir_all(&import_dir).expect("import dir");
        let import_path = import_dir.join("imported.jsonl");
        std::fs::write(
            &import_path,
            format!(
                "{}\n",
                json!({"type":"session","version":3,"id":"imported","timestamp":"2026-01-01T00:00:00.000Z","cwd":host.cwd})
            ),
        )
        .expect("import session");

        let error = host
            .runtime
            .import_from_jsonl(import_path.to_str().unwrap(), None)
            .await
            .expect_err("mkdir must fail");
        std::fs::set_permissions(&readonly_parent, std::fs::Permissions::from_mode(0o700))
            .expect("restore");
        assert_eq!(
            error.to_string(),
            format!(
                "EACCES: permission denied, mkdir '{}'",
                normalized_session_dir
            )
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn emits_session_before_switch_and_session_start_for_new_and_resume_flows() {
    run(async {
        let events = RecordedEvents::default();
        let cancel = Arc::new(Mutex::new(None));
        let host = runtime_host(RuntimeHostOptions {
            extension_factory: Some(recording_factory(events.clone(), cancel)),
            ..Default::default()
        })
        .await;
        host.bind_extensions().await;
        assert_eq!(
            summaries(&events.drain()),
            vec![json!({"type":"session_start","reason":"startup","previousSessionFile":null})]
        );

        host.runtime
            .session()
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let original_session_file = host.runtime.session().session_file();
        let original_session = host.runtime.session();

        let result = host
            .runtime
            .new_session(None)
            .await
            .expect("new session");
        assert!(!result.cancelled);
        host.bind_extensions().await;
        assert!(!std::ptr::eq(
            &host.runtime.session() as *const _,
            &original_session as *const _
        ));
        assert!(host.runtime.session().messages().is_empty());
        let second_session_file = host.runtime.session().session_file();
        assert_eq!(
            summaries(&events.drain()),
            vec![
                json!({"type":"session_before_switch","reason":"new","targetSessionFile":null}),
                json!({"type":"session_shutdown","reason":"new","targetSessionFile":second_session_file}),
                json!({"type":"session_start","reason":"new","previousSessionFile":original_session_file}),
            ]
        );

        let result = host
            .runtime
            .switch_session(
                original_session_file.as_deref().unwrap(),
                None,
            )
            .await
            .expect("switch");
        assert!(!result.cancelled);
        host.bind_extensions().await;
        assert_eq!(
            summaries(&events.drain()),
            vec![
                json!({"type":"session_before_switch","reason":"resume","targetSessionFile":original_session_file}),
                json!({"type":"session_shutdown","reason":"resume","targetSessionFile":original_session_file}),
                json!({"type":"session_start","reason":"resume","previousSessionFile":second_session_file}),
            ]
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn honors_session_before_switch_cancellation_for_new_and_resume() {
    run(async {
        let events = RecordedEvents::default();
        let cancel = Arc::new(Mutex::new(None));
        let host = runtime_host(RuntimeHostOptions {
            extension_factory: Some(recording_factory(events.clone(), Arc::clone(&cancel))),
            ..Default::default()
        })
        .await;
        host.bind_extensions().await;
        events.drain();
        host.runtime
            .session()
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let original_session_file = host.runtime.session().session_file();

        *cancel.lock().unwrap() = Some("new".to_string());
        let result = host.runtime.new_session(None).await.expect("new");
        assert!(result.cancelled);
        assert_eq!(host.runtime.session().session_file(), original_session_file);

        events.drain();
        let other_dir = tempfile::tempdir().expect("other dir");
        let other = SessionManager::create(
            other_dir.path().to_str().unwrap(),
            Some(other_dir.path().join("sessions").to_str().unwrap()),
            None,
        )
        .expect("other session");
        let other_file = other.get_session_file().map(str::to_string);
        // 写入一个用户消息以持久化。
        let mut other = other;
        other
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text("other".to_string()),
                    timestamp: 0,
                },
            )))
            .expect("append");
        drop(other);
        *cancel.lock().unwrap() = Some("resume".to_string());
        let result = host
            .runtime
            .switch_session(other_file.as_deref().unwrap(), None)
            .await
            .expect("switch");
        assert!(result.cancelled);
        assert_eq!(host.runtime.session().session_file(), original_session_file);
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn emits_session_before_fork_and_session_start_and_honors_cancellation() {
    run(async {
        let events = RecordedEvents::default();
        let cancel = Arc::new(Mutex::new(None));
        let host = runtime_host(RuntimeHostOptions {
            extension_factory: Some(recording_factory(events.clone(), Arc::clone(&cancel))),
            ..Default::default()
        })
        .await;
        host.bind_extensions().await;
        events.drain();
        host.runtime
            .session()
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let user_message = host.runtime.session().get_user_messages_for_forking()[0].clone();
        let previous_session_file = host.runtime.session().session_file();

        let result = host
            .runtime
            .fork(&user_message.0, None)
            .await
            .expect("fork");
        assert!(!result.cancelled);
        assert_eq!(result.selected_text.as_deref(), Some("hello"));
        host.bind_extensions().await;
        let file = host.runtime.session().session_file();
        assert_eq!(
            summaries(&events.drain()),
            vec![
                json!({"type":"session_before_fork","entryId":user_message.0,"position":"before"}),
                json!({"type":"session_shutdown","reason":"fork","targetSessionFile":file}),
                json!({"type":"session_start","reason":"fork","previousSessionFile":previous_session_file}),
            ]
        );
        let session_id = host.runtime.session().session_id();
        assert!(file.as_deref().unwrap().contains(&format!("_{session_id}.jsonl")));

        events.drain();
        *cancel.lock().unwrap() = Some("fork".to_string());
        let result = host
            .runtime
            .fork(&user_message.0, None)
            .await
            .expect("fork");
        assert!(result.cancelled);
        assert_eq!(
            summaries(&events.drain()),
            vec![json!({"type":"session_before_fork","entryId":user_message.0,"position":"before"})]
        );

        events.drain();
        *cancel.lock().unwrap() = Some("fork".to_string());
        let result = host
            .runtime
            .fork(
                "missing-entry",
                Some(ForkSessionOptions {
                    position: Some(ForkPosition::At),
                    ..Default::default()
                }),
            )
            .await
            .expect("fork");
        assert!(result.cancelled);
        assert_eq!(
            summaries(&events.drain()),
            vec![json!({"type":"session_before_fork","entryId":"missing-entry","position":"at"})]
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn reports_why_an_unflushed_session_cannot_be_forked() {
    run(async {
        let host = runtime_host(RuntimeHostOptions::default()).await;
        let session_file = host.runtime.session().session_file().expect("session file");
        let leaf_id = host
            .runtime
            .session()
            .session_manager()
            .get_leaf_id()
            .map(str::to_string)
            .expect("leaf");
        assert!(!std::path::Path::new(&session_file).exists());
        let error = host
            .runtime
            .fork(
                &leaf_id,
                Some(ForkSessionOptions {
                    position: Some(ForkPosition::At),
                    ..Default::default()
                }),
            )
            .await
            .expect_err("must fail");
        assert_eq!(
            error.to_string(),
            "This session has not been saved yet. Send a message before cloning or forking it."
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn duplicates_the_current_active_branch_when_forking_at_the_current_position() {
    run(async {
        let host = runtime_host(RuntimeHostOptions::default()).await;
        let session = host.runtime.session();
        session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("p1");
        session
            .prompt("again".to_string(), PromptOptions::default())
            .await
            .expect("p2");
        let before: Vec<(String, String)> = session
            .messages()
            .iter()
            .map(|message| (message.role().to_string(), message_text(message)))
            .collect();
        let previous_session_file = session.session_file();
        let leaf_id = session
            .session_manager()
            .get_leaf_id()
            .map(str::to_string)
            .expect("leaf");
        let result = host
            .runtime
            .fork(
                &leaf_id,
                Some(ForkSessionOptions {
                    position: Some(ForkPosition::At),
                    ..Default::default()
                }),
            )
            .await
            .expect("fork");
        assert!(!result.cancelled);
        assert!(result.selected_text.is_none());
        let new_session = host.runtime.session();
        assert_ne!(new_session.session_file(), previous_session_file);
        let after: Vec<(String, String)> = new_session
            .messages()
            .iter()
            .map(|message| (message.role().to_string(), message_text(message)))
            .collect();
        assert_eq!(after, before);
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn duplicates_the_current_active_branch_in_memory_when_forking_at_the_current_position() {
    run(async {
        let temp = tempfile::tempdir().expect("temp");
        let cwd = temp.path().join("project");
        std::fs::create_dir_all(&cwd).expect("cwd");
        let cwd = cwd.to_string_lossy().into_owned();
        let session_manager = SessionManager::in_memory(&cwd, None, None).expect("session");
        let host = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.clone()),
            session_manager: Some(session_manager),
            ..Default::default()
        })
        .await;
        let session = host.runtime.session();
        session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("p1");
        session
            .prompt("again".to_string(), PromptOptions::default())
            .await
            .expect("p2");
        let before: Vec<(String, String)> = session
            .messages()
            .iter()
            .map(|message| (message.role().to_string(), message_text(message)))
            .collect();
        let leaf_id = session
            .session_manager()
            .get_leaf_id()
            .map(str::to_string)
            .expect("leaf");
        assert_eq!(session.session_file(), None);
        let result = host
            .runtime
            .fork(
                &leaf_id,
                Some(ForkSessionOptions {
                    position: Some(ForkPosition::At),
                    ..Default::default()
                }),
            )
            .await
            .expect("fork");
        assert!(!result.cancelled);
        assert!(result.selected_text.is_none());
        let new_session = host.runtime.session();
        assert_eq!(new_session.session_file(), None);
        let after: Vec<(String, String)> = new_session
            .messages()
            .iter()
            .map(|message| (message.role().to_string(), message_text(message)))
            .collect();
        assert_eq!(after, before);
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn throws_when_forking_with_an_invalid_entry_id() {
    run(async {
        let host = runtime_host(RuntimeHostOptions::default()).await;
        let error = host
            .runtime
            .fork("missing-entry", None)
            .await
            .expect_err("must fail");
        assert!(matches!(
            error,
            AgentSessionRuntimeError::InvalidEntryIdForForking
        ));
        assert_eq!(error.to_string(), "Invalid entry ID for forking");
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn updates_the_runtime_session_cwd_on_cross_cwd_session_replacement() {
    run(async {
        let first_dir = tempfile::tempdir().expect("first");
        let second_dir = tempfile::tempdir().expect("second");
        let first = runtime_host(RuntimeHostOptions {
            cwd: Some(first_dir.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await;
        let second_session_dir = second_dir.path().join("sessions");
        let mut second_session = SessionManager::create(
            second_dir.path().to_str().unwrap(),
            Some(second_session_dir.to_str().unwrap()),
            None,
        )
        .expect("second session");
        second_session
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text("other".to_string()),
                    timestamp: 0,
                },
            )))
            .expect("persist second session");
        let other_session_file = second_session.get_session_file().expect("file").to_string();
        drop(second_session);
        first
            .runtime
            .switch_session(&other_session_file, None)
            .await
            .expect("switch");
        assert_eq!(
            std::fs::canonicalize(first.runtime.session().session_manager().get_cwd())
                .expect("canonical"),
            std::fs::canonicalize(second_dir.path()).expect("canonical")
        );
        assert_eq!(
            std::fs::canonicalize(first.runtime.cwd()).expect("canonical cwd"),
            std::fs::canonicalize(second_dir.path()).expect("canonical")
        );
        first.dispose().await;
    })
    .await;
}

const WRITER_LEASE_CHILD_PATH: &str = "KIANA_RESUME_LEASE_CHILD_PATH";
const WRITER_LEASE_CHILD_READY: &str = "KIANA_RESUME_LEASE_CHILD_READY";
const WRITER_LEASE_CHILD_RELEASE: &str = "KIANA_RESUME_LEASE_CHILD_RELEASE";

struct WriterLeaseChild(std::process::Child);

impl Drop for WriterLeaseChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn hold_session_writer_lease_child() {
    let Ok(session_file) = std::env::var(WRITER_LEASE_CHILD_PATH) else {
        return;
    };
    let ready_file = std::env::var(WRITER_LEASE_CHILD_READY).expect("ready file");
    let release_file = std::env::var(WRITER_LEASE_CHILD_RELEASE).expect("release file");
    let mut manager = SessionManager::open(&session_file, None, None).expect("child open");
    manager
        .acquire_existing_writer_lease()
        .expect("child acquires writer lease");
    std::fs::write(&ready_file, "ready").expect("write ready file");
    while !std::path::Path::new(&release_file).exists() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[tokio::test]
async fn refusing_a_busy_resume_keeps_the_current_session_usable() {
    run(async {
        let current_dir = tempfile::tempdir().expect("current");
        let target_dir = tempfile::tempdir().expect("target");
        let current = runtime_host(RuntimeHostOptions {
            cwd: Some(current_dir.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await;
        current
            .runtime
            .session()
            .prompt("current session".to_string(), PromptOptions::default())
            .await
            .expect("current prompt");
        let current_session_id = current.runtime.session().session_id();

        let target_session_dir = target_dir.path().join("sessions");
        let mut target_session = SessionManager::create(
            target_dir.path().to_str().unwrap(),
            Some(target_session_dir.to_str().unwrap()),
            None,
        )
        .expect("target session");
        target_session
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text("target".to_string()),
                    timestamp: 0,
                },
            )))
            .expect("persist target session");
        let target_session_file = target_session
            .get_session_file()
            .expect("target file")
            .to_string();
        drop(target_session);

        let ready_file = target_dir.path().join("writer-ready");
        let release_file = target_dir.path().join("writer-release");
        let mut child = WriterLeaseChild(
            std::process::Command::new(std::env::current_exe().expect("test executable"))
                .args([
                    "--exact",
                    test_name!("hold_session_writer_lease_child"),
                    "--nocapture",
                ])
                .env(WRITER_LEASE_CHILD_PATH, &target_session_file)
                .env(WRITER_LEASE_CHILD_READY, &ready_file)
                .env(WRITER_LEASE_CHILD_RELEASE, &release_file)
                .spawn()
                .expect("spawn lease holder"),
        );
        let mut lease_acquired = false;
        for _ in 0..500 {
            if ready_file.exists() {
                lease_acquired = true;
                break;
            }
            if child.0.try_wait().expect("poll lease holder").is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(lease_acquired, "child did not acquire the writer lease");

        let result = current
            .runtime
            .switch_session(&target_session_file, None)
            .await;
        std::fs::write(&release_file, "release").expect("release child");
        let child_status = child.0.wait().expect("wait for lease holder");
        assert!(child_status.success(), "lease holder failed");

        let error = result.expect_err("another process owns the target writer lease");
        assert!(error.to_string().contains("Session file is busy"));
        assert_eq!(current.runtime.session().session_id(), current_session_id);
        current
            .runtime
            .session()
            .prompt("still usable".to_string(), PromptOptions::default())
            .await
            .expect("prompt after rejected resume");

        current.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn read_only_follow_adopts_external_entries_and_upgrades_to_writer() {
    run(async {
        let current_dir = tempfile::tempdir().expect("current");
        let target_dir = tempfile::tempdir().expect("target");
        let current = runtime_host(RuntimeHostOptions {
            cwd: Some(current_dir.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await;

        let target_session_dir = target_dir.path().join("sessions");
        let mut target_session = SessionManager::create(
            target_dir.path().to_str().unwrap(),
            Some(target_session_dir.to_str().unwrap()),
            None,
        )
        .expect("target session");
        target_session
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text("target".to_string()),
                    timestamp: 0,
                },
            )))
            .expect("persist target session");
        let target_session_file = target_session
            .get_session_file()
            .expect("target file")
            .to_string();
        drop(target_session);

        let ready_file = target_dir.path().join("writer-ready");
        let release_file = target_dir.path().join("writer-release");
        let mut child = WriterLeaseChild(
            std::process::Command::new(std::env::current_exe().expect("test executable"))
                .args([
                    "--exact",
                    test_name!("hold_session_writer_lease_child"),
                    "--nocapture",
                ])
                .env(WRITER_LEASE_CHILD_PATH, &target_session_file)
                .env(WRITER_LEASE_CHILD_READY, &ready_file)
                .env(WRITER_LEASE_CHILD_RELEASE, &release_file)
                .spawn()
                .expect("spawn lease holder"),
        );
        let mut lease_acquired = false;
        for _ in 0..500 {
            if ready_file.exists() {
                lease_acquired = true;
                break;
            }
            if child.0.try_wait().expect("poll lease holder").is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(lease_acquired, "child did not acquire the writer lease");

        let result = current
            .runtime
            .switch_session_read_only(&target_session_file, None)
            .await
            .expect("read-only switch succeeds while another window writes");
        assert!(!result.cancelled);
        let session = current.runtime.session();
        assert!(session.is_read_only());
        assert!(session.is_busy_elsewhere());
        assert_eq!(
            session.busy_owner().map(|owner| owner.pid),
            Some(child.0.id())
        );

        let error = session
            .prompt("blocked".to_string(), PromptOptions::default())
            .await
            .expect_err("read-only follower cannot send");
        assert!(error.to_string().contains("只读"), "got: {error}");
        let approval = session
            .approve_work("missing-approval")
            .await
            .expect_err("read-only follower cannot approve");
        assert!(
            approval.contains("只读") || approval.contains("不能审批"),
            "got: {approval}"
        );

        std::fs::write(&release_file, "release").expect("release child");
        assert!(child.0.wait().expect("wait for lease holder").success());

        let mut external = SessionManager::open(&target_session_file, None, None)
            .expect("external writer after child exit");
        external
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text("external".to_string()),
                    timestamp: 1,
                },
            )))
            .expect("external append");
        drop(external);

        let before = session.messages().len();
        let off_thread = session.clone();
        assert!(
            tokio::task::spawn_blocking(move || off_thread.adopt_external_entries())
                .await
                .expect("join refresh")
                .expect("adopt")
        );
        assert_eq!(session.messages().len(), before + 1);

        session
            .upgrade_to_writer(DEFAULT_TAKEOVER_TIMEOUT)
            .expect("upgrade to writer");
        assert!(!session.is_read_only());
        assert!(!session.is_busy_elsewhere());
        session
            .prompt("after takeover".to_string(), PromptOptions::default())
            .await
            .expect("prompt after takeover");

        current.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn writer_polling_takeover_request_downgrades_to_reader() {
    run(async {
        let dir = tempfile::tempdir().expect("dir");
        let current = runtime_host(RuntimeHostOptions {
            cwd: Some(dir.path().to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await;
        let session = current.runtime.session();
        session
            .prompt("first".to_string(), PromptOptions::default())
            .await
            .expect("first prompt");
        let session_file = session.session_file().expect("session file");
        let requester_file = session_file.clone();
        let requester = std::thread::spawn(move || {
            SessionWriterLease::try_acquire_takeover(
                std::path::Path::new(&requester_file),
                DEFAULT_TAKEOVER_TIMEOUT,
            )
        });
        let mut downgraded = false;
        for _ in 0..500 {
            if session.poll_takeover_request() {
                downgraded = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            downgraded,
            "writer should see the takeover request and downgrade"
        );
        assert!(session.is_read_only());
        let lease = requester
            .join()
            .expect("join requester")
            .expect("requester acquires after downgrade");
        let error = session
            .prompt("blocked".to_string(), PromptOptions::default())
            .await
            .expect_err("downgraded session cannot send");
        assert!(error.to_string().contains("只读"), "got: {error}");
        drop(lease);
        session
            .upgrade_to_writer(DEFAULT_TAKEOVER_TIMEOUT)
            .expect("take back ownership");
        assert!(!session.is_read_only());
        session
            .prompt("after re-takeover".to_string(), PromptOptions::default())
            .await
            .expect("prompt after re-takeover");
        current.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn restores_model_and_thinking_state_from_the_destination_session() {
    run(async {
        let _engine = install_engine();
        let dir = tempfile::tempdir().expect("dir");
        let other_dir = dir.path().join("other");
        std::fs::create_dir_all(&other_dir).expect("other");
        let source_cwd = dir.path().join("source");
        std::fs::create_dir_all(&source_cwd).expect("source");
        let source = runtime_host(RuntimeHostOptions {
            cwd: Some(source_cwd.to_string_lossy().into_owned()),
            bootstrap_model: false,
            ..Default::default()
        })
        .await;
        let other = runtime_host(RuntimeHostOptions {
            cwd: Some(other_dir.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .await;
        let other_session = other.runtime.session();
        other_session
            .set_model(
                other
                    .faux
                    .get_model(Some("faux-2"))
                    .expect("faux-2")
                    .clone(),
                Default::default(),
            )
            .await
            .expect("set model");
        other_session
            .set_thinking_level(kiana_ai::types::ModelThinkingLevel::Off, Default::default());
        other_session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let target = other_session.session_file().expect("file");

        source
            .runtime
            .switch_session(&target, None)
            .await
            .expect("switch");
        let session = source.runtime.session();
        assert_eq!(
            session.model().map(|model| model.id),
            Some("faux-2".to_string())
        );
        assert_eq!(
            session.thinking_level(),
            kiana_ai::types::ModelThinkingLevel::Off
        );
        source.dispose().await;
        other.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn new_session_treats_an_empty_parent_session_as_absent() {
    run(async {
        let host = runtime_host(RuntimeHostOptions::default()).await;
        host.runtime
            .new_session(Some(NewSessionOptionsInput {
                parent_session: Some(String::new()),
                setup: None,
                with_session: None,
            }))
            .await
            .expect("new session");
        let header = host
            .runtime
            .session()
            .session_manager()
            .get_header()
            .cloned()
            .expect("header");
        assert_eq!(header.parent_session, None);

        host.runtime
            .new_session(Some(NewSessionOptionsInput {
                parent_session: Some("/tmp/parent-session.jsonl".to_string()),
                setup: None,
                with_session: None,
            }))
            .await
            .expect("new session");
        let header = host
            .runtime
            .session()
            .session_manager()
            .get_header()
            .cloned()
            .expect("header");
        assert_eq!(
            header.parent_session,
            Some("/tmp/parent-session.jsonl".to_string())
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn awaits_async_new_session_setup_before_refreshing_context() {
    run(async {
        let host = runtime_host(RuntimeHostOptions::default()).await;
        let setup: kiana_ext_api::types::SetupFn = Arc::new(|manager| {
            Box::pin(async move {
                // 真正的异步等待：只有在 setup 被 await 时才会继续。
                tokio::task::yield_now().await;
                manager
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .append_message(AgentMessage::Standard(Message::User(
                        kiana_ai::types::UserMessage {
                            role: kiana_ai::types::UserRole::User,
                            content: kiana_ai::types::UserContent::Text("from setup".to_string()),
                            timestamp: 0,
                        },
                    )))
                    .expect("append from setup");
            })
        });
        host.runtime
            .new_session(Some(NewSessionOptionsInput {
                parent_session: None,
                setup: Some(setup),
                with_session: None,
            }))
            .await
            .expect("new session");
        let session = host.runtime.session();
        assert!(
            session
                .messages()
                .iter()
                .any(|message| message_text(message) == "from setup"),
            "setup must be awaited and refreshContext must run after it"
        );
        host.dispose().await;
    })
    .await;
}

/// 阻塞到 abort 的工具（TS 的 `block` 工具）。
struct BlockingExecute {
    started: Arc<tokio::sync::Notify>,
    release: Option<Arc<tokio::sync::Notify>>,
    completed: Option<Arc<tokio::sync::Notify>>,
}

impl kiana_ext_api::tool_types::ToolDefinitionExecute for BlockingExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: serde_json::Value,
        signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        _ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> kiana_agent_core::types::BoxFuture<
        'a,
        Result<
            kiana_agent_core::types::AgentToolResult<serde_json::Value>,
            kiana_agent_core::types::AgentToolError,
        >,
    > {
        let started = Arc::clone(&self.started);
        let release = self.release.clone();
        let completed = self.completed.clone();
        Box::pin(async move {
            started.notify_one();
            if let Some(release) = release {
                release.notified().await;
            } else if let Some(signal) = signal {
                signal.cancelled().await;
            }
            if let Some(completed) = completed {
                completed.notify_one();
            }
            Ok(kiana_agent_core::types::AgentToolResult {
                content: vec![kiana_ai::types::UserContentBlock::Text(
                    kiana_ai::types::TextContent {
                        kind_text: kiana_ai::types::TextKind::Text,
                        text: "tool aborted".to_string(),
                        text_signature: None,
                    },
                )],
                details: serde_json::Value::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

#[tokio::test]
async fn follower_defers_external_entries_until_active_run_finishes() {
    run(async {
        let started = Arc::new(tokio::sync::Notify::new());
        let started_for_tool = Arc::clone(&started);
        let release = Arc::new(tokio::sync::Notify::new());
        let release_for_tool = Arc::clone(&release);
        let completed = Arc::new(tokio::sync::Notify::new());
        let completed_for_tool = Arc::clone(&completed);
        let factory: kiana_ext_api::types::ExtensionFactory = Arc::new(move |kiana| {
            let mut tool = common::simple_tool_definition("block", "Blocks until aborted", None);
            tool.execute = Arc::new(BlockingExecute {
                started: Arc::clone(&started_for_tool),
                release: Some(Arc::clone(&release_for_tool)),
                completed: Some(Arc::clone(&completed_for_tool)),
            });
            kiana.register_tool(tool);
            Box::pin(async {})
        });
        let host = runtime_host(RuntimeHostOptions {
            extension_factory: Some(factory),
            ..Default::default()
        })
        .await;
        let session = host.runtime.session();
        session.set_permission_mode(PermissionMode::BypassPermissions);
        host.bind_extensions().await;
        host.set_responses(vec![common::faux_tool_response(
            kiana_ai::providers::faux::faux_tool_call("block", kiana_ai::types::JsonObject::new()),
            kiana_ai::types::StopReason::ToolUse,
        )]);
        let task = tokio::task::spawn_local({
            let session = session.clone();
            async move {
                session
                    .prompt("start blocking tool".to_string(), PromptOptions::default())
                    .await
            }
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
            .await
            .expect("operation started");
        let path = session.session_file().expect("active session persisted");
        session.downgrade_to_reader();
        assert!(
            !session.is_read_only(),
            "active run must keep the writer lease"
        );
        // Simulate an external forced release to retain the refresh race coverage.
        session.with_session_manager_mut(|manager| manager.release_writer_lease());
        let before = session.messages();
        let mut external = SessionManager::open(&path, None, None).expect("new writer");
        external
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text(
                        "external while running".to_string(),
                    ),
                    timestamp: 1,
                },
            )))
            .expect("external append");
        drop(external);
        assert!(
            !session
                .adopt_external_entries_on_session_thread()
                .await
                .expect("deferred refresh")
        );
        assert_eq!(
            session.messages(),
            before,
            "active context must remain untouched"
        );
        release.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(10), completed.notified())
            .await
            .expect("tool completed");
        let _result = tokio::time::timeout(std::time::Duration::from_secs(10), task)
            .await
            .expect("prompt finished")
            .expect("join prompt");
        assert!(
            session
                .adopt_external_entries_on_session_thread()
                .await
                .expect("refresh after run")
        );
        assert!(
            session
                .messages()
                .iter()
                .any(|message| message_text(message) == "external while running")
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn follower_defers_refresh_during_navigation_and_keeps_selected_branch() {
    run(async {
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let factory: kiana_ext_api::types::ExtensionFactory = Arc::new({
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            move |kiana| {
                let started = Arc::clone(&started);
                let release = Arc::clone(&release);
                let _ = kiana.on(
                    ExtensionEventKind::SessionBeforeTree,
                    ExtensionHandler::Standard(Arc::new(move |_, _| {
                        let started = Arc::clone(&started);
                        let release = Arc::clone(&release);
                        Box::pin(async move {
                            started.notify_one();
                            release.notified().await;
                            Ok(None)
                        })
                    })),
                );
                Box::pin(async {})
            }
        });
        let host = runtime_host(RuntimeHostOptions {
            extension_factory: Some(factory),
            ..Default::default()
        })
        .await;
        host.bind_extensions().await;
        host.set_responses(vec![
            kiana_ai::providers::faux::FauxResponseStep::Message(
                kiana_ai::providers::faux::faux_assistant_message(
                    "first reply",
                    Default::default(),
                ),
            ),
            kiana_ai::providers::faux::FauxResponseStep::Message(
                kiana_ai::providers::faux::faux_assistant_message(
                    "second reply",
                    Default::default(),
                ),
            ),
        ]);
        let session = host.runtime.session();
        session
            .prompt("first".to_string(), PromptOptions::default())
            .await
            .expect("first");
        session
            .prompt("second".to_string(), PromptOptions::default())
            .await
            .expect("second");
        let target = session.with_session_manager_mut(|manager| {
            manager
                .get_entries()
                .iter()
                .rev()
                .find_map(|entry| match entry {
                    SessionEntry::Message(message) if message.message.role() == "user" => {
                        Some(message.id.clone())
                    }
                    _ => None,
                })
                .expect("second user")
        });
        let path = session.session_file().expect("session file");
        session.downgrade_to_reader();
        let original_file = std::fs::read(&path).expect("read session before navigation");
        let original_leaf =
            session.with_session_manager_mut(|manager| manager.get_leaf_id().map(str::to_owned));
        for options in [
            kiana_session::agent_session::NavigateTreeOptions {
                summarize: Some(true),
                ..Default::default()
            },
            kiana_session::agent_session::NavigateTreeOptions {
                label: Some("label".into()),
                ..Default::default()
            },
        ] {
            assert!(
                session
                    .navigate_tree(target.clone(), options)
                    .await
                    .is_err()
            );
            assert_eq!(std::fs::read(&path).unwrap(), original_file);
            assert_eq!(
                session
                    .with_session_manager_mut(|manager| manager.get_leaf_id().map(str::to_owned)),
                original_leaf
            );
        }
        let navigation = tokio::task::spawn_local({
            let session = session.clone();
            async move { session.navigate_tree(target, Default::default()).await }
        });
        tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
            .await
            .expect("operation started");
        let mut external = SessionManager::open(&path, None, None).expect("new writer");
        external
            .append_message(AgentMessage::Standard(Message::User(
                kiana_ai::types::UserMessage {
                    role: kiana_ai::types::UserRole::User,
                    content: kiana_ai::types::UserContent::Text(
                        "external after branch".to_string(),
                    ),
                    timestamp: 2,
                },
            )))
            .expect("append");
        drop(external);
        assert!(
            !session
                .adopt_external_entries_on_session_thread()
                .await
                .expect("deferred")
        );
        release.notify_one();
        assert!(
            !tokio::time::timeout(std::time::Duration::from_secs(10), navigation)
                .await
                .expect("navigation finished")
                .expect("join")
                .expect("navigate")
                .cancelled
        );
        let selected =
            session.with_session_manager_mut(|manager| manager.get_leaf_id().map(str::to_owned));
        assert!(
            session
                .adopt_external_entries_on_session_thread()
                .await
                .expect("refresh")
        );
        assert_eq!(
            session.with_session_manager_mut(|manager| manager.get_leaf_id().map(str::to_owned)),
            selected
        );
        assert!(
            !session
                .messages()
                .iter()
                .any(|message| message_text(message) == "external after branch")
        );
        host.dispose().await;
    })
    .await;
}

#[tokio::test]
async fn settles_the_active_response_before_session_replacement() {
    run(async {
        let started = Arc::new(tokio::sync::Notify::new());
        let started_for_tool = Arc::clone(&started);
        let factory: kiana_ext_api::types::ExtensionFactory = Arc::new(move |kiana| {
            let mut tool = common::simple_tool_definition("block", "Blocks until aborted", None);
            tool.execute = Arc::new(BlockingExecute {
                started: Arc::clone(&started_for_tool),
                release: None,
                completed: None,
            });
            kiana.register_tool(tool);
            Box::pin(async {})
        });
        let host = runtime_host(RuntimeHostOptions {
            extension_factory: Some(factory),
            ..Default::default()
        })
        .await;
        host.runtime
            .session()
            .set_permission_mode(PermissionMode::BypassPermissions);
        host.bind_extensions().await;
        host.set_responses(vec![kiana_ai::providers::faux::FauxResponseStep::Message(
            kiana_ai::providers::faux::faux_assistant_message("hello reply", Default::default()),
        )]);
        host.runtime
            .session()
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("first prompt");
        let first_session_file = host.runtime.session().session_file().expect("file");
        assert!(!host.runtime.new_session(None).await.expect("new").cancelled);
        // 新会话会重建权限引擎；测试夹具的扩展工具需要显式放行。
        host.runtime
            .session()
            .set_permission_mode(PermissionMode::BypassPermissions);
        host.bind_extensions().await;

        host.set_responses(vec![common::faux_tool_response(
            kiana_ai::providers::faux::faux_tool_call("block", kiana_ai::types::JsonObject::new()),
            kiana_ai::types::StopReason::ToolUse,
        )]);
        let outgoing = host.runtime.session();
        let outgoing_prompt = tokio::task::spawn_local({
            let outgoing = outgoing.clone();
            async move {
                outgoing
                    .prompt("start blocking tool".to_string(), PromptOptions::default())
                    .await
            }
        });
        started.notified().await;
        let switch = host
            .runtime
            .switch_session(&first_session_file, None)
            .await
            .expect("switch");
        let _ = outgoing_prompt.await.expect("join");
        assert!(!switch.cancelled);
        assert_eq!(
            host.runtime.session().session_file().as_deref(),
            Some(first_session_file.as_str())
        );
        // 替换前旧会话已结算：中断的工具调用留下持久化的 toolResult，而不是悬空，
        // 且已取消的 run 不再发起额外的模型回合（04d604b）。
        let outgoing_file = outgoing.session_file().expect("outgoing file");
        let roles: Vec<String> = SessionManager::open(&outgoing_file, None, None)
            .expect("open outgoing")
            .get_entries()
            .iter()
            .filter_map(|entry| match entry {
                SessionEntry::Message(message) => Some(message.message.role().to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(roles, vec!["system", "user", "assistant", "toolResult"]);
        host.dispose().await;
    })
    .await;
}

// 供未使用的 helper（避免 dead_code 噪音在编译目标里）。
#[allow(dead_code)]
fn _unused(host: &RuntimeHost, options: NewSessionOptionsInput, switch: SwitchSessionOptions) {
    let _ = host;
    let _ = options;
    let _ = switch;
}

#[tokio::test]
async fn factory_failure_preserves_the_live_in_memory_session() {
    run(async {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().to_str().unwrap();
        let host = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.into()),
            session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
            ..Default::default()
        })
        .await;
        let session = host.runtime.session();
        session
            .prompt("original".into(), PromptOptions::default())
            .await
            .unwrap();
        let leaf = session.session_manager().get_leaf_id().unwrap().to_owned();
        let runtime = kiana_session::agent_session_runtime::AgentSessionRuntime::new(
            session.clone(),
            host.runtime.services(),
            Arc::new(|_| {
                Box::pin(async { Err(AgentSessionRuntimeError::Other("factory failure".into())) })
            }),
            Vec::new(),
            None,
        );
        let other = runtime_host(RuntimeHostOptions {
            cwd: Some(cwd.into()),
            ..Default::default()
        })
        .await;
        let target = other.runtime.session();
        target
            .prompt("target".into(), PromptOptions::default())
            .await
            .unwrap();
        let target_file = target.session_file().unwrap();
        assert!(matches!(
            runtime.switch_session(&target_file, None).await,
            Err(AgentSessionRuntimeError::Other(message)) if message == "factory failure"
        ));
        assert!(runtime.new_session(None).await.is_err());
        assert!(
            runtime
                .fork(
                    &leaf,
                    Some(ForkSessionOptions {
                        position: Some(ForkPosition::At),
                        ..Default::default()
                    })
                )
                .await
                .is_err()
        );
        assert_eq!(
            runtime.session().session_manager().get_leaf_id(),
            Some(leaf.as_str())
        );
        session
            .prompt("after failure".into(), PromptOptions::default())
            .await
            .unwrap();
        host.runtime
            .switch_session(&target_file, None)
            .await
            .unwrap();
        other.dispose().await;
        host.dispose().await;
    })
    .await;
}
