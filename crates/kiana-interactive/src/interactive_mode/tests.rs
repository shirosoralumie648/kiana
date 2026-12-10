//! 交互模式共享逻辑与运行时的回归测试。

use super::display_paths::{node_path_options, posix_relative};
use super::main_loop::prompt_error_message;
use super::test_common as common;
use super::*;
use crate::components::custom_editor::CustomEditorOptions;
use crate::components::oauth_selector::AuthSelectorProvider;
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, faux_assistant_message};
use kiana_ai::types::StopReason;
use kiana_core::config::APP_NAME;
use kiana_session::agent_session::AgentSessionError;
use kiana_session::agent_session::AgentSessionEvent;
use kiana_tui::autocomplete::CombinedAutocompleteProvider;
use kiana_tui::components::editor::EditorTui;
use kiana_tui::terminal_colors::ProgramStatus as TerminalProgramStatus;
use kiana_tui::theme::get_editor_theme;
use kiana_tui::tui::TuiMouseEvent;
use std::pin::Pin;

fn error_message(message: &str) -> AssistantMessage {
    faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some(message.to_string()),
            ..Default::default()
        },
    )
}

#[test]
fn does_not_suggest_reports_for_retryable_provider_failures() {
    let failures = [
        "500 Internal Server Error",
        "502 Bad Gateway",
        "503 Service Unavailable",
        "504 Gateway Timeout",
        "429 Too Many Requests",
        "Provider overloaded",
        "Network connection lost",
        "Request timed out",
    ];
    for failure in failures {
        assert!(
            !should_suggest_bug_report(&error_message(failure)),
            "unexpected bug hint for {failure}"
        );
    }
}

/// case 3：取消/中止不算崩溃。
#[test]
fn does_not_suggest_reports_for_cancellations() {
    assert!(!should_suggest_bug_report(&error_message(
        "This operation was aborted"
    )));
    assert!(!should_suggest_bug_report(&error_message(
        "Request cancelled"
    )));
    let aborted = faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Aborted),
            ..Default::default()
        },
    );
    assert!(!should_suggest_bug_report(&aborted));
}

/// case 4：意外错误给出提示。
#[test]
fn suggests_reports_for_unexpected_errors() {
    assert!(should_suggest_bug_report(&error_message(
        "Unexpected internal state"
    )));
}

/// case 5：安装变更的判定在调用方（`maybeShowInstallChangeWarning`）；纯判定仍返回 true。
///
/// TS 用 `vi.fn(() => true)` mock 该调用并断言 `suggestBugReport` 未被调用；Rust 的
/// 组合方法（`maybe_suggest_bug_report`）在 `interactive_mode/render.rs`（im-runtime
/// 单元），这条优先级断言只能在那里覆盖（本单元无法构造/mock 那个方法）。
#[test]
fn unexpected_module_errors_are_candidates_for_the_bug_hint() {
    assert!(should_suggest_bug_report(&error_message(
        "Cannot find module './worker.js'"
    )));
}

/// `formatCrashExtensionHint` 的多种匹配（case 1 在集成测试里）。
#[test]
fn formats_multiple_extension_matches() {
    assert_eq!(
        format_crash_extension_hint(Some(&["a".to_string(), "b".to_string()])).as_deref(),
        Some(
            "A stack frame came from loaded extensions `a` and `b`, which may be involved. Try disabling them with `kiana config`, or run `kiana -ne` to confirm."
        )
    );
    assert_eq!(
        format_crash_extension_hint(Some(&[
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "d".to_string(),
        ]))
        .as_deref(),
        Some(
            "A stack frame came from loaded extensions `a`, `b`, `c`, and `d`, which may be involved. Try disabling them with `kiana config`, or run `kiana -ne` to confirm."
        )
    );
    assert_eq!(format_crash_extension_hint(Some(&[])), None);
}

