//! Matches daemon UI requests to pending replies from the client.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use kiana_core::event_bus::Unsubscribe;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::ui::{
    ASK_USER_DECLINED, AskUserPromptAnswer, AskUserRequest, ExtensionUIDialogOptions,
    ExtensionUiContext, ExtensionWidgetOptions, NotifyKind, PlanApprovalChoice,
    PlanApprovalRequest, PlanReviewResponse, TerminalInputHandler, WidgetContent,
    WorkingIndicatorOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::daemon::body::read_rpc_body;
use crate::daemon::control::json_status;
use crate::daemon::{ServerBody, json_response};
use crate::event_feed::{EventChannel, EventFeed};
use crate::lock_unpoisoned;

pub(super) const RESPOND_PATH: &str = "/extension/ui/respond";
pub(super) const PENDING_PATH: &str = "/extension/ui/pending";
pub(super) const UI_REQUEST: &str = "extension.ui.request";
pub(super) const UI_CLOSED: &str = "extension.ui.closed";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
mod planning;

const MAX_PENDING: usize = 128;

#[derive(Default)]
pub(super) struct UiBridge {
    pending: Mutex<HashMap<Uuid, Pending>>,
}

struct Pending {
    expected: AnswerKind,
    view: Option<Value>,
    sender: oneshot::Sender<Answer>,
    deadline: Option<Instant>,
    signal: CancellationToken,
    shutdown: CancellationToken,
}

enum AnswerKind {
    Confirm,
    Text,
    Select(Vec<String>),
    AskUser(AskUserRequest),
    PlanApproval,
}

enum Answer {
    Confirmed(bool),
    Text(String),
    Cancelled,
    Questions(Vec<AskUserPromptAnswer>),
    Plan(PlanReviewResponse),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    request_id: String,
    #[serde(default)]
    cancelled: bool,
    confirmed: Option<bool>,
    value: Option<String>,
    answers: Option<Vec<AskUserPromptAnswer>>,
    feedback: Option<String>,
}

impl Reply {
    fn answer(self, expected: &AnswerKind) -> Option<Answer> {
        if self.cancelled {
            return (self.confirmed.is_none()
                && self.value.is_none()
                && self.answers.is_none()
                && self.feedback.is_none())
            .then_some(Answer::Cancelled);
        }
        if self.feedback.as_ref().is_some_and(|text| {
            !matches!(expected, AnswerKind::PlanApproval)
                || self.value.as_deref() != Some("keep_planning")
                || text.trim().is_empty()
                || text.len() > 8192
        }) {
            return None;
        }
        if let Some(answers) = self.answers {
            return match expected {
                AnswerKind::AskUser(request)
                    if self.confirmed.is_none()
                        && self.value.is_none()
                        && planning::valid_answers(request, &answers) =>
                {
                    Some(Answer::Questions(answers))
                }
                _ => None,
            };
        }
        match (self.confirmed, self.value, expected) {
            (Some(value), None, AnswerKind::Confirm) => Some(Answer::Confirmed(value)),
            (None, Some(value), AnswerKind::Text) => Some(Answer::Text(value)),
            (None, Some(value), AnswerKind::Select(options)) if options.contains(&value) => {
                Some(Answer::Text(value))
            }
            (None, Some(value), AnswerKind::PlanApproval) => match value.as_str() {
                "accept_manual" => Some(Answer::Plan(PlanReviewResponse {
                    choice: PlanApprovalChoice::AcceptManual,
                    feedback: None,
                })),
                "keep_planning" => Some(Answer::Plan(PlanReviewResponse {
                    choice: PlanApprovalChoice::KeepPlanning,
                    feedback: self.feedback,
                })),
                _ => None,
            },
            _ => None,
        }
    }
}

