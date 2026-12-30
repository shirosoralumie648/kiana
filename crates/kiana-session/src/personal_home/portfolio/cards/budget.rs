//! Preview the same Work pool and first assignment that the receiving project will use.
use super::*;
use crate::subagent::task_tool::handoff_project_route;
use crate::work_d0::control::management::Management;

pub(super) fn auto_project(ticket: &Ticket) -> bool {
    handoff_project_route(
        &execution::dispatch_description(&ticket.objective),
        &ticket.dispatch_prompt(),
        &ticket.acceptance_criteria,
    )
}

impl DispatchCard {
    pub(super) fn auto_project(&self) -> bool {
        let objective = self.objective.trim();
        let origin = match &self.follow_up {
            Some(quote) if has_follow_up(&self.base_origin, quote) => &self.base_origin,
            _ => &self.origin,
        };
        let opinions = if self.ticket.is_some() {
            &self.queued_opinions
        } else {
            &self.opinions
        };
        let prompt =
            execution::dispatch_prompt(objective, self.delivery.as_ref(), origin, opinions);
        handoff_project_route(
            &execution::dispatch_description(objective),
            &prompt,
            &self.checks,
        )
    }

    /// Limits for a local handoff. A live follow-up cannot refill the current Run.
    pub fn budget_summary(&self, policy: &str, package: u64, session: &str) -> String {
        if self.running {
            return "只追加要求，沿用执行中的预算，不增加额度。".into();
        }
        let (turns, total) =
            Management::initial(self.objective.trim(), &self.checks, package).remaining();
        let project = match policy {
            "direct" => false,
            "project" => true,
            "auto" => self.auto_project(),
            _ => return "无法核对本次派工预算，请重新打开派工卡。".into(),
        };
        let assignment = if project {
            let limit = package.min(total);
            format!("本次规划和执行共享 {limit} token，助手只能用规划后剩余的额度。")
        } else {
            format!("本次直接派给助手，上限 {total} token。")
        };
        format!("{assignment}\n工单总上限 {total} token · {turns} 轮。\n会话共享限制 · {session}")
    }
}
