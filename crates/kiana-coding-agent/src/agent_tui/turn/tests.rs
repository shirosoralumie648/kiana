use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_ai::types::ModelInputModality;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::rc::Rc;
use tokio::io::AsyncReadExt;
use tokio::task::LocalSet;

const PNG_1X1: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0,
    0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5, 1, 1,
    39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn launch_for(cwd: &str) -> Launch {
    Launch {
        cwd: cwd.to_owned(),
        work: false,
        local_project: true,
        messages: Vec::new(),
        images: Vec::new(),
        benchmark: false,
        inline: false,
    }
}

async fn turn_session(
    root: &std::path::Path,
    input: Option<Vec<ModelInputModality>>,
) -> AgentSession {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let agent_dir_str = agent_dir.to_string_lossy().into_owned();
    let settings = SettingsManager::in_memory(Default::default());
    settings.set_project_trusted(true);
    let faux = faux_provider();
    let mut runtime_options = CreateModelRuntimeOptions::with_credentials(std::sync::Arc::new(
        AuthStorage::in_memory(Default::default()),
    ));
    runtime_options.refresh_on_create = Some(false);
    let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
    model_runtime
        .register_native_provider(faux.provider.clone())
        .unwrap();
    let skip = input.is_none();
    let model = input.map(|input| {
        let mut model = faux.get_model(None).unwrap().clone();
        model.input = input;
        model
    });
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.clone()),
        agent_dir: Some(agent_dir_str),
        model,
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        skip_default_model_discovery: skip,
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

fn turn_runtime(
    session: &AgentSession,
    root: &std::path::Path,
) -> Rc<kiana_session::agent_session_runtime::AgentSessionRuntime> {
    let services = AgentSessionServices {
        cwd: session.session_cwd(),
        agent_dir: root.join("agent").to_string_lossy().into_owned(),
        model_runtime: session.model_runtime().clone(),
        settings_manager: session.settings_manager(),
        effective_env: None,
        resource_loader: session.resource_loader(),
        diagnostics: Vec::new(),
    };
    Rc::new(
        kiana_session::agent_session_runtime::AgentSessionRuntime::new(
            session.clone(),
            services,
            std::sync::Arc::new(|_| unreachable!()),
            Vec::new(),
            None,
        ),
    )
}

#[tokio::test(flavor = "current_thread")]
async fn text_model_rejects_images_before_any_prompt_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(dir.path(), Some(vec![ModelInputModality::Text])).await;
            std::fs::write(dir.path().join("ws").join("pic.png"), PNG_1X1).unwrap();
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            let error = ui.send(&mut rpc, "看 @pic.png").await.unwrap_err();
            assert_eq!(
                error,
                "当前模型不支持图片。请换用支持图片的模型，或去掉图片附件。"
            );
            assert!(!ui.events.active());
            assert!(ui.retry.request.is_none());
            let mut buf = [0u8; 64];
            assert!(futures::FutureExt::now_or_never(reader.read(&mut buf)).is_none());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn image_model_sends_the_expanded_image_without_inlining_base64() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(
                dir.path(),
                Some(vec![ModelInputModality::Text, ModelInputModality::Image]),
            )
            .await;
            std::fs::write(dir.path().join("ws").join("pic.png"), PNG_1X1).unwrap();
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.send(&mut rpc, "看 @pic.png").await.unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let n = reader.read(&mut buf).await.unwrap();
            let request: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(request["type"], "prompt");
            assert_eq!(request["images"].as_array().unwrap().len(), 1);
            let message = request["message"].as_str().unwrap();
            assert!(message.contains("看 @pic.png"));
            assert!(!message.contains("iVBOR"));
            assert!(ui.events.active());
            assert!(ui.retry.request.is_some());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn accepts_images_requires_a_selected_model_with_image_input() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let text_only = turn_session(
                &dir.path().join("text"),
                Some(vec![ModelInputModality::Text]),
            )
            .await;
            assert!(!files::accepts_images(&text_only));
            let with_image = turn_session(
                &dir.path().join("image"),
                Some(vec![ModelInputModality::Text, ModelInputModality::Image]),
            )
            .await;
            assert!(files::accepts_images(&with_image));
            let no_model = turn_session(&dir.path().join("none"), None).await;
            assert!(readonly_commands::selected_model(&no_model).is_none());
            assert!(!files::accepts_images(&no_model));
            text_only.dispose();
            with_image.dispose();
            no_model.dispose();
        })
        .await;
}

