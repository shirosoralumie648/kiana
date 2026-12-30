//! 每次重新读取当前分支。只有同一次同步检查可复用已经解析的历史。

use super::*;
use crate::work_context::ScopedProjection;

pub(in crate::agent_session) type RequestProjection = (Arc<SessionProjection>, ScopedProjection);

impl Core {
    /// 发送前的作用域门禁。失败时禁止用历史回退结果发送请求。
    pub(super) async fn checked_request_projection(&self) -> Option<RequestProjection> {
        self.refresh_work_scope().await;
        let projection = self.projection();
        let mut scoped = match self.resolve_scope_sync(&projection) {
            Ok(scoped) => scoped,
            Err(error) => {
                self.set_context_error(error);
                return None;
            }
        };
        if self.is_pm() {
            // 管家可能修改旧工具结果；预算处理后必须从新历史重建。
            drop((projection, scoped));
            #[cfg(test)]
            tests::record_budget_boundary(tests::BudgetBoundary::Start);
            self.enforce_aggregate_tool_result_budget().await;
            #[cfg(test)]
            tests::record_budget_boundary(tests::BudgetBoundary::End);
            return Some(self.scoped_request_projection());
        }
        self.select_desk_history(&projection, &mut scoped);
        self.strip_replay(&mut scoped);
        Some((projection, scoped))
    }

    /// 重建请求消息必须按当前 Work 过滤，禁止直接使用完整投影的消息（F-02）。
    pub(in crate::agent_session) fn scoped_request_projection(&self) -> RequestProjection {
        let (projection, mut scoped, _) = self.request_history();
        self.strip_replay(&mut scoped);
        (projection, scoped)
    }

    /// 返回剥离重放内容前的历史。解析失败时仍按历史标记过滤，
    /// 但回退结果不能参与自动压缩，发送前也必须另过门禁。
    pub(super) fn request_history(&self) -> (Arc<SessionProjection>, ScopedProjection, bool) {
        let projection = self.projection();
        let scope = self.resolve_scope_sync(&projection);
        let resolved = scope.is_ok();
        let mut scoped = scope.unwrap_or_else(|_| {
            let branch = self.branch();
            let active = crate::work_context::active_work_from_entries(&branch);
            match active {
                Some(active) => {
                    crate::work_context::scope_projection_with_history(&projection, &branch, active)
                }
                None => crate::work_context::active_work_uid_from_entries(&branch).map_or_else(
                    || crate::work_context::unscoped_projection(&projection),
                    |uid| crate::work_context::scope_projection_with_uid(&projection, &branch, uid),
                ),
            }
        });
        self.select_desk_history(&projection, &mut scoped);
        (projection, scoped, resolved)
    }

    pub(super) fn strip_replay(&self, scoped: &mut ScopedProjection) {
        // 回退截断处的 assistant 消息在请求里不再携带旧的思考块和签名。
        if let Some(key) = lock(&self.rewind_replay_strip_key).clone()
            && let Some(message) = scoped
                .messages
                .iter_mut()
                .find(|message| message_key(message) == key)
        {
            crate::agent_session::fallback_models::strip_replay_message(message);
        }
    }
}

#[cfg(test)]
mod tests;
