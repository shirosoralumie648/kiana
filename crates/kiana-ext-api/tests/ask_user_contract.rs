//! 提问 API 的默认失败语义与 wire 字段。

#[cfg(feature = "tui")]
use std::any::Any;
use std::future::Future;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::ui::{
    AskUserPromptAnswer, AskUserRequest, ExtensionUIDialogOptions, ExtensionUiContext,
    ExtensionWidgetOptions, NotifyKind, TerminalInputHandler, WidgetContent,
    WorkingIndicatorOptions,
};
#[cfg(feature = "tui")]
use kiana_ext_api::ui::{
    AutocompleteProviderFactory, CustomFactory, CustomOptions, EditorFactory, FooterFactory,
    HeaderFactory, ThemeInfo, ThemeOrName, ThemeResult,
};
#[cfg(feature = "tui")]
use kiana_tui::theme::theme::Theme;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

struct HeadlessUi;

macro_rules! unused_methods {
    ($(fn $name:ident(&self $(, $arg:ident: $type:ty)*) $(-> $result:ty)?;)*) => {
        $(fn $name(&self $(, $arg: $type)*) $(-> $result)? {
            unreachable!(concat!("unexpected UI call to ", stringify!($name)))
        })*
    };
}

impl ExtensionUiContext for HeadlessUi {
    unused_methods! {
        fn select(&self, _title: &str, _options: &[String], _opts: Option<ExtensionUIDialogOptions>) -> LocalBoxFuture<'_, Option<String>>;
        fn confirm(&self, _title: &str, _message: &str, _opts: Option<ExtensionUIDialogOptions>) -> LocalBoxFuture<'_, bool>;
        fn input(&self, _title: &str, _placeholder: Option<&str>, _opts: Option<ExtensionUIDialogOptions>) -> LocalBoxFuture<'_, Option<String>>;
        fn notify(&self, _message: &str, _kind: Option<NotifyKind>);
        fn on_terminal_input(&self, _handler: TerminalInputHandler) -> Unsubscribe;
        fn set_status(&self, _key: &str, _text: Option<&str>);
        fn set_working_message(&self, _message: Option<&str>);
        fn set_working_visible(&self, _visible: bool);
        fn set_working_indicator(&self, _options: Option<WorkingIndicatorOptions>);
        fn set_hidden_thinking_label(&self, _label: Option<&str>);
        fn set_widget(&self, _key: &str, _content: Option<WidgetContent>, _options: Option<ExtensionWidgetOptions>);
        fn set_title(&self, _title: &str);
        fn paste_to_editor(&self, _text: &str);
        fn set_editor_text(&self, _text: &str);
        fn get_editor_text(&self) -> String;
        fn editor(&self, _title: &str, _prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>>;
        fn get_tools_expanded(&self) -> bool;
        fn set_tools_expanded(&self, _expanded: bool);
    }

    #[cfg(feature = "tui")]
    unused_methods! {
        fn set_footer(&self, _factory: Option<FooterFactory>);
        fn set_header(&self, _factory: Option<HeaderFactory>);
        fn custom(&self, _factory: CustomFactory, _opts: Option<CustomOptions>) -> LocalBoxFuture<'_, Box<dyn Any + Send>>;
        fn add_autocomplete_provider(&self, _factory: AutocompleteProviderFactory);
        fn set_editor_component(&self, _factory: Option<EditorFactory>);
        fn get_editor_component(&self) -> Option<EditorFactory>;
        fn theme(&self) -> std::sync::Arc<Theme>;
        fn get_all_themes(&self) -> Vec<ThemeInfo>;
        fn get_theme(&self, _name: &str) -> Option<Theme>;
        fn set_theme(&self, _theme: ThemeOrName) -> ThemeResult;
    }
}

fn request() -> AskUserRequest {
    AskUserRequest::deserialize(
        kiana_json::parse(
            r#"{"questions":[{"question":"Which option?","header":"Choice","options":[{"label":"A"},{"label":"B","description":"Second"}]}]}"#,
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn ask_user_default_fails_closed_on_first_poll() {
    let ui: &dyn ExtensionUiContext = &HeadlessUi;
    let signal = CancellationToken::new();
    let start = Instant::now();
    let mut future = ui.ask_user(
        request(),
        Some(ExtensionUIDialogOptions {
            signal: Some(signal),
            timeout: Some(600_000.0),
        }),
    );
    let mut context = Context::from_waker(Waker::noop());
    assert_eq!(
        Future::poll(future.as_mut(), &mut context),
        Poll::Ready(Err("AskUserQuestion requires an interactive UI".to_string()))
    );
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn ask_user_wire_fields_are_camel_case() {
    let request = request();
    assert!(!request.questions[0].multi_select);
    let value = serde_json::to_value(request).unwrap();
    assert_eq!(value["questions"][0]["multiSelect"], false);
    assert_eq!(value["questions"][0]["options"][1]["description"], "Second");

    let answer = AskUserPromptAnswer {
        selected_indices: vec![1],
        other: None,
    };
    let value = serde_json::to_value(&answer).unwrap();
    assert_eq!(
        kiana_json::stringify(&value),
        r#"{"selectedIndices":[1],"other":null}"#
    );
    assert_eq!(AskUserPromptAnswer::deserialize(value).unwrap(), answer);
}
