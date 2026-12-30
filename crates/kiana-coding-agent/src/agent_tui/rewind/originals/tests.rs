use super::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::types::{ImageContent, TextContent, UserMessage, UserRole};

fn user(text: &str, image: &str) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Blocks(vec![
            UserContentBlock::Text(TextContent {
                text: text.into(),
                ..Default::default()
            }),
            UserContentBlock::Image(ImageContent {
                data: image.into(),
                mime_type: "image/png".into(),
                ..Default::default()
            }),
        ]),
        timestamp: 0,
    }))
}

#[tokio::test(flavor = "current_thread")]
async fn restored_input_keeps_the_existing_draft_and_images() {
    use kiana_config::auth::storage::AuthStorage;
    use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
    use tokio::task::LocalSet;

    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let cwd = dir.path().to_string_lossy().into_owned();
            let settings = SettingsManager::in_memory(Default::default());
            settings.set_project_trusted(true);
            let mut options = CreateModelRuntimeOptions::with_credentials(std::sync::Arc::new(
                AuthStorage::in_memory(Default::default()),
            ));
            options.refresh_on_create = Some(false);
            let runtime = ModelRuntime::create(options).await.unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.clone()),
                agent_dir: Some(cwd.clone()),
                model: None,
                model_runtime: Some(runtime),
                session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
                settings_manager: Some(settings),
                no_tools: Some(NoTools::All),
                memory_enabled_override: Some(false),
                skip_default_model_discovery: true,
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let launch = Launch {
                cwd,
                work: false,
                local_project: true,
                messages: Vec::new(),
                images: Vec::new(),
                benchmark: false,
                inline: false,
            };
            let mut ui = Ui::new(session.clone(), launch, false);
            let second = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(ui.cwd.clone()),
                agent_dir: Some(ui.cwd.clone()),
                model_runtime: Some(session.model_runtime().clone()),
                session_manager: Some(SessionManager::in_memory(&ui.cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Default::default())),
                no_tools: Some(NoTools::All),
                memory_enabled_override: Some(false),
                skip_default_model_discovery: true,
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            check_input(&mut ui, &session, &second);
            check_continuation(&mut ui, &session);
            check_queue_edit(&mut ui, &session);
            second.dispose();
            session.dispose();
        })
        .await;
}

fn check_input(ui: &mut Ui, session: &AgentSession, second: &AgentSession) {
    let long = format!("{}\n第二行", "长句".repeat(100));
    let image = json!({"type":"image", "mimeType":"image/png", "data":"b2xk"});
    ui.images = vec![image.clone()];
    ui.begin_original(&long, &long, &[]);
    let id = session
        .with_session_manager_mut(|manager| manager.append_message(user(&long, "b2xk")).unwrap());
    ui.bind_original();
    ui.images.clear();
    ui.wrap = Some(80);
    let request = json!({"sessionId":session.session_id(),"entryId":id,"mode":"both"});
    let result = json!({"conversation":true,"entryId":id});
    let mut code = request.clone();
    code["mode"] = json!("code");
    ui.restore_input(&code, &json!({"conversation":false,"entryId":id}));
    ui.restore_input(
        &request,
        &json!({"conversation":true,"cancelled":true,"entryId":id}),
    );
    let mut foreign = request.clone();
    foreign["sessionId"] = json!("other");
    ui.restore_input(&foreign, &result);
    assert!(ui.draft.text.is_empty() && ui.images.is_empty());
    assert!(ui.originals.lookup("other", &id).is_none());
    ui.restore_input(&request, &result);
    ui.locale = Locale::English;
    ui.pick(Picker::History);
    assert_eq!(ui.picker_rows[0].id, "rewound");
    assert_eq!(ui.picker_rows[0].hint, "Undone");
    ui.locale = Locale::Chinese;
    assert_eq!(ui.rewound_choice().unwrap().hint, "已撤销");
    ui.close_picker();
    assert_eq!(ui.draft.text, long);
    assert!(ui.draft.at_end());
    assert_eq!(ui.images, vec![image.clone()]);

    let other = json!({"type":"image", "mimeType":"image/png", "data":"bmV3"});
    ui.draft = Editor::new("未发送的\n草稿");
    ui.wrap = Some(80);
    ui.images = vec![other.clone()];
    let old = json!({"sessionId":session.session_id(),"entryId":"old","mode":"conversation"});
    ui.restore_input(&old, &json!({"conversation":true,"entryId":"old"}));
    assert!(ui.rewound_choice().is_none());
    let screen = ui
        .feed
        .viewport(Theme::Plain, 80, 20, &mut 0)
        .lines
        .join("");
    assert!(screen.contains("/tree"));
    assert_eq!(ui.draft.text, "未发送的\n草稿");
    assert_eq!(ui.images, vec![other.clone()]);
    ui.restore_input(&request, &result);
    assert_eq!(ui.draft.text, "未发送的\n草稿");
    assert_eq!(ui.images, vec![other.clone()]);
    ui.move_or_recall(true).unwrap();
    assert_eq!(ui.draft.text, "未发送的\n草稿");
    ui.move_or_recall(true).unwrap();
    assert_eq!(ui.draft.text, long);
    assert_eq!(ui.images, vec![image]);
    let first_scope = ui.scope();
    ui.session = second.clone();
    ui.reset_conversation(first_scope);
    assert!(ui.draft.text.is_empty() && ui.images.is_empty());
    assert!(ui.rewound_choice().is_none());
    assert!(!ui.originals.recall.has_data());
    let second_scope = ui.scope();
    ui.session = session.clone();
    ui.reset_conversation(second_scope);
    assert_eq!(ui.draft.text, long);
    ui.move_or_recall(true).unwrap();
    assert!(!ui.draft.at_end());
    ui.move_or_recall(false).unwrap();
    assert!(ui.draft.at_end());
    ui.draft.key("!");
    ui.move_or_recall(false).unwrap();
    assert_eq!(ui.draft.text, "未发送的\n草稿");
    assert_eq!(ui.images, vec![other]);
    ui.pick(Picker::History);
    ui.pick_rewound().unwrap();
    assert!(ui.draft.text.ends_with('!'));
    ui.restore_displaced_after_send();
    assert_eq!(ui.draft.text, "未发送的\n草稿");
    ui.images.clear();
    ui.draft = Editor::default();
    check_paths(ui, session);
}