/// 运行时单元用 `tokio::sync::mpsc::UnboundedSender<AgentSessionEvent>` 把
/// `AgentSession::subscribe`（`Send + Sync` 回调）的事件转投到 UI LocalSet；
/// 这里做编译期断言（spec §7.2 / planner 要求）。
#[test]
fn agent_session_event_is_clone_and_send() {
    fn assert_clone<T: Clone>() {}
    fn assert_send<T: Send>() {}
    assert_clone::<kiana_session::agent_session::AgentSessionEvent>();
    assert_send::<kiana_session::agent_session::AgentSessionEvent>();
}

/// `quoteIfNeeded` 的安全字符集合。
#[test]
fn quotes_only_when_needed() {
    assert_eq!(
        quote_if_needed("/tmp/custom-kiana_sessions.1"),
        "/tmp/custom-kiana_sessions.1"
    );
    assert_eq!(quote_if_needed("a:b@c~d"), "a:b@c~d");
    assert_eq!(quote_if_needed(""), "''");
    assert_eq!(quote_if_needed("a b"), "'a b'");
    assert_eq!(quote_if_needed("a'b"), "'a'\\''b'");
    assert_eq!(quote_if_needed("ümlaut"), "'ümlaut'");
}

/// `encodeURIComponent` 的保留字符。
#[test]
fn encodes_uri_components_like_javascript() {
    assert_eq!(encode_uri_component("1.4.0"), "1.4.0");
    assert_eq!(encode_uri_component("a b/c"), "a%20b%2Fc");
    assert_eq!(encode_uri_component("!*'()~-_.a"), "!*'()~-_.a");
    assert_eq!(encode_uri_component("ü"), "%C3%BC");
}

/// `new Date(crash.timestamp).toLocaleString()`：**本地时区**（review #4）。
///
/// Node 26：`TZ=Asia/Shanghai node -e 'console.log(new Date("2026-11-03T20:05:09Z").toLocaleString("en-US"))'`
/// → `11/4/2026, 4:05:09 AM`；UTC 渲染会得到 `11/3/2026, 8:05:09 PM`。
#[test]
fn formats_crash_timestamp_in_the_local_timezone() {
    if std::env::var_os("TZ").as_deref() == Some(std::ffi::OsStr::new("Asia/Shanghai")) {
        let formatted = format_crash_timestamp(Some("2026-11-03T20:05:09Z"));
        assert_eq!(formatted, "11/4/2026, 4:05:09 AM");
        return;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "interactive_mode::tests::formats_crash_timestamp_in_the_local_timezone",
        ])
        .env("TZ", "Asia/Shanghai")
        .status()
        .unwrap();
    assert!(status.success());
}

/// 无效 / 缺失时间戳与 JS `new Date(NaN).toLocaleString()` 一致。
#[test]
fn formats_invalid_crash_timestamps_as_invalid_date() {
    assert_eq!(format_crash_timestamp(None), "Invalid Date");
    assert_eq!(format_crash_timestamp(Some("not a date")), "Invalid Date");
}

/// JS 真值：空描述与缺失描述都只产生 `[tag]`（review #7）。
#[test]
fn prefixes_autocomplete_descriptions_with_js_truthiness() {
    assert_eq!(
        prefix_autocomplete_description_with(None, Some("hello")),
        Some("hello".to_string())
    );
    assert_eq!(
        prefix_autocomplete_description_with(None, Some("")),
        Some(String::new())
    );
    assert_eq!(
        prefix_autocomplete_description_with(Some("u"), Some("hello")),
        Some("[u] hello".to_string())
    );
    assert_eq!(
        prefix_autocomplete_description_with(Some("u"), Some("")),
        Some("[u]".to_string())
    );
    assert_eq!(
        prefix_autocomplete_description_with(Some("u"), None),
        Some("[u]".to_string())
    );
}

/// `/login` provider 排序走 `localeCompare`，不是码点序（review #6）。
#[test]
fn login_provider_options_use_locale_compare_order() {
    use kiana_ai::auth::types::AuthType;

    let provider = |id: &str, name: &str| AuthSelectorProvider {
        id: id.to_string(),
        name: name.to_string(),
        auth_type: AuthType::ApiKey,
        method: None,
        status: None,
        subscription: None,
    };
    let options = get_login_provider_completion_options(&[
        provider("zai", "Z.AI"),
        provider("xai", "xAI"),
        provider("lmstudio", "LM Studio"),
        provider("llamacpp", "llama.cpp"),
    ]);
    let names: Vec<&str> = options.iter().map(|option| option.name.as_str()).collect();
    assert_eq!(names, ["llama.cpp", "LM Studio", "xAI", "Z.AI"]);
}