#[test]
fn output_limit_pauses_the_queue_without_offering_auth_or_prompt_replay() {
    let mut events = Events::default();
    events.start("session", "turn");
    let end = events.event(&json!({"type":"message_end","message":{
        "role":"assistant", "stopReason":"length", "content":"partial"
    }}));
    assert_eq!(end.last().unwrap()["params"]["item"]["text"], "partial");
    let settled = events.event(&json!({"type":"agent_settled"}));
    let turn = &settled.last().unwrap()["params"]["turn"];
    assert_eq!(turn["status"], "failed");
    let mut retry = Retry {
        request: Some(json!({"type":"prompt"})),
        ready: false,
    };
    assert!(!retry.settle(turn, false));
    assert!(!retry.ready && retry.request.is_none());

    retry.request = Some(json!({"type":"prompt"}));
    assert!(retry.settle(
        &json!({"status":"failed","error":{"message":"connection failed"}}),
        false
    ));
    assert!(retry.ready && retry.request.is_some());
    assert!(!retry.settle(&json!({"status":"interrupted"}), true));
    assert!(retry.ready && retry.request.is_some());
}

#[test]
fn refusal_at_the_limit_keeps_its_own_explanation_without_a_paid_retry() {
    let mut events = Events::default();
    events.start("session", "turn");
    events.event(&json!({"type":"message_end","message":{
        "role":"assistant", "stopReason":"length", "content":"refused",
        "diagnostics":[{"type":"model_refusal"}]
    }}));
    let settled = events.event(&json!({"type":"agent_settled"}));
    let turn = &settled.last().unwrap()["params"]["turn"];
    assert_eq!(turn["status"], "failed");
    assert_eq!(turn["error"]["message"], "模型拒答，输出达到长度上限");
    let mut retry = Retry {
        request: Some(json!({"type":"prompt"})),
        ready: false,
    };
    assert!(!retry.settle(turn, false));
    assert!(!retry.ready && retry.request.is_none());
}

#[test]
fn image_check_covers_existing_and_expanded_images() {
    assert!(files::check_images(false, 0, 1, false).is_err());
    assert!(files::check_images(false, 1, 0, false).is_err());
    assert!(files::check_images(false, 1, 1, true).is_ok());
    assert!(files::check_images(false, 0, 0, false).is_ok());
    assert!(files::check_images(true, 1, 0, false).is_ok());
}

#[test]
fn attachment_notice_keeps_missing_and_skipped_together() {
    let missing = vec!["@nope".to_owned()];
    let skipped = vec!["@bin.dat（不是文本文件）".to_owned()];
    let notice = attachment_notice(&missing, &skipped).expect("notice");
    assert!(notice.contains("没找到 @nope，已按原文发送。"));
    assert!(notice.contains("没附上 @bin.dat（不是文本文件）。"));
    assert_eq!(attachment_notice(&[], &[]), None);
}