impl UiBridge {
    pub(super) async fn respond(
        &self,
        request: Request<Incoming>,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Response<ServerBody> {
        let body = match read_rpc_body(request.into_body(), cancel, timeout).await {
            Ok(body) => body,
            Err(response) => return *response,
        };
        let Some(reply) = std::str::from_utf8(&body)
            .ok()
            .and_then(|text| kiana_json::parse_native(text).ok())
            .and_then(|value| serde_json::from_value::<Reply>(value).ok())
        else {
            return invalid_response();
        };
        let Ok(id) = Uuid::parse_str(&reply.request_id) else {
            return invalid_response();
        };
        let (sender, answer) = {
            let mut pending = lock_unpoisoned(&self.pending);
            let Some(entry) = pending.get(&id) else {
                return missing_request();
            };
            if entry
                .deadline
                .is_some_and(|deadline| deadline <= Instant::now())
                || entry.signal.is_cancelled()
                || entry.shutdown.is_cancelled()
            {
                pending.remove(&id);
                return missing_request();
            }
            let Some(answer) = reply.answer(&entry.expected) else {
                return invalid_response();
            };
            let entry = pending.remove(&id).expect("pending is locked");
            (entry.sender, answer)
        };
        if sender.send(answer).is_err() {
            return missing_request();
        }
        json_response(&json!({"ok": true}))
    }
}

fn invalid_response() -> Response<ServerBody> {
    json_status(
        StatusCode::BAD_REQUEST,
        &json!({"code": "E_INVALID_PARAMS", "message": "Invalid extension UI response"}),
    )
}

fn missing_request() -> Response<ServerBody> {
    json_status(
        StatusCode::NOT_FOUND,
        &json!({"code": "E_NOT_FOUND", "message": "Extension UI request is no longer pending"}),
    )
}

#[derive(Serialize)]
struct UiEvent<'a> {
    request_id: String,
    space_id: &'a str,
    session_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout_ms: Option<u64>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    request: Option<UiRequest>,
}

#[derive(Clone, Serialize)]
#[serde(tag = "method", rename_all = "snake_case")]
enum UiRequest {
    AskUser {
        request: AskUserRequest,
    },
    PlanApproval {
        strict: bool,
    },

    Confirm {
        title: String,
        message: String,
    },
    Select {
        title: String,
        options: Vec<String>,
    },
    Input {
        title: String,
        placeholder: Option<String>,
    },
    Editor {
        title: String,
        prefill: Option<String>,
    },
    Notify {
        message: String,
        level: &'static str,
    },
    SetStatus {
        key: String,
        text: Option<String>,
    },
}

struct Dialog<'a> {
    ui: &'a HttpExtensionUiContext,
    id: Uuid,
}

impl Drop for Dialog<'_> {
    fn drop(&mut self) {
        lock_unpoisoned(&self.ui.bridge.pending).remove(&self.id);
        self.ui.publish(UI_CLOSED, self.id, None, None);
    }
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending::<()>().await,
    }
}

pub(super) struct HttpExtensionUiContext {
    bridge: Arc<UiBridge>,
    feed: EventFeed,
    space_id: String,
    session_id: String,
    shutdown: CancellationToken,
    #[cfg(feature = "tui")]
    fallback: Arc<dyn ExtensionUiContext>,
}

impl HttpExtensionUiContext {
    pub(super) fn new(
        bridge: Arc<UiBridge>,
        feed: EventFeed,
        space_id: String,
        session_id: String,
        shutdown: CancellationToken,
    ) -> Self {
        Self {
            bridge,
            feed,
            space_id,
            session_id,
            shutdown,
            #[cfg(feature = "tui")]
            fallback: kiana_extensions::runner::noop_ui::no_op_ui_context(),
        }
    }

    fn publish(
        &self,
        kind: &str,
        id: Uuid,
        request: Option<UiRequest>,
        timeout: Option<Duration>,
    ) -> bool {
        self.feed
            .publish(
                EventChannel::Volatile,
                kind,
                &self.event(id, request, timeout),
            )
            .is_ok()
    }

