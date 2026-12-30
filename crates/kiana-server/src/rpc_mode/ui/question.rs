//! Ordinary question transport is separate from permission and plan approvals.
use super::*;

type QuestionSender = Arc<dyn Fn(u64, &Value) -> bool + Send + Sync>;

#[derive(Clone)]
pub(super) struct QuestionChannel {
    enabled: Arc<Mutex<bool>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    generation: Arc<std::sync::atomic::AtomicU64>,
    send: QuestionSender,
}

impl RpcUiContext {
    pub(in crate::rpc_mode) fn with_question_channel(
        mut self,
        enabled: Arc<Mutex<bool>>,
        pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
        generation: Arc<std::sync::atomic::AtomicU64>,
        send: QuestionSender,
    ) -> Self {
        self.question_channel = Some(QuestionChannel {
            enabled,
            pending,
            generation,
            send,
        });
        self
    }

    pub(super) fn question_dialog(
        &self,
        request: AskUserRequest,
        opts: Option<ExtensionUIDialogOptions>,
    ) -> LocalBoxFuture<'_, Result<Vec<AskUserPromptAnswer>, String>> {
        let mut ui = self.clone();
        if let Some(channel) = self.question_channel.as_ref() {
            let enabled = lock(&channel.enabled);
            if !*enabled {
                return Box::pin(async { Err(ASK_USER_REQUIRES_UI.into()) });
            }
            let generation = channel.generation.load(Ordering::SeqCst);
            let send = Arc::clone(&channel.send);
            ui.pending = Arc::clone(&channel.pending);
            ui.send_dialog = Some(Arc::new(move |packet| send(generation, packet)));
        }
        if ui.send_dialog.is_none() {
            return Box::pin(async { Err(ASK_USER_REQUIRES_UI.into()) });
        }
        Box::pin(async move {
            let send = ui.send_dialog.as_ref().expect("question channel checked");
            ui.wait_for_dialog(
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
}
