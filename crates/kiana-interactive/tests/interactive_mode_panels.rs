//! TUI panel and MCP command routing integration tests.

#![allow(
    clippy::await_holding_lock,
    reason = "主题初始化是进程级状态：同文件的用例必须串行（TS 的 beforeAll(initTheme) 等价）"
)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use kiana_config::settings::TuiMode;
use kiana_ext_api::types::{ExtensionFactory, RegisterCommandOptions};
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};

static THEME_LOCK: Mutex<()> = Mutex::new(());

fn theme() -> MutexGuard<'static, ()> {
    let guard = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_theme::init_theme(Some("dark"), false);
    guard
}

async fn fixture() -> InteractiveMode {
    fixture_with_extension(None, common::TestTerminal::new()).await
}

async fn fixture_with_extension(
    extension_factory: Option<ExtensionFactory>,
    terminal: common::TestTerminal,
) -> InteractiveMode {
    unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
    let host = common::runtime_host(common::RuntimeHostOptions {
        extension_factory,
        ..common::RuntimeHostOptions::new()
    })
    .await;
    let common::RuntimeHost {
        runtime,
        faux,
        temp_dir,
        cwd,
        engine,
        ..
    } = host;
    // 让夹具的生命周期覆盖 mode：把依赖挂到静态之外不可行，这里泄露测试专用的
    // runtime 句柄，避免 `InteractiveMode` 持有悬垂引用（测试进程很快退出）。
    std::mem::forget(faux);
    std::mem::forget(temp_dir);
    std::mem::forget(engine);
    std::mem::forget(cwd);
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(terminal)),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    )
}