    fn event(&self, id: Uuid, request: Option<UiRequest>, timeout: Option<Duration>) -> Value {
        let sensitive = matches!(request, Some(UiRequest::AskUser { .. }));
        let mut event = json!(UiEvent {
            request_id: id.to_string(),
            space_id: &self.space_id,
            session_id: &self.session_id,
            timeout_ms: timeout.map(|duration| duration.as_millis() as u64),
            request,
        });
        if sensitive {
            kiana_session_core::work_protocol::sanitize::sanitize_display(
                &mut event["request"],
                &[],
            );
        }
        event
    }

    async fn dialog(
        &self,
        request: UiRequest,
        expected: AnswerKind,
        options: Option<ExtensionUIDialogOptions>,
    ) -> Option<Answer> {
        let options = options.unwrap_or_default();
        let signal = options.signal.unwrap_or_default();
        // Plan and question dialogs can be recovered by an authorized client
        // after a connection drops. Generic extension UI retains its policy.
        let recoverable = matches!(
            request,
            UiRequest::AskUser { .. } | UiRequest::PlanApproval { .. }
        );
        if self.shutdown.is_cancelled()
            || signal.is_cancelled()
            || (!recoverable && self.feed.subscriber_count() == 0)
        {
            return None;
        }
        // 挂起的提问不设短超时：记录可以挂很久，等用户迟答。
        let pending_question =
            matches!(&request, UiRequest::AskUser { request } if request.pending);
        let timeout = (!pending_question).then(|| {
            options
                .timeout
                .filter(|ms| ms.is_finite() && *ms > 0.0)
                .map_or(DEFAULT_TIMEOUT, |ms| {
                    Duration::from_secs_f64(ms.clamp(1.0, 2_147_483_647.0) / 1000.0)
                })
        });
        let id = Uuid::new_v4();
        let (sender, receiver) = oneshot::channel();
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let view = recoverable.then(|| self.event(id, Some(request.clone()), timeout));

        {
            let mut pending = lock_unpoisoned(&self.bridge.pending);
            if pending.len() >= MAX_PENDING {
                return None;
            }
            pending.insert(
                id,
                Pending {
                    expected,
                    view,
                    sender,
                    deadline,
                    signal: signal.clone(),
                    shutdown: self.shutdown.clone(),
                },
            );
        }
        let _dialog = Dialog { ui: self, id };
        if !self.publish(UI_REQUEST, id, Some(request), timeout) && !recoverable {
            return None;
        }
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => None,
            () = signal.cancelled() => None,
            answer = receiver => answer.ok(),
            () = wait_until(deadline) => None,
        }
    }

    fn text_dialog(
        &self,
        request: UiRequest,
        expected: AnswerKind,
        options: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        Box::pin(async move {
            match self.dialog(request, expected, options).await {
                Some(Answer::Text(value)) => Some(value),
                _ => None,
            }
        })
    }
}

