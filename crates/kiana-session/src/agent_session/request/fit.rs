//! Verify the projected request leaves enough room for a model response.

use kiana_session_core::compaction::answer_room_fits;

use super::super::helpers::answer_room_error;
use super::*;

impl Core {
    /// 请求前输入预检（第 9 周）：估算放不进窗口时先压缩一次，仍放不进则返回 typed
    /// `ContextWindowExceeded`，由流函数入口在下一次 stream 调用时失败（零 provider 请求）。
    /// 请求前输入预检；必要时压缩并**重新应用 Work 作用域**。
    ///
    /// 返回 `(error, refreshed_scope)`：`refreshed_scope` 只在发生压缩后为 `Some`，
    /// 调用方必须用它覆盖 revision 使用的 scoped 元数据。压缩后绝不能把请求副本
    /// 重置为全量 `projection().messages`：那会把其它 Work 的内容注入并让
    /// `ContextRevision` 虚报 `focusApplied=true`（V1.1 审计 F-02）。
    pub(super) async fn ensure_request_fits_context(
        &self,
        model: &Model,
        context: &mut AgentContext,
    ) -> (
        Option<kiana_ai::AiError>,
        Option<crate::work_context::ScopedProjection>,
    ) {
        // faux provider 的 context_window 只用于驱动会话阈值测试，provider 本身不执行
        // 窗口限制；硬失败会改变脚本化轨迹的语义。非 faux provider（含测试用的独立
        // mock provider）仍然零请求失败。
        if model.provider == kiana_ai::providers::faux::DEFAULT_PROVIDER {
            return (None, None);
        }
        if fixed_context_too_large(model, context) {
            return (Some(fixed_context_error()), None);
        }
        let transcript = kiana_ai::api::input_projection::project_transcript_for_model(
            model,
            transcript_for_context(context),
        );
        let context_window = model.context_window.unwrap_or(0);
        let input_error = match precheck_input_with_defaults(&transcript, model) {
            Ok(input)
                if answer_room_fits(
                    input.estimated_input_tokens,
                    context_window,
                    model.max_tokens,
                ) =>
            {
                return (None, None);
            }
            Ok(_) => None,
            Err(_) if self.compiled_history_fits(model, &transcript) => return (None, None),
            Err(error) => Some(error),
        };
        let settings = self.compaction_settings(Some(model));
        if !settings.enabled || self.agent.is_continuing_text() {
            // The token breakdown is only needed to explain an actual rejection.
            let error = match input_error {
                Some(error) => error.into(),
                None => {
                    let room = estimate_answer_room(&transcript, context_window, model.max_tokens);
                    answer_room_error(&room, false, false, false)
                }
            };
            return (Some(error), None);
        }
        // Use the same adaptive, scope-aware preparation used after a turn.
        // A second check below still rejects an unsendable request.
        self.run_auto_compaction_for(CompactionReason::Overflow, false, Some(model))
            .await;
        let projection = self.projection();
        let mut refreshed = match self.resolve_scope_sync(&projection) {
            Ok(scoped) => scoped,
            Err(error) => {
                *lock(&self.last_context_error) = Some(error.clone());
                return (Some(error.to_ai_error()), None);
            }
        };
        self.select_desk_history(&projection, &mut refreshed);
        context.messages = refreshed.messages.clone();
        self.restore_compacted_prompt(context);
        declare_scoped_tools(context, &refreshed);
        let transcript = kiana_ai::api::input_projection::project_transcript_for_model(
            model,
            transcript_for_context(context),
        );
        let input_overflow = match precheck_input_with_defaults(&transcript, model) {
            Ok(input)
                if answer_room_fits(
                    input.estimated_input_tokens,
                    context_window,
                    model.max_tokens,
                ) =>
            {
                return (None, Some(refreshed));
            }
            Ok(_) => false,
            Err(_) if self.compiled_history_fits(model, &transcript) => {
                return (None, Some(refreshed));
            }
            Err(_) => true,
        };
        let room = estimate_answer_room(&transcript, context_window, model.max_tokens);
        (
            Some(answer_room_error(&room, input_overflow, true, true)),
            Some(refreshed),
        )
    }
}
