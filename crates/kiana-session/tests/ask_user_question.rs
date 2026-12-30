//! WP09 的提问工具输入、结果和会话生命周期契约。

use crate::common;

use std::any::Any;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiana_agent_core::types::{AgentToolError, AgentToolResult};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{AssistantContentBlock, StopReason, UserContentBlock};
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
use kiana_policy::PermissionMode;
use kiana_session::agent_session::{
    AgentSession, ExtensionBindings, PendingQuestionOutcome, PromptOptions, SessionPlanState,
};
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

fn default_question(question_text: &str, header: &str, labels: &[&str], default: &str) -> Value {
    let mut value = question(question_text, header, labels);
    value["default"] = json!(default);
    value
}

fn with_default(mut question: Value, default: Value) -> Value {
    question["default"] = default;
    question
}

fn default_arguments(questions: Vec<Value>) -> Value {
    json!({"questions": questions, "mode": "default"})
}

fn pending_id(value: &Value) -> String {
    value["questionId"]
        .as_str()
        .expect("questionId")
        .to_string()
}

#[tokio::test]
async fn ask_user_default_mode_validates_defaults() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let tool = harness.session.ask_user_tool_definition();

        let invalid = [
            (
                json!({"questions": [question("Q1", "H1", &["A", "B"])], "mode": "default"}),
                "default mode requires a default for every question",
            ),
            (
                default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "C")]),
                "default must be one of the option labels: C",
            ),
            (
                default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "Other")]),
                "\"Other\" is added by the UI and must not be a default",
            ),
            (
                default_arguments(vec![with_default(
                    question("Q1", "H1", &["A", "B"]),
                    json!(["A"]),
                )]),
                "single-select default must be an option label string",
            ),
            (
                default_arguments(vec![with_default(multi_question(), json!("X"))]),
                "multiSelect default must be an array of option labels",
            ),
            (
                default_arguments(vec![with_default(multi_question(), json!([]))]),
                "multiSelect default must select at least one option",
            ),
            (
                default_arguments(vec![with_default(multi_question(), json!(["X", "Y", "Z"]))]),
                "default must be one of the option labels: Z",
            ),
            (
                json!({"questions": [default_question("Q1", "H1", &["A", "B"], "A")], "mode": "blocking"}),
                "default is only allowed in default mode",
            ),
            (
                json!({"questions": [with_default(question("Q1", "H1", &["A", "B"]), json!(null))], "mode": "blocking"}),
                "default is only allowed in default mode",
            ),
            (
                default_arguments(vec![with_default(
                    question("Q1", "H1", &["A", "B"]),
                    json!(null),
                )]),
                "default mode requires a default for every question",
            ),
        ];
        for (arguments, expected) in invalid {
            assert_eq!(
                execute(&tool, arguments, None).await.unwrap_err().message,
                expected
            );
        }
        assert!(harness.session.pending_questions().is_empty());

        let valid = default_arguments(vec![
            default_question("Q1", "H1", &["A", "B"], "B"),
            with_default(multi_question(), json!(["X"])),
        ]);
        let result = execute(&tool, valid, None).await.unwrap();
        let value: Value = serde_json::from_str(text(&result)).unwrap();
        assert_eq!(value["pending"], json!(true));
        assert_eq!(value["usedDefaults"], json!(true));
        assert_eq!(value["cancelled"], json!(false));
        assert!(!pending_id(&value).is_empty());
        assert_eq!(value["answers"][0]["selected"], json!(["B"]));
        assert_eq!(value["answers"][1]["selected"], json!(["X"]));
        let pending = harness.session.pending_questions();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, pending_id(&value));
        assert_eq!(
            pending[0].defaults,
            vec![selected(&[1], None), selected(&[0], None)]
        );
        assert_eq!(pending[0].questions.len(), 2);

        let deduped = default_arguments(vec![with_default(multi_question(), json!(["X", "X"]))]);
        let result = execute(&tool, deduped, None).await.unwrap();
        let value: Value = serde_json::from_str(text(&result)).unwrap();
        assert_eq!(value["answers"][0]["selected"], json!(["X"]));
        assert_eq!(
            harness.session.pending_questions().last().unwrap().defaults,
            vec![selected(&[0], None)]
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_mode_returns_immediately_without_ui() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let tool = harness.session.ask_user_tool_definition();
        let begin = Instant::now();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        assert!(begin.elapsed() < Duration::from_secs(1));
        let value: Value = serde_json::from_str(text(&result)).unwrap();
        assert_eq!(value["pending"], json!(true));
        assert_eq!(value["usedDefaults"], json!(true));
        assert_eq!(harness.session.pending_questions().len(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_mode_continues_after_model_asks() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "用哪个库？",
                "选库",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("没回答前我先按 A 做，已经继续做完了"),
        ]);
        let begin = Instant::now();
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        assert!(
            begin.elapsed() < Duration::from_secs(2),
            "default mode must not wait for the user"
        );
        assert_eq!(harness.session.pending_questions().len(), 1);
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        assert_eq!(pending.request.questions[0].question, "用哪个库？");
        assert_eq!(pending.opts.timeout, None);
        assert!(
            common::get_assistant_texts(&harness)
                .iter()
                .any(|text| text.contains("已经继续做完"))
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_matching_default_removes_record_without_a_new_request() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let tool = harness.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        let value: Value = serde_json::from_str(text(&result)).unwrap();
        let id = pending_id(&value);
        let messages_before = harness.session.messages().len();

        harness.set_responses(vec![common::faux_text_response("不应被请求")]);
        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[0], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::MatchesDefault);
        assert!(harness.session.pending_questions().is_empty());
        assert_eq!(harness.get_pending_response_count(), 1);
        assert!(harness.events_of_type("agent_start").is_empty());
        assert_eq!(harness.session.messages().len(), messages_before);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_different_sends_the_change_and_the_model_acts_on_it() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        let tool = harness.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![
                default_question("用哪个库？", "选库", &["A", "B"], "A"),
                with_default(multi_question(), json!(["X"])),
            ]),
            None,
        )
        .await
        .unwrap();
        let value: Value = serde_json::from_str(text(&result)).unwrap();
        let id = pending_id(&value);
        assert_eq!(value["answers"][0]["selected"], json!(["A"]));
        assert_eq!(value["answers"][1]["selected"], json!(["X"]));

        let seen = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&seen);
        harness.set_responses(vec![
            FauxResponseStep::message_factory(move |input| {
                let sink = Arc::clone(&sink);
                let text =
                    common::json_text(&input.context.as_context().messages).unwrap_or_default();
                async move {
                    *sink.lock().unwrap() = text;
                    faux_assistant_message(
                        AssistantContentBlock::ToolCall(faux_tool_call(
                            "write",
                            serde_json::from_value(
                                json!({"path": "choice.txt", "content": "选 B\n"}),
                            )
                            .unwrap(),
                        )),
                        FauxAssistantMessageOptions {
                            stop_reason: Some(StopReason::ToolUse),
                            ..Default::default()
                        },
                    )
                }
            }),
            common::faux_text_response("已改成 B，并写好了 choice.txt"),
        ]);

        let outcome = harness
            .session
            .answer_pending_question(
                &id,
                vec![selected(&[1], None), selected(&[0, 1], Some("自定义"))],
            )
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Changed);
        assert!(harness.session.pending_questions().is_empty());
        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains("问题：用哪个库？"), "{seen}");
        assert!(seen.contains("默认：A"), "{seen}");
        assert!(seen.contains("用户回答：B"), "{seen}");
        assert!(seen.contains("问题：Q2"), "{seen}");
        assert!(seen.contains("用户回答：X、Y、Other：自定义"), "{seen}");
        assert_eq!(
            fs::read_to_string(harness.temp_dir.path().join("choice.txt")).unwrap(),
            "选 B\n"
        );
        assert!(!common::get_tool_result(&harness, "write").is_error);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_after_a_branch_switch_is_discarded() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "Q1",
                "H1",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("先按 A 做"),
        ]);
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        let id = harness.session.pending_questions()[0].id.clone();

        let branch = harness.session.session_manager().get_branch(None);
        let earliest = branch[0].id().to_string();
        harness
            .session
            .with_session_manager_mut(|manager| manager.branch(&earliest))
            .unwrap();
        harness.session.refresh_context();

        let starts_before = harness.events_of_type("agent_start").len();
        harness.set_responses(vec![common::faux_text_response("不应被请求")]);
        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Stale);
        assert!(harness.session.pending_questions().is_empty());
        assert_eq!(harness.get_pending_response_count(), 1);
        assert_eq!(harness.events_of_type("agent_start").len(), starts_before);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_after_a_session_switch_is_discarded() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "Q1",
                "H1",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("先按 A 做"),
        ]);
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        let id = harness.session.pending_questions()[0].id.clone();

        let before = harness.session.session_id();
        let leaf = harness
            .session
            .session_manager()
            .get_leaf_id()
            .unwrap()
            .to_string();
        harness
            .session
            .with_session_manager_mut(|manager| manager.create_branched_session(&leaf))
            .unwrap();
        harness.session.refresh_context();
        assert_ne!(harness.session.session_id(), before);

        harness.set_responses(vec![common::faux_text_response("不应被请求")]);
        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Stale);
        assert!(harness.session.pending_questions().is_empty());
        assert_eq!(harness.get_pending_response_count(), 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_after_the_model_continued_is_still_applied() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "用哪个库？",
                "选库",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("没回答前先按 A 做完了"),
        ]);
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        let id = harness.session.pending_questions()[0].id.clone();

        let seen = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&seen);
        harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            let sink = Arc::clone(&sink);
            let text = common::json_text(&input.context.as_context().messages).unwrap_or_default();
            async move {
                *sink.lock().unwrap() = text;
                faux_assistant_message("已按 B 改好", Default::default())
            }
        })]);

        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Changed);
        assert!(harness.session.pending_questions().is_empty());
        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains("问题：用哪个库？"), "{seen}");
        assert!(seen.contains("默认：A"), "{seen}");
        assert!(seen.contains("用户回答：B"), "{seen}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_after_forking_from_the_anchor_is_still_applied() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions {
            extension_factories: vec![common::factory(|kiana| {
                let _ = kiana.on(
                    kiana_ext_api::events::ExtensionEventKind::MessageEnd,
                    common::standard(|event, _ctx| {
                        Box::pin(async move {
                            if let kiana_ext_api::events::ExtensionEvent::MessageEnd(end) = event
                                && let kiana_agent_core::types::AgentMessage::Standard(
                                    kiana_ai::types::Message::Assistant(assistant),
                                ) = &end.message
                                && assistant.content.iter().any(|block| {
                                    matches!(block, AssistantContentBlock::ToolCall(_))
                                })
                            {
                                let mut replacement = assistant.clone();
                                replacement.content.push(AssistantContentBlock::Text(
                                    kiana_ai::types::TextContent {
                                        kind_text: kiana_ai::types::TextKind::Text,
                                        text: "extension edit".into(),
                                        text_signature: None,
                                    },
                                ));
                                return Ok(Some(
                                    kiana_ext_api::events::ExtensionEventResult::MessageEnd(
                                        kiana_ext_api::events::MessageEndEventResult {
                                            message: Some(
                                                kiana_agent_core::types::AgentMessage::Standard(
                                                    kiana_ai::types::Message::Assistant(
                                                        replacement,
                                                    ),
                                                ),
                                            ),
                                        },
                                    ),
                                ));
                            }
                            Ok(None)
                        })
                    }),
                );
            })],
            ..Default::default()
        })
        .await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "用哪个库？",
                "选库",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        let first = faux_tool_call(
            "read",
            serde_json::from_value(json!({"path": "missing.txt"})).unwrap(),
        );
        harness.set_responses(vec![
            FauxResponseStep::Message(faux_assistant_message(
                vec![
                    AssistantContentBlock::ToolCall(first),
                    AssistantContentBlock::ToolCall(ask),
                ],
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::ToolUse),
                    ..Default::default()
                },
            )),
            common::faux_text_response("先按 A 做"),
        ]);
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        assert!(common::get_tool_result(&harness, "read").is_error);
        assert!(harness.session_entries().iter().any(|entry| {
            entry
                .message()
                .and_then(|message| message.as_assistant())
                .is_some_and(|assistant| {
                    assistant.content.iter().any(|block| {
                        matches!(block,
                    AssistantContentBlock::Text(text) if text.text == "extension edit")
                    })
                })
        }));
        let id = harness.session.pending_questions()[0].id.clone();

        // 挂起时的锚点是带 AskUserQuestion 调用的 assistant 条目。从锚点 fork 出新分支
        // （问题节点仍在当前分支路径上），迟到的回答仍应生效。
        let anchor = harness
            .session_entries()
            .into_iter()
            .rev()
            .find(|entry| {
                entry
                    .message()
                    .and_then(|message| message.as_assistant())
                    .is_some_and(|message| {
                        message.content.iter().any(|block| match block {
                            AssistantContentBlock::ToolCall(call) => call.name == "AskUserQuestion",
                            _ => false,
                        })
                    })
            })
            .expect("ask user tool call entry")
            .id()
            .to_string();
        harness
            .session
            .with_session_manager_mut(|manager| manager.branch(&anchor))
            .unwrap();
        harness.session.refresh_context();
        harness.set_responses(vec![common::faux_text_response("换条路走")]);
        harness
            .session
            .prompt("换个方向".into(), PromptOptions::default())
            .await
            .unwrap();
        assert!(
            harness
                .session
                .session_manager()
                .get_branch(None)
                .iter()
                .any(|entry| entry.id() == anchor)
        );

        harness.set_responses(vec![common::faux_text_response("已按 B 改好")]);
        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Changed);
        assert!(harness.session.pending_questions().is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn default_question_does_not_attach_to_a_branch_selected_during_tool_preflight() {
    common::run(async {
        use kiana_ext_api::events::ExtensionEventKind;
        use tokio::sync::Notify;

        let tree_started = Arc::new(Notify::new());
        let tree_release = Arc::new(Notify::new());
        let tool_started = Arc::new(Notify::new());
        let tool_release = Arc::new(Notify::new());
        let harness = common::create_harness(common::HarnessOptions {
            extension_factories: vec![common::factory({
                let (tree_started, tree_release) = (tree_started.clone(), tree_release.clone());
                let (tool_started, tool_release) = (tool_started.clone(), tool_release.clone());
                move |kiana| {
                    let _ = kiana.on(
                        ExtensionEventKind::SessionBeforeTree,
                        common::standard(move |_, _| {
                            let (started, release) = (tree_started.clone(), tree_release.clone());
                            Box::pin(async move {
                                started.notify_one();
                                release.notified().await;
                                Ok(None)
                            })
                        }),
                    );
                    let _ = kiana.on(
                        ExtensionEventKind::ToolCall,
                        common::standard(move |_, _| {
                            let (started, release) = (tool_started.clone(), tool_release.clone());
                            Box::pin(async move {
                                started.notify_one();
                                release.notified().await;
                                Ok(None)
                            })
                        }),
                    );
                }
            })],
            ..Default::default()
        })
        .await;
        let mut calls = bind_ui(&harness.session).await;
        let target = harness.append_session_message(common::assistant_msg("old branch"));
        harness.append_session_message(common::user_msg("later branch"));
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "Which?",
                "Choice",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("tool failed"),
        ]);
        let navigation = tokio::task::spawn_local({
            let session = harness.session.clone();
            async move { session.navigate_tree(target, Default::default()).await }
        });
        tokio::time::timeout(Duration::from_secs(5), tree_started.notified())
            .await
            .unwrap();
        let prompt = tokio::task::spawn_local({
            let session = harness.session.clone();
            async move {
                session
                    .prompt("start".into(), PromptOptions::default())
                    .await
            }
        });
        tokio::time::timeout(Duration::from_secs(5), tool_started.notified())
            .await
            .unwrap();
        tree_release.notify_one();
        navigation.await.unwrap().unwrap();
        tool_release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), prompt)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let result = common::get_tool_result(&harness, "AskUserQuestion");
        assert!(result.is_error);
        assert!(
            common::get_message_text(&kiana_agent_core::types::AgentMessage::Standard(
                kiana_ai::types::Message::ToolResult(result)
            ))
            .contains("originating branch is no longer active")
        );
        assert!(harness.session.pending_questions().is_empty());
        assert!(matches!(
            calls.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn direct_question_reusing_an_old_model_call_id_keeps_its_own_branch_scope() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut old_call = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "Old",
                "Old",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        old_call.id = "ask-question".to_string();
        harness.set_responses(vec![
            common::faux_tool_response(old_call, StopReason::ToolUse),
            common::faux_text_response("done"),
        ]);
        harness
            .session
            .prompt("start".into(), PromptOptions::default())
            .await
            .unwrap();
        let old_id = harness.session.pending_questions()[0].id.clone();
        assert_eq!(
            harness
                .session
                .answer_pending_question(&old_id, vec![selected(&[0], None)])
                .await
                .unwrap(),
            PendingQuestionOutcome::MatchesDefault
        );
        let old_anchor = harness
            .session_entries()
            .into_iter()
            .find(|entry| {
                entry
                    .message()
                    .and_then(|message| message.as_assistant())
                    .is_some_and(|message| {
                        message.content.iter().any(|block| {
                            matches!(block,
                    AssistantContentBlock::ToolCall(call) if call.id == "ask-question")
                        })
                    })
            })
            .expect("old model call")
            .id()
            .to_string();
        let tool = harness.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("New", "New", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        let id = pending_id(&serde_json::from_str(text(&result)).unwrap());
        harness
            .session
            .with_session_manager_mut(|manager| manager.branch(&old_anchor))
            .unwrap();
        harness.session.refresh_context();
        assert_eq!(
            harness
                .session
                .answer_pending_question(&id, vec![selected(&[1], None)])
                .await
                .unwrap(),
            PendingQuestionOutcome::Stale
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_mode_keeps_at_most_sixteen_pending_questions() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let tool = harness.session.ask_user_tool_definition();
        let mut ids = Vec::new();
        for index in 0..17 {
            let result = execute(
                &tool,
                default_arguments(vec![default_question(
                    &format!("Q{index}"),
                    "H1",
                    &["A", "B"],
                    "A",
                )]),
                None,
            )
            .await
            .unwrap();
            let value: Value = serde_json::from_str(text(&result)).unwrap();
            ids.push(pending_id(&value));
        }
        let pending = harness.session.pending_questions();
        assert_eq!(pending.len(), 16);
        assert_eq!(pending.first().unwrap().id, ids[1]);
        assert_eq!(pending.last().unwrap().id, ids[16]);
        assert!(pending.iter().all(|question| question.id != ids[0]));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_does_not_grant_permissions() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        // Default asks for a workspace write; without a UI it is denied unless
        // the answer incorrectly created an approval. ReadOnly would mask that bug.
        harness.session.set_permission_mode(PermissionMode::Default);
        let tool = harness.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        let value: Value = serde_json::from_str(text(&result)).unwrap();
        let id = pending_id(&value);

        harness.set_responses(vec![
            common::faux_tool_response(
                faux_tool_call(
                    "write",
                    serde_json::from_value(json!({"path": "blocked.txt", "content": "x"})).unwrap(),
                ),
                StopReason::ToolUse,
            ),
            common::faux_text_response("写不了"),
        ]);
        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Changed);
        let write = common::get_tool_result(&harness, "write");
        assert!(
            write.is_error,
            "default-mode answer must not grant permissions: {write:?}"
        );
        assert!(!harness.temp_dir.path().join("blocked.txt").exists());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_with_invalid_answers_keeps_the_record() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let tool = harness.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        let id = pending_id(&serde_json::from_str::<Value>(text(&result)).unwrap());

        let error = harness
            .session
            .answer_pending_question(&id, vec![])
            .await
            .unwrap_err();
        assert!(error.to_string().contains("invalid answers"), "{error}");
        assert_eq!(harness.session.pending_questions().len(), 1);

        let error = harness
            .session
            .answer_pending_question(&id, vec![selected(&[9], None)])
            .await
            .unwrap_err();
        assert!(error.to_string().contains("invalid answers"), "{error}");
        assert_eq!(harness.session.pending_questions().len(), 1);

        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[0], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::MatchesDefault);
        assert!(harness.session.pending_questions().is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_concurrent_answers_deliver_one_change() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let tool = harness.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        let id = pending_id(&serde_json::from_str::<Value>(text(&result)).unwrap());

        let calls_before = harness.faux.state().call_count();
        harness.set_responses(vec![common::faux_text_response("已按 B 改好")]);
        let (left, right) = tokio::join!(
            harness
                .session
                .answer_pending_question(&id, vec![selected(&[1], None)]),
            harness
                .session
                .answer_pending_question(&id, vec![selected(&[1], None)]),
        );
        let outcomes = [left.unwrap(), right.unwrap()];
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| **outcome == PendingQuestionOutcome::Changed)
                .count(),
            1,
            "{outcomes:?}"
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| **outcome == PendingQuestionOutcome::NotFound)
                .count(),
            1,
            "{outcomes:?}"
        );
        assert!(harness.session.pending_questions().is_empty());
        assert_eq!(harness.faux.state().call_count(), calls_before + 1);
        let changes = harness
            .session
            .messages()
            .iter()
            .filter(|message| {
                common::get_message_text(message).contains("用户回答了之前挂起的提问")
            })
            .count();
        assert_eq!(changes, 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_answer_cannot_touch_another_sessions_pending_question() {
    common::run(async {
        let first = common::create_harness(common::HarnessOptions::default()).await;
        let second = common::create_harness(common::HarnessOptions::default()).await;
        let tool = first.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("Q1", "H1", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        let id = pending_id(&serde_json::from_str::<Value>(text(&result)).unwrap());

        let outcome = second
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::NotFound);
        assert_eq!(first.session.pending_questions().len(), 1);
        assert_eq!(first.session.pending_questions()[0].id, id);
        first.cleanup();
        second.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_dispose_clears_pending_questions_and_cancels_listeners() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "用哪个库？",
                "选库",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("先按 A 做"),
        ]);
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        assert_eq!(harness.session.pending_questions().len(), 1);

        harness.session.dispose();
        assert!(harness.session.pending_questions().is_empty());
        tokio::time::timeout(Duration::from_secs(1), async {
            while !pending.reply.is_closed() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("dispose should cancel the waiting listener");
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_mode_eviction_cancels_the_waiting_listener() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let tool = harness.session.ask_user_tool_definition();
        let result = execute(
            &tool,
            default_arguments(vec![default_question("Q0", "H1", &["A", "B"], "A")]),
            None,
        )
        .await
        .unwrap();
        let first_id = pending_id(&serde_json::from_str::<Value>(text(&result)).unwrap());
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);

        for index in 1..=16 {
            execute(
                &tool,
                default_arguments(vec![default_question(
                    &format!("Q{index}"),
                    "H1",
                    &["A", "B"],
                    "A",
                )]),
                None,
            )
            .await
            .unwrap();
        }
        let ids: Vec<String> = harness
            .session
            .pending_questions()
            .into_iter()
            .map(|question| question.id)
            .collect();
        assert_eq!(ids.len(), 16);
        assert!(!ids.contains(&first_id));
        tokio::time::timeout(Duration::from_secs(1), async {
            while !pending.reply.is_closed() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("eviction should cancel the waiting listener");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_ui_invalid_answer_keeps_the_record() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "用哪个库？",
                "选库",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("先按 A 做"),
        ]);
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        let starts_before = harness.events_of_type("agent_start").len();
        let calls_before = harness.faux.state().call_count();

        pending.reply.send(Ok(vec![])).unwrap();
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert_eq!(harness.session.pending_questions().len(), 1);
        assert_eq!(harness.events_of_type("agent_start").len(), starts_before);
        assert_eq!(harness.faux.state().call_count(), calls_before);

        let id = harness.session.pending_questions()[0].id.clone();
        harness.set_responses(vec![common::faux_text_response("已按 B 改好")]);
        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Changed);
        assert!(harness.session.pending_questions().is_empty());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ask_user_default_ui_error_keeps_the_record() {
    common::run(async {
        let harness = common::create_harness(common::HarnessOptions::default()).await;
        let mut calls = bind_ui(&harness.session).await;
        let ask = faux_tool_call(
            "AskUserQuestion",
            serde_json::from_value(default_arguments(vec![default_question(
                "用哪个库？",
                "选库",
                &["A", "B"],
                "A",
            )]))
            .unwrap(),
        );
        harness.set_responses(vec![
            common::faux_tool_response(ask, StopReason::ToolUse),
            common::faux_text_response("先按 A 做"),
        ]);
        harness
            .session
            .prompt("开始".into(), PromptOptions::default())
            .await
            .unwrap();
        let pending = received(&mut calls).await;
        assert!(pending.request.pending);
        let starts_before = harness.events_of_type("agent_start").len();
        let calls_before = harness.faux.state().call_count();

        pending.reply.send(Err("no answer".to_string())).unwrap();
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert_eq!(harness.session.pending_questions().len(), 1);
        assert_eq!(harness.events_of_type("agent_start").len(), starts_before);
        assert_eq!(harness.faux.state().call_count(), calls_before);

        let id = harness.session.pending_questions()[0].id.clone();
        harness.set_responses(vec![common::faux_text_response("已按 B 改好")]);
        let outcome = harness
            .session
            .answer_pending_question(&id, vec![selected(&[1], None)])
            .await
            .unwrap();
        assert_eq!(outcome, PendingQuestionOutcome::Changed);
        assert!(harness.session.pending_questions().is_empty());
        harness.cleanup();
    })
    .await;
}
