//! RPC-backed extension UI requests, pending replies, and timeout handling.

#[cfg(feature = "tui")]
use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::ui::{
    ASK_USER_DECLINED, ASK_USER_REQUIRES_UI, AskUserPromptAnswer, AskUserRequest,
    ExtensionUIDialogOptions, ExtensionUiContext, ExtensionWidgetOptions, NotifyKind,
    PermissionCardChoice, PermissionCardRequest, PlanApprovalChoice, PlanApprovalRequest,
    WidgetContent, WidgetPlacement,
};
#[cfg(feature = "tui")]
use kiana_ext_api::ui::{ThemeInfo, ThemeOrName, ThemeResult};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::legacy_output::write_timeout_warning;
use crate::rpc_types::{RpcExtensionUIRequest, RpcNotifyType, RpcWidgetPlacement};

use super::js_values::{is_truthy, js_number_string};
use super::lock;

mod permission;
mod plan;

/// 登记了 pending 请求的清理守卫。
///
/// `dialog` / `editor_dialog` 的 future 可能在等待期间被丢弃（扩展任务随 session
/// 替换/`LocalSet` 拆除而中止）。仅靠正常路径末尾的 `remove` 会把这个 UUID 和 oneshot
/// sender 永久留在 map 里；Drop 保证任何退出路径都会移除。
struct PendingRequest {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    id: String,
    on_cancel: Option<Arc<SendDialog>>,
}

impl Drop for PendingRequest {
    fn drop(&mut self) {
        // The transport already removes a request before sending its reply.
        // A remaining entry indicates timeout, cancellation or another client
        // deciding a worker approval through the broker.
        let unresolved = lock(&self.pending).remove(&self.id).is_some();
        if unresolved && let Some(send) = &self.on_cancel {
            send(&json!({"type":"extension_ui_closed","id":self.id}));
        }
    }
}

type SendUiRequest = dyn Fn(&RpcExtensionUIRequest) -> bool + Send + Sync;
pub(super) type SendDialog = dyn Fn(&Value) -> bool + Send + Sync;

/// RPC 模式的 [`ExtensionUiContext`] 实现（TS 的 `createExtensionUIContext()`）。
///
/// 每次 `rebindSession()` 新建一个，pending map 与服务器共用。
#[derive(Clone)]
pub(super) struct RpcUiContext {
    send_request: Arc<SendUiRequest>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    send_dialog: Option<Arc<SendDialog>>,
    worker: bool,
    mcp_recovery_commands: bool,
}

impl RpcUiContext {
    pub(super) fn new(
        send_request: Arc<SendUiRequest>,
        pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
        send_dialog: Option<Arc<SendDialog>>,
    ) -> Self {
        Self {
            send_request,
            pending,
            send_dialog,
            worker: false,
            mcp_recovery_commands: false,
        }
    }

    pub(super) fn worker(&self) -> Self {
        Self {
            worker: true,
            ..self.clone()
        }
    }

    pub(super) fn with_mcp_recovery_commands(mut self, supported: bool) -> Self {
        self.mcp_recovery_commands = supported;
        self
    }

    /// Reports whether the transport can receive a response to this request.
    fn send(&self, request: &RpcExtensionUIRequest) -> bool {
        (self.send_request)(request)
    }

    /// `createDialogPromise`：signal 已中止 -> 默认值且不发请求；否则登记 pending 后写出，
    /// 在 response / timeout / signal 三者中最先到达者上解析（timeout 与 abort 都返回默认值）。
    async fn dialog<T>(
        &self,
        opts: Option<ExtensionUIDialogOptions>,
        default: T,
        build: impl FnOnce(&str) -> RpcExtensionUIRequest,
        parse: impl FnOnce(&Value) -> T,
    ) -> T {
        self.wait_for_dialog(opts, default, |id| self.send(&build(id)), parse)
            .await
    }

