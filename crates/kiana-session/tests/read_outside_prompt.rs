use std::any::Any;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, FauxToolCallOptions, faux_assistant_message,
    faux_tool_call, faux_tool_call_with,
};
use kiana_ai::types::{AssistantContentBlock, JsonObject, Message, StopReason, ToolCall};
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::ExtensionMode;
use kiana_ext_api::ui::{
    APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON, AutocompleteProviderFactory,
    CustomFactory, CustomOptions, EditorFactory, ExtensionUIDialogOptions, ExtensionUiContext,
    ExtensionWidgetOptions, FooterFactory, HeaderFactory, NotifyKind, PermissionCardChoice,
    PermissionCardRequest, TerminalInputHandler, ThemeInfo, ThemeOrName, ThemeResult,
    WidgetContent, WorkingIndicatorOptions,
};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::PromptOptions;
use kiana_tui::theme::theme::Theme;
use serde_json::{Value, json};

use crate::common::{
    Harness, HarnessOptions, ScriptedUi, create_harness, faux_text_response, faux_tool_response,
    get_message_text, run,
};

struct CardUi {
    inner: Arc<ScriptedUi>,
    answers: Mutex<VecDeque<Option<PermissionCardChoice>>>,
    seen: Mutex<Vec<PermissionCardRequest>>,
}

