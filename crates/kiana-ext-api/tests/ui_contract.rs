//! `ExtensionUiContext` / `ReadonlyFooterDataProvider` / `ReplacedSessionContextApi` 的契约。
//!
//! UI 上下文用完整 mock 证明对象安全与 28 个成员（27 个方法 + 只读 `theme`）：漏实现任一成员
//! 都无法编译，方法集合因此被编译器钉住。`ReplacedSessionContextApi` 的完整 mock 需要实现
//! 其父 trait 的全部 25 个上下文方法（依赖会话管理器/模型注册表等运行时对象），因此这里改用
//! trait 方法指针证明对象安全与两个 `LocalBoxFuture` 方法的签名。

#![cfg(feature = "tui")]

use std::any::Any;
use std::collections::VecDeque;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;

use indexmap::IndexMap;
use kiana_config::keybindings::KeybindingsManager;
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::ReplacedSessionContextApi;
use kiana_ext_api::ui::{
    AskUserPromptAnswer, AskUserRequest, AutocompleteProviderFactory, CustomDoneFn, CustomFactory,
    CustomOptions, EditorFactory, ExtensionUIDialogOptions, ExtensionUiContext,
    ExtensionWidgetOptions, FooterFactory, HeaderFactory, NotifyKind, PermissionCardChoice,
    PermissionCardRequest, PermissionScopeKind, PlanApprovalChoice, PlanApprovalRequest,
    ReadonlyFooterDataProvider, TerminalInputHandler, TerminalInputResult, ThemeInfo, ThemeOrName,
    ThemeResult, WidgetContent, WidgetPlacement, WorkingIndicatorOptions,
};
use kiana_tui::theme::theme::{Theme, get_theme_by_name};
use serde_json::json;
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// ExtensionUiContext 的完整 mock
// ---------------------------------------------------------------------------

/// `(key, 内容种类, placement)`：setWigdget 的记录项。
type RecordedWidget = (String, Option<&'static str>, Option<WidgetPlacement>);
type RecordedSelect = (String, Vec<String>, Option<ExtensionUIDialogOptions>);

struct MockUi {
    theme: Arc<Theme>,
    editor_text: Mutex<String>,
    statuses: Mutex<IndexMap<String, String>>,
    tools_expanded: AtomicBool,
    notifications: Mutex<Vec<(String, Option<NotifyKind>)>>,
    widgets: Mutex<Vec<RecordedWidget>>,
    title: Mutex<Option<String>>,
    terminal_handler: Mutex<Option<TerminalInputHandler>>,
    autocomplete_count: AtomicUsize,
    editor_component: Mutex<Option<EditorFactory>>,
    select_requests: Mutex<Vec<RecordedSelect>>,
    select_answers: Mutex<VecDeque<String>>,
    input_options: Mutex<Vec<Option<ExtensionUIDialogOptions>>>,
    wait_for_answer: AtomicBool,
    prompt_backend: Option<Arc<dyn ExtensionUiContext>>,
}

impl MockUi {
    fn new() -> Self {
        Self {
            theme: get_theme_by_name("system").expect("内置 system 主题必须可构造"),
            editor_text: Mutex::new(String::new()),
            statuses: Mutex::new(IndexMap::new()),
            tools_expanded: AtomicBool::new(false),
            notifications: Mutex::new(Vec::new()),
            widgets: Mutex::new(Vec::new()),
            title: Mutex::new(None),
            terminal_handler: Mutex::new(None),
            autocomplete_count: AtomicUsize::new(0),
            editor_component: Mutex::new(None),
            select_requests: Mutex::new(Vec::new()),
            select_answers: Mutex::new(VecDeque::new()),
            input_options: Mutex::new(Vec::new()),
            wait_for_answer: AtomicBool::new(false),
            prompt_backend: None,
        }
    }
}

fn panic_custom_factory(
    _tui: Arc<kiana_tui::tui::ExtensionTui>,
    _theme: &Theme,
    _keybindings: Arc<KeybindingsManager>,
    _done: CustomDoneFn,
) -> LocalBoxFuture<'static, Box<dyn kiana_tui::tui::Component>> {
    panic!("测试不调用自定义组件工厂")
}