    async fn wait_for_dialog<T>(
        &self,
        opts: Option<ExtensionUIDialogOptions>,
        default: T,
        send: impl FnOnce(&str) -> bool,
        parse: impl FnOnce(&Value) -> T,
    ) -> T {
        if let Some(signal) = opts.as_ref().and_then(|opts| opts.signal.as_ref())
            && signal.is_cancelled()
        {
            return default;
        }
        let id = Uuid::new_v4().to_string();
        let (sender, receiver) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), sender);
        // guard 持有一份 Arc；future 被取消时也会把 id 从 pending 里移除。
        let pending_guard = PendingRequest {
            pending: Arc::clone(&self.pending),
            id: id.clone(),
            on_cancel: self.send_dialog.clone(),
        };
        if !send(&id) {
            return default;
        }

        let signal = opts.as_ref().and_then(|opts| opts.signal.clone());
        let timeout = opts
            .as_ref()
            .and_then(|opts| opts.timeout)
            .filter(|timeout| *timeout != 0.0 && !timeout.is_nan());
        if let Some(timeout) = timeout {
            warn_timeout_delay(timeout);
        }
        let response = match (signal, timeout) {
            (Some(signal), Some(timeout)) => {
                tokio::select! {
                    biased;
                    () = signal.cancelled() => None,
                    value = receiver => value.ok(),
                    () = tokio::time::sleep(timeout_duration(timeout)) => None,
                }
            }
            (Some(signal), None) => {
                tokio::select! {
                    biased;
                    () = signal.cancelled() => None,
                    value = receiver => value.ok(),
                }
            }
            (None, Some(timeout)) => {
                tokio::select! {
                    biased;
                    value = receiver => value.ok(),
                    () = tokio::time::sleep(timeout_duration(timeout)) => None,
                }
            }
            (None, None) => receiver.await.ok(),
        };
        // 正常路径也走 guard：显式释放，避免再把 id 留在 map 里。
        drop(pending_guard);
        match response {
            Some(response) => parse(&response),
            None => default,
        }
    }

    /// `editor(title, prefill?)`：无 timeout / signal 支持。
    async fn editor_dialog(&self, title: &str, prefill: Option<&str>) -> Option<String> {
        let id = Uuid::new_v4().to_string();
        let (sender, receiver) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), sender);
        let pending_guard = PendingRequest {
            pending: Arc::clone(&self.pending),
            id: id.clone(),
            on_cancel: self.send_dialog.clone(),
        };
        if !self.send(&RpcExtensionUIRequest::editor(
            id.clone(),
            title,
            prefill.map(str::to_owned),
        )) {
            return None;
        }
        let response = receiver.await.ok();
        drop(pending_guard);
        response.as_ref().and_then(parse_string_response)
    }
}

/// `parseResponse`（select / input / editor）：`cancelled` 真值 -> `None`；
/// 否则 `"value" in r ? r.value : undefined`。
///
/// 已知跨 crate 缺口：TS 原样返回 `r.value`（可能是 `null`/数字/对象）；冻结的
/// [`ExtensionUiContext::select`] 返回 `Option<String>`，无法承载非字符串值，这里只能
/// 映射为 `None`（JS 侧表现为 `undefined`）。需要 kiana-ext-api 改成 `Value` 才能完全对齐。
fn parse_string_response(response: &Value) -> Option<String> {
    let map = response.as_object()?;
    if is_truthy(map.get("cancelled")) {
        return None;
    }
    map.get("value").and_then(Value::as_str).map(str::to_owned)
}

/// `parseResponse`（confirm）：`cancelled` 真值 -> `false`；否则 `confirmed` 的真值。
///
/// TS 原样返回 `r.confirmed`（类型声明是 boolean，运行时未校验）。Rust 的 trait 返回 `bool`，
/// 因此按 JS 真值映射（`1`/`"yes"`/对象 -> true，`0`/`""`/`null`/缺失 -> false），与调用方
/// `if (confirmed)` 的语义一致；`confirmed === true` 之类的严格比较无法复刻（冻结签名）。
fn parse_confirm_response(response: &Value) -> bool {
    let Some(map) = response.as_object() else {
        return false;
    };
    if is_truthy(map.get("cancelled")) {
        return false;
    }
    map.get("confirmed")
        .is_some_and(|value| is_truthy(Some(value)))
}

