//! WP09 的提问工具输入、结果和会话生命周期契约。

use crate::common;

use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kiana_agent_core::types::{AgentToolError, AgentToolResult};
use kiana_ai::types::UserContentBlock;
use kiana_config::settings::schema::Settings;
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_ext_api::ui::{
    AskUserPromptAnswer, AskUserRequest, AutocompleteProviderFactory, CustomFactory, CustomOptions,
    EditorFactory, ExtensionUIDialogOptions, ExtensionUiContext, ExtensionWidgetOptions,
    FooterFactory, HeaderFactory, NotifyKind, TerminalInputHandler, ThemeInfo, ThemeOrName,
    ThemeResult, WidgetContent, WorkingIndicatorOptions,
};
use kiana_session::agent_session::{AgentSession, ExtensionBindings, SessionPlanState};
use kiana_tui::theme::theme::Theme;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

type ToolResult = Result<AgentToolResult<Value>, AgentToolError>;

struct PendingQuestion {
    request: AskUserRequest,
    opts: ExtensionUIDialogOptions,
    reply: oneshot::Sender<Result<Vec<AskUserPromptAnswer>, String>>,
}

struct TestUi(mpsc::UnboundedSender<PendingQuestion>);

macro_rules! unused_methods {
    ($(fn $name:ident(&self $(, $arg:ident: $type:ty)*) $(-> $result:ty)?;)*) => {
        $(fn $name(&self $(, $arg: $type)*) $(-> $result)? {
            unreachable!(concat!("unexpected UI call to ", stringify!($name)))
        })*
    };
}

impl ExtensionUiContext for TestUi {
    fn ask_user(
        &self,
        request: AskUserRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<Vec<AskUserPromptAnswer>, String>> {
        let (reply, response) = oneshot::channel();
        self.0
            .send(PendingQuestion {
                request,
                opts: opts.unwrap(),
                reply,
            })
            .unwrap();
        Box::pin(async { response.await.unwrap() })
    }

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
        fn set_footer(&self, _factory: Option<FooterFactory>);
        fn set_header(&self, _factory: Option<HeaderFactory>);
        fn set_title(&self, _title: &str);
        fn custom(&self, _factory: CustomFactory, _opts: Option<CustomOptions>) -> LocalBoxFuture<'_, Box<dyn Any + Send>>;
        fn paste_to_editor(&self, _text: &str);
        fn set_editor_text(&self, _text: &str);
        fn get_editor_text(&self) -> String;
        fn editor(&self, _title: &str, _prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>>;
        fn add_autocomplete_provider(&self, _factory: AutocompleteProviderFactory);
        fn set_editor_component(&self, _factory: Option<EditorFactory>);
        fn get_editor_component(&self) -> Option<EditorFactory>;
        fn theme(&self) -> Arc<Theme>;
        fn get_all_themes(&self) -> Vec<ThemeInfo>;
        fn get_theme(&self, _name: &str) -> Option<Theme>;
        fn set_theme(&self, _theme: ThemeOrName) -> ThemeResult;
        fn get_tools_expanded(&self) -> bool;
        fn set_tools_expanded(&self, _expanded: bool);
    }
}

async fn bind_ui(session: &AgentSession) -> mpsc::UnboundedReceiver<PendingQuestion> {
    let (tx, rx) = mpsc::unbounded_channel();
    session
        .bind_extensions(ExtensionBindings {
            ui_context: Some(Arc::new(TestUi(tx))),
            ..Default::default()
        })
        .await;
    rx
}

async fn received(rx: &mut mpsc::UnboundedReceiver<PendingQuestion>) -> PendingQuestion {
    tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("tool should reach the UI")
        .unwrap()
}

fn question(question: &str, header: &str, labels: &[&str]) -> Value {
    let options: Vec<_> = labels.iter().map(|label| json!({"label":label})).collect();
    json!({"question": question, "header": header, "options": options})
}

fn multi_question() -> Value {
    let mut question = question("Q2", "H2", &["X", "Y"]);
    question["multiSelect"] = json!(true);
    question
}

fn arguments(questions: Vec<Value>) -> Value {
    json!({"questions": questions})
}

fn single_request() -> Value {
    arguments(vec![question("Q1", "H1", &["A", "B"])])
}

fn selected(indices: &[usize], other: Option<&str>) -> AskUserPromptAnswer {
    AskUserPromptAnswer {
        selected_indices: indices.to_vec(),
        other: other.map(str::to_string),
    }
}

async fn execute(
    tool: &ToolDefinition,
    arguments: Value,
    signal: Option<&CancellationToken>,
) -> ToolResult {
    tool.execute
        .execute(
            "ask-question",
            arguments,
            signal,
            None,
            kiana_tools::definition::missing_tool_context(),
        )
        .await
}

fn start(
    tool: &ToolDefinition,
    arguments: Value,
    signal: Option<CancellationToken>,
) -> JoinHandle<ToolResult> {
    let tool = tool.clone();
    tokio::task::spawn_local(async move { execute(&tool, arguments, signal.as_ref()).await })
}

async fn finished(pending: JoinHandle<ToolResult>) -> ToolResult {
    tokio::time::timeout(Duration::from_secs(2), pending)
        .await
        .expect("ask-user tool should finish")
        .unwrap()
}

fn text(result: &AgentToolResult<Value>) -> &str {
    let [UserContentBlock::Text(content)] = &result.content[..] else {
        panic!("expected one text result");
    };
    &content.text
}

#[tokio::test]
async fn ask_user_question_schema_validation() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let tool = harness.session.ask_user_tool_definition();
        assert_eq!(tool.name, "AskUserQuestion");