macro_rules! mock_ui_methods {
    () => {
        fn select(
            &self,
            title: &str,
            options: &[String],
            opts: Option<ExtensionUIDialogOptions>,
        ) -> LocalBoxFuture<'_, Option<String>> {
            self.select_requests
                .lock()
                .unwrap()
                .push((title.to_string(), options.to_vec(), opts));
            if let Some(answer) = self.select_answers.lock().unwrap().pop_front() {
                return Box::pin(async move { Some(answer) });
            }
            if self.wait_for_answer.load(Ordering::SeqCst) {
                return Box::pin(std::future::pending());
            }
            let answer = format!(
                "{title}|{}|{}",
                options.len(),
                options.first().cloned().unwrap_or_default()
            );
            Box::pin(async move { Some(answer) })
        }

        fn confirm(
            &self,
            _title: &str,
            _message: &str,
            _opts: Option<ExtensionUIDialogOptions>,
        ) -> LocalBoxFuture<'_, bool> {
            Box::pin(async { true })
        }

        fn input(
            &self,
            title: &str,
            placeholder: Option<&str>,
            opts: Option<ExtensionUIDialogOptions>,
        ) -> LocalBoxFuture<'_, Option<String>> {
            self.input_options.lock().unwrap().push(opts);
            if self.wait_for_answer.load(Ordering::SeqCst) {
                return Box::pin(std::future::pending());
            }
            let answer = format!("{title}|{}", placeholder.unwrap_or("<none>"));
            Box::pin(async move { Some(answer) })
        }

        fn notify(&self, message: &str, kind: Option<NotifyKind>) {
            self.notifications
                .lock()
                .unwrap()
                .push((message.to_string(), kind));
        }

        fn on_terminal_input(&self, handler: TerminalInputHandler) -> Unsubscribe {
            *self.terminal_handler.lock().unwrap() = Some(handler);
            Box::new(|| {})
        }

        fn set_status(&self, key: &str, text: Option<&str>) {
            let mut statuses = self.statuses.lock().unwrap();
            match text {
                Some(text) => {
                    statuses.insert(key.to_string(), text.to_string());
                }
                None => {
                    statuses.shift_remove(key);
                }
            }
        }

        fn set_working_message(&self, _message: Option<&str>) {}

        fn set_working_visible(&self, _visible: bool) {}

        fn set_working_indicator(&self, _options: Option<WorkingIndicatorOptions>) {}

        fn set_hidden_thinking_label(&self, _label: Option<&str>) {}

        fn set_widget(
            &self,
            key: &str,
            content: Option<WidgetContent>,
            options: Option<ExtensionWidgetOptions>,
        ) {
            let kind = match &content {
                None => None,
                Some(WidgetContent::Lines(_)) => Some("lines"),
                Some(WidgetContent::Component(_)) => Some("component"),
            };
            let placement = options.and_then(|options| options.placement);
            self.widgets
                .lock()
                .unwrap()
                .push((key.to_string(), kind, placement));
        }

        fn set_footer(&self, _factory: Option<FooterFactory>) {}

        fn set_header(&self, _factory: Option<HeaderFactory>) {}

        fn set_title(&self, title: &str) {
            *self.title.lock().unwrap() = Some(title.to_string());
        }

        fn custom(
            &self,
            _factory: CustomFactory,
            _options: Option<CustomOptions>,
        ) -> LocalBoxFuture<'_, Box<dyn Any + Send>> {
            Box::pin(async { Box::new(7u32) as Box<dyn Any + Send> })
        }

        fn paste_to_editor(&self, text: &str) {
            self.editor_text.lock().unwrap().push_str(text);
        }

        fn set_editor_text(&self, text: &str) {
            *self.editor_text.lock().unwrap() = text.to_string();
        }

        fn get_editor_text(&self) -> String {
            self.editor_text.lock().unwrap().clone()
        }

        fn editor(&self, title: &str, prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>> {
            let answer = format!("{title}|{}", prefill.unwrap_or(""));
            Box::pin(async move { Some(answer) })
        }

        fn add_autocomplete_provider(&self, _factory: AutocompleteProviderFactory) {
            self.autocomplete_count.fetch_add(1, Ordering::SeqCst);
        }

        fn set_editor_component(&self, factory: Option<EditorFactory>) {
            *self.editor_component.lock().unwrap() = factory;
        }

        fn get_editor_component(&self) -> Option<EditorFactory> {
            self.editor_component.lock().unwrap().clone()
        }

        fn theme(&self) -> Arc<Theme> {
            Arc::clone(&self.theme)
        }

        fn get_all_themes(&self) -> Vec<ThemeInfo> {
            vec![ThemeInfo {
                name: "system".to_string(),
                path: None,
            }]
        }

        fn get_theme(&self, name: &str) -> Option<Theme> {
            get_theme_by_name(name).and_then(|theme| Arc::try_unwrap(theme).ok())
        }

        fn set_theme(&self, theme: ThemeOrName) -> ThemeResult {
            match theme {
                ThemeOrName::Name(name) if name == "system" => ThemeResult {
                    success: true,
                    error: None,
                },
                ThemeOrName::Name(name) => ThemeResult {
                    success: false,
                    error: Some(format!("Theme not found: {name}")),
                },
                ThemeOrName::Theme(_) => ThemeResult {
                    success: true,
                    error: None,
                },
            }
        }

        fn get_tools_expanded(&self) -> bool {
            self.tools_expanded.load(Ordering::SeqCst)
        }

        fn set_tools_expanded(&self, expanded: bool) {
            self.tools_expanded.store(expanded, Ordering::SeqCst);
        }
    };
}

