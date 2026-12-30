//! 跟踪计划多久没有更新，并在请求末尾追加一次性的计划提醒。
//!
//! 计划提醒只作为用户数据消息追加在请求末尾，不修改系统提示词或已有消息；
//! 计划更新、完成、无计划或用户换话题时重置计数。收尾提醒每个计划只发一次，
//! 避免模型拒绝继续时反复催收。

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, ToolResultMessage, UserContent, UserContentBlock};
use kiana_config::settings::PlanningSettings;
use kiana_session_core::session_manager::SessionEntry;

use super::super::plan_intent::{self, Intent};
use super::super::plan_tools::plan_prompt;
use super::super::{AgentSessionEvent, Core, PlanStep, PlanStepStatus, SessionPlanState, lock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::agent_session) enum Relevance {
    #[default]
    Active,
    Cancelled,
    Paused,
    Unknown,
}

fn relevance(messages: &[AgentMessage], initially_active: bool) -> Relevance {
    let mut state = if initially_active {
        Relevance::Active
    } else {
        Relevance::Unknown
    };
    for message in messages {
        let AgentMessage::Standard(Message::User(user)) = message else {
            continue;
        };
        let text = match &user.content {
            UserContent::Text(text) => text.as_str(),
            UserContent::Blocks(blocks) => match blocks.as_slice() {
                [UserContentBlock::Text(text)] => text.text.as_str(),
                _ => {
                    if !matches!(state, Relevance::Paused | Relevance::Cancelled) {
                        state = Relevance::Unknown;
                    }
                    continue;
                }
            },
        };
        if is_synthetic_note(text) {
            continue;
        }
        state = match plan_intent::classify(text) {
            Intent::Continue => Relevance::Active,
            Intent::Cancel => Relevance::Cancelled,
            Intent::Pause => Relevance::Paused,
            Intent::FollowUp => state,
            Intent::Unknown if matches!(state, Relevance::Paused | Relevance::Cancelled) => state,
            Intent::Unknown => Relevance::Unknown,
        };
    }
    state
}

/// Replay only messages after this plan's first persisted generation.
pub(in crate::agent_session) fn branch_relevance(
    branch: &[SessionEntry],
    plan: &SessionPlanState,
    fallback: &[AgentMessage],
) -> Relevance {
    let start = plan.plan_id.as_deref().and_then(|id| branch.iter().position(|entry| {
        matches!(entry, SessionEntry::Custom(custom)
            if custom.custom_type == "kiana.plan.state"
                && custom.data.as_ref().and_then(|data| data.get("planId")).and_then(|id| id.as_str()) == Some(id))
    }));
    let Some(start) = start else {
        return relevance(fallback, false);
    };
    let messages = branch[start + 1..]
        .iter()
        .filter_map(|entry| match entry {
            SessionEntry::Message(entry) => Some(entry.message.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    relevance(&messages, true)
}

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
    relevance: Relevance,
    plan: SessionPlanState,
}

impl State {
    /// 每次模型请求组装完成后调用一次；返回需要追加到末尾的计划提醒。
    pub(in crate::agent_session) fn observe_request(
        &mut self,
        settings: &PlanningSettings,
        plan: &SessionPlanState,
        declared: impl Fn(&str) -> bool,
        user_messages: usize,
        relevance: Relevance,
    ) -> Option<String> {
        let Some(tool) = active_tool(settings, &declared) else {
            *self = Self {
                plan: plan.clone(),
                relevance,
                ..Default::default()
            };
            return None;
        };
        let unfinished = unfinished_steps(plan);
        if unfinished.is_empty() {
            *self = Self {
                plan: plan.clone(),
                relevance,
                ..Default::default()
            };
            return None;
        }
        let key = fingerprint(plan);
        let changed = self.fingerprint.as_deref() != Some(key.as_str());
        let topic_changed = self.user_messages != user_messages;
        if changed || topic_changed {
            *self = Self {
                fingerprint: Some(key),
                user_messages,
                relevance,
                plan: plan.clone(),
                ..Default::default()
            };
            return None;
        }
        self.user_messages = user_messages;
        self.relevance = relevance;
        self.plan = plan.clone();
        if relevance != Relevance::Active {
            self.wrap_up_pending = false;
            return None;
        }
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
        declared: impl Fn(&str) -> bool,
        tool_results: usize,
    ) {
        if tool_results == 0 {
            return;
        }
        if active_tool(settings, &declared).is_none() || unfinished_steps(&self.plan).is_empty() {
            return;
        }
        let key = fingerprint(&self.plan);
        if self.fingerprint.as_deref() == Some(key.as_str()) {
            self.stale_tool_calls = self.stale_tool_calls.saturating_add(tool_results);
        }
    }

    /// 模型准备收尾时决定是否再继续一轮；每个计划最多触发一次。
    pub(in crate::agent_session) fn request_wrap_up(
        &mut self,
        settings: &PlanningSettings,
        declared: impl Fn(&str) -> bool,
    ) -> bool {
        if active_tool(settings, &declared).is_none() {
            return false;
        }
        if self.relevance != Relevance::Active {
            return false;
        }
        if unfinished_steps(&self.plan).is_empty() {
            return false;
        }
        let key = fingerprint(&self.plan);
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
        let declared = self.plan_tracking_declared();
        lock(&self.request_notes).reminder.note_tool_results(
            &settings,
            declared,
            tool_results.len(),
        );
    }

    /// 模型没有工具调用、准备结束时，按计划状态请求一次收尾前提醒。
    pub(in crate::agent_session) fn request_plan_wrap_up(&self) -> bool {
        let settings = self.settings_manager.get_planning_settings();
        let declared = self.plan_tracking_declared();
        lock(&self.request_notes)
            .reminder
            .request_wrap_up(&settings, declared)
    }

    /// 结束时若计划仍有未完成步骤，发一条用户可见的提醒事件。
    pub(in crate::agent_session) fn emit_unfinished_plan_notice(&self, aborted: bool) {
        if aborted {
            return;
        }
        let notes = lock(&self.request_notes);
        let remaining = unfinished_count(&notes.reminder.plan);
        if remaining == 0 {
            return;
        }
        let relevance = notes.reminder.relevance;
        drop(notes);
        let message = match relevance {
            Relevance::Active => format!("计划还有 {remaining} 步没完成"),
            Relevance::Paused => format!(
                "计划提醒已搁置，仍保留 {remaining} 个未完成步骤；发送“继续原计划”可恢复提醒"
            ),
            Relevance::Cancelled => format!(
                "已停止催办已取消的原计划，仍保留 {remaining} 个未完成步骤；发送“继续原计划”可恢复提醒"
            ),
            Relevance::Unknown => {
                format!("计划还有 {remaining} 步未完成；如要继续，请发送“继续原计划”")
            }
        };
        self.emit(AgentSessionEvent::HookNotification {
            message,
            level: "info".to_owned(),
            hook_event: "plan_reminder".to_owned(),
        });
    }
}

#[cfg(test)]
#[path = "plan_reminder_tests.rs"]
mod tests;