/// `setTimeout` 的等价时长。Node 内部把 `!(delay >= 1 && delay <= TIMEOUT_MAX)` 的
/// 延迟（负数、0、`NaN`、`Infinity`、超过 2^31-1）统一改成 **1ms**；调用点已按
/// `if (opts?.timeout)` 过滤掉 0/NaN，这里仍按同一规则处理其余值。
fn timeout_duration(milliseconds: f64) -> std::time::Duration {
    const TIMEOUT_MAX: f64 = 2_147_483_647.0;
    if !(1.0..=TIMEOUT_MAX).contains(&milliseconds) {
        return std::time::Duration::from_millis(1);
    }
    std::time::Duration::from_secs_f64(milliseconds / 1000.0)
}

/// Node 对负延迟只发一次 `TimeoutNegativeWarning`（进程级去重），见 v26
/// `lib/internal/timers.js`；溢出警告则每次调用都发。
static NEGATIVE_TIMEOUT_WARNING_EMITTED: AtomicBool = AtomicBool::new(false);
/// Node 只在进程的第一条警告后追加 `(Use node --trace-warnings ...)` 提示行。
static TIMEOUT_WARNING_HINT_PRINTED: AtomicBool = AtomicBool::new(false);

/// 复刻 Node `setTimeout` 对越界延迟的 stderr 警告（`process.emitWarning` 的默认文本）。
///
/// 负数 -> `TimeoutNegativeWarning`（每个进程仅第一条）；`> 2^31-1`（含 `Infinity`）
/// -> `TimeoutOverflowWarning`（每条都发）；`0 < delay < 1` 静默钳到 1ms。
/// 调用点已经保证 `delay` 是 JS 真值（非 0、非 `NaN`）。Node 的 `--trace-warnings`
/// 会额外打印 V8 调用栈，Rust 进程没有等价的 JS 栈，这里只输出默认三行。
fn warn_timeout_delay(milliseconds: f64) {
    if std::env::var_os("NODE_NO_WARNINGS").is_some_and(|value| value == "1") {
        return;
    }
    const TIMEOUT_MAX: f64 = 2_147_483_647.0;
    let (name, message) = if milliseconds > TIMEOUT_MAX {
        (
            "TimeoutOverflowWarning",
            format!(
                "{} does not fit into a 32-bit signed integer.",
                js_number_string(milliseconds)
            ),
        )
    } else if milliseconds < 0.0 {
        if NEGATIVE_TIMEOUT_WARNING_EMITTED.swap(true, Ordering::SeqCst) {
            return;
        }
        (
            "TimeoutNegativeWarning",
            format!("{} is a negative number.", js_number_string(milliseconds)),
        )
    } else {
        return;
    };
    let include_hint = !TIMEOUT_WARNING_HINT_PRINTED.swap(true, Ordering::SeqCst);
    write_timeout_warning(name, &message, include_hint);
}

impl ExtensionUiContext for RpcUiContext {
    fn supports_mcp_recovery_commands(&self) -> bool {
        self.mcp_recovery_commands && !self.worker
    }

    fn supports_shell_retry(&self) -> bool {
        self.send_dialog.is_some() && !self.worker
    }

    fn permission_card(
        &self,
        request: PermissionCardRequest,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        self.permission_card_with_options(request, None)
    }

