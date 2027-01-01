//! 只加进这一次请求、不写进会话的附件：压缩后的恢复信息和 hook 给的资料。
use super::*;
use kiana_session_core::compaction::answer_room_fits;

impl Core {
    /// Called immediately after a successful precheck for this model, including
    /// any refresh after compaction. An unchanged request has the same budget.
    pub(super) async fn attach_checked_contexts(
        &self,
        context: &mut AgentContext,
        model: &Model,
        scoped: &crate::work_context::ScopedProjection,
    ) {
        if self.attach_request_contexts(context, model, scoped).await
            && let Some(error) = self.check_final_request_fits(model, context)
        {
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
            Ok(input)
                if answer_room_fits(
                    input.estimated_input_tokens,
                    model.context_window.unwrap_or(0),
                    model.max_tokens,
                ) =>
            {
                return None;
            }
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
        Self::attach_recovery_if_fits(context, model, attachment.text);
    }

    fn attach_recovery_if_fits(context: &mut AgentContext, model: &Model, text: String) {
        let original_len = context.messages.len();
        // CTX-03：恢复附件包含文件正文、工具输出与技能正文，是低信任参考数据。
        // 它只能以 user 消息进入请求，不能提升为 system 指令。
        context
            .messages
            .push(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(text),
                timestamp: now_ms(),
            })));
        let transcript = kiana_ai::api::input_projection::project_transcript_for_model(
            model,
            transcript_for_context(context),
        );
        // This is the private request copy. Roll back only our optional insertion
        // if it would crowd out either mandatory input or the minimum answer.
        if !precheck_input_with_defaults(&transcript, model).is_ok_and(|input| {
            answer_room_fits(
                input.estimated_input_tokens,
                model.context_window.unwrap_or(0),
                model.max_tokens,
            )
        }) {
            context.messages.truncate(original_len);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_recovery_respects_the_minimum_answer_even_when_input_fits() {
        let model = Model {
            context_window: Some(32_000),
            max_tokens: Some(1024),
            ..Model::default()
        };
        let recovery =
            build_recovery_attachment(&RecoveryInput::default(), &RecoveryBudget::default()).text;
        let user = |text| {
            AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text(text),
                timestamp: 1,
            }))
        };
        let mut required = AgentContext {
            messages: vec![
                user("大段补充资料".repeat(1400)),
                user("<hook-context>required</hook-context>".into()),
            ],
            tools: None,
        };
        // Fill the rest of the input budget so that recovery leaves exactly 1024 tokens.
        let remaining = 32_000
            - 4096
            - 1024
            - kiana_ai::request_policy::estimate_input_tokens(&transcript_for_context(&required))
            - kiana_ai::utils::estimate::estimate_text_tokens(&recovery);
        // The estimator charges one token per CJK punctuation character.
        required
            .messages
            .push(user("。".repeat(remaining as usize)));
        let mut boundary = required.clone();
        let text_address = |request: &AgentContext| match &request.messages[0] {
            AgentMessage::Standard(Message::User(UserMessage {
                content: UserContent::Text(text),
                ..
            })) => text.as_ptr(),
            _ => panic!("expected the original text"),
        };
        let original = text_address(&boundary);
        Core::attach_recovery_if_fits(&mut boundary, &model, recovery.clone());
        assert_eq!(original, text_address(&boundary));
        assert_eq!(boundary.messages.len(), required.messages.len() + 1);
        assert!(boundary.messages.starts_with(&required.messages));
        assert!(
            matches!(boundary.messages.last(), Some(AgentMessage::Standard(Message::User(message)))
            if message.content == UserContent::Text(recovery.clone()))
        );
        let room =
            estimate_answer_room(&transcript_for_context(&boundary), 32_000, model.max_tokens);
        assert_eq!(room.available_answer_tokens, 1024);

        // One extra token still passes the input check, but now the attachment must yield.
        let extra = user("x".into());
        boundary
            .messages
            .insert(required.messages.len(), extra.clone());
        let transcript = transcript_for_context(&boundary);
        assert!(precheck_input_with_defaults(&transcript, &model).is_ok());
        assert_eq!(
            estimate_answer_room(&transcript, 32_000, model.max_tokens).available_answer_tokens,
            1023
        );
        required.messages.push(extra);
        let mut request = required.clone();
        Core::attach_recovery_if_fits(&mut request, &model, recovery);
        assert_eq!(request.messages, required.messages);
        Core::attach_recovery_if_fits(&mut request, &model, "x".repeat(200_000));
        assert_eq!(request.messages, required.messages);
    }
}
