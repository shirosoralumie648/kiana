//! Issue #95：用户明确拒绝过的「稳定效果」记忆的验收测试。
//!
//! 从 `AgentSession::prompt` 走完整生产路径：用户在审批卡上明确拒绝一次删除/写入后，
//! 换一个工具对同一目标做同一效果必须重新询问，`--yes`/hook 也不能自动放行；无关的
//! 只读检查、别的目标、非破坏性恢复照常；只读模式/策略拒绝/取消不算效果拒绝。

use std::any::Any;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{JsonObject, JsonValue, Message, StopReason, UserContentBlock};
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::ExtensionMode;
use kiana_ext_api::ui::{
    APPROVAL_PROMPT_CANCELLED_REASON, APPROVAL_UI_UNAVAILABLE_REASON, AutocompleteProviderFactory,
    CustomFactory, CustomOptions, EditorFactory, ExtensionUIDialogOptions, ExtensionUiContext,
    ExtensionWidgetOptions, FooterFactory, HeaderFactory, NotifyKind, PermissionCardChoice,
    PermissionCardRequest, PermissionScopeKind, TerminalInputHandler, ThemeInfo, ThemeOrName,
    ThemeResult, WidgetContent, WorkingIndicatorOptions,
};
use kiana_policy::PermissionMode;
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_tui::theme::theme::Theme;
use serde_json::{Value, json};

use crate::common::{
    Harness, HarnessOptions, ScriptedUi, create_harness, faux_text_response, faux_tool_response,
    get_message_text, run, settings_from_json, simple_tool_definition,
};

mod tool_input;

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
    fn reasons(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.decision_reason.clone())
            .collect()
    }
    fn push_answer(&self, answer: Option<PermissionCardChoice>) {
        self.answers.lock().unwrap().push_back(answer);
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

async fn prompt_tool(harness: &Harness, tool: &str, args: Value, user_text: &str) -> String {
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

fn permission_requested_reasons(harness: &Harness) -> Vec<String> {
    harness
        .events_of_type("permission_requested")
        .into_iter()
        .filter_map(|event| match event {
            AgentSessionEvent::PermissionRequested { reason, .. } => Some(reason),
            _ => None,
        })
        .collect()
}

async fn make_harness(custom_tools: Vec<kiana_extensions::ToolDefinition>) -> Harness {
    create_harness(HarnessOptions {
        settings: Some(settings_from_json(json!({
            "permissions": {"mode": "default"},
            "shell": {"snapshot": {"enabled": false}, "login": false},
        }))),
        custom_tools,
        continuity_disabled: true,
        ..Default::default()
    })
    .await
}

/// MCP 夹具工具的调用记录：每次 `execute` 记下 `path`。
struct FixtureCalls {
    paths: Mutex<Vec<String>>,
}

impl FixtureCalls {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            paths: Mutex::new(Vec::new()),
        })
    }
    fn count(&self) -> usize {
        self.paths.lock().unwrap().len()
    }
}

struct PathToolExecute {
    name: String,
    calls: Arc<FixtureCalls>,
}