    fn permission_card_with_options(
        &self,
        request: PermissionCardRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<PermissionCardChoice>> {
        self.permission_dialog(request, opts)
    }

    fn plan_approval(
        &self,
        request: PlanApprovalRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<PlanApprovalChoice, String>> {
        self.plan_dialog(request, opts)
    }

    fn ask_user(
        &self,
        request: AskUserRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<Vec<AskUserPromptAnswer>, String>> {
        let Some(send) = self.send_dialog.as_ref() else {
            return Box::pin(async { Err(ASK_USER_REQUIRES_UI.into()) });
        };
        Box::pin(async move {
            self.wait_for_dialog(
                opts,
                None,
                |id| {
                    // 只在挂起提问时带 pending：blocking 的老客户端（deny_unknown_fields）仍能解析。
                    let mut packet = json!({
                        "type":"extension_ui_request","method":"ask_user","id":id,
                        "questions":request.questions,
                    });
                    if request.pending {
                        packet["pending"] = json!(true);
                    }
                    send(&packet)
                },
                |reply| {
                    if is_truthy(reply.get("cancelled")) {
                        return None;
                    }
                    let answers: Vec<AskUserPromptAnswer> =
                        serde_json::from_value(reply["value"].clone()).ok()?;
                    (answers.len() == request.questions.len()).then_some(answers)
                },
            )
            .await
            .ok_or_else(|| ASK_USER_DECLINED.to_owned())
        })
    }

    fn select(
        &self,
        title: &str,
        options: &[String],
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        let title = title.to_string();
        let options = options.to_vec();
        let timeout = opts.as_ref().and_then(|opts| opts.timeout);
        Box::pin(async move {
            self.dialog(
                opts,
                None,
                |id| RpcExtensionUIRequest::select(id, title, options, timeout),
                parse_string_response,
            )
            .await
        })
    }

    fn confirm(
        &self,
        title: &str,
        message: &str,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, bool> {
        let title = title.to_string();
        let message = message.to_string();
        let timeout = opts.as_ref().and_then(|opts| opts.timeout);
        Box::pin(async move {
            self.dialog(
                opts,
                false,
                |id| RpcExtensionUIRequest::confirm(id, title, message, timeout),
                parse_confirm_response,
            )
            .await
        })
    }

    fn input(
        &self,
        title: &str,
        placeholder: Option<&str>,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        let title = title.to_string();
        let placeholder = placeholder.map(str::to_owned);
        let timeout = opts.as_ref().and_then(|opts| opts.timeout);
        Box::pin(async move {
            self.dialog(
                opts,
                None,
                |id| RpcExtensionUIRequest::input(id, title, placeholder, timeout),
                parse_string_response,
            )
            .await
        })
    }

    fn notify(&self, message: &str, kind: Option<NotifyKind>) {
        self.send(&RpcExtensionUIRequest::notify(
            Uuid::new_v4().to_string(),
            message,
            kind.map(notify_type_value),
        ));
    }

    fn on_terminal_input(&self, _handler: kiana_ext_api::ui::TerminalInputHandler) -> Unsubscribe {
        Box::new(|| {})
    }

    fn set_status(&self, key: &str, text: Option<&str>) {
        self.send(&RpcExtensionUIRequest::set_status(
            Uuid::new_v4().to_string(),
            key,
            text.map(str::to_owned),
        ));
    }

    fn set_working_message(&self, _message: Option<&str>) {}

    fn set_working_visible(&self, _visible: bool) {}

    fn set_working_indicator(&self, _options: Option<kiana_ext_api::ui::WorkingIndicatorOptions>) {}

    fn set_hidden_thinking_label(&self, _label: Option<&str>) {}

    fn set_widget(
        &self,
        key: &str,
        content: Option<WidgetContent>,
        options: Option<ExtensionWidgetOptions>,
    ) {
        // 组件工厂不发出任何记录（RPC 没有 TUI）。
        let lines = match content {
            None => None,
            Some(WidgetContent::Lines(lines)) => Some(lines),
            #[cfg(feature = "tui")]
            Some(WidgetContent::Component(_)) => return,
        };
        let placement = options
            .and_then(|options| options.placement)
            .map(widget_placement_value);
        self.send(&RpcExtensionUIRequest::set_widget(
            Uuid::new_v4().to_string(),
            key,
            lines,
            placement,
        ));
    }

    #[cfg(feature = "tui")]
    fn set_footer(&self, _factory: Option<kiana_ext_api::ui::FooterFactory>) {}

    #[cfg(feature = "tui")]
    fn set_header(&self, _factory: Option<kiana_ext_api::ui::HeaderFactory>) {}

    fn set_title(&self, title: &str) {
        self.send(&RpcExtensionUIRequest::set_title(
            Uuid::new_v4().to_string(),
            title,
        ));
    }

    #[cfg(feature = "tui")]
    fn custom(
        &self,
        _factory: kiana_ext_api::ui::CustomFactory,
        _options: Option<kiana_ext_api::ui::CustomOptions>,
    ) -> LocalBoxFuture<'_, Box<dyn Any + Send>> {
        // TS: `async () => undefined as never`。
        Box::pin(async { Box::new(()) as Box<dyn Any + Send> })
    }

    fn paste_to_editor(&self, text: &str) {
        self.set_editor_text(text);
    }

    fn set_editor_text(&self, text: &str) {
        self.send(&RpcExtensionUIRequest::set_editor_text(
            Uuid::new_v4().to_string(),
            text,
        ));
    }

    fn get_editor_text(&self) -> String {
        String::new()
    }

    fn editor(&self, title: &str, prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>> {
        let title = title.to_string();
        let prefill = prefill.map(str::to_owned);
        Box::pin(async move { self.editor_dialog(&title, prefill.as_deref()).await })
    }

    #[cfg(feature = "tui")]
    fn add_autocomplete_provider(&self, _factory: kiana_ext_api::ui::AutocompleteProviderFactory) {}

    #[cfg(feature = "tui")]
    fn set_editor_component(&self, _factory: Option<kiana_ext_api::ui::EditorFactory>) {}

    #[cfg(feature = "tui")]
    fn get_editor_component(&self) -> Option<kiana_ext_api::ui::EditorFactory> {
        None
    }

    #[cfg(feature = "tui")]
    fn theme(&self) -> Arc<kiana_tui::theme::theme::Theme> {
        global_theme()
    }

    #[cfg(feature = "tui")]
    fn get_all_themes(&self) -> Vec<ThemeInfo> {
        Vec::new()
    }

    #[cfg(feature = "tui")]
    fn get_theme(&self, _name: &str) -> Option<kiana_tui::theme::theme::Theme> {
        None
    }

    #[cfg(feature = "tui")]
    fn set_theme(&self, _theme: ThemeOrName) -> ThemeResult {
        ThemeResult {
            success: false,
            error: Some("Theme switching not supported in RPC mode".to_string()),
        }
    }

    fn get_tools_expanded(&self) -> bool {
        false
    }

    fn set_tools_expanded(&self, _expanded: bool) {}
}

/// 当前全局主题（与 `kiana_extensions::runner::noop_ui::global_theme` 同法：每次访问重新读取
/// [`kiana_tui::theme::theme::current_theme`]，未初始化时克隆内置 `dark` 回退实例，不保留任何
/// 静态历史表）。
///
/// 已知跨 crate 缺口（spec §8.4 第 12 项）：TS 的 `theme` 是 Proxy，未 `initTheme()` 时读取
/// 任意属性抛 `Theme not initialized. Call initTheme() first.`。`ExtensionUiContext::theme`
/// 返回 `Arc<Theme>`，没有错误通道（无法表达该异常）；而且扩展实际拿到的是 `kiana-extensions`
/// 的 JS 桥（`ui::theme_value_from_ref` → `live_theme_value`），同样回退内置 `dark`。
#[cfg(feature = "tui")]
fn global_theme() -> Arc<kiana_tui::theme::theme::Theme> {
    use std::sync::LazyLock;

    static FALLBACK_THEME: LazyLock<Arc<kiana_tui::theme::theme::Theme>> = LazyLock::new(|| {
        kiana_tui::theme::theme::get_theme_by_name("dark")
            .expect("the builtin dark theme must always be available")
    });

    kiana_tui::theme::theme::current_theme().unwrap_or_else(|| Arc::clone(&FALLBACK_THEME))
}

fn notify_type_value(kind: NotifyKind) -> RpcNotifyType {
    match kind {
        NotifyKind::Info => RpcNotifyType::Info,
        NotifyKind::Warning => RpcNotifyType::Warning,
        NotifyKind::Error => RpcNotifyType::Error,
    }
}

fn widget_placement_value(placement: WidgetPlacement) -> RpcWidgetPlacement {
    match placement {
        WidgetPlacement::AboveEditor => RpcWidgetPlacement::AboveEditor,
        WidgetPlacement::BelowEditor => RpcWidgetPlacement::BelowEditor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> PermissionCardRequest {
        PermissionCardRequest {
            tool_name: "bash".into(),
            builtin: true,
            args: json!({"command": "x".repeat(500)}),
            cwd: "/work".into(),
            decision_reason: "Work #2".into(),
            dangerous: true,
            always_scopes: vec![],
            read_directory: None,
            read_mentioned: false,
        }
    }

    #[tokio::test]
    async fn worker_card_preserves_arguments_and_closes_on_broker_cancellation() {
        let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
        let ui = RpcUiContext::new(
            Arc::new(|_| panic!("unexpected legacy select")),
            Default::default(),
            Some(Arc::new(move |packet| sender.send(packet.clone()).is_ok())),
        )
        .worker();
        let mut prompt = ui.permission_card(card());
        assert!(futures::poll!(&mut prompt).is_pending());
        let packet = received.try_recv().unwrap();
        assert_eq!(packet["worker"], true);
        assert_eq!(packet["builtin"], true);
        assert_eq!(packet["args"], card().args);
        drop(prompt);
        assert!(lock(&ui.pending).is_empty());
        assert_eq!(
            received.try_recv().unwrap(),
            json!({"type":"extension_ui_closed","id":packet["id"]})
        );
    }

    #[tokio::test]
    async fn structured_ask_user_sends_pending_only_for_pending_requests() {
        let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
        let ui = RpcUiContext::new(
            Arc::new(|_| panic!("unexpected legacy request")),
            Default::default(),
            Some(Arc::new(move |packet| sender.send(packet.clone()).is_ok())),
        );
        for pending in [false, true] {
            let request: AskUserRequest = serde_json::from_value(json!({
                "questions": [{"question": "Which target?", "header": "Tests",
                    "options": [{"label": "Unit"}]}], "pending": pending
            }))
            .unwrap();
            let mut dialog = ui.ask_user(request, None);
            assert!(futures::poll!(&mut dialog).is_pending());
            let packet = received.try_recv().unwrap();
            assert_eq!(packet["method"], "ask_user");
            if pending {
                assert_eq!(packet["pending"], true);
            } else {
                assert!(packet.get("pending").is_none());
            }
            let id = packet["id"].as_str().unwrap();
            let reply = lock(&ui.pending).remove(id).unwrap();
            reply
                .send(json!({"value": [{"selectedIndices": [0], "other": null}]}))
                .unwrap();
            assert_eq!(
                dialog.await.unwrap(),
                vec![AskUserPromptAnswer {
                    selected_indices: vec![0],
                    other: None,
                }]
            );
        }
    }

    #[tokio::test]
    async fn closed_transport_rejects_commands_and_declines_questions() {
        let ui = RpcUiContext::new(
            Arc::new(|_| false),
            Default::default(),
            Some(Arc::new(|_| false)),
        );
        assert!(matches!(
            ui.permission_card(card()).await,
            Some(PermissionCardChoice::Reject { .. })
        ));
        let request = AskUserRequest {
            questions: vec![],
            pending: false,
        };
        assert_eq!(
            ui.ask_user(request, None).await.unwrap_err(),
            ASK_USER_DECLINED
        );
        assert!(lock(&ui.pending).is_empty());
    }

    #[tokio::test]
    async fn regular_rpc_keeps_legacy_select_and_no_structured_questions() {
        let ui = RpcUiContext::new(
            Arc::new(|req| {
                assert_eq!(req.method.as_str(), "select");
                true
            }),
            Default::default(),
            None,
        );
        let mut prompt = ui.permission_card(card());
        assert!(futures::poll!(&mut prompt).is_pending());
        drop(prompt);
        let request = AskUserRequest {
            questions: vec![],
            pending: false,
        };
        assert_eq!(
            ui.ask_user(request, None).await.unwrap_err(),
            ASK_USER_REQUIRES_UI
        );
    }
}