fn check_paths(ui: &mut Ui, session: &AgentSession) {
    let reference = files::Reference::new("src.rs", 0, 1, "fn main() {}");
    let raw = format!("{} @a.png", reference.token);
    ui.references.push(reference);
    ui.begin_original(
        &raw,
        "expanded",
        &[json!({"mimeType":"image/png","data":"cG5n"})],
    );
    let path_id = session.with_session_manager_mut(|manager| {
        manager.append_message(user("expanded", "cG5n")).unwrap()
    });
    ui.bind_original();
    ui.references.clear();
    ui.restore_input(
        &json!({"sessionId":session.session_id(),"entryId":path_id,"mode":"conversation"}),
        &json!({"entryId":path_id,"conversation":true}),
    );
    assert_eq!(ui.draft.text, raw);
    assert!(ui.reclaim_paths);
    assert_eq!(ui.images[0]["data"], "cG5n");
    assert!(ui.references[0].included(&raw));
    let token = ui.references[0].token.clone();
    assert!(ui.check_reclaimed_images(&raw).is_err());
    assert!(ui.check_reclaimed_images(&token).is_ok());
    assert!(ui.check_reclaimed_images("@other.rs:1-2").is_err());
    ui.recovered_steer = true;
    assert!(ui.check_reclaimed_images(&token).is_err());
    ui.recovered_steer = false;
    ui.images.clear();
    assert!(ui.check_reclaimed_images(&token).is_err());
}

#[test]
fn turn_binding_requires_a_unique_new_entry_with_matching_image() {
    let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
    let old = manager.append_message(user("same", "old")).unwrap();
    let before = Some(old.as_str());
    let first = manager.append_message(user("same", "new")).unwrap();
    let digest = digest_parts("same", [("image/png", "new")]);
    assert_eq!(matching_turn(&manager, before, digest), Some(first));
    assert_eq!(
        matching_turn(
            &manager,
            before,
            digest_parts("same", [("image/png", "old")])
        ),
        None
    );
    manager.append_message(user("same", "new")).unwrap();
    assert_eq!(matching_turn(&manager, before, digest), None);
}

#[test]
fn digest_distinguishes_boundaries_and_multiline_text() {
    assert_ne!(
        digest_parts("a\nb", [("image/png", "x")]),
        digest_parts("a\nbx", [("image/png", "")])
    );
    assert_ne!(
        digest_parts("a", [("bc", "d")]),
        digest_parts("a", [("b", "cd")])
    );
}

