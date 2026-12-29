use super::*;
use kiana_ai::providers::faux::faux_provider;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_core::diagnostics::DiagnosticKind;
use kiana_ext_api::types::{ExtensionFactory, InlineExtension, RegisterShortcutOptions};
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::task::LocalSet;

fn shortcut(binding: &str, handler: ShortcutHandler) -> ExtensionShortcut {
    ExtensionShortcut {
        shortcut: binding.to_owned(),
        description: None,
        handler,
        extension_path: "/ext/demo.ts".into(),
    }
}

fn noop_handler() -> ShortcutHandler {
    Arc::new(|_ctx| Box::pin(async {}))
}

#[test]
fn matching_handler_uses_physical_key_aliases() {
    let mut shortcuts = IndexMap::new();
    shortcuts.insert("alt+y".into(), shortcut("alt+y", noop_handler()));
    assert!(matching_handler(&shortcuts, "\x1by").is_some());
    assert!(matching_handler(&shortcuts, "y").is_none());
    assert!(matching_handler(&shortcuts, "\x1bn").is_none());
}

#[test]
fn conflict_notice_lists_first_diagnostic_and_keybindings_file() {
    assert!(conflict_notice(&[]).is_empty());
    let diagnostic = ResourceDiagnostic {
        kind: DiagnosticKind::Warning,
        message: "Extension shortcut 'ctrl+c' from /ext/demo.ts conflicts with built-in shortcut. Skipping.".into(),
        path: Some("/ext/demo.ts".into()),
        collision: None,
    };
    let notice = conflict_notice(std::slice::from_ref(&diagnostic));
    assert!(notice.contains("Extension shortcut 'ctrl+c'"));
    assert!(notice.contains("keybindings.json"));
    let both = conflict_notice(&[diagnostic.clone(), diagnostic]);
    assert!(both.contains("共 2 条"));
}

async fn session_with_extension(root: &std::path::Path, factory: ExtensionFactory) -> AgentSession {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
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
        extension_factories: vec![InlineExtension::Factory(factory)],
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
    session
}

#[tokio::test(flavor = "current_thread")]
async fn registered_alt_y_fires_handler_and_conflict_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let fired = Arc::new(AtomicBool::new(false));
            let fired_in_factory = Arc::clone(&fired);
            let factory: ExtensionFactory = Arc::new(move |kiana| {
                let fired = Arc::clone(&fired_in_factory);
                Box::pin(async move {
                    kiana.register_shortcut(
                        "alt+y",
                        RegisterShortcutOptions {
                            description: Some("测试快捷键".into()),
                            handler: Arc::new(move |_ctx| {
                                let fired = Arc::clone(&fired);
                                Box::pin(async move {
                                    fired.store(true, Ordering::SeqCst);
                                })
                            }),
                        },
                    );
                    kiana.register_shortcut(
                        "ctrl+c",
                        RegisterShortcutOptions {
                            description: None,
                            handler: noop_handler(),
                        },
                    );
                })
            });
            let session = session_with_extension(dir.path(), factory).await;
            let keys = ExtensionKeys::load(&session);
            // alt+y 默认绑在非保留内建动作上：扩展保留它并给出冲突提示。
            assert!(keys.notice().contains("alt+y"));
            assert!(keys.notice().contains("tui.editor.yankPop"));
            // 两条冲突只展示首条并标出总数，避免启动提示过长。
            assert!(keys.notice().contains("（共 2 条）"));
            assert!(!keys.notice().contains("ctrl+c"));
            assert!(keys.notice().contains("keybindings.json"));
            assert!(keys.handler("\x03").is_none());

            let handler = keys.handler("\x1by").expect("alt+y 已注册");
            handler(session.extension_runner().create_context()).await;
            assert!(fired.load(Ordering::SeqCst));
            session.dispose();
        })
        .await;
}
