mod common;

use std::sync::{Arc, Mutex};

use kiana_ext_api::types::ExtensionFactory;
use kiana_ext_api::types::RegisterCommandOptions;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

#[tokio::test]
async fn registered_mcp_runs_the_extension() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let called = Arc::new(Mutex::new(None));
        let capture = Arc::clone(&called);
        let factory: ExtensionFactory = Arc::new(move |api| {
            let capture = Arc::clone(&capture);
            Box::pin(async move {
                api.register_command(
                    "mcp",
                    RegisterCommandOptions {
                        description: None,
                        get_argument_completions: None,
                        handler: Arc::new(move |args, _| {
                            let capture = Arc::clone(&capture);
                            Box::pin(async move {
                                *capture.lock().unwrap() = Some(args);
                            })
                        }),
                    },
                );
            })
        });
        let host = common::runtime_host(common::RuntimeHostOptions {
            extension_factory: Some(factory),
            ..Default::default()
        })
        .await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.init().await;
        mode.test_dispatch_submit("/mcp nosuch");
        assert!(!mode.test_has_active_selector());
        let text = mode.test_get_user_input().await;
        mode.session()
            .prompt(text, Default::default())
            .await
            .unwrap();
        assert_eq!(called.lock().unwrap().as_deref(), Some("nosuch"));
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test]
async fn fallback_rejects_arguments() {
    common::run_local(async {
        kiana_tui::theme::init_theme(Some("dark"), false);
        let host = common::runtime_host(Default::default()).await;
        let mut mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                ..Default::default()
            },
        );
        mode.init().await;
        mode.test_dispatch_submit("/mcp");
        assert!(mode.test_has_active_selector());
        mode.test_ui_handle_input("\x1b");
        common::yield_tasks(3).await;
        mode.test_dispatch_submit("/mcp nosuch");
        assert!(
            mode.chat_render_text()
                .contains("MCP actions require the MCP extension")
        );
        assert!(!mode.test_has_active_selector());
        assert_eq!(mode.test_pending_user_input_count(), 0);
    })
    .await;
}
