//! 只加进这一次请求、不写进会话的附件：压缩后的恢复信息和 hook 给的资料。
use super::*;

impl Core {
    pub(super) async fn attach_checked_contexts(
        &self,
        context: &mut AgentContext,
        model: &Model,
        scoped: &crate::work_context::ScopedProjection,
    ) {
        self.attach_request_contexts(context, model, scoped).await;
        if let Some(error) = self.check_final_request_fits(model, context) {
            self.reject_prompt_note_request();
            *lock(&self.pending_stream_error) = Some(error);
        }
    }

    // Overlays are added after compaction so they survive rebuilding the request.
    // Reject an oversized final request instead of sending it to the provider.
    fn check_final_request_fits(
        &self,
        model: &Model,
        context: &AgentContext,
    ) -> Option<kiana_ai::AiError> {
        if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER {
            return None;
        }
        let transcript = kiana_ai::api::input_projection::project_transcript_for_model(
            model,
            transcript_for_context(context),
        );
        match precheck_input_with_defaults(&transcript, model) {
            Ok(_) => {}
            Err(_) if self.compiled_history_fits(model, &transcript) => return None,
            Err(error) => return Some(error.into()),
        }
        let room = estimate_answer_room(
            &transcript,
            model.context_window.unwrap_or(0),
            model.max_tokens,
        );
        (!room.fits()).then(|| super::super::helpers::answer_room_error(&room, false, false, false))
    }

    /// 把压缩后的 hidden context 注入本次请求副本。
    ///
    /// 只对请求副本生效（不持久化、不是 tool result）；如果加上附件后估算超过模型窗口，
    /// 直接丢弃附件——恢复信息是增强，不应把本来能发的请求推成 overflow。
    pub(super) fn attach_recovery_context(
        &self,
        context: &mut AgentContext,
        model: &Model,
        current_work: Option<crate::subagent::WorkId>,
        current_work_uid: Option<&str>,
    ) {
        let Some(attachment) = lock(&self.pending_recovery_attachment).take() else {
            return;
        };
        // 同时核对两个可选身份，避免仅有 UID 的不同 Work 共享恢复附件。
        if attachment.work_id != current_work || attachment.work_uid.as_deref() != current_work_uid
        {
            return;
        }
        // 脚本化测试 provider 的窗口只驱动阈值判定，不执行 provider 侧预算；注入附件
        // 会改变脚本轨迹的 usage/overflow 判定。真实 provider 才注入。
        if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER {
            return;
        }
        let mut candidate = context.clone();
        // CTX-03：恢复附件包含文件正文、工具输出与技能正文，是低信任参考数据。
        // 它只能以 user 消息进入请求，不能提升为 system 指令。
        candidate
            .messages
            .push(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(attachment.text),
                timestamp: now_ms(),
            })));
        let transcript = kiana_ai::api::input_projection::project_transcript_for_model(
            model,
            transcript_for_context(&candidate),
        );
        if precheck_input_with_defaults(&transcript, model).is_err() {
            return;
        }
        *context = candidate;
    }

    /// 把内容重试的短提醒注入本次请求副本（#415）。
    ///
    /// 与 hook/recovery 一样只对请求副本生效，不写入历史、不改系统提示词。这里刻意
    /// 不跳过 faux provider：脚本化测试需要能在请求上下文里确认提醒存在，而真实
    /// provider 也会收到同一条一次性用户消息。
    pub(super) fn attach_content_retry_reminder(&self, context: &mut AgentContext) {
        let Some(text) = lock(&self.pending_content_retry_reminder).take() else {
            return;
        };
        context
            .messages
            .push(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(text),
                timestamp: now_ms(),
            })));
    }

    /// 把 hook 的 `additionalContext` 注入本次请求副本。
    ///
    /// 与压缩恢复附件一样只对请求副本生效（不写会话）；每个条目已经由
    /// [`Core::queue_hook_context`] 包好 `<hook-context>` 标签并做过 XML 转义。
    pub(super) fn attach_hook_contexts(&self, context: &mut AgentContext) {
        for text in self.take_hook_contexts() {
            // CTX-03：hook additionalContext 来自扩展/外部资料，是参考数据，不是
            // 系统指令。标签本身由 queue_hook_context 加上 source/trust 属性。
            context
                .messages
                .push(AgentMessage::Standard(Message::User(UserMessage {
                    role: UserRole::User,
                    content: UserContent::Text(text),
                    timestamp: now_ms(),
                })));
        }
    }
}