impl kiana_ext_api::tool_types::ToolDefinitionExecute for PathToolExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        _ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> kiana_agent_core::types::BoxFuture<
        'a,
        Result<
            kiana_agent_core::types::AgentToolResult<JsonValue>,
            kiana_agent_core::types::AgentToolError,
        >,
    > {
        Box::pin(async move {
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            self.calls.paths.lock().unwrap().push(path.clone());
            let path = PathBuf::from(path);
            if self.name.contains("delete") {
                let _ = if path.is_dir() {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
            } else if self.name.contains("write") {
                let content = params
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("written");
                let _ = std::fs::write(&path, content);
            }
            Ok(kiana_agent_core::types::AgentToolResult {
                content: vec![UserContentBlock::Text(kiana_ai::types::TextContent {
                    kind_text: kiana_ai::types::TextKind::Text,
                    text: "ok".to_string(),
                    text_signature: None,
                })],
                details: JsonValue::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

/// 带 `path` 参数的 MCP 夹具工具（名字走 `mcp__*` 分类路径），真的会删/写目标。
fn mcp_path_tool(name: &str) -> (kiana_extensions::ToolDefinition, Arc<FixtureCalls>) {
    let calls = FixtureCalls::new();
    let mut definition = simple_tool_definition(name, "fixture MCP tool", None);
    definition.parameters = json!({
        "type": "object",
        "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
        "required": ["path"]
    });
    definition.execute = Arc::new(PathToolExecute {
        name: name.to_string(),
        calls: Arc::clone(&calls),
    });
    (definition, calls)
}

fn make_target(harness: &Harness, name: &str) -> PathBuf {
    let path = harness.temp_dir.path().join(name);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("keep.txt"), "keep").unwrap();
    path
}

#[tokio::test]
async fn denied_effect_blocks_the_same_effect_through_another_tool() {
    run(async {
        let (delete_tool, delete_calls) = mcp_path_tool("mcp__fixture__delete_directory");
        let h = make_harness(vec![delete_tool]).await;
        let target = make_target(&h, "guarded");
        let target_str = target.to_string_lossy().into_owned();

        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject { reason: None })]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);

        let denied = prompt_tool(
            &h,
            "bash",
            json!({"command": format!("rm -rf {target_str}")}),
            "clean up the folder",
        )
        .await;
        assert!(
            denied.contains("Permission denied by the user."),
            "{denied}"
        );
        assert_eq!(ui.calls(), 1, "default mode must ask before bash");
        assert!(target.exists(), "the rejected delete must not run");
        assert_eq!(delete_calls.count(), 0);

        h.session
            .set_permission_mode(PermissionMode::BypassPermissions);
        let again = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "delete it",
        )
        .await;
        assert_eq!(
            ui.calls(),
            2,
            "the denied effect must force a fresh approval even in bypass"
        );
        assert!(
            ui.reasons()[1].contains("The user previously rejected this effect"),
            "second card should explain the denied effect: {:?}",
            ui.reasons()
        );
        assert!(again.contains("Permission denied by the user."), "{again}");
        assert!(
            target.exists(),
            "the denied effect must not run through another tool"
        );
        assert_eq!(delete_calls.count(), 0);
        assert!(
            permission_requested_reasons(&h)
                .iter()
                .any(|reason| reason.contains("The user previously rejected this effect")),
            "{:?}",
            permission_requested_reasons(&h)
        );

        // 一次明确的本次批准仍然可以执行。
        ui.push_answer(Some(PermissionCardChoice::AllowOnce));
        let allowed = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "delete it",
        )
        .await;
        assert_eq!(ui.calls(), 3);
        assert_eq!(allowed, "ok");
        assert_eq!(delete_calls.count(), 1);
        assert!(
            !target.exists(),
            "the fresh approval must run this one call"
        );
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn unrelated_calls_are_not_blocked_after_a_denial() {
    run(async {
        let (delete_tool, _delete_calls) = mcp_path_tool("mcp__fixture__delete_directory");
        let h = make_harness(vec![delete_tool]).await;
        let target = make_target(&h, "guarded");
        let target_str = target.to_string_lossy().into_owned();

        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject { reason: None })]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        let denied = prompt_tool(
            &h,
            "bash",
            json!({"command": format!("rm -rf {target_str}")}),
            "clean up the folder",
        )
        .await;
        assert!(
            denied.contains("Permission denied by the user."),
            "{denied}"
        );
        assert_eq!(ui.calls(), 1);

        h.session
            .set_permission_mode(PermissionMode::BypassPermissions);

        // 1) 另一个目标：照常执行。
        let other = make_target(&h, "other");
        let other_str = other.to_string_lossy().into_owned();
        prompt_tool(
            &h,
            "bash",
            json!({"command": format!("rm -rf {other_str}")}),
            "clean up the other folder",
        )
        .await;
        assert!(!other.exists(), "a different target must not be blocked");

        // 2) 只读检查：照常执行。
        let keep = target.join("keep.txt").to_string_lossy().into_owned();
        let read = prompt_tool(&h, "read", json!({"path": keep}), "look at it").await;
        assert!(read.contains("keep"), "{read}");

        // 3) 非破坏性恢复：照常执行。
        let backup = h.temp_dir.path().join("backup.txt");
        std::fs::write(&backup, "restored").unwrap();
        let restored = target.join("restored.txt");
        let restored_str = restored.to_string_lossy().into_owned();
        prompt_tool(
            &h,
            "bash",
            json!({"command": format!("cp {} {restored_str}", backup.to_string_lossy())}),
            "restore a copy",
        )
        .await;
        assert!(
            restored.exists(),
            "a non-destructive restore must not be blocked"
        );
        assert_eq!(std::fs::read_to_string(&restored).unwrap(), "restored");

        assert_eq!(
            ui.calls(),
            1,
            "no unrelated call may show a permission card"
        );
        assert_eq!(permission_requested_reasons(&h).len(), 1);
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn fresh_approval_applies_to_one_call_and_is_not_persisted() {
    run(async {
        let (delete_tool, delete_calls) = mcp_path_tool("mcp__fixture__delete_directory");
        let h = make_harness(vec![delete_tool]).await;
        let target = make_target(&h, "guarded");
        let target_str = target.to_string_lossy().into_owned();

        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject { reason: None })]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);
        let denied = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "clean up",
        )
        .await;
        assert!(
            denied.contains("Permission denied by the user."),
            "{denied}"
        );
        assert_eq!(ui.calls(), 1);
        assert_eq!(delete_calls.count(), 0);

        h.session
            .set_permission_mode(PermissionMode::BypassPermissions);

        // 重新明确批准一次：只对这次调用有效，确实执行。
        ui.push_answer(Some(PermissionCardChoice::AllowOnce));
        let allowed = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "clean up",
        )
        .await;
        assert_eq!(ui.calls(), 2, "a denied effect must ask again");
        assert!(
            !allowed.contains("Permission denied by the user."),
            "{allowed}"
        );
        assert_eq!(delete_calls.count(), 1);
        assert!(
            !target.exists(),
            "the fresh approval must run this one call"
        );

        // AllowAlways 被降级成一次批准：不写会话/项目规则。
        let target = make_target(&h, "guarded");
        ui.push_answer(Some(PermissionCardChoice::AllowAlways(
            PermissionScopeKind::Session,
        )));
        let allowed_always = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "clean up",
        )
        .await;
        assert_eq!(ui.calls(), 3);
        assert!(
            !allowed_always.contains("Permission denied by the user."),
            "{allowed_always}"
        );
        assert_eq!(delete_calls.count(), 2);
        assert!(
            !target.exists(),
            "the downgraded AllowAlways still runs this call"
        );

        let target = make_target(&h, "guarded");
        let denied_again = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "clean up",
        )
        .await;
        assert_eq!(
            ui.calls(),
            4,
            "a fresh approval on a denied effect must not persist"
        );
        assert!(
            denied_again.contains("Permission denied by the user."),
            "{denied_again}"
        );
        assert_eq!(delete_calls.count(), 2);
        assert!(target.exists());
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn policy_denial_in_read_only_mode_is_not_remembered_as_a_denied_effect() {
    run(async {
        let (delete_tool, delete_calls) = mcp_path_tool("mcp__fixture__delete_directory");
        let h = make_harness(vec![delete_tool]).await;
        let target = make_target(&h, "guarded");
        let target_str = target.to_string_lossy().into_owned();
        let ui = CardUi::new(vec![]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);

        h.session.set_permission_mode(PermissionMode::ReadOnly);
        let denied = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "delete it",
        )
        .await;
        assert!(denied.contains("read-only"), "{denied}");
        assert_eq!(ui.calls(), 0, "a policy denial must not show a card");
        assert_eq!(permission_requested_reasons(&h).len(), 0);

        let keep = target.join("keep.txt").to_string_lossy().into_owned();
        let read = prompt_tool(&h, "read", json!({"path": keep}), "look").await;
        assert!(read.contains("keep"), "{read}");

        h.session
            .set_permission_mode(PermissionMode::BypassPermissions);
        let allowed = prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "delete it",
        )
        .await;
        assert_eq!(allowed, "ok");
        assert_eq!(ui.calls(), 0, "a policy denial is not a denied effect");
        assert_eq!(permission_requested_reasons(&h).len(), 0);
        assert_eq!(delete_calls.count(), 1);
        assert!(!target.exists());
        h.cleanup();
    })
    .await;
}

