use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session_services::AgentSessionServices;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::rc::Rc;
use tokio::task::LocalSet;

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

async fn test_ui(root: &std::path::Path) -> (Ui, AgentSession) {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd_str = cwd.to_string_lossy().into_owned();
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
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.clone()),
        agent_dir: Some(agent_dir.to_string_lossy().into_owned()),
        model: None,
        model_runtime: Some(model_runtime),
        session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        skip_default_model_discovery: true,
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    let ui = Ui::new(session.clone(), launch_for(&cwd_str), false);
    (ui, session)
}

fn test_runtime(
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

fn queue(items: &[&str]) -> Queue {
    let mut queue = Queue::default();
    for item in items {
        queue.push_for_test("s", item).unwrap();
    }
    queue
}

fn init_commit(dir: &std::path::Path) {
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=test@example.com",
        "-c",
        "user.name=test",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "init",
    ]);
}

#[test]
fn agent_submit_deletes_only_explicitly_emptied_edit() {
    let mut queue = queue(&["A", "B"]);
    queue.take(1).unwrap();
    let blank = Editor::new("");
    assert!(composer::enter_edit(&mut queue, Some(&blank), false));
    queue.delete_edit();
    assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
}

#[test]
fn agent_cleared_draft_restores_original_edit() {
    let mut queue = queue(&["A", "B"]);
    queue.take(1).unwrap();
    let cleared = Editor::default();
    assert!(!composer::enter_edit(&mut queue, Some(&cleared), false));
    assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("A"));
    queue.sent();
    assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
}

#[test]
fn agent_saving_edit_keeps_manual_pause_and_sends_a2_b_once() {
    let mut queue = queue(&["A", "B"]);
    queue.toggle().unwrap();
    queue.take(1).unwrap();
    queue.push_for_test("s", "A2").unwrap();
    assert_eq!(queue.next_for_test("s").unwrap(), None);
    queue.toggle().unwrap();
    assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("A2"));
    queue.sent();
    assert_eq!(queue.next_for_test("s").unwrap().as_deref(), Some("B"));
    queue.sent();
    assert_eq!(queue.next_for_test("s").unwrap(), None);
}

#[test]
fn ultra_plain_text_rejects_images_references_and_mentions() {
    let reference = files::Reference::new("src/lib.rs", 0, 1, "fn main() {}\n");
    assert!(ultra_plain_text("普通问题", 0, &[]));
    assert!(!ultra_plain_text("看 @README.md", 0, &[]));
    assert!(!ultra_plain_text("看 @src/lib.rs:1-2", 0, &[reference]));
    assert!(!ultra_plain_text("普通问题", 1, &[]));
}

#[test]
fn reference_included_and_inline_mention_detection() {
    let reference = files::Reference::new("src/lib.rs", 0, 1, "fn main() {}\n");
    assert!(reference.included("改一下 @src/lib.rs:1-2 这里"));
    assert!(!reference.included("改一下 src/lib.rs 这里"));
    // 句内 @path 不在 self.references 里，排队后 dispatch 时按文本展开。
    assert!(files::has_inline_mention("看看 @README.md"));
    assert!(files::has_inline_mention("看看 @\"带 空格.txt\""));
    assert!(!files::has_inline_mention("邮箱 a@b.com"));
}