/// 编辑器代理的焦点地址必须是 `Box` 的堆地址（review #2）。
///
/// 装箱前的栈地址永远解析不到组件；`init()` 与
/// `setCustomEditorComponent` 的 `setFocus(editor)` 都依赖它。
#[test]
fn editor_proxy_address_resolves_to_the_mounted_component() {
    static THEME: std::sync::Once = std::sync::Once::new();
    THEME.call_once(|| kiana_tui::theme::init_theme(Some("dark"), false));

    let terminal: Rc<RefCell<Box<dyn Terminal>>> = Rc::new(RefCell::new(Box::new(NullTerminal)));
    let editor = Rc::new(RefCell::new(CustomEditor::new(
        EditorTui::from_terminal(Rc::clone(&terminal)),
        get_editor_theme(),
        Arc::new(KeybindingsManager::create_default()),
        CustomEditorOptions {
            padding_x: Some(0.0),
            autocomplete_max_visible: Some(5.0),
            embed_working_status: true,
        },
    )));

    // 旧实现取的是装箱前栈上临时值的地址，无法在挂载树里解析。
    let stack_proxy = DefaultEditorProxy(Rc::clone(&editor));
    let stale_address = &stack_proxy as *const DefaultEditorProxy as *const () as usize;

    let container = new_container();
    let (proxy, address) = DefaultEditorProxy::new(Rc::clone(&editor));
    container.borrow_mut().add_child(proxy);

    let mut ui = kiana_tui::TuiMainScreen::new(Box::new(NullTerminal));
    ui.base_mut().add_child(boxed_shared(&shared(&container)));

    assert!(
        ui.base().focus_target_of_address(address).is_some(),
        "boxed editor proxy address must resolve in the mount tree"
    );
    assert_eq!(ui.base().focus_target_of_address(stale_address), None);
}

/// 扩展提供的编辑器必须收到 provider（review #5：旧实现 `drop(provider)` 丢掉了）。
#[test]
fn custom_editor_receives_the_autocomplete_provider() {
    use kiana_tui::editor_component::{AutocompleteProviderObject, EditorComponent};

    struct RecordingEditor {
        received: Rc<Cell<bool>>,
    }
    impl Component for RecordingEditor {
        fn render(&mut self, _width: usize) -> Vec<String> {
            Vec::new()
        }
        fn handle_input(&mut self, _data: &str) {}
    }
    impl EditorComponent for RecordingEditor {
        fn get_text(&self) -> String {
            String::new()
        }
        fn set_text(&mut self, _text: &str) {}
        fn set_autocomplete_provider(&mut self, provider: AutocompleteProviderObject) {
            self.received
                .set(provider.downcast::<Box<dyn AutocompleteProvider>>().is_ok());
        }
    }

    let received = Rc::new(Cell::new(false));
    let handle: Rc<RefCell<Box<dyn EditorComponent>>> =
        Rc::new(RefCell::new(Box::new(RecordingEditor {
            received: Rc::clone(&received),
        })));
    let editor = ActiveEditor::Custom {
        handle: Rc::clone(&handle),
        address: 0,
    };
    editor.set_autocomplete_provider(Box::new(CombinedAutocompleteProvider::new(
        Vec::new(),
        ".".to_string(),
        None,
    )));
    assert!(
        received.get(),
        "the active custom editor must receive the provider"
    );
}

// -----------------------------------------------------------------------
// 审阅回归（review #1/#2/#3/#4/#5/#7/#8/#9/#10）
// -----------------------------------------------------------------------