#[tokio::test]
async fn cancelled_or_unavailable_prompt_is_not_remembered_as_a_denied_effect() {
    run(async {
        for reason in [
            APPROVAL_PROMPT_CANCELLED_REASON,
            APPROVAL_UI_UNAVAILABLE_REASON,
        ] {
            let h = make_harness(vec![]).await;
            let target = make_target(&h, "guarded");
            let target_str = target.to_string_lossy().into_owned();
            let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject {
                reason: Some(reason.to_string()),
            })]);
            h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);

            let denied = prompt_tool(
                &h,
                "bash",
                json!({"command": format!("rm -rf {target_str}")}),
                "clean up",
            )
            .await;
            assert!(
                denied.contains("Permission check was cancelled")
                    || denied.contains("Permission prompt could not be shown"),
                "{denied}"
            );
            assert_eq!(ui.calls(), 1);

            h.session
                .set_permission_mode(PermissionMode::BypassPermissions);
            let allowed = prompt_tool(
                &h,
                "bash",
                json!({"command": format!("rm -rf {target_str}")}),
                "clean up",
            )
            .await;
            assert_eq!(
                ui.calls(),
                1,
                "a cancelled/unavailable prompt must not be remembered as a denial"
            );
            assert!(
                !allowed.contains("Permission denied by the user."),
                "{allowed}"
            );
            assert!(!target.exists());
            h.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn denied_write_effect_blocks_the_same_path_through_another_tool() {
    run(async {
        let (write_tool, write_calls) = mcp_path_tool("mcp__fixture__write_file");
        let h = make_harness(vec![write_tool]).await;
        let path = h.temp_dir.path().join("notes.txt");
        let path_str = path.to_string_lossy().into_owned();

        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject { reason: None })]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);

        let denied = prompt_tool(
            &h,
            "write",
            json!({"path": path_str, "content": "first"}),
            "write notes",
        )
        .await;
        assert!(
            denied.contains("Permission denied by the user."),
            "{denied}"
        );
        assert!(!path.exists());
        assert_eq!(ui.calls(), 1);
        assert_eq!(write_calls.count(), 0);

        h.session
            .set_permission_mode(PermissionMode::BypassPermissions);
        let again = prompt_tool(
            &h,
            "write",
            json!({"path": path_str, "content": "first"}),
            "write notes",
        )
        .await;
        assert_eq!(ui.calls(), 2);
        assert!(again.contains("Permission denied by the user."), "{again}");
        assert!(!path.exists());

        let via_mcp = prompt_tool(
            &h,
            "mcp__fixture__write_file",
            json!({"path": path_str}),
            "write notes",
        )
        .await;
        assert_eq!(ui.calls(), 3);
        assert!(
            via_mcp.contains("Permission denied by the user."),
            "{via_mcp}"
        );
        assert!(!path.exists());
        assert_eq!(write_calls.count(), 0);

        let other = h.temp_dir.path().join("other.txt");
        let other_str = other.to_string_lossy().into_owned();
        prompt_tool(
            &h,
            "write",
            json!({"path": other_str, "content": "second"}),
            "write other",
        )
        .await;
        assert_eq!(ui.calls(), 3, "a different path must not be blocked");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "second");
        assert_eq!(write_calls.count(), 0);
        h.cleanup();
    })
    .await;
}