#[tokio::test(flavor = "current_thread")]
async fn permissions_command_mounts_the_panel_and_clears_the_editor() {
    let _theme = theme();
    common::run_local(async {
        let mut mode = fixture().await;
        mode.test_set_editor_text("/permissions");
        mode.test_dispatch_submit("/permissions");
        assert_eq!(mode.test_editor_text(), "");
        assert!(mode.test_has_active_selector());
        assert!(mode.test_selector_child_address().is_some());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn permissions_with_arguments_reports_usage_without_mounting() {
    let _theme = theme();
    common::run_local(async {
        let mut mode = fixture().await;
        mode.test_dispatch_submit("/permissions allow");
        assert!(!mode.test_has_active_selector());
        assert!(mode.chat_render_text().contains("Usage: /permissions"));
        assert_eq!(mode.test_pending_user_input_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn tasks_command_mounts_the_panel_after_loading_the_snapshot() {
    let _theme = theme();
    common::run_local(async {
        let mut mode = fixture().await;
        mode.test_set_editor_text("/tasks");
        mode.test_dispatch_submit("/tasks");
        assert_eq!(mode.test_editor_text(), "");
        common::yield_tasks(20).await;
        assert!(mode.test_has_active_selector());
        assert!(mode.test_selector_child_address().is_some());
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn tasks_with_arguments_reports_usage_without_mounting() {
    let _theme = theme();
    common::run_local(async {
        let mut mode = fixture().await;
        mode.test_dispatch_submit("/tasks all");
        common::yield_tasks(5).await;
        assert!(!mode.test_has_active_selector());
        assert!(mode.chat_render_text().contains("Usage: /tasks"));
        assert_eq!(mode.test_pending_user_input_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_without_extension_stays_out_of_the_message_queue() {
    let _theme = theme();
    common::run_local(async {
        let agent_dir = tempfile::tempdir().unwrap();
        let _agent_dir_override = EnvOverride::set("KIANA_CODING_AGENT_DIR", agent_dir.path());
        let config_path = agent_dir.path().join("mcp.json");
        std::fs::write(
            &config_path,
            r#"{"mcpServers":{"local-stdio":{"command":"sample-mcp","args":["--stdio"]}}}"#,
        )
        .unwrap();

        let mut mode = fixture().await;
        mode.init().await;
        mode.test_set_editor_text("/mcp");
        mode.test_dispatch_submit("/mcp");
        assert_eq!(mode.test_editor_text(), "");
        let list = mode.test_selector_render_text();
        assert!(list.contains("local-stdio"));
        assert!(list.contains("Live status and tools require the MCP extension"));
        assert!(!list.contains("sign in"));
        assert!(!list.contains("0 tools"));
        assert_eq!(mode.test_pending_user_input_count(), 0);

        mode.test_ui_handle_input("\r");
        assert!(
            mode.test_selector_render_text()
                .contains("sample-mcp --stdio")
        );
        mode.test_ui_handle_input("e");
        // WP15-AC26: fallback `/mcp` without the MCP extension is strictly read-only.
        assert_eq!(config_enabled(&config_path), None);
        mode.test_ui_handle_input("\x1b");
        mode.test_ui_handle_input("\x1b");
        common::yield_tasks(5).await;
        assert!(!mode.test_has_active_selector());

        mode.test_dispatch_submit("/mcp login");
        assert!(
            mode.chat_render_text()
                .contains("MCP actions require the MCP extension")
        );
        mode.test_set_editor_text("/mcp reconnect local");
        mode.test_handle_follow_up().await;
        assert_eq!(mode.test_editor_text(), "");
        assert_eq!(mode.test_pending_user_input_count(), 0);

        mode.test_dispatch_submit("/mcproxy");
        assert_eq!(mode.test_pending_user_input_count(), 1);
    })
    .await;
}

async fn wait_until(check: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("TUI condition timed out");
}

#[tokio::test(flavor = "current_thread")]
async fn registered_mcp_receives_empty_and_subcommand_arguments() {
    let _theme = theme();
    common::run_local(async {
        let _render_core_override = EnvOverride::set("KIANA_NEXT_RENDER_CORE", "1");
        let received = Arc::new(Mutex::new(Vec::new()));
        let received_by_extension = Arc::clone(&received);
        let factory: ExtensionFactory = Arc::new(move |api| {
            let received = Arc::clone(&received_by_extension);
            Box::pin(async move {
                api.register_command(
                    "mcp",
                    RegisterCommandOptions {
                        description: None,
                        get_argument_completions: None,
                        handler: Arc::new(move |args, _| {
                            let received = Arc::clone(&received);
                            Box::pin(async move { received.lock().unwrap().push(args) })
                        }),
                    },
                );
            })
        });
        let mut mode = fixture_with_extension(Some(factory), common::TestTerminal::new()).await;
        mode.init().await;
        let original_message_count = mode.session().messages().len();
        let mut runner = mode.clone();
        let task = tokio::task::spawn_local(async move { runner.run().await });

        mode.test_dispatch_submit("/mcp");
        mode.test_dispatch_submit("/mcp reconnect local");
        wait_until(|| received.lock().unwrap().len() == 2).await;
        assert_eq!(*received.lock().unwrap(), ["", "reconnect local"]);
        assert_eq!(mode.session().messages().len(), original_message_count);
        assert!(mode.test_pending_user_lines().is_empty());
        assert!(!mode.test_has_active_selector());
        task.abort();
    })
    .await;
}

async fn wait_for_output(output: &Rc<RefCell<String>>, expected: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !output.borrow().contains(expected) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "Expected {expected:?} in terminal output: {:?}",
            output.borrow()
        )
    });
}

struct EnvOverride {
    key: &'static str,
    saved: Option<std::ffi::OsString>,
}

impl EnvOverride {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let saved = std::env::var_os(key);
        // All tests in this process hold THEME_LOCK before constructing a host.
        unsafe { std::env::set_var(key, value) };
        Self { key, saved }
    }
}

impl Drop for EnvOverride {
    fn drop(&mut self) {
        unsafe {
            match &self.saved {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn builtin_mcp_manager_shows_live_tools_and_controls_the_connection() {
    let _theme = theme();
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("Skipping the stdio MCP fixture because Node.js is unavailable");
        return;
    }
    common::run_local(async {
        use kiana_builtin_extensions::mcp::index::{McpExtensionOptions, create_mcp_extension};
        use kiana_ext_api::events::{ExtensionEventKind, ExtensionHandler};
        use serde_json::json;

        let agent_dir = tempfile::tempdir().unwrap();
        let _agent_dir_override = EnvOverride::set("KIANA_CODING_AGENT_DIR", agent_dir.path());
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../kiana-builtin-extensions/tests/fixtures/mcp_cli/stdio-server.mjs");
        let config_path = agent_dir.path().join("mcp.json");
        std::fs::write(
            &config_path,
            json!({
                "mcpServers": {
                    "local-stdio": { "command": "node", "args": [fixture], "exposure": "direct" }
                }
            })
            .to_string(),
        )
        .unwrap();

        let terminal = common::TestTerminal::with_size(100, 32);
        let output = terminal.output_handle();
        let queued_input = terminal.queued_input_handle();
        let send_key = |key: &str| queued_input.borrow_mut().push(key.to_string());
        let prompt_events = Arc::new(Mutex::new(Vec::new()));
        let events_by_extension = Arc::clone(&prompt_events);
        let install_mcp = create_mcp_extension(McpExtensionOptions::default());
        let factory: ExtensionFactory = Arc::new(move |api| {
            for kind in [
                ExtensionEventKind::UIPromptStart,
                ExtensionEventKind::UIPromptEnd,
            ] {
                let events = Arc::clone(&events_by_extension);
                let _unsubscribe = api.on(
                    kind,
                    ExtensionHandler::Standard(Arc::new(move |_, _| {
                        let events = Arc::clone(&events);
                        Box::pin(async move {
                            events.lock().unwrap().push(kind);
                            Ok(None)
                        })
                    })),
                );
            }
            install_mcp(api)
        });
        let mut mode = fixture_with_extension(Some(factory), terminal).await;
        mode.init().await;
        let mut runner = mode.clone();
        let task = tokio::task::spawn_local(async move { runner.run().await });

        let session = mode.session();
        let tool_active = || {
            session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "mcp__local_stdio__echo")
        };
        output.borrow_mut().clear();
        mode.test_set_editor_text("/mcp");
        send_key("\r");
        wait_for_output(&output, "MCP servers").await;
        wait_for_output(&output, "1 tool").await;
        wait_until(tool_active).await;
        send_key("\r");
        wait_for_output(&output, "1 offered").await;
        send_key("\r");
        wait_for_output(&output, "Tools of local-stdio").await;
        assert!(output.borrow().contains("echo"));

        output.borrow_mut().clear();
        send_key("\x1b");
        wait_for_output(&output, "MCP server local-stdio").await;
        for _ in 0..3 {
            send_key("\x1b[B");
        }
        output.borrow_mut().clear();
        send_key("\r");
        wait_for_output(&output, "State: disabled").await;
        wait_until(|| config_enabled(&config_path) == Some(false) && !tool_active()).await;
        output.borrow_mut().clear();
        send_key("\r");
        wait_for_output(&output, "1 offered").await;
        wait_until(|| config_enabled(&config_path) != Some(false) && tool_active()).await;

        output.borrow_mut().clear();
        send_key("\x1b");
        wait_for_output(&output, "MCP servers").await;
        send_key("\x1b");
        wait_until(|| prompt_events.lock().unwrap().len() == 2).await;
        send_key("x");
        wait_until(|| mode.test_editor_text() == "x").await;
        assert_eq!(
            *prompt_events.lock().unwrap(),
            [
                ExtensionEventKind::UIPromptStart,
                ExtensionEventKind::UIPromptEnd
            ]
        );

        mode.test_set_editor_text("/mcp reconnect local-stdio");
        send_key("\r");
        wait_for_output(&output, "Reconnected to MCP server").await;
        task.abort();
    })
    .await;
}

fn config_enabled(path: &std::path::Path) -> Option<bool> {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    config["mcpServers"]["local-stdio"]["enabled"].as_bool()
}