        let matrix = [
            (vec![], Some("questions must contain 1-4 items")),
            (
                (0..5)
                    .map(|index| question(&format!("Q{index}"), "H", &["A", "B"]))
                    .collect(),
                Some("questions must contain 1-4 items"),
            ),
            (
                vec![question("", "H", &["A", "B"])],
                Some("question must not be empty"),
            ),
            (
                vec![question("Q", &"😀".repeat(13), &["A", "B"])],
                Some("header must be 12 characters or fewer"),
            ),
            (
                vec![question("Q", "H", &["A"])],
                Some("options must contain 2-4 items"),
            ),
            (
                vec![question("Q", "H", &["A", "B", "C", "D", "E"])],
                Some("options must contain 2-4 items"),
            ),
            (
                vec![question("Q", "H", &["A", ""])],
                Some("option label must not be empty"),
            ),
            (
                vec![
                    question("Q", "H1", &["A", "B"]),
                    question("Q", "H2", &["X", "Y"]),
                ],
                Some("duplicate question"),
            ),
            (
                vec![question("Q", "H", &["A", "oThEr"])],
                Some("\"Other\" is added by the UI and must not be an option"),
            ),
            (
                vec![
                    question("Q", &"😀".repeat(12), &["A", "B"]),
                    multi_question(),
                ],
                None,
            ),
        ];

        for (questions, error) in matrix {
            match error {
                Some(error) => {
                    assert_eq!(
                        execute(&tool, arguments(questions), None)
                            .await
                            .unwrap_err()
                            .message,
                        error
                    );
                    assert!(matches!(
                        calls.try_recv(),
                        Err(mpsc::error::TryRecvError::Empty)
                    ));
                }
                None => {
                    let call = start(&tool, arguments(questions), None);
                    let pending = received(&mut calls).await;
                    assert!(!call.is_finished());
                    assert!(!pending.request.questions[0].multi_select);
                    assert_eq!(pending.request.questions[0].header, "😀".repeat(12));
                    assert!(pending.request.questions[1].multi_select);
                    assert_eq!(pending.request.questions[1].options.len(), 2);
                    pending
                        .reply
                        .send(Ok(vec![selected(&[0], None), selected(&[1], None)]))
                        .unwrap();
                    assert!(finished(call).await.is_ok());
                }
            }
        }
    })
    .await;
}