#[tokio::test(flavor = "current_thread")]
async fn action_picker_preserves_resource_command_arguments() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(dir.path(), Some(vec![ModelInputModality::Text])).await;
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.resources
                .push(Choice::new("skill:check", "/skill:check", ""));
            ui.picker = Some(Picker::Actions);
            ui.query = Editor::new("skill:check 参数");
            ui.picker_key(&mut rpc, "\r").await.unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            let n = reader.read(&mut buf).await.unwrap();
            let request: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(request["type"], "prompt");
            assert_eq!(request["message"], "/skill:check 参数");
            assert!(ui.picker.is_none());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_steers_restore_their_own_attachments_without_overwriting_a_draft() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new().run_until(async {
        let session = turn_session(dir.path(), Some(vec![ModelInputModality::Text, ModelInputModality::Image])).await;
        std::fs::write(dir.path().join("ws/pic.png"), PNG_1X1).unwrap();
        let runtime = turn_runtime(&session, dir.path());
        let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
        let mut ui = Ui::new(session.clone(), launch_for(session.session_cwd().as_str()), false);
        ui.events.start(&session.session_id(), "running");

        ui.attach("pic.png").await.unwrap();
        let a_images = ui.images.clone();
        ui.draft = Editor::new("  A 原文  ");
        ui.key(&mut rpc, "\r", 24).await.unwrap();
        let mut buf = vec![0; 64 * 1024];
        let n = reader.read(&mut buf).await.unwrap();
        let a: Value = serde_json::from_slice(&buf[..n]).unwrap();
        assert_eq!(a["message"], "  A 原文  ");
        assert_eq!(a["images"], json!(a_images));
        assert_eq!(a["streamingBehavior"], "steer");
        assert!(ui.images.is_empty());
        assert_eq!(ui.steering.len(), 1); // no receipt means unknown, not retryable
        assert!(!ui.retry.ready);
        ui.receive(&mut rpc, json!({"type":"response","command":"other","id":a["id"],"success":false})).await.unwrap();
        ui.receive(&mut rpc, json!({"type":"response","command":"prompt","id":a["id"]})).await.unwrap();
        assert_eq!(ui.steering.len(), 1);
        assert!(ui.rejected_steering.is_empty());

        ui.attach("pic.png").await.unwrap();
        ui.attach("pic.png").await.unwrap();
        let b_images = ui.images.clone();
        ui.draft = Editor::new("B 原文");
        ui.key(&mut rpc, "\r", 24).await.unwrap();
        let n = reader.read(&mut buf).await.unwrap();
        let b: Value = serde_json::from_slice(&buf[..n]).unwrap();
        assert_eq!(b["images"], json!(b_images));
        assert_ne!(a["id"], b["id"]);
        std::fs::remove_file(dir.path().join("ws/pic.png")).unwrap();

        ui.draft = Editor::new("新草稿");
        ui.receive(&mut rpc, json!({"type":"response","command":"prompt","id":b["id"],"success":false,"error":"B rejected"})).await.unwrap();
        ui.receive(&mut rpc, json!({"type":"response","command":"prompt","id":a["id"],"success":false,"error":"A rejected"})).await.unwrap();
        assert_eq!(ui.draft.text, "新草稿");
        assert!(ui.key(&mut rpc, "\x1b[A", 24).await.is_err());
        assert_eq!(ui.draft.text, "新草稿");
        ui.draft = Editor::default();
        ui.key(&mut rpc, "\x1b[A", 24).await.unwrap();
        assert_eq!(ui.draft.text, "  A 原文  ");
        assert_eq!(ui.images, a_images);
        ui.draft = Editor::default();
        ui.images.clear();
        ui.key(&mut rpc, "\x1b[A", 24).await.unwrap();
        assert_eq!(ui.draft.text, "B 原文");
        assert_eq!(ui.images, b_images);
        assert!(ui.rejected_steering.is_empty());
        assert!(ui.steering.is_empty());
        session.dispose();
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn steer_success_discards_snapshot_and_path_images_require_reattachment() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(
                dir.path(),
                Some(vec![ModelInputModality::Text, ModelInputModality::Image]),
            )
            .await;
            std::fs::write(dir.path().join("ws/pic.png"), PNG_1X1).unwrap();
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.events.start(&session.session_id(), "running");
            ui.attach("pic.png").await.unwrap();
            ui.draft = Editor::new("accepted");
            ui.key(&mut rpc, "\r", 24).await.unwrap();
            let mut buf = vec![0; 64 * 1024];
            let n = reader.read(&mut buf).await.unwrap();
            let accepted: Value = serde_json::from_slice(&buf[..n]).unwrap();
            ui.receive(
                &mut rpc,
                json!({"type":"response","command":"prompt","id":accepted["id"],"success":true}),
            )
            .await
            .unwrap();
            assert!(ui.steering.is_empty());
            assert!(ui.rejected_steering.is_empty());
            assert!(ui.images.is_empty());

            ui.attach("pic.png").await.unwrap();
            ui.draft = Editor::new("看 @pic.png");
            ui.key(&mut rpc, "\r", 24).await.unwrap();
            let n = reader.read(&mut buf).await.unwrap();
            let path: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(path["images"].as_array().unwrap().len(), 2);
            ui.receive(
                &mut rpc,
                json!({"type":"response","command":"prompt","id":path["id"],"success":false}),
            )
            .await
            .unwrap();
            ui.key(&mut rpc, "\x1b[A", 24).await.unwrap();
            assert_eq!(ui.draft.text, "看 @pic.png");
            assert!(ui.notice.contains("重新附图"));
            assert!(
                ui.key(&mut rpc, "\r", 24)
                    .await
                    .unwrap_err()
                    .contains("重新附图")
            );
            assert!(futures::FutureExt::now_or_never(reader.read(&mut buf)).is_none());
            session.dispose();
        })
        .await;
}