#[tokio::test(flavor = "current_thread")]
async fn enqueue_rejects_line_references_and_only_accepts_plain_text() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            ui.references = vec![files::Reference::new("src/lib.rs", 0, 1, "fn main() {}\n")];
            ui.draft = Editor::new("改一下 @src/lib.rs:1-2 这里");
            assert_eq!(
                ui.enqueue().unwrap_err(),
                "带行号引用的消息不能排队，请等这一轮结束后再发送。"
            );
            ui.references.clear();
            ui.draft = Editor::new("看看 @README.md");
            ui.enqueue().unwrap();
            assert_eq!(
                ui.queue.next(&session).unwrap().as_deref(),
                Some("看看 @README.md")
            );
            ui.draft = Editor::new("   ");
            assert_eq!(
                ui.enqueue().unwrap_err(),
                "只可排队普通文字。当前输入已保留。"
            );
            ui.draft = Editor::new("普通文字");
            ui.images.push(json!({}));
            assert_eq!(
                ui.enqueue().unwrap_err(),
                "只可排队普通文字。当前输入已保留。"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn ultra_submission_rejects_images_references_and_mentions() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            ui.images.push(json!({}));
            assert_eq!(
                ui.ultra_submission("修搜索").await.unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            assert!(!ui.ultra.visible());
            ui.images.clear();
            assert_eq!(
                ui.ultra_submission("看 @README.md").await.unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            ui.references = vec![files::Reference::new("src/lib.rs", 0, 1, "fn main() {}\n")];
            assert_eq!(
                ui.ultra_submission("改一下 @src/lib.rs:1-2 这里")
                    .await
                    .unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            assert!(!ui.ultra.visible());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn ultra_submission_rejects_attachments_when_a_view_already_exists() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            init_commit(std::path::Path::new(&session.session_cwd()));
            ui.ultra_task("修搜索").await.unwrap();
            assert!(ui.ultra.visible());

            ui.images.push(json!({}));
            ui.draft = Editor::new("修搜索");
            assert_eq!(
                ui.ultra_submission("修搜索").await.unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            assert!(ui.ultra.visible());
            assert_eq!(ui.draft.text, "修搜索");

            ui.images.clear();
            ui.references = vec![files::Reference::new("src/lib.rs", 0, 1, "fn main() {}\n")];
            assert_eq!(
                ui.ultra_submission("改一下 @src/lib.rs:1-2 这里")
                    .await
                    .unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            assert!(ui.ultra.visible());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn submit_in_ultra_mode_sends_an_image_only_draft_to_the_attachment_check() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            let runtime = test_runtime(&session, dir.path());
            let mut rpc = Rpc::detached_for_test(runtime);
            ui.ultra_mode = true;
            ui.images.push(json!({}));
            assert_eq!(
                ui.submit(&mut rpc).await.unwrap_err(),
                "Ultra 任务只接受文字，请先移除附件或关闭 Ultra。"
            );
            assert!(!ui.ultra.visible());
            session.dispose();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn enter_saves_recalled_queue_item_at_its_position() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let (mut ui, session) = test_ui(dir.path()).await;
            let runtime = test_runtime(&session, dir.path());
            let mut rpc = Rpc::detached_for_test(runtime);
            ui.queue.push(&session, "A").unwrap();
            ui.queue.push(&session, "B").unwrap();
            ui.compose_action(Action::Take(1)).unwrap();
            ui.draft = Editor::new("A with attachment");
            ui.images.push(json!({}));
            assert!(ui.key(&mut rpc, "\r", 24).await.is_err());
            assert_eq!(ui.draft.text, "A with attachment");
            assert_eq!(ui.queue.next(&session).unwrap(), None);
            ui.images.clear();
            ui.draft = Editor::new("A2");
            assert_eq!(ui.queue.next(&session).unwrap(), None);
            ui.queue.toggle().unwrap();
            let original_plan = session.plan_state();
            let mut changed_plan = original_plan.clone();
            changed_plan.plan_mode = !changed_plan.plan_mode;
            session.set_plan_state(changed_plan);
            assert!(ui.key(&mut rpc, "\r", 24).await.is_err());
            assert_eq!(ui.draft.text, "A2");
            session.set_plan_state(original_plan);
            ui.key(&mut rpc, "\r", 24).await.unwrap();
            assert!(ui.draft.text.is_empty());
            assert_eq!(ui.queue.next(&session).unwrap(), None);
            ui.queue.toggle().unwrap();
            assert_eq!(ui.queue.next(&session).unwrap().as_deref(), Some("A2"));
            ui.queue.sent();
            assert_eq!(ui.queue.next(&session).unwrap().as_deref(), Some("B"));
            session.dispose();
        })
        .await;
}
