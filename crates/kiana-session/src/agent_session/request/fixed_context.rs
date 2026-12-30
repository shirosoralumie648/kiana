//! First-turn preflight for fixed instructions and tool declarations.
use super::*;

// This message survives the stream boundary; avoid overflow keywords so it is not
// mistaken for a recoverable conversation overflow on the post-run path.
pub(in crate::agent_session) const FIXED_CONTEXT_TOO_LARGE: &str = "这个模型装不下 Kiana 的固定指令和工具声明，请换一个窗口更大的模型。 / This model cannot fit Kiana’s fixed instructions and tool declarations; choose a model with a larger window.";

pub(super) fn fixed_context_too_large(model: &Model, context: &AgentContext) -> bool {
    // Only diagnose the first user turn: historical system entries can contain
    // tool-state changes, and must not be mistaken for immutable instructions.
    if context
        .messages
        .iter()
        .filter(|message| message.role() == "user")
        .count()
        > 1
        || context
            .messages
            .iter()
            .any(|message| !matches!(message.role(), "system" | "user"))
    {
        return false;
    }
    let mut fixed = context.clone();
    fixed.messages.retain(|message| message.role() == "system");
    let transcript = kiana_ai::api::input_projection::project_transcript_for_model(
        model,
        transcript_for_context(&fixed),
    );
    kiana_ai::request_policy::precheck_input(&transcript, model, 0).is_err()
}

pub(super) fn fixed_context_error() -> kiana_ai::AiError {
    kiana_ai::AiError::new(kiana_ai::AiErrorKind::Request, FIXED_CONTEXT_TOO_LARGE)
        .with_name("FixedContextTooLarge")
}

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
        let input_error = match precheck_input_with_defaults(&transcript, model) {
            Ok(_) => None,
            Err(_) if self.compiled_history_fits(model, &transcript) => return (None, None),
            Err(error) => Some(error),
        };
        // 发请求前估算回答空间：适配器会再扣 4096 安全余量，若只剩极少空间，模型只能
        // 吐出半个词，随后再压缩重试既多付输入费用又白等一轮。空间不够时先压缩一次。
        let room = estimate_answer_room(
            &transcript,
            model.context_window.unwrap_or(0),
            model.max_tokens,
        );
        if input_error.is_none() && room.fits() {
            return (None, None);
        }
        let settings = self.compaction_settings(Some(model));
        if !settings.enabled {
            // 不能把已知放不下的请求发出去：压缩关闭时直接返回可读错误。
            let error = match input_error {
                Some(error) => error.into(),
                None => super::super::helpers::answer_room_error(&room, false, false, false),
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
            Ok(_) => false,
            Err(_) if self.compiled_history_fits(model, &transcript) => {
                return (None, Some(refreshed));
            }
            Err(_) => true,
        };
        let room = estimate_answer_room(
            &transcript,
            model.context_window.unwrap_or(0),
            model.max_tokens,
        );
        if input_overflow {
            return (
                Some(super::super::helpers::answer_room_error(
                    &room, true, true, true,
                )),
                Some(refreshed),
            );
        }
        if !room.fits() {
            return (
                Some(super::super::helpers::answer_room_error(
                    &room, false, true, true,
                )),
                Some(refreshed),
            );
        }
        (None, Some(refreshed))
    }

    pub(super) fn route_needs_compaction(
        &self,
        model: &Model,
        context: &AgentContext,
        projection: &SessionProjection,
        scoped: &crate::work_context::ScopedProjection,
    ) -> bool {
        !fixed_context_too_large(model, context)
            && self.exceeds_compaction_threshold_with_scoped(model, projection, scoped)
    }
}

#[cfg(test)]
mod tests;
