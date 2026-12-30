use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::sync::Arc;
use tokio::task::LocalSet;

fn server(state: &str) -> ServerRow {
    ServerRow {
        name: "example".into(),
        source: "project".into(),
        state: state.into(),
        error: None,
        tools: Vec::new(),
        oauth: false,
        paused: false,
    }
}

#[test]
fn approval_pages_preserve_long_cjk_content_at_small_sizes() {
    let text = "来源：项目目录/连接 参数一 参数二 another-long-argument";
    for (width, capacity) in [(4, 1), (8, 2), (15, 1)] {
        let mut offset = 0;
        let mut shown = String::new();
        while offset < text.chars().count() {
            let (lines, consumed) = review_page(text, offset, width, capacity);
            assert!(consumed > 0);
            assert!(lines.len() <= capacity);
            assert!(
                lines
                    .iter()
                    .all(|line| kiana_tui::text::visible_width(line) <= width)
            );
            shown.push_str(&lines.concat());
            offset += consumed;
        }
        assert_eq!(shown, text);
    }
    assert_eq!(review_page(text, 0, 0, 1).1, 0);
    assert_eq!(review_page(text, 0, 4, 0).1, 0);
}

#[test]
fn project_approval_states_offer_only_safe_actions() {
    let pending = server("pending-approval");
    assert!(state(&pending).contains("等待你批准"));
    assert_eq!(
        Manager::server_actions(&pending)
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        vec!["review"]
    );
    let denied = server("policy-denied");
    assert!(state(&denied).contains("管理员规定禁止"));
    assert!(Manager::server_actions(&denied).is_empty());
    assert!(Manager::server_actions(&server("rejected")).is_empty());
    assert!(
        Manager::server_actions(&server("connected"))
            .iter()
            .any(|c| c.id == "revoke")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn skill_rows_show_unsupported_items() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let cwd = dir.path().join("ws");
            let agent_dir = dir.path().join("agent");
            let skill_dir = agent_dir.join("skills").join("panel-bad");
            std::fs::create_dir_all(&cwd).unwrap();
            std::fs::create_dir_all(&skill_dir).unwrap();
            std::fs::write(
                skill_dir.join("SKILL.md"),
                "---\nname: panel-bad\ndescription: x\nmodel: ghost-model\nargument-hint: \"<file>\"\nauthor: someone\n---\n\nBody\n",
            )
            .unwrap();
            let cwd_str = cwd.to_string_lossy().into_owned();
            let agent_dir_str = agent_dir.to_string_lossy().into_owned();
            let settings = SettingsManager::in_memory(Default::default());
            #[allow(
                clippy::arc_with_non_send_sync,
                reason = "thread-local resource loader"
            )]
            let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
                cwd: cwd_str.clone(),
                agent_dir: agent_dir_str.clone(),
                settings_manager: Some(settings.clone()),
                ..Default::default()
            }));
            loader.reload(None).await.unwrap();
            let faux = faux_provider();
            let mut runtime_options = CreateModelRuntimeOptions::with_credentials(Arc::new(
                AuthStorage::in_memory(Default::default()),
            ));
            runtime_options.refresh_on_create = Some(false);
            let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
            model_runtime
                .register_native_provider(faux.provider.clone())
                .unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd_str.clone()),
                agent_dir: Some(agent_dir_str),
                model: faux.get_model(None).cloned(),
                model_runtime: Some(model_runtime),
                resource_loader: Some(loader),
                session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
                settings_manager: Some(settings),
                no_tools: Some(NoTools::All),
                memory_enabled_override: Some(false),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            session.bind_extensions(Default::default()).await;
            let mut ui = Ui::new(
                session.clone(),
                Launch {
                    cwd: session.session_cwd(),
                    work: false,
                    local_project: true,
                    messages: Vec::new(),
                    images: Vec::new(),
                    benchmark: false,
                    inline: false,
                },
                false,
            );
            let rows = ui.skill_rows();
            let row = rows
                .iter()
                .find(|choice| choice.label == "/skill:panel-bad")
                .expect("skill row");
            assert!(row.hint.contains("未生效 3 项"), "{}", row.hint);
            assert!(
                row.hint.contains("model：找不到模型 `ghost-model`"),
                "{}",
                row.hint
            );
            // A hidden or freshly advanced approval page cannot authorize from stale pixels.
            ui.manager.page = Page::Approval;
            ui.manager.review_visible.set(10);
            let mut hits = Hits::new(8, 2);
            ui.picker_lines(Picker::Resources, 8, 0, &mut hits, 0);
            assert_eq!(ui.manager.review_visible.get(), 0);
            ui.pick(Picker::Resources);
            ui.selected = 4; // next
            ui.manager.review_visible.set(10);
            assert!(ui.resource_key(Picker::Resources, "\r").unwrap());
            assert_eq!(ui.manager.review_visible.get(), 0);
            ui.selected = 1; // allow
            assert_eq!(
                ui.resource_key(Picker::Resources, "\r").unwrap_err(),
                "请放大窗口并查看完整连接内容后再决定。"
            );
            session.dispose();
        })
        .await;
}

#[test]
fn mcp_detail_distinguishes_failed_and_recovered_catalog_with_same_count() {
    let mut manager = Manager::default();
    manager.page = Page::Server;
    manager.server = "example".into();
    let mut row = server("connected");
    row.tools.push("lookup".into());
    row.error = Some("工具列表未更新，暂用上次结果：Failed to refresh tools: temporary".into());
    manager.data.mcp.servers.push(row);
    let failed = manager.details();
    assert!(failed[0].contains("已连接") && failed[0].contains("1 个工具"));
    assert!(failed[1].contains("工具列表未更新，暂用上次结果"));
    assert!(manager.rows().iter().any(|item| item.id == "reconnect"));

    manager.data.mcp.servers[0].error = Some(format!(
        "历史记录，工具列表已恢复\n{}\nFailed to refresh tools: temporary",
        "prompt failure ".repeat(80),
    ));
    let recovered = manager.details();
    assert_eq!(failed[0], recovered[0]);
    assert!(
        wrap(&clean(&recovered[1]), 40)
            .iter()
            .take(5)
            .any(|line| line.contains("历史记录，工具列表已恢复"))
    );
    assert!(recovered[1].contains("prompt failure"));
    assert!(recovered[1].contains("temporary"));
}