#[test]
fn steer_budget_is_bounded_in_count_and_encoded_bytes() {
    assert!(fits_steer_budget(
        MAX_STEER_SNAPSHOTS - 1,
        MAX_STEER_BYTES - 1,
        1
    ));
    assert!(!fits_steer_budget(MAX_STEER_SNAPSHOTS, 0, 0));
    assert!(!fits_steer_budget(0, MAX_STEER_BYTES, 1));
    assert!(!fits_steer_budget(0, usize::MAX, 1));
}

#[tokio::test(flavor = "current_thread")]
async fn full_steer_budget_preserves_the_unsent_draft_and_can_be_freed() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = turn_session(
                dir.path(),
                Some(vec![ModelInputModality::Text, ModelInputModality::Image]),
            )
            .await;
            std::fs::write(dir.path().join("ws/pic.png"), PNG_1X1).unwrap();
            let runtime = turn_runtime(&session, dir.path());
            let (mut rpc, mut reader) = Rpc::duplex_for_test(runtime);
            let mut ui = Ui::new(
                session.clone(),
                launch_for(session.session_cwd().as_str()),
                false,
            );
            ui.events.start(&session.session_id(), "running");
            for _ in 0..MAX_STEER_SNAPSHOTS {
                ui.rejected_steering.push_back(SteerDraft {
                    text: "旧消息".into(),
                    images: vec![],
                    path_images: false,
                });
            }
            ui.attach("pic.png").await.unwrap();
            let images = ui.images.clone();
            ui.draft = Editor::new("保留新输入");
            assert!(
                ui.key(&mut rpc, "\r", 24)
                    .await
                    .unwrap_err()
                    .contains("空间已满")
            );
            assert_eq!(ui.draft.text, "保留新输入");
            assert_eq!(ui.images, images);
            let mut buf = vec![0; 64 * 1024];
            assert!(futures::FutureExt::now_or_never(reader.read(&mut buf)).is_none());
            // Clearing the current draft and deliberately discarding one rejected item
            // frees exactly one slot; no pending request is retried automatically.
            ui.key(&mut rpc, "\x03", 24).await.unwrap();
            ui.key(&mut rpc, "\x03", 24).await.unwrap();
            assert_eq!(ui.rejected_steering.len(), MAX_STEER_SNAPSHOTS - 1);
            assert!(ui.notice.contains("放弃"));
            assert!(futures::FutureExt::now_or_never(reader.read(&mut buf)).is_none());
            ui.attach("pic.png").await.unwrap();
            ui.draft = Editor::new("重新输入");
            ui.key(&mut rpc, "\r", 24).await.unwrap();
            let n = reader.read(&mut buf).await.unwrap();
            let request: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(request["message"], "重新输入");
            assert_eq!(ui.steering.len(), 1);
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_snapshots_stay_in_their_session_and_count_against_global_budget() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let a = turn_session(&dir.path().join("a"), Some(vec![ModelInputModality::Text])).await;
            let b = turn_session(&dir.path().join("b"), Some(vec![ModelInputModality::Text])).await;
            let mut ui = Ui::new(a.clone(), launch_for(a.session_cwd().as_str()), false);
            let old_a = ui.scope();
            ui.rejected_steering.push_back(SteerDraft {
                text: "A private".into(),
                images: vec![json!({"type":"image","data":"AQID","mimeType":"image/png"})],
                path_images: false,
            });
            for _ in 1..MAX_STEER_SNAPSHOTS {
                ui.rejected_steering.push_back(SteerDraft {
                    text: "other".into(),
                    images: Vec::new(),
                    path_images: false,
                });
            }
            ui.session = b.clone();
            ui.reset_conversation(old_a);
            assert!(ui.rejected_steering.is_empty());
            assert_eq!(ui.sessions.steer_usage(), (MAX_STEER_SNAPSHOTS, 4));
            assert!(!ui.steer_budget_available(&[], 0));
            let old_b = ui.scope();
            ui.session = a.clone();
            ui.reset_conversation(old_b);
            assert_eq!(ui.rejected_steering.len(), MAX_STEER_SNAPSHOTS);
            assert_eq!(ui.rejected_steering[0].text, "A private");
            assert_eq!(ui.sessions.steer_usage(), (0, 0));
            a.dispose();
            b.dispose();
        })
        .await;
}