impl CardUi {
    fn new(answers: Vec<Option<PermissionCardChoice>>) -> Arc<Self> {
        Arc::new(Self {
            inner: ScriptedUi::new(vec![], vec![]),
            answers: Mutex::new(answers.into()),
            seen: Mutex::new(Vec::new()),
        })
    }
    fn calls(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

impl ExtensionUiContext for CardUi {
    fn permission_card(
        &self,
        request: PermissionCardRequest,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        self.seen.lock().unwrap().push(request);
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Some(PermissionCardChoice::Reject { reason: None }));
        Box::pin(async move { answer })
    }

    fn select(
        &self,
        title: &str,
        options: &[String],
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        self.inner.select(title, options, opts)
    }
    fn confirm(
        &self,
        title: &str,
        message: &str,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, bool> {
        self.inner.confirm(title, message, opts)
    }
    fn input(
        &self,
        title: &str,
        placeholder: Option<&str>,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        self.inner.input(title, placeholder, opts)
    }
    fn notify(&self, message: &str, kind: Option<NotifyKind>) {
        self.inner.notify(message, kind)
    }
    fn on_terminal_input(&self, handler: TerminalInputHandler) -> Unsubscribe {
        self.inner.on_terminal_input(handler)
    }
    fn set_status(&self, key: &str, text: Option<&str>) {
        self.inner.set_status(key, text)
    }
    fn set_working_message(&self, message: Option<&str>) {
        self.inner.set_working_message(message)
    }
    fn set_working_visible(&self, visible: bool) {
        self.inner.set_working_visible(visible)
    }
    fn set_working_indicator(&self, options: Option<WorkingIndicatorOptions>) {
        self.inner.set_working_indicator(options)
    }
    fn set_hidden_thinking_label(&self, label: Option<&str>) {
        self.inner.set_hidden_thinking_label(label)
    }
    fn set_widget(
        &self,
        key: &str,
        content: Option<WidgetContent>,
        options: Option<ExtensionWidgetOptions>,
    ) {
        self.inner.set_widget(key, content, options)
    }
    fn set_footer(&self, factory: Option<FooterFactory>) {
        self.inner.set_footer(factory)
    }
    fn set_header(&self, factory: Option<HeaderFactory>) {
        self.inner.set_header(factory)
    }
    fn set_title(&self, title: &str) {
        self.inner.set_title(title)
    }
    fn custom(
        &self,
        factory: CustomFactory,
        options: Option<CustomOptions>,
    ) -> LocalBoxFuture<'_, Box<dyn Any + Send>> {
        self.inner.custom(factory, options)
    }
    fn paste_to_editor(&self, text: &str) {
        self.inner.paste_to_editor(text)
    }
    fn set_editor_text(&self, text: &str) {
        self.inner.set_editor_text(text)
    }
    fn get_editor_text(&self) -> String {
        self.inner.get_editor_text()
    }
    fn editor(&self, title: &str, prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>> {
        self.inner.editor(title, prefill)
    }
    fn add_autocomplete_provider(&self, factory: AutocompleteProviderFactory) {
        self.inner.add_autocomplete_provider(factory)
    }
    fn set_editor_component(&self, factory: Option<EditorFactory>) {
        self.inner.set_editor_component(factory)
    }
    fn get_editor_component(&self) -> Option<EditorFactory> {
        self.inner.get_editor_component()
    }
    fn theme(&self) -> Arc<Theme> {
        self.inner.theme()
    }
    fn get_all_themes(&self) -> Vec<ThemeInfo> {
        self.inner.get_all_themes()
    }
    fn get_theme(&self, name: &str) -> Option<Theme> {
        self.inner.get_theme(name)
    }
    fn set_theme(&self, theme: ThemeOrName) -> ThemeResult {
        self.inner.set_theme(theme)
    }
    fn get_tools_expanded(&self) -> bool {
        self.inner.get_tools_expanded()
    }
    fn set_tools_expanded(&self, expanded: bool) {
        self.inner.set_tools_expanded(expanded)
    }
}

fn last_tool_text(harness: &Harness, tool: &str) -> String {
    harness
        .session
        .messages()
        .into_iter()
        .rev()
        .find_map(|m| match m {
            AgentMessage::Standard(Message::ToolResult(r)) if r.tool_name == tool => Some(
                get_message_text(&AgentMessage::Standard(Message::ToolResult(r))),
            ),
            _ => None,
        })
        .expect("tool result")
}

async fn tool_once(harness: &Harness, tool: &str, args: Value, user_text: &str) -> String {
    let map: JsonObject = serde_json::from_value(args).unwrap();
    harness.set_responses(vec![
        faux_tool_response(faux_tool_call(tool, map), StopReason::ToolUse),
        faux_text_response("done"),
    ]);
    harness
        .session
        .prompt(user_text.to_owned(), PromptOptions::default())
        .await
        .unwrap();
    last_tool_text(harness, tool)
}

#[tokio::test]
async fn four_rejection_reasons_are_distinct_and_only_user_reject_blames_user() {
    run(async {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, "outside body").unwrap();
        let path = target.to_string_lossy().into_owned();

        let h1 = create_harness(HarnessOptions::default()).await;
        h1.session.set_permission_mode(PermissionMode::Workspace);
        let ui1 = CardUi::new(vec![Some(PermissionCardChoice::Reject { reason: None })]);
        h1.session.set_extension_ui(ui1.clone(), ExtensionMode::Tui);
        let user_reject = tool_once(&h1, "read", json!({"path":path}), "read it").await;
        assert!(
            user_reject.contains("Permission denied by the user."),
            "{user_reject}"
        );
        assert_eq!(ui1.calls(), 1);

        let h2 = create_harness(HarnessOptions::default()).await;
        h2.session.set_permission_mode(PermissionMode::Workspace);
        h2.session
            .set_permission_rules(vec![PermissionRule::path(&target, RuleDecision::Deny)]);
        let ui2 = CardUi::new(vec![]);
        h2.session.set_extension_ui(ui2.clone(), ExtensionMode::Tui);
        let rule_deny = tool_once(&h2, "read", json!({"path":path}), "read it").await;
        assert!(
            rule_deny.contains("Permission denied by rule"),
            "{rule_deny}"
        );
        assert_eq!(ui2.calls(), 0);

        let h3 = create_harness(HarnessOptions::default()).await;
        h3.session.set_permission_mode(PermissionMode::Workspace);
        let ui3 = CardUi::new(vec![Some(PermissionCardChoice::Reject {
            reason: Some(APPROVAL_UI_UNAVAILABLE_REASON.into()),
        })]);
        h3.session.set_extension_ui(ui3, ExtensionMode::Tui);
        let ui_unavailable = tool_once(&h3, "read", json!({"path":path}), "read it").await;
        assert!(
            ui_unavailable.contains("Permission prompt could not be shown"),
            "{ui_unavailable}"
        );

        let h4 = create_harness(HarnessOptions::default()).await;
        h4.session.set_permission_mode(PermissionMode::Workspace);
        let ui4 = CardUi::new(vec![Some(PermissionCardChoice::Reject {
            reason: Some(APPROVAL_PROMPT_CANCELLED_REASON.into()),
        })]);
        h4.session.set_extension_ui(ui4, ExtensionMode::Tui);
        let cancelled = tool_once(&h4, "read", json!({"path":path}), "read it").await;
        assert!(
            cancelled.contains("Permission check was cancelled"),
            "{cancelled}"
        );

        let all = [&user_reject, &rule_deny, &ui_unavailable, &cancelled];
        for i in 0..all.len() {
            for j in (i + 1)..all.len() {
                assert_ne!(all[i], all[j]);
            }
        }
        for text in [&rule_deny, &ui_unavailable, &cancelled] {
            assert!(!text.contains("Permission denied by the user"), "{text}");
        }
        for h in [h1, h2, h3, h4] {
            h.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn four_read_tools_offer_outside_directory_and_mark_mentioned_path() {
    run(async {
        let outside = tempfile::tempdir().unwrap();
        let a = outside.path().join("a.txt");
        std::fs::write(&a, "alpha").unwrap();
        let dir_str = outside.path().to_string_lossy().into_owned();
        let a_str = a.to_string_lossy().into_owned();

        for tool in ["read", "grep", "find", "ls"] {
            let h = create_harness(HarnessOptions::default()).await;
            h.session.set_permission_mode(PermissionMode::Workspace);
            let ui = CardUi::new(vec![Some(PermissionCardChoice::AllowOnce)]);
            h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
            let (args, expected_dir) = match tool {
                "read" => (json!({"path":a_str}), outside.path()),
                "grep" | "find" => (json!({"path":dir_str,"pattern":"alpha"}), outside.path()),
                _ => (json!({"path":dir_str}), outside.path()),
            };
            let out = tool_once(&h, tool, args, "go").await;
            assert!(!out.contains("Permission denied"), "{tool}: {out}");
            let seen = ui.seen.lock().unwrap();
            assert_eq!(seen.len(), 1, "{tool}");
            assert_eq!(seen[0].tool_name, tool);
            assert!(seen[0].builtin, "{tool}");
            assert_eq!(
                seen[0].read_directory.as_deref(),
                Some(expected_dir.to_string_lossy().as_ref()),
            );
            assert!(!seen[0].read_mentioned);
            drop(seen);
            h.cleanup();
        }

        // User explicitly names the outside path in the current input: marked as mentioned.
        let h = create_harness(HarnessOptions::default()).await;
        h.session.set_permission_mode(PermissionMode::Workspace);
        let ui = CardUi::new(vec![Some(PermissionCardChoice::AllowOnce)]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        tool_once(
            &h,
            "read",
            json!({"path":a_str}),
            &format!("请帮我读一下 {a_str} 这个文件"),
        )
        .await;
        assert!(ui.seen.lock().unwrap()[0].read_mentioned);
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn directory_approval_stops_repeat_prompts_for_same_folder_only() {
    run(async {
        let outside = tempfile::tempdir().unwrap();
        let sub = outside.path().join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        let a = outside.path().join("a.txt");
        let b = sub.join("b.txt");
        std::fs::write(&a, "first-file-body").unwrap();
        std::fs::write(&b, "second-file-body").unwrap();

        let other = tempfile::tempdir().unwrap();
        let c = other.path().join("c.txt");
        std::fs::write(&c, "other-dir-body").unwrap();

        let h = create_harness(HarnessOptions::default()).await;
        h.session.set_permission_mode(PermissionMode::Workspace);
        let ui = CardUi::new(vec![
            Some(PermissionCardChoice::AllowReadDirectory),
            Some(PermissionCardChoice::Reject { reason: None }),
        ]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);

        let a_str = a.to_string_lossy().into_owned();
        let b_str = b.to_string_lossy().into_owned();
        let c_str = c.to_string_lossy().into_owned();

        let r1 = tool_once(&h, "read", json!({"path":a_str}), "read a").await;
        assert!(r1.contains("first-file-body"), "{r1}");
        assert_eq!(ui.calls(), 1);

        // Different file in the same directory (subdirectory of granted folder) does not prompt again.
        let r2 = tool_once(&h, "read", json!({"path":b_str}), "read b").await;
        assert!(!r2.contains("Permission denied"), "{r2}");
        assert_eq!(
            ui.calls(),
            1,
            "same granted directory must not prompt again"
        );

        // A sibling directory still asks.
        let r3 = tool_once(&h, "read", json!({"path":c_str}), "read c").await;
        assert!(r3.contains("Permission denied by the user."), "{r3}");
        assert_eq!(ui.calls(), 2, "different directory must ask again");

        h.cleanup();
    })
    .await;
}

fn faux_call(id: &str, name: &str, args: Value) -> ToolCall {
    faux_tool_call_with(
        name,
        serde_json::from_value(args).unwrap(),
        FauxToolCallOptions {
            id: Some(id.to_owned()),
        },
    )
}

fn faux_batch_response(calls: Vec<ToolCall>) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        calls
            .into_iter()
            .map(AssistantContentBlock::ToolCall)
            .collect::<Vec<_>>(),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn tool_text_by_id(harness: &Harness, id: &str) -> String {
    harness
        .session
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) if result.tool_call_id == id => {
                Some(get_message_text(&AgentMessage::Standard(
                    Message::ToolResult(result),
                )))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing tool result {id}"))
}

#[tokio::test]
async fn direct_reject_skips_later_modifying_calls_and_stops_turn() {
    run(async {
        let h = create_harness(HarnessOptions::default()).await;
        h.session.set_permission_mode(PermissionMode::Workspace);
        std::fs::write(h.temp_dir.path().join("inside.txt"), "inside body").unwrap();
        let outside = tempfile::tempdir().unwrap();
        let p1 = outside.path().join("blocked.txt");
        let p2 = outside.path().join("skipped.txt");
        let p1_str = p1.to_string_lossy().into_owned();
        let p2_str = p2.to_string_lossy().into_owned();
        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject { reason: None })]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        h.set_responses(vec![
            faux_batch_response(vec![
                faux_call(
                    "call-reject",
                    "write",
                    json!({"path": p1_str, "content": "should not write"}),
                ),
                faux_call(
                    "call-skip",
                    "write",
                    json!({"path": p2_str, "content": "should not write either"}),
                ),
                faux_call("call-read", "read", json!({"path": "inside.txt"})),
            ]),
            faux_text_response("should not run"),
        ]);
        h.session
            .prompt("do it".to_owned(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(h.faux.state().call_count(), 1, "无理由拒绝后不应再请求模型");
        assert_eq!(ui.calls(), 1, "同批后面的修改调用不应再弹审批");
        assert!(!p1.exists(), "被拒绝的写入不能落盘");
        assert!(!p2.exists(), "同批后面的写入不能落盘");

        let denied = tool_text_by_id(&h, "call-reject");
        assert!(
            denied.starts_with("Permission denied by the user."),
            "{denied}"
        );
        assert!(denied.contains("The user rejected this action"), "{denied}");
        assert!(
            denied.contains("Do not try to accomplish the same thing with a different tool"),
            "{denied}"
        );
        assert!(denied.contains("ask the user instead"), "{denied}");
        assert!(
            denied.contains("本轮已停止，停在第 1 步（write）"),
            "{denied}"
        );

        let details = h
            .session
            .messages()
            .into_iter()
            .find_map(|message| match message {
                AgentMessage::Standard(Message::ToolResult(result))
                    if result.tool_call_id == "call-reject" =>
                {
                    result.details
                }
                _ => None,
            })
            .expect("denial carries display metadata");
        assert_eq!(details["kianaUserDenial"]["step"], 1);
        assert_eq!(details["kianaUserDenial"]["stopped"], true);
        assert_eq!(details["kianaUserDenial"]["reason"], "");

        let skipped = tool_text_by_id(&h, "call-skip");
        assert!(skipped.contains("因为前一步被拒绝，没有执行"), "{skipped}");

        let read = tool_text_by_id(&h, "call-read");
        assert!(read.contains("inside body"), "只读调用应照常执行：{read}");
        assert!(
            h.session
                .messages()
                .iter()
                .all(|message| get_message_text(message) != "should not run"),
            "停本轮后不应再调用模型"
        );
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn reject_with_reason_continues_turn_and_skips_later_modifying_calls() {
    run(async {
        let h = create_harness(HarnessOptions::default()).await;
        h.session.set_permission_mode(PermissionMode::Workspace);
        let outside = tempfile::tempdir().unwrap();
        let p1 = outside.path().join("blocked.txt");
        let p2 = outside.path().join("skipped.txt");
        let p1_str = p1.to_string_lossy().into_owned();
        let p2_str = p2.to_string_lossy().into_owned();
        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject {
            reason: Some("改用回收站".to_owned()),
        })]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        let seen_requests = Arc::new(Mutex::new(Vec::new()));
        let seen_for_factory = Arc::clone(&seen_requests);
        h.set_responses(vec![
            faux_batch_response(vec![
                faux_call(
                    "call-reject",
                    "write",
                    json!({"path": p1_str, "content": "should not write"}),
                ),
                faux_call(
                    "call-skip",
                    "write",
                    json!({"path": p2_str, "content": "should not write either"}),
                ),
            ]),
            FauxResponseStep::message_factory(move |input| {
                let text = crate::common::json_text(&input.context.as_context().messages)
                    .unwrap_or_default();
                seen_for_factory.lock().unwrap().push(text);
                async move { faux_assistant_message("adjusted", Default::default()) }
            }),
        ]);
        h.session
            .prompt("do it".to_owned(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(
            h.faux.state().call_count(),
            2,
            "带理由拒绝后模型应自动继续，不用再发用户消息"
        );
        assert_eq!(ui.calls(), 1, "同批后面的修改调用不应再弹审批");
        assert!(!p1.exists());
        assert!(!p2.exists());

        let denied = tool_text_by_id(&h, "call-reject");
        assert!(
            denied.starts_with("Permission denied by the user: 改用回收站"),
            "{denied}"
        );
        assert!(denied.contains("The user rejected this action"), "{denied}");
        assert!(
            denied.contains("Do not try to accomplish the same thing"),
            "{denied}"
        );
        assert!(
            denied.contains("Adjust your plan according to the user's reason"),
            "{denied}"
        );
        assert!(!denied.contains("本轮已停止"), "{denied}");

        let skipped = tool_text_by_id(&h, "call-skip");
        assert!(skipped.contains("因为前一步被拒绝，没有执行"), "{skipped}");

        let requests = seen_requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains("Permission denied by the user: 改用回收站"));
        assert!(requests[0].contains("Do not try to accomplish the same thing"));
        assert!(requests[0].contains("The user rejected this action"));
        drop(requests);

        let user_messages = h
            .session
            .messages()
            .into_iter()
            .filter(|message| matches!(message, AgentMessage::Standard(Message::User(_))))
            .count();
        assert_eq!(user_messages, 1, "继续本轮不应新增用户消息");
        assert_eq!(
            h.session.messages().last().map(get_message_text).as_deref(),
            Some("adjusted")
        );
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn continue_after_reject_keeps_running_and_asks_model_to_stop_or_ask() {
    run(async {
        let h = create_harness(HarnessOptions::default()).await;
        h.session.set_permission_mode(PermissionMode::Default);
        assert!(!h.session.continue_after_reject());
        h.session.set_continue_after_reject(true);
        assert!(h.session.continue_after_reject());
        let outside = tempfile::tempdir().unwrap();
        let p1 = outside.path().join("blocked.txt");
        let p2 = h.temp_dir.path().join("allowed.txt");
        let p1_str = p1.to_string_lossy().into_owned();
        let p2_str = p2.to_string_lossy().into_owned();
        let ui = CardUi::new(vec![
            Some(PermissionCardChoice::Reject { reason: None }),
            Some(PermissionCardChoice::AllowOnce),
        ]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        let seen_requests = Arc::new(Mutex::new(Vec::new()));
        let seen_for_factory = Arc::clone(&seen_requests);
        h.set_responses(vec![
            faux_batch_response(vec![
                faux_call(
                    "call-reject",
                    "write",
                    json!({"path": p1_str, "content": "should not write"}),
                ),
                faux_call(
                    "call-allowed",
                    "write",
                    json!({"path": p2_str, "content": "allowed content"}),
                ),
            ]),
            FauxResponseStep::message_factory(move |input| {
                let text = crate::common::json_text(&input.context.as_context().messages)
                    .unwrap_or_default();
                seen_for_factory.lock().unwrap().push(text);
                async move { faux_assistant_message("after switch", Default::default()) }
            }),
        ]);
        h.session
            .prompt("do it".to_owned(), PromptOptions::default())
            .await
            .unwrap();

        assert_eq!(h.faux.state().call_count(), 2, "开启拒绝后继续不应停本轮");
        assert_eq!(ui.calls(), 2, "开启后同批后面的调用照常询问");
        assert!(!p1.exists());
        let is_error = h
            .session
            .messages()
            .into_iter()
            .find_map(|message| match message {
                AgentMessage::Standard(Message::ToolResult(result))
                    if result.tool_call_id == "call-allowed" =>
                {
                    Some(result.is_error)
                }
                _ => None,
            });
        assert_eq!(is_error, Some(false), "获批的合法写入应成功");
        assert_eq!(
            std::fs::read_to_string(&p2).unwrap(),
            "allowed content",
            "开启后同批后面的调用不应被跳过"
        );

        let denied = tool_text_by_id(&h, "call-reject");
        assert!(
            denied.starts_with("Permission denied by the user."),
            "{denied}"
        );
        assert!(
            denied.contains("Stop this turn or ask the user what to do instead"),
            "{denied}"
        );
        assert!(!denied.contains("本轮已停止"), "{denied}");

        let allowed = tool_text_by_id(&h, "call-allowed");
        assert!(!allowed.contains("因为前一步被拒绝"), "{allowed}");

        let requests = seen_requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains("Stop this turn or ask the user what to do instead"));
        drop(requests);
        h.cleanup();
    })
    .await;
}