impl ExtensionUiContext for MockUi {
    mock_ui_methods!();

    fn dialog_delegate(&self) -> Option<&dyn ExtensionUiContext> {
        self.prompt_backend.as_deref()
    }
}

struct PromptBackend(MockUi);

impl Deref for PromptBackend {
    type Target = MockUi;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ExtensionUiContext for PromptBackend {
    mock_ui_methods!();

    fn plan_approval(
        &self,
        request: PlanApprovalRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<PlanApprovalChoice, String>> {
        assert!(request.strict);
        assert_eq!(opts.unwrap().timeout, Some(1000.0));
        Box::pin(async move { Ok(request.default_choice) })
    }

    fn ask_user(
        &self,
        request: AskUserRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<Vec<AskUserPromptAnswer>, String>> {
        assert_eq!(request.questions[0].question, "Proceed?");
        assert_eq!(opts.unwrap().timeout, Some(1000.0));
        Box::pin(async move {
            Ok(vec![AskUserPromptAnswer {
                selected_indices: vec![0],
                other: None,
            }])
        })
    }

    fn permission_card(
        &self,
        request: PermissionCardRequest,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        assert!(request.dangerous);
        assert_eq!(request.tool_name, "write");
        Box::pin(async {
            Some(PermissionCardChoice::AllowAlways(
                PermissionScopeKind::Session,
            ))
        })
    }

    fn permission_card_with_options(
        &self,
        request: PermissionCardRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        assert_eq!(opts.unwrap().timeout, Some(1000.0));
        self.permission_card(request)
    }
}

#[tokio::test]
async fn extension_ui_context_is_object_safe_with_all_members() {
    let mock = Arc::new(MockUi::new());
    let ui: Arc<dyn ExtensionUiContext> = mock.clone();

    assert_eq!(
        ui.select("pick", &["a".to_string(), "b".to_string()], None)
            .await
            .as_deref(),
        Some("pick|2|a")
    );
    assert!(ui.confirm("ok?", "really", None).await);
    assert_eq!(
        ui.input("name", Some("hint"), None).await.as_deref(),
        Some("name|hint")
    );
    assert_eq!(
        ui.input("name", None, None).await.as_deref(),
        Some("name|<none>")
    );

    ui.notify("hello", Some(NotifyKind::Warning));
    ui.notify("quiet", None);

    let handler: TerminalInputHandler = Arc::new(|data: &str| {
        Some(TerminalInputResult {
            consume: Some(true),
            data: Some(format!("{data}!")),
        })
    });
    let unsubscribe = ui.on_terminal_input(handler);
    let stored = mock
        .terminal_handler
        .lock()
        .unwrap()
        .clone()
        .expect("handler 必须被保存");
    let result = stored("x").expect("handler 必须返回结果");
    assert_eq!(result.consume, Some(true));
    assert_eq!(result.data.as_deref(), Some("x!"));
    unsubscribe();

    ui.set_status("k", Some("v"));
    ui.set_status("k", None);
    ui.set_working_message(Some("busy"));
    ui.set_working_message(None);
    ui.set_working_visible(true);
    ui.set_working_indicator(Some(WorkingIndicatorOptions {
        frames: Some(Vec::new()),
        interval_ms: Some(80.0),
    }));
    ui.set_hidden_thinking_label(Some("hidden"));

    ui.set_widget(
        "w1",
        Some(WidgetContent::Lines(vec!["line".to_string()])),
        Some(ExtensionWidgetOptions {
            placement: Some(WidgetPlacement::BelowEditor),
        }),
    );
    ui.set_widget("w2", None, None);
    ui.set_footer(None);
    ui.set_header(None);
    ui.set_title("kiana");

    let custom = ui
        .custom(
            Arc::new(panic_custom_factory) as CustomFactory,
            Some(CustomOptions {
                overlay: Some(false),
                overlay_options: None,
                on_handle: None,
            }),
        )
        .await;
    assert_eq!(custom.downcast_ref::<u32>(), Some(&7));

    ui.paste_to_editor("ab");
    ui.set_editor_text("cd");
    assert_eq!(ui.get_editor_text(), "cd");
    ui.paste_to_editor("ef");
    assert_eq!(ui.get_editor_text(), "cdef");
    assert_eq!(
        ui.editor("body", Some("prefill")).await.as_deref(),
        Some("body|prefill")
    );

    ui.add_autocomplete_provider(Arc::new(|current| current));
    assert_eq!(mock.autocomplete_count.load(Ordering::SeqCst), 1);

    ui.set_editor_component(None);
    assert!(ui.get_editor_component().is_none());

    // 只读 theme 属性返回实现方持有的主题实例。
    assert_eq!(ui.theme().name(), Some("system"));

    let themes = ui.get_all_themes();
    assert_eq!(themes.len(), 1);
    assert_eq!(themes[0].name, "system");
    assert!(themes[0].path.is_none());
    let theme = ui.get_theme("system").expect("system 主题存在");
    assert_eq!(theme.name(), Some("system"));
    assert!(ui.get_theme("definitely-missing").is_none());

    assert!(!ui.get_tools_expanded());
    ui.set_tools_expanded(true);
    assert!(ui.get_tools_expanded());

    // 上面逐个调用了 27 个方法与只读 `theme`：28 个成员齐全。
    let widgets = mock.widgets.lock().unwrap().clone();
    assert_eq!(widgets.len(), 2);
    assert_eq!(widgets[0].1, Some("lines"));
    assert_eq!(widgets[0].2, Some(WidgetPlacement::BelowEditor));
    assert_eq!(widgets[1].1, None);
}

/// 默认审批卡必须在用户选择之前展示工具名与命令/路径。
#[tokio::test]
async fn default_permission_card_shows_tool_and_target_before_approval() {
    let mock = MockUi::new();
    mock.select_answers
        .lock()
        .unwrap()
        .push_back("Reject".into());

    let choice = mock
        .permission_card(PermissionCardRequest {
            tool_name: "bash".to_string(),
            builtin: true,
            args: json!({"command": "rm -rf /tmp/important"}),
            cwd: "/workspace".to_string(),
            decision_reason: "default mode asks before execute actions".to_string(),
            always_scopes: vec![PermissionScopeKind::Session],
            dangerous: false,
            read_directory: None,
            read_mentioned: false,
        })
        .await;
    assert!(matches!(choice, Some(PermissionCardChoice::Reject { .. })));

    {
        let requests = mock.select_requests.lock().unwrap();
        let (title, options, _) = requests.first().expect("permission card must select");
        assert!(
            title.contains("bash") && title.contains("rm -rf /tmp/important"),
            "title must show the tool and command: {title}"
        );
        assert!(
            title.contains("default mode asks"),
            "title must keep the decision reason: {title}"
        );
        assert_eq!(options.first().unwrap(), "Allow once");
        assert!(options.iter().any(|option| option == "Reject"));
    }

    // 文件写入：标题展示目标路径；没有可持久化作用域时不展示 Always allow。
    mock.select_requests.lock().unwrap().clear();
    let choice = mock
        .permission_card(PermissionCardRequest {
            tool_name: "write".to_string(),
            builtin: true,
            args: json!({"path": "/workspace/src/lib.rs"}),
            cwd: "/workspace".to_string(),
            decision_reason: "write targets a protected subdirectory (.git/.kiana)".to_string(),
            always_scopes: Vec::new(),
            dangerous: false,
            read_directory: None,
            read_mentioned: false,
        })
        .await;
    assert!(matches!(choice, Some(PermissionCardChoice::Reject { .. })));
    let requests = mock.select_requests.lock().unwrap();
    let (title, options, _) = requests.first().expect("permission card must select");
    assert!(
        title.contains("/workspace/src/lib.rs"),
        "title must show the path: {title}"
    );
    assert!(
        !options.iter().any(|option| option == "Always allow"),
        "safety checks must not offer Always allow: {options:?}"
    );
}

fn dangerous_write_request() -> PermissionCardRequest {
    PermissionCardRequest {
        tool_name: "write".into(),
        builtin: true,
        args: json!({"path": "/workspace/report.md"}),
        cwd: "/workspace".into(),
        decision_reason: "Write requires confirmation".into(),
        always_scopes: vec![PermissionScopeKind::Session],
        dangerous: true,
        read_directory: None,
        read_mentioned: false,
    }
}

#[tokio::test]
async fn dangerous_permission_card_focuses_reject_before_any_allow_choice() {
    let ui = MockUi::new();
    ui.select_answers.lock().unwrap().push_back("Reject".into());
    let result = ui.permission_card(dangerous_write_request()).await;
    assert!(matches!(result, Some(PermissionCardChoice::Reject { .. })));
    let requests = ui.select_requests.lock().unwrap();
    assert_eq!(requests[0].1, ["Reject", "Allow once", "Always allow"]);
}

#[tokio::test]
async fn permission_card_cancelled_before_display_rejects_without_opening_dialog() {
    let ui = MockUi::new();
    let signal = CancellationToken::new();
    signal.cancel();
    let result = ui
        .permission_card_with_options(
            dangerous_write_request(),
            Some(ExtensionUIDialogOptions {
                signal: Some(signal),
                timeout: None,
            }),
        )
        .await;
    assert!(matches!(result, Some(PermissionCardChoice::Reject { .. })));
    assert!(ui.select_requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn permission_card_cancels_at_each_dialog_stage() {
    for initial_answer in [None, Some("Always allow"), Some("Reject")] {
        let ui = MockUi::new();
        ui.select_answers
            .lock()
            .unwrap()
            .extend(initial_answer.map(str::to_owned));
        ui.wait_for_answer.store(true, Ordering::SeqCst);
        let signal = CancellationToken::new();
        let mut result = ui.permission_card_with_options(
            dangerous_write_request(),
            Some(ExtensionUIDialogOptions {
                signal: Some(signal.clone()),
                timeout: Some(5000.0),
            }),
        );
        assert!(
            std::future::poll_fn(|cx| Poll::Ready(result.as_mut().poll(cx).is_pending())).await
        );
        let select_requests = ui.select_requests.lock().unwrap();
        let input_options = ui.input_options.lock().unwrap();
        let options = match initial_answer {
            Some("Always allow") => &select_requests[1].2,
            Some("Reject") => &input_options[0],
            _ => &select_requests[0].2,
        }
        .as_ref()
        .unwrap();
        assert_eq!(options.timeout, Some(5000.0));
        let dialog_signal = options.signal.clone().unwrap();
        assert!(!dialog_signal.is_cancelled());
        drop(input_options);
        drop(select_requests);
        signal.cancel();
        assert!(matches!(
            result.await,
            Some(PermissionCardChoice::Reject { .. })
        ));
        assert!(dialog_signal.is_cancelled());
    }
}

#[tokio::test]
async fn permission_card_timeout_rejects_and_signals_the_dialog_to_close() {
    let ui = MockUi::new();
    ui.wait_for_answer.store(true, Ordering::SeqCst);
    let signal = CancellationToken::new();
    let result = ui
        .permission_card_with_options(
            dangerous_write_request(),
            Some(ExtensionUIDialogOptions {
                signal: Some(signal.clone()),
                timeout: Some(10.0),
            }),
        )
        .await;
    assert!(matches!(result, Some(PermissionCardChoice::Reject { .. })));
    let select_requests = ui.select_requests.lock().unwrap();
    let options = select_requests[0].2.as_ref().unwrap();
    assert!(options.signal.as_ref().unwrap().is_cancelled());
    assert!(!signal.is_cancelled());
}

#[tokio::test]
async fn prompt_decorator_forwards_approval_and_question_dialogs() {
    let ui = MockUi {
        prompt_backend: Some(Arc::new(PromptBackend(MockUi::new()))),
        ..MockUi::new()
    };
    let wrapped: &dyn ExtensionUiContext = &ui;
    let opts = Some(ExtensionUIDialogOptions {
        timeout: Some(1000.0),
        ..Default::default()
    });
    let plan = PlanApprovalRequest {
        strict: true,
        default_choice: PlanApprovalChoice::KeepPlanning,
    };
    assert_eq!(
        wrapped.plan_approval(plan, opts.clone()).await.unwrap(),
        plan.default_choice
    );
    let question = serde_json::from_value(json!({
        "questions": [{"question": "Proceed?", "header": "Action", "options": [{"label": "Yes"}]}]
    }))
    .unwrap();
    assert_eq!(
        wrapped.ask_user(question, opts.clone()).await.unwrap()[0].selected_indices,
        [0]
    );
    let choice = Some(PermissionCardChoice::AllowAlways(
        PermissionScopeKind::Session,
    ));
    assert_eq!(
        wrapped.permission_card(dangerous_write_request()).await,
        choice
    );
    assert_eq!(
        wrapped
            .permission_card_with_options(dangerous_write_request(), opts)
            .await,
        choice
    );
    for origin in [None, Some("live".to_owned())] {
        assert_eq!(
            wrapped
                .permission_card_with_edit_preview(dangerous_write_request(), origin)
                .await,
            choice
        );
    }
    assert!(ui.select_requests.lock().unwrap().is_empty());
}

#[test]
fn set_theme_and_theme_result_shapes() {
    let ui = MockUi::new();

    let system = ui.set_theme(ThemeOrName::Name("system".into()));
    assert_eq!(
        system,
        ThemeResult {
            success: true,
            error: None
        }
    );
    assert!(system.success);
    assert!(system.error.is_none());

    let missing = ui.set_theme(ThemeOrName::Name("missing".into()));
    assert!(!missing.success);
    assert_eq!(missing.error.as_deref(), Some("Theme not found: missing"));

    let theme = ui.get_theme("system").expect("system 主题存在");
    let direct = ui.set_theme(ThemeOrName::Theme(theme));
    assert_eq!(
        direct,
        ThemeResult {
            success: true,
            error: None
        }
    );

    // 无 UI 时的默认结果（逐字；行为实现在 kiana-extensions）。
    let no_ui = ThemeResult {
        success: false,
        error: Some("UI not available".to_string()),
    };
    assert!(!no_ui.success);
    assert_eq!(no_ui.error.as_deref(), Some("UI not available"));
    assert_eq!(
        format!("{no_ui:?}"),
        r#"ThemeResult { success: false, error: Some("UI not available") }"#
    );
}

#[test]
fn theme_info_and_theme_or_name_debug() {
    let info = ThemeInfo {
        name: "dark".into(),
        path: Some("/themes/dark.json".into()),
    };
    assert_eq!(info.name, "dark");
    assert_eq!(info.path.as_deref(), Some("/themes/dark.json"));
    assert!(format!("{info:?}").contains("dark"));

    let by_name = ThemeOrName::Name("dark".into());
    assert_eq!(format!("{by_name:?}"), r#"Name("dark")"#);
    let owned = match Arc::try_unwrap(get_theme_by_name("system").expect("system 主题存在")) {
        Ok(theme) => theme,
        Err(_) => panic!("主题 Arc 必须唯一"),
    };
    let by_theme = ThemeOrName::Theme(owned);
    assert!(format!("{by_theme:?}").starts_with("Theme("));
}

// ---------------------------------------------------------------------------
// ReadonlyFooterDataProvider
// ---------------------------------------------------------------------------

struct MockFooter {
    statuses: IndexMap<String, String>,
}

impl ReadonlyFooterDataProvider for MockFooter {
    fn get_git_branch(&self) -> Option<String> {
        // detached HEAD 的字面量是小写 "detached"。
        Some("detached".to_string())
    }

    fn get_extension_statuses(&self) -> IndexMap<String, String> {
        self.statuses.clone()
    }

    fn get_available_provider_count(&self) -> usize {
        3
    }

    fn on_branch_change(&self, callback: Arc<dyn Fn() + Send + Sync>) -> Unsubscribe {
        Box::new(move || callback())
    }
}

#[test]
fn readonly_footer_data_provider_contract() {
    let footer: Arc<dyn ReadonlyFooterDataProvider> = Arc::new(MockFooter {
        statuses: IndexMap::from([("ext".to_string(), "ok".to_string())]),
    });

    assert_eq!(footer.get_git_branch().as_deref(), Some("detached"));
    let mut statuses = footer.get_extension_statuses();
    assert_eq!(statuses.get("ext").map(String::as_str), Some("ok"));
    statuses.clear();
    assert_eq!(footer.get_extension_statuses().len(), 1);
    assert_eq!(footer.get_available_provider_count(), 3);

    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let unsubscribe = footer.on_branch_change(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    unsubscribe();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// ReplacedSessionContextApi
// ---------------------------------------------------------------------------

fn assert_replaced_context_object_safe(_context: &dyn ReplacedSessionContextApi) {}

#[test]
fn replaced_session_context_api_is_object_safe_with_two_async_methods() {
    // 对象安全：可以存在 &dyn ReplacedSessionContextApi（并因此实现父 trait 的方法）。
    let _object_safe: fn(&dyn ReplacedSessionContextApi) = assert_replaced_context_object_safe;

    // 两个异步方法：把它们作为 trait 对象上的方法项取出，确实存在且是对象安全方法
    // （签名由 trait 声明钉住：`LocalBoxFuture<'static, ()>`，与 `SendMessageOptions` /
    // `UserContent + Option<SendUserMessageOptions>` 参数）。
    let send_message = <dyn ReplacedSessionContextApi>::send_message;
    let send_user_message = <dyn ReplacedSessionContextApi>::send_user_message;
    let _ = (send_message, send_user_message);

    // LocalBoxFuture 不是 Send（实现跑在 TUI 单线程上）；这里只检查类型可命名。
    fn accepts_local(_: LocalBoxFuture<'static, ()>) {}
    accepts_local(Box::pin(async {}));
}

#[test]
fn permission_summary_uses_js_key_order_and_number_spelling() {
    let request = PermissionCardRequest {
        tool_name: "custom".into(),
        builtin: false,
        args: json!({"10": 1.0, "2": 2.0}),
        cwd: String::new(),
        decision_reason: String::new(),
        always_scopes: vec![],
        dangerous: false,
        read_directory: None,
        read_mentioned: false,
    };
    assert!(
        request
            .card_title()
            .contains(r#"Arguments: {"2":2,"10":1}"#)
    );
}