fn check_continuation(ui: &mut Ui, session: &AgentSession) {
    use kiana_ai::types::{AssistantMessage, AssistantMessageDiagnostic, StopReason};
    ui.draft = Editor::default();
    ui.images.clear();
    ui.references.clear();
    ui.reclaim_paths = false;
    let input = "继续说明原问题";
    ui.begin_original(input, input, &[]);
    let (original, continuation) = session.with_session_manager_mut(|manager| {
        let original = manager
            .append_message(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(input.into()),
                timestamp: 1,
            })))
            .unwrap();
        manager
            .append_message(AgentMessage::Standard(Message::Assistant(
                AssistantMessage {
                    timestamp: 2,
                    stop_reason: StopReason::Length,
                    ..Default::default()
                },
            )))
            .unwrap();
        let continuation = manager
            .append_message(AgentMessage::Standard(Message::Assistant(
                AssistantMessage {
                    timestamp: 3,
                    diagnostics: Some(vec![AssistantMessageDiagnostic {
                        kind: kiana_agent_core::agent_loop::TEXT_CONTINUATION.into(),
                        timestamp: 3,
                        details: None,
                        error: None,
                    }]),
                    ..Default::default()
                },
            )))
            .unwrap();
        (original, continuation)
    });
    let mut events = Events::default();
    events.start("session", "turn");
    let end = events.event(&json!({"type":"message_end","message":{
        "role":"assistant", "stopReason":"length", "content":"partial"
    }}));
    assert!(!end.is_empty());
    let settled = events.event(&json!({"type":"agent_settled"}));
    let turn = &settled.last().unwrap()["params"]["turn"];
    assert_eq!(turn["status"], "failed");
    ui.finish_turn(turn);
    assert!(!ui.retry.ready);
    assert!(
        ui.originals
            .lookup(&session.session_id(), &continuation)
            .is_none()
    );
    ui.restore_input(
        &json!({"sessionId":session.session_id(),"entryId":original,"mode":"both"}),
        &json!({"entryId":original,"conversation":true}),
    );
    assert_eq!(ui.draft.text, input);
    assert!(ui.images.is_empty());
    assert!(ui.draft.at_end());
}

fn check_queue_edit(ui: &mut Ui, session: &AgentSession) {
    let undone = ui.draft.text.clone();
    assert_eq!(undone, "继续说明原问题");
    let queued = "排队原文";
    ui.queue.push(session, queued).unwrap();
    ui.queue.pause();
    ui.draft = Editor::default();
    ui.move_or_recall(true).unwrap();
    assert!(ui.queue.is_editing());
    assert_eq!(ui.draft.text, queued);
    ui.pick(Picker::History);
    assert_eq!(
        ui.pick_rewound().unwrap_err(),
        ui.locale.text("native.rewind.editing")
    );
    ui.close_picker();
    assert_eq!(ui.draft.text, queued);
    ui.enqueue().unwrap();
    ui.queue.toggle().unwrap();
    assert_eq!(ui.queue.next(session).unwrap().as_deref(), Some(queued));

    // An explicitly emptied edit still owns its queue slot.
    ui.compose_action(ui.queue.last().unwrap()).unwrap();
    ui.draft = Editor::new("");
    ui.apply_rewound_original(ui.latest_rewound().cloned());
    assert!(ui.draft.text.is_empty());
    ui.move_or_recall(true).unwrap();
    assert_eq!(ui.notice, ui.locale.text("native.rewind.editing"));
    assert!(ui.draft.text.is_empty() && ui.queue.is_editing());

    // After cancelling, the undone input and displaced draft remain available.
    ui.draft = Editor::default();
    ui.move_or_recall(true).unwrap();
    assert!(!ui.queue.is_editing());
    assert_eq!(ui.draft.text, undone);
    ui.move_or_recall(false).unwrap();
    ui.draft = Editor::new("草稿");
    ui.move_or_recall(true).unwrap();
    assert_eq!(ui.draft.text, undone);
    ui.draft = Editor::default();
    ui.compose_action(ui.queue.last().unwrap()).unwrap();
    ui.move_or_recall(false).unwrap();
    assert!(ui.queue.is_editing());
    assert_eq!(ui.draft.text, queued);
    ui.draft = Editor::default();
    ui.move_or_recall(false).unwrap();
    assert_eq!(ui.draft.text, "草稿");
    assert_eq!(ui.queue.next(session).unwrap().as_deref(), Some(queued));
}