#[tokio::test]
async fn ask_user_answer_json_is_byte_stable_and_fail_closed() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let tool = harness.session.ask_user_tool_definition();
        let plan = SessionPlanState {
            plan_mode: true,
            content: Some("Existing plan".to_string()),
            ..Default::default()
        };
        harness.session.set_plan_state(plan.clone());
        let entries = harness.session.session_manager().get_entries().len();

        let call = start(&tool, single_request(), None);
        let pending = received(&mut calls).await;
        assert!(!call.is_finished());
        pending.reply.send(Err("User declined to answer questions".to_string())).unwrap();
        assert_eq!(finished(call).await.unwrap_err().message, "User declined to answer questions");
        assert_eq!(harness.session.session_manager().get_entries().len(), entries);

        let call = start(&tool, arguments(vec![question("Q1", "H1", &["A", "B"]), multi_question()]), None);
        let pending = received(&mut calls).await;
        assert!(!call.is_finished());
        pending.reply.send(Ok(vec![selected(&[1], None), selected(&[1, 0], Some("自定义"))])).unwrap();
        assert_eq!(
            text(&finished(call).await.unwrap()),
            r#"{"answers":[{"header":"H1","other":null,"question":"Q1","selected":["B"]},{"header":"H2","other":"自定义","question":"Q2","selected":["X","Y"]}],"cancelled":false}"#
        );

        let call = start(&tool, single_request(), None);
        received(&mut calls)
            .await
            .reply
            .send(Ok(vec![selected(&[], Some("自定义"))]))
            .unwrap();
        assert_eq!(
            text(&finished(call).await.unwrap()),
            r#"{"answers":[{"header":"H1","other":"自定义","question":"Q1","selected":[]}],"cancelled":false}"#
        );

        let malformed = start(&tool, single_request(), None);
        received(&mut calls)
            .await
            .reply
            .send(Ok(vec![selected(&[2], None)]))
            .unwrap();
        assert_eq!(
            finished(malformed).await.unwrap_err().message,
            "The interactive UI returned invalid question answers"
        );
        assert_eq!(harness.session.plan_state(), plan);
        assert_eq!(harness.session.session_manager().get_entries().len(), entries);
    })
    .await;
}

#[tokio::test]
async fn ask_user_answer_times_out_using_approval_ttl() {
    common::run(async {
        let settings =
            Settings::deserialize(json!({"planning": {"approval": {"ttlSeconds": 60}}})).unwrap();
        let harness = common::create_harness(common::HarnessOptions {
            settings: Some(settings),
            ..Default::default()
        })
        .await;
        let mut calls = bind_ui(&harness.session).await;
        let configured = harness.session.ask_user_tool_definition();
        let call = start(&configured, single_request(), None);
        let pending = received(&mut calls).await;
        assert_eq!(pending.opts.timeout, Some(60_000.0));
        pending.reply.send(Ok(vec![selected(&[0], None)])).unwrap();
        assert!(finished(call).await.is_ok());

        let tool = harness
            .session
            .test_ask_user_tool_definition_with_ttl(Duration::from_secs(1));
        let begin = Instant::now();
        let call = start(&tool, single_request(), None);
        let mut pending = received(&mut calls).await;
        assert_eq!(pending.opts.timeout, Some(1000.0));
        assert_eq!(
            finished(call).await.unwrap_err().message,
            "User declined to answer questions"
        );
        assert!((Duration::from_millis(900)..Duration::from_secs(2)).contains(&begin.elapsed()));
        tokio::time::timeout(Duration::from_secs(1), pending.reply.closed())
            .await
            .expect("the timed-out UI future should be dropped");
    })
    .await;
}

#[tokio::test]
async fn ask_user_answer_observes_cancellation_without_ui_cooperation() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let tool = harness.session.ask_user_tool_definition();
        let signal = CancellationToken::new();
        let call = start(&tool, single_request(), Some(signal.clone()));
        let mut pending = received(&mut calls).await;

        signal.cancel();
        assert!(pending.opts.signal.unwrap().is_cancelled());
        assert_eq!(
            finished(call).await.unwrap_err().message,
            "User declined to answer questions"
        );
        tokio::time::timeout(Duration::from_secs(1), pending.reply.closed())
            .await
            .expect("the cancelled UI future should be dropped");

        assert_eq!(
            execute(&tool, single_request(), Some(&signal))
                .await
                .unwrap_err()
                .message,
            "User declined to answer questions"
        );
        assert!(matches!(
            calls.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    })
    .await;
}

#[tokio::test]
async fn ask_user_question_fails_closed_headless_and_after_core_drop() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let tool = harness.session.ask_user_tool_definition();
        assert_eq!(
            execute(&tool, single_request(), None)
                .await
                .unwrap_err()
                .message,
            "AskUserQuestion requires an interactive UI"
        );
        drop(harness);
        assert_eq!(
            execute(&tool, single_request(), None)
                .await
                .unwrap_err()
                .message,
            "the session is not running; cannot ask the user"
        );
    })
    .await;
}

#[tokio::test]
async fn a_late_answer_after_a_scope_change_cannot_authorize_the_new_turn() {
    common::run(async {
        let h = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&h.session).await;
        let tool = h.session.ask_user_tool_definition();
        let call = start(&tool, single_request(), None);
        let pending = received(&mut calls).await;
        h.session.set_work_legacy(true);
        pending.reply.send(Ok(vec![selected(&[0], None)])).unwrap();
        assert_eq!(
            finished(call).await.unwrap_err().message,
            "User declined to answer questions"
        );
        h.cleanup();
    })
    .await;
}