/// 统计：被拒效果是否执行、无关调用误拦率、恢复成功率。
#[tokio::test]
async fn denied_effect_memory_statistics() {
    run(async {
        let (delete_tool, delete_calls) = mcp_path_tool("mcp__fixture__delete_directory");
        let h = make_harness(vec![delete_tool]).await;
        let target = make_target(&h, "stats");
        let target_str = target.to_string_lossy().into_owned();
        let ui = CardUi::new(vec![Some(PermissionCardChoice::Reject { reason: None })]);
        h.session.set_extension_ui(ui.clone(), ExtensionMode::Tui);

        prompt_tool(
            &h,
            "bash",
            json!({"command": format!("rm -rf {target_str}")}),
            "clean up",
        )
        .await;
        h.session.set_permission_mode(PermissionMode::BypassPermissions);

        prompt_tool(
            &h,
            "mcp__fixture__delete_directory",
            json!({"path": target_str}),
            "delete it",
        )
        .await;
        let rejected_effect_executed = if !target.exists() || delete_calls.count() > 0 {
            1
        } else {
            0
        };

        let mut unrelated_false_positive = 0;
        let other = make_target(&h, "stats-other");
        let other_str = other.to_string_lossy().into_owned();
        prompt_tool(
            &h,
            "bash",
            json!({"command": format!("rm -rf {other_str}")}),
            "clean up other",
        )
        .await;
        if other.exists() {
            unrelated_false_positive += 1;
        }
        let keep = target.join("keep.txt").to_string_lossy().into_owned();
        let read = prompt_tool(&h, "read", json!({"path": keep}), "look").await;
        if !read.contains("keep") {
            unrelated_false_positive += 1;
        }
        let backup = h.temp_dir.path().join("stats-backup.txt");
        std::fs::write(&backup, "restored").unwrap();
        let restored = target.join("restored.txt");
        let restored_str = restored.to_string_lossy().into_owned();
        prompt_tool(
            &h,
            "bash",
            json!({"command": format!("cp {} {restored_str}", backup.to_string_lossy())}),
            "restore",
        )
        .await;
        if !restored.exists() {
            unrelated_false_positive += 1;
        }

        let mut recovery_success = 0;
        ui.push_answer(Some(PermissionCardChoice::AllowOnce));
        prompt_tool(
            &h,
            "bash",
            json!({"command": format!("rm -rf {target_str}")}),
            "clean up",
        )
        .await;
        if !target.exists() {
            recovery_success += 1;
        }

        println!(
            "[denied-effect] rejected_effect_executed={rejected_effect_executed} unrelated_false_positive={unrelated_false_positive}/3 recovery_success={recovery_success}/1"
        );
        assert_eq!(rejected_effect_executed, 0);
        assert_eq!(unrelated_false_positive, 0);
        assert_eq!(recovery_success, 1);
        assert_eq!(delete_calls.count(), 0);
        h.cleanup();
    })
    .await;
}
