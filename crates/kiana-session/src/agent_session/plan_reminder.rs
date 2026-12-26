//! 跟踪计划多久没有更新，并在请求末尾追加一次性的计划提醒。
//!
//! 计划提醒只作为用户数据消息追加在请求末尾，不修改系统提示词或已有消息；
//! 计划更新、完成、无计划或用户换话题时重置计数。收尾提醒每个计划只发一次，
//! 避免模型拒绝继续时反复催收。

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, ToolResultMessage, UserContent};
use kiana_config::settings::PlanningSettings;

use super::super::plan_tools::plan_prompt;
use super::super::{AgentSessionEvent, Core, PlanStep, PlanStepStatus, SessionPlanState, lock};

/// 连续多少次请求或工具调用没有更新计划后，发一次中途提醒。
const STALE_INTERVAL: usize = 8;
/// 每个计划最多发几次中途提醒。
const MAX_STALE_REMINDERS: usize = 1;
/// 至少经过多少次未更新的请求或工具调用后，才在收尾前提醒。
const WRAP_UP_MIN_STALE: usize = 2;

#[derive(Default)]
pub(in crate::agent_session) struct State {
    fingerprint: Option<String>,
    user_messages: usize,
    stale_requests: usize,
    stale_tool_calls: usize,
    stale_reminders_sent: usize,
    wrap_up_pending: bool,
    wrap_up_sent: bool,
}

impl State {
    /// 每次模型请求组装完成后调用一次；返回需要追加到末尾的计划提醒。
    pub(in crate::agent_session) fn observe_request(
        &mut self,
        settings: &PlanningSettings,
        plan: &SessionPlanState,
        declared: impl Fn(&str) -> bool,
        user_messages: usize,
    ) -> Option<String> {
        let Some(tool) = active_tool(settings, &declared) else {
            *self = Self::default();
            return None;
        };
        let unfinished = unfinished_steps(plan);
        if unfinished.is_empty() {
            *self = Self::default();
            return None;
        }
        let key = fingerprint(plan);
        let changed = self.fingerprint.as_deref() != Some(key.as_str());
        let topic_changed = self.user_messages != user_messages;
        if changed || topic_changed {
            *self = Self {
                fingerprint: Some(key),
                user_messages,
                ..Default::default()
            };
            return None;
        }
        self.user_messages = user_messages;
        if self.wrap_up_pending {
            self.wrap_up_pending = false;
            self.wrap_up_sent = true;
            return Some(wrap_up_text(tool, &unfinished));
        }
        self.stale_requests = self.stale_requests.saturating_add(1);
        if self.stale_reminders_sent < MAX_STALE_REMINDERS
            && (self.stale_requests >= STALE_INTERVAL || self.stale_tool_calls >= STALE_INTERVAL)
        {
            self.stale_reminders_sent += 1;
            return Some(stale_text(tool, &unfinished));
        }
        None
    }

    /// 记录本回合完成的工具调用；只有计划指纹未变时才累计。
    pub(in crate::agent_session) fn note_tool_results(
        &mut self,
        settings: &PlanningSettings,
        plan: &SessionPlanState,
        declared: impl Fn(&str) -> bool,
        tool_results: usize,
    ) {
        if tool_results == 0 {
            return;
        }
        if active_tool(settings, &declared).is_none() || unfinished_steps(plan).is_empty() {
            *self = Self::default();
            return;
        }
        let key = fingerprint(plan);
        if self.fingerprint.as_deref() == Some(key.as_str()) {
            self.stale_tool_calls = self.stale_tool_calls.saturating_add(tool_results);
        }
    }

    /// 模型准备收尾时决定是否再继续一轮；每个计划最多触发一次。
    pub(in crate::agent_session) fn request_wrap_up(
        &mut self,
        settings: &PlanningSettings,
        plan: &SessionPlanState,
        declared: impl Fn(&str) -> bool,
    ) -> bool {
        if active_tool(settings, &declared).is_none() {
            *self = Self::default();
            return false;
        }
        if unfinished_steps(plan).is_empty() {
            *self = Self::default();
            return false;
        }
        let key = fingerprint(plan);
        if self.fingerprint.as_deref() != Some(key.as_str()) {
            return false;
        }
        if self.wrap_up_pending || self.wrap_up_sent {
            return false;
        }
        if self.stale_requests < WRAP_UP_MIN_STALE && self.stale_tool_calls < WRAP_UP_MIN_STALE {
            return false;
        }
        self.wrap_up_pending = true;
        true
    }
}

fn active_tool(
    settings: &PlanningSettings,
    declared: &impl Fn(&str) -> bool,
) -> Option<&'static str> {
    let tool = plan_prompt::tracking_tool(settings)?;
    declared(tool).then_some(tool)
}

