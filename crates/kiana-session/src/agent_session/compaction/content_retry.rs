//! 内容重试（空回答、纯思考、文字工具调用）与取消收尾（#415）。

use super::*;

impl Core {
    pub(in crate::agent_session) fn finish_cancelled_retry(&self) {
        let error_attempt = self.reset_retry_budget();
        let content_attempt = self.content_retry_attempt.swap(0, Ordering::SeqCst);
        lock(&self.pending_content_retry_reminder).take();
        let attempt = if error_attempt > 0 {
            error_attempt
        } else if content_attempt > 0 {
            content_attempt
        } else {
            return;
        };
        self.emit(AgentSessionEvent::AutoRetryEnd {
            success: false,
            attempt,
            final_error: Some("Retry cancelled".to_string()),
        });
    }

    /// 内容重试的前置：独立计数最多 `MAX_CONTENT_RETRY_ATTEMPTS` 次，复用错误重试的
    /// 退避、取消和失败回答省略，只省略这次无效回答本身（没有工具调用，不触碰此前已执行
    /// 工具的结果），并把短提醒留给下一份请求副本（#415）。
    pub(in crate::agent_session) async fn prepare_content_retry(
        &self,
        message: &AssistantMessage,
        kind: kiana_core::content_retry::EmptyReplyKind,
    ) -> Result<bool, AgentSessionError> {
        let settings = self.settings_manager.get_retry_settings();
        if !settings.enabled {
            return Ok(false);
        }
        let attempt = self.content_retry_attempt.fetch_add(1, Ordering::SeqCst) + 1;
        if attempt > kiana_core::content_retry::MAX_CONTENT_RETRY_ATTEMPTS {
            self.content_retry_attempt.fetch_sub(1, Ordering::SeqCst);
            return Ok(false);
        }
        let delay_ms = retry_delay_ms_js(
            settings.base_delay_ms,
            Some(settings.max_agent_delay_ms),
            attempt as f64,
        ) as u64;
        self.telemetry
            .record_retry_event(&kiana_telemetry::error_class::RetryEvent {
                attempt: attempt as u32,
                reason: kind.reason_code().to_string(),
                delay_ms,
                model_switched: false,
            });
        self.emit(AgentSessionEvent::AutoRetryStart {
            attempt,
            max_attempts: kiana_core::content_retry::MAX_CONTENT_RETRY_ATTEMPTS,
            delay_ms,
            error_message: kind.reason().to_string(),
        });
        self.omit_recovery_attempt(message)?;
        let token = CancellationToken::new();
        *lock(&self.retry_abort) = Some(token.clone());
        if self.agent_run_abort_requested.load(Ordering::SeqCst) {
            token.cancel();
        }
        let cancelled = tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(delay_ms)) => false,
            _ = token.cancelled() => true,
        };
        *lock(&self.retry_abort) = None;
        if cancelled {
            self.finish_cancelled_retry();
            return Ok(false);
        }
        *lock(&self.pending_content_retry_reminder) =
            Some(kiana_core::content_retry::retry_reminder(kind).to_string());
        Ok(true)
    }
}