impl ExtensionUiContext for HttpExtensionUiContext {
    fn ask_user(
        &self,
        request: AskUserRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<Vec<AskUserPromptAnswer>, String>> {
        planning::ask_user(self, request, opts)
    }

    fn plan_approval(
        &self,
        request: PlanApprovalRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<PlanApprovalChoice, String>> {
        Box::pin(async move {
            self.review_plan(request, opts)
                .await
                .map(|review| review.choice)
        })
    }

    fn review_plan(
        &self,
        request: PlanApprovalRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<PlanReviewResponse, String>> {
        planning::review_plan(self, request, opts)
    }

    fn select(
        &self,
        title: &str,
        options: &[String],
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        self.text_dialog(
            UiRequest::Select {
                title: title.into(),
                options: options.to_vec(),
            },
            AnswerKind::Select(options.to_vec()),
            opts,
        )
    }

    fn confirm(
        &self,
        title: &str,
        message: &str,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, bool> {
        let request = UiRequest::Confirm {
            title: title.into(),
            message: message.into(),
        };
        Box::pin(async move {
            matches!(
                self.dialog(request, AnswerKind::Confirm, opts).await,
                Some(Answer::Confirmed(true))
            )
        })
    }

    fn input(
        &self,
        title: &str,
        placeholder: Option<&str>,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Option<String>> {
        self.text_dialog(
            UiRequest::Input {
                title: title.into(),
                placeholder: placeholder.map(str::to_owned),
            },
            AnswerKind::Text,
            opts,
        )
    }

    fn editor(&self, title: &str, prefill: Option<&str>) -> LocalBoxFuture<'_, Option<String>> {
        self.text_dialog(
            UiRequest::Editor {
                title: title.into(),
                prefill: prefill.map(str::to_owned),
            },
            AnswerKind::Text,
            None,
        )
    }

    fn notify(&self, message: &str, kind: Option<NotifyKind>) {
        let level = match kind {
            None | Some(NotifyKind::Info) => "info",
            Some(NotifyKind::Warning) => "warning",
            Some(NotifyKind::Error) => "error",
        };
        self.publish(
            UI_REQUEST,
            Uuid::new_v4(),
            Some(UiRequest::Notify {
                message: message.into(),
                level,
            }),
            None,
        );
    }

    fn set_status(&self, key: &str, text: Option<&str>) {
        self.publish(
            UI_REQUEST,
            Uuid::new_v4(),
            Some(UiRequest::SetStatus {
                key: key.into(),
                text: text.map(str::to_owned),
            }),
            None,
        );
    }

    fn on_terminal_input(&self, _: TerminalInputHandler) -> Unsubscribe {
        Box::new(|| {})
    }
    fn set_working_message(&self, _: Option<&str>) {}
    fn set_working_visible(&self, _: bool) {}
    fn set_working_indicator(&self, _: Option<WorkingIndicatorOptions>) {}
    fn set_hidden_thinking_label(&self, _: Option<&str>) {}
    fn set_widget(&self, _: &str, _: Option<WidgetContent>, _: Option<ExtensionWidgetOptions>) {}
    fn set_title(&self, _: &str) {}
    fn paste_to_editor(&self, _: &str) {}
    fn set_editor_text(&self, _: &str) {}
    fn get_editor_text(&self) -> String {
        String::new()
    }
    fn get_tools_expanded(&self) -> bool {
        false
    }
    fn set_tools_expanded(&self, _: bool) {}

    #[cfg(feature = "tui")]
    fn set_footer(&self, _: Option<kiana_ext_api::ui::FooterFactory>) {}
    #[cfg(feature = "tui")]
    fn set_header(&self, _: Option<kiana_ext_api::ui::HeaderFactory>) {}
    #[cfg(feature = "tui")]
    fn custom(
        &self,
        _: kiana_ext_api::ui::CustomFactory,
        _: Option<kiana_ext_api::ui::CustomOptions>,
    ) -> LocalBoxFuture<'_, Box<dyn std::any::Any + Send>> {
        Box::pin(async { Box::new(()) as Box<dyn std::any::Any + Send> })
    }
    #[cfg(feature = "tui")]
    fn add_autocomplete_provider(&self, _: kiana_ext_api::ui::AutocompleteProviderFactory) {}
    #[cfg(feature = "tui")]
    fn set_editor_component(&self, _: Option<kiana_ext_api::ui::EditorFactory>) {}
    #[cfg(feature = "tui")]
    fn get_editor_component(&self) -> Option<kiana_ext_api::ui::EditorFactory> {
        None
    }
    #[cfg(feature = "tui")]
    fn theme(&self) -> Arc<kiana_tui::theme::theme::Theme> {
        self.fallback.theme()
    }
    #[cfg(feature = "tui")]
    fn get_all_themes(&self) -> Vec<kiana_ext_api::ui::ThemeInfo> {
        self.fallback.get_all_themes()
    }
    #[cfg(feature = "tui")]
    fn get_theme(&self, name: &str) -> Option<kiana_tui::theme::theme::Theme> {
        self.fallback.get_theme(name)
    }
    #[cfg(feature = "tui")]
    fn set_theme(&self, theme: kiana_ext_api::ui::ThemeOrName) -> kiana_ext_api::ui::ThemeResult {
        self.fallback.set_theme(theme)
    }
}