pub(in crate::agent_session) fn unfinished_steps(plan: &SessionPlanState) -> Vec<&PlanStep> {
    plan.steps
        .iter()
        .filter(|step| step.status != PlanStepStatus::Completed)
        .collect()
}

pub(in crate::agent_session) fn unfinished_count(plan: &SessionPlanState) -> usize {
    plan.steps
        .iter()
        .filter(|step| step.status != PlanStepStatus::Completed)
        .count()
}

fn fingerprint(plan: &SessionPlanState) -> String {
    let mut key = format!(
        "{}:{}:{}:{}",
        plan.plan_id.as_deref().unwrap_or(""),
        plan.revision,
        u8::from(plan.plan_mode),
        plan.content.as_deref().unwrap_or("")
    );
    for step in &plan.steps {
        key.push('\x1f');
        key.push_str(step.status.as_str());
        key.push('\x1e');
        key.push_str(&step.step);
        key.push('\x1e');
        key.push_str(step.active_form.as_deref().unwrap_or(""));
    }
    key
}

fn step_lines(steps: &[&PlanStep]) -> String {
    steps
        .iter()
        .map(|step| {
            let label = step.step.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("- {} {label}", step.status.markdown_marker())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn stale_text(tool: &str, steps: &[&PlanStep]) -> String {
    format!(
        "<plan-reminder kind=\"stale\" source=\"user_data\">\n\
         The plan has not been updated recently and still has {} unfinished steps. \
         Update the plan with `{tool}` or continue the remaining work:\n{}\n\
         </plan-reminder>",
        steps.len(),
        step_lines(steps)
    )
}

fn wrap_up_text(tool: &str, steps: &[&PlanStep]) -> String {
    format!(
        "<plan-reminder kind=\"wrap-up\" source=\"user_data\">\n\
         You are about to finish, but the plan still has {} unfinished steps. \
         Continue the remaining work, update the plan with `{tool}`, or explain why these steps are not done:\n{}\n\
         </plan-reminder>",
        steps.len(),
        step_lines(steps)
    )
}

/// 只数真实用户消息；Agent 循环写入历史的提醒和技能更新不算换话题。
pub(in crate::agent_session) fn human_user_message_count(messages: &[AgentMessage]) -> usize {
    messages
        .iter()
        .filter(|message| match message {
            AgentMessage::Standard(Message::User(user)) => match &user.content {
                UserContent::Text(text) => !is_synthetic_note(text),
                UserContent::Blocks(_) => true,
            },
            _ => false,
        })
        .count()
}

fn is_synthetic_note(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("<system-reminder>")
        || text.starts_with("<plan-reminder")
        || text.starts_with("<plan-state ")
        || text.starts_with("<pm-home")
        || text.starts_with("<skill-directory-update")
}

impl Core {
    fn plan_tracking_declared(&self) -> impl Fn(&str) -> bool {
        let tools = self.agent.tools();
        move |name: &str| tools.iter().any(|tool| tool.name == name)
    }

    /// 记录本回合有效工具结果，用于判断计划是否长期未更新。
    pub(in crate::agent_session) fn note_plan_turn_results(
        &self,
        tool_results: &[ToolResultMessage],
    ) {
        if tool_results.is_empty() {
            return;
        }
        let settings = self.settings_manager.get_planning_settings();
        let plan = self.plan_state_snapshot();
        let declared = self.plan_tracking_declared();
        lock(&self.request_notes).reminder.note_tool_results(
            &settings,
            &plan,
            declared,
            tool_results.len(),
        );
    }

    /// 模型没有工具调用、准备结束时，按计划状态请求一次收尾前提醒。
    pub(in crate::agent_session) fn request_plan_wrap_up(&self) -> bool {
        let settings = self.settings_manager.get_planning_settings();
        let plan = self.plan_state_snapshot();
        let declared = self.plan_tracking_declared();
        lock(&self.request_notes)
            .reminder
            .request_wrap_up(&settings, &plan, declared)
    }

    /// 结束时若计划仍有未完成步骤，发一条用户可见的提醒事件。
    pub(in crate::agent_session) fn emit_unfinished_plan_notice(&self, aborted: bool) {
        if aborted {
            return;
        }
        let plan = self.plan_state_snapshot();
        let remaining = unfinished_count(&plan);
        if remaining == 0 {
            return;
        }
        self.emit(AgentSessionEvent::HookNotification {
            message: format!("计划还有 {remaining} 步没完成"),
            level: "info".to_owned(),
            hook_event: "plan_reminder".to_owned(),
        });
    }
}