/// `path.posix.relative(a, a)` 是 `""`（review #7）。
#[test]
fn posix_relative_returns_empty_for_equal_paths() {
    assert_eq!(posix_relative("/a", "/a"), "");
    assert_eq!(posix_relative("/a/", "/a"), "");
    assert_eq!(posix_relative("/a/b", "/a/b/c"), "c");
    assert_eq!(posix_relative("/a/b", "/a"), "..");
}

/// Node `path.posix.basename` / `path.win32.basename`（review #9）。
#[test]
fn path_basename_matches_node_posix() {
    assert_eq!(path_basename("/a/b/"), "b");
    assert_eq!(path_basename("/a/b"), "b");
    assert_eq!(path_basename("/"), "");
    assert_eq!(path_basename(""), "");
}

/// Windows 盘符 root 的 basename 是空串（Node `path.win32.basename("C:\\") === ""`）。
#[cfg(windows)]
#[test]
fn path_basename_matches_node_win32_for_drive_roots() {
    assert_eq!(path_basename("C:\\"), "");
    assert_eq!(path_basename("C:"), "");
    assert_eq!(path_basename("C:/"), "");
    assert_eq!(path_basename("C:\\foo\\"), "foo");
    assert_eq!(path_basename("C:foo"), "foo");
    assert_eq!(path_basename("C::"), ":");
    // 非盘符（第二位是冒号但首位不是字母）保持整串。
    assert_eq!(path_basename("1:foo"), "1:foo");
    assert_eq!(path_basename("ab:cd"), "ab:cd");
}

/// `ExpandableText` 可从 `&mut dyn Component` 向下转型（review #5）。
///
/// TS `isExpandable(child)` 对 `loadedResourcesContainer` / `chatContainer` 的子项做
/// 结构判定；Rust 侧对应 `Component::as_any_mut`。
#[test]
fn expandable_text_can_be_downcast_from_a_component_reference() {
    let mut child: Box<dyn Component> = Box::new(ExpandableText::new(
        Rc::new(|| "collapsed".to_string()),
        Rc::new(|| "expanded".to_string()),
        false,
        1,
        0,
    ));
    let expandable = child
        .as_any_mut()
        .and_then(|any| any.downcast_mut::<ExpandableText>())
        .expect("ExpandableText must be downcastable");
    expandable.set_expanded(true);
    assert!(expandable.expanded());
    assert_eq!(expandable.expanded_text(), "expanded");
    assert!(child.as_any().is_some());
}

/// Node 的 `path.resolve` 从不展开 `~`（review #8）。
#[test]
fn node_path_options_do_not_expand_tilde() {
    let options = node_path_options();
    assert!(!options.expand_tilde);
    assert_eq!(
        kiana_core::paths::resolve_path("~/notes.md", "/tmp/project", &options),
        "/tmp/project/~/notes.md"
    );
}

/// TS `error instanceof Error ? error.message : "Unknown error occurred"`（review #10）。
#[test]
fn prompt_errors_use_the_ts_unknown_error_fallback() {
    assert_eq!(
        prompt_error_message(&AgentSessionError::other("boom")),
        "boom"
    );
    assert_eq!(
        prompt_error_message(&AgentSessionError::other("")),
        "Unknown error occurred"
    );
    assert_eq!(
        prompt_error_message(&AgentSessionError::NoModelSelected),
        AgentSessionError::NoModelSelected.to_string()
    );
}

/// 完整交互模式 + 录制终端的测试宿主。
struct TestMode {
    mode: InteractiveMode,
    program_statuses: Rc<RefCell<Vec<kiana_tui::terminal_colors::ProgramStatus>>>,
    _engine: common::TestEngine,
    _temp_dir: tempfile::TempDir,
}

async fn create_test_mode() -> TestMode {
    let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
    let common::RuntimeHost {
        runtime,
        engine,
        temp_dir,
        ..
    } = host;
    let terminal = common::TestTerminal::new();
    let program_statuses = terminal.program_status_handle();
    let mode = InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(terminal)),
            ..Default::default()
        },
    );
    TestMode {
        mode,
        program_statuses,
        _engine: engine,
        _temp_dir: temp_dir,
    }
}

fn init_test_theme() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        kiana_tui::theme::init_theme(Some("dark"), false);
    });
}

#[tokio::test(flavor = "current_thread")]
async fn repeated_tui_mode_switches_share_one_terminal_handle() {
    init_test_theme();
    common::run_local(async {
        let mut test = create_test_mode().await;
        test.mode.init().await;
        let terminal = test.mode.inner.borrow().renderer.borrow().terminal();
        for _ in 0..24 {
            for mode in [TuiMode::Fullscreen, TuiMode::Regular] {
                assert!(test.mode.switch_tui_mode(mode, false, false));
                let inner = test.mode.inner.borrow();
                assert!(Rc::ptr_eq(&terminal, &inner.renderer.borrow().terminal()));
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn share_failure_keeps_the_editor_usable() {
    init_test_theme();
    common::run_local(async {
        let mut test = create_test_mode().await;
        test.mode.init().await;
        let mut input = InteractiveMode {
            inner: Rc::clone(&test.mode.inner),
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(
                test.mode.handle_share_command_with(|_| async {
                    Err(kiana_ai::auth::types::AuthError::new("fixture share error"))
                }),
                async {
                    common::yield_tasks(10).await;
                    input.test_ui_handle_input("\x1b[B");
                    input.test_ui_handle_input("\r");
                }
            );
        })
        .await
        .expect("share confirmation did not complete");
        assert!(test.mode.chat_render_text().contains("fixture share error"));
        test.mode.test_ui_handle_input("still editing");
        assert_eq!(test.mode.test_editor_text(), "still editing");
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn changing_locale_updates_the_main_tui_in_place() {
    init_test_theme();
    common::run_local(async {
        let mut test = create_test_mode().await;
        test.mode.test_apply_ui_locale("en");
        test.mode.init().await;
        test.mode.test_set_editor_text("draft");
        test.mode.test_apply_ui_locale("zh");

        let inner = test.mode.inner.borrow();
        let width = 38;
        let header = match &inner.built_in_header {
            Some(HeaderComponent::BuiltIn(header)) => header,
            _ => panic!("expected a built-in header"),
        };
        let header = header.borrow_mut().render(width);
        let editor = inner.default_editor.borrow_mut().render(width);
        let footer = inner.footer.borrow_mut().render(width);
        let header_text = header.join("\n");
        assert!(header_text.contains("模型配置"));
        assert!(header_text.contains("Kiana"));
        assert!(!header_text.contains(['█', '▀']));
        assert!(editor.join("\n").contains("▏"));
        assert!(editor.join("\n").contains("draft"));
        assert!(footer.join("\n").contains("上下文"));
        for line in header.iter().chain(&editor).chain(&footer) {
            assert!(kiana_tui::text::visible_width(line) <= width, "{line}");
        }
        let mut input = inner.default_editor.borrow_mut();
        let event = TuiMouseEvent {
            event_type: kiana_tui::tui::TuiMouseEventType::Click,
            button: kiana_tui::tui::TuiMouseButton::Left,
            x: 3,
            y: 1,
            screen_x: 3,
            screen_y: 1,
            width,
            height: editor.len(),
            shift: false,
            alt: false,
            ctrl: false,
            wheel_delta: None,
            click_count: Some(1),
        };
        input.handle_mouse(&event);
        assert_eq!(input.get_cursor(), (0, 1));
        drop(input);
        drop(inner);

        test.mode.test_set_editor_text("");
        let inner = test.mode.inner.borrow();
        let editor = inner.default_editor.borrow_mut().render(width);
        assert!(editor.join("\n").contains("查看命令"));
    })
    .await;
}

/// review #1：事件驱动的 OSC 7501 上报必须带上会话名。
///
/// im-runtime 的写法是 `self.inner.borrow_mut().program_status.handle_event(&event)`
/// （`program_status` 不是 `Clone`）。旧实现从同一个 `InteractiveModeInner` 里
/// `try_borrow` 读会话名；事件路径必然失败，working/done 丢掉 `message`。
#[tokio::test(flavor = "current_thread")]
async fn program_status_reports_the_session_name_while_inner_is_borrowed() {
    common::run_local(async {
        let test = create_test_mode().await;
        let mode = &test.mode;
        mode.session().set_session_name("Fix login");

        {
            // TS 字段表里的两个 readonly 默认值（review #4）。
            let inner = mode.inner.borrow();
            assert_eq!(inner.default_working_message, "Working");
            assert_eq!(inner.default_hidden_thinking_label, "Thinking...");
            assert_eq!(inner.hidden_thinking_label, "Thinking...");
        }

        let mut inner = mode.inner.borrow_mut();
        inner
            .program_status
            .handle_event(&kiana_session::agent_session::AgentSessionEvent::AgentStart);
        drop(inner);

        let statuses = test.program_statuses.borrow();
        let last = statuses.last().expect("agent_start must report a status");
        assert_eq!(
            last.state,
            kiana_tui::terminal_colors::ProgramStatusState::Working
        );
        assert_eq!(last.message.as_deref(), Some("Fix login"));
        assert_eq!(last.app.as_deref(), Some(APP_NAME));
    })
    .await;
}

/// review #2：mermaid 的 `getMode` 必须读**当前会话**的 SettingsManager。
#[tokio::test(flavor = "current_thread")]
async fn mermaid_transformer_follows_the_current_sessions_settings_manager() {
    common::run_local(async {
        init_test_theme();
        let test = create_test_mode().await;
        let mode = &test.mode;

        // 旧会话关闭渲染；新会话（新的 SettingsManager 实例）开启。
        mode.session()
            .settings_manager()
            .set_mermaid_rendering_mode(kiana_config::settings::MermaidRenderingMode::Off)
            .expect("set mermaid mode");
        let runtime = Rc::clone(&mode.inner.borrow().runtime_host);
        runtime.new_session(None).await.expect("new session");
        mode.session()
            .settings_manager()
            .set_mermaid_rendering_mode(kiana_config::settings::MermaidRenderingMode::Final)
            .expect("set mermaid mode");

        let transformer = Arc::clone(&mode.inner.borrow().mermaid_markdown_transformer);
        let markdown = "```mermaid\nflowchart LR\n  A --> B\n```";
        let context = kiana_ext_api::types::MarkdownTransformContext {
            available_width: 120,
            ..Default::default()
        };
        let rendered = transformer(markdown, &context);
        assert_ne!(
            rendered, markdown,
            "getMode must follow the new session's settings manager (mode=final)"
        );
    })
    .await;
}

/// review #3：`/reload` 后默认编辑器也必须看到新键位。
///
/// TS 的 `KeybindingsManager` 是可变单例；Rust 侧编辑器持有 `Arc`，核心的
/// [`InteractiveMode::reload_keybindings`] 负责替换 inner、全局与编辑器的句柄。
#[tokio::test(flavor = "current_thread")]
async fn reload_keybindings_updates_the_manager_the_global_and_the_editor() {
    common::run_local(async {
        let mut test = create_test_mode().await;
        let mode = &mut test.mode;

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("keybindings.json");
        std::fs::write(&path, "{}").expect("write v1");
        mode.inner.borrow_mut().keybindings = Arc::new(KeybindingsManager::new(
            kiana_config::keybindings::KeybindingsConfig::new(),
            Some(path.clone()),
        ));
        // 让编辑器先持有同一份 manager。
        mode.reload_keybindings();

        let fired = Rc::new(Cell::new(0));
        {
            let editor = mode.default_editor();
            let fired = Rc::clone(&fired);
            editor.borrow_mut().set_action_handler(
                "app.interrupt",
                Box::new(move || fired.set(fired.get() + 1)),
            );
        }

        let press_ctrl_x = |mode: &InteractiveMode| {
            let editor = mode.default_editor();
            Component::handle_input(&mut *editor.borrow_mut(), "\x18");
        };
        press_ctrl_x(mode);
        assert_eq!(
            fired.get(),
            0,
            "ctrl+x must not be app.interrupt before the reload"
        );

        std::fs::write(&path, "{\"app.interrupt\":\"ctrl+x\"}").expect("write v2");
        mode.reload_keybindings();
        press_ctrl_x(mode);
        assert_eq!(
            fired.get(),
            1,
            "the default editor must use the reloaded bindings"
        );

        assert!(
            mode.inner
                .borrow()
                .keybindings
                .matches("\x18", "app.interrupt")
        );
        assert!(kiana_tui::keybindings::get_keybindings().matches("\x18", "app.interrupt"));
    })
    .await;
}

/// 渲染宿主在构造时解析环境开关。
#[test]
fn render_core_flag_is_read_at_construction() {
    const EXPECTED: &str = "KIANA_TEST_RENDER_CORE_ENABLED";
    if let Ok(expected) = std::env::var(EXPECTED) {
        let host = render_core_host::RenderCoreHost::from_env();
        assert_eq!(host.enabled(), expected == "true");
        return;
    }
    for (flag, expected) in [("1", "true"), ("0", "false")] {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "interactive_mode::tests::render_core_flag_is_read_at_construction",
            ])
            .env(EXPECTED, expected)
            .env("KIANA_NEXT_RENDER_CORE", flag)
            .status()
            .unwrap();
        assert!(status.success());
    }
}

/// 第 12 周渲染核心的端到端接线：提交显示在待发区域，`MessageStart` 的 user 回显
/// 消费它，两处不会同时出现同一条输入。
#[tokio::test(flavor = "current_thread")]
async fn render_core_pending_user_message_is_rendered_and_consumed_by_the_echo() {
    init_test_theme();
    common::run_local(async {
        let mut test = create_test_mode().await;
        // 环境变量在所有测试间共享；这里直接注入开关，避免并行测试互相影响。
        test.mode.inner.borrow_mut().render_core_host = render_core_host::RenderCoreHost::new(true);

        test.mode
            .note_pending_user_submission("hello from the user");
        assert_eq!(
            test.mode.pending_user_lines(),
            vec!["Sending... hello from the user".to_string()]
        );
        test.mode.update_pending_messages_display();
        let rendered = {
            let container = Rc::clone(&test.mode.inner.borrow().pending_messages_container);
            let mut container = container.borrow_mut();
            container
                .render(120)
                .iter()
                .map(|line| kiana_tui::text::strip_terminal_sequences(line))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(
            rendered.contains("Sending... hello from the user"),
            "{rendered}"
        );

        test.mode
            .handle_event(&AgentSessionEvent::MessageStart {
                message: common::user_msg("hello from the user"),
            })
            .await;
        assert!(test.mode.pending_user_lines().is_empty());
        let rendered = {
            let container = Rc::clone(&test.mode.inner.borrow().pending_messages_container);
            let mut container = container.borrow_mut();
            container
                .render(120)
                .iter()
                .map(|line| kiana_tui::text::strip_terminal_sequences(line))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(
            !rendered.contains("Sending... hello from the user"),
            "{rendered}"
        );
    })
    .await;
}

/// 不写任何字节的终端（组件/焦点相关的单元测试用）。
struct NullTerminal;

impl Terminal for NullTerminal {
    fn start(&mut self, _on_input: Box<dyn FnMut(&str)>, _on_resize: Box<dyn FnMut()>) {}
    fn stop(&mut self) {}
    fn drain_input(
        &mut self,
        _max_ms: u64,
        _idle_ms: u64,
    ) -> Pin<Box<dyn Future<Output = ()> + 'static>> {
        Box::pin(std::future::ready(()))
    }
    fn write(&mut self, _data: &str) {}
    fn columns(&self) -> usize {
        80
    }
    fn rows(&self) -> usize {
        24
    }
    fn kitty_protocol_active(&self) -> bool {
        false
    }
    fn move_by(&mut self, _lines: isize) {}
    fn hide_cursor(&mut self) {}
    fn show_cursor(&mut self) {}
    fn clear_line(&mut self) {}
    fn clear_from_cursor(&mut self) {}
    fn clear_screen(&mut self) {}
    fn set_title(&mut self, _title: &str) {}
    fn set_progress(&mut self, _active: bool) {}
    fn set_program_status(&mut self, _status: &TerminalProgramStatus) {}
}
