use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use kiana_agent_core::types::AgentMessage;
use kiana_ai::models::thinking::clamp_thinking_level;
use kiana_ai::types::{
    AssistantContentBlock, JsonValue, Message, ModelThinkingLevel, StopReason, UserContent,
    UserContentBlock,
};
use kiana_session::agent_session::{
    AgentSession, AgentSessionEvent, PlanStepStatus, SessionPlanState,
};
use kiana_session::subagent::WorkGraphState;
use kiana_session_core::session_manager::SessionEntry;
use kiana_session_core::usage_totals::{UsageTotals, add_usage_to_totals};
use kiana_session_core::work_protocol::WireState;
use kiana_session_core::work_protocol::foreground::{
    FocusResolution, ForegroundSnapshot, RunState, Verdict, WorkLifecycle,
};
use kiana_tui::layout_node::SharedComponent;
use kiana_tui::terminal_colors::ProgramStatusKind;
use kiana_tui::tui::Component;

use crate::cockpit::inspector_drawer::{InspectorData, InspectorDrawer};
use crate::cockpit::pulse_bar::{PulseBar, PulseMode, PulseStatus, PulseUsage};
use crate::interactive_mode::{InteractiveMode, InteractiveModeInner, shared};
use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::first_nonempty_line;

#[derive(Default)]
pub(super) struct PulseState {
    pub(super) usage: UsageTotals,
    started_at: Option<Instant>,
    stopped_at: Option<Instant>,
    status: PulseStatus,
    last_goal: Option<String>,
    tool: Option<String>,
    failure: Option<MessageKey>,
    requested_effort: Option<ModelThinkingLevel>,
    reported_effort: Option<String>,
    pending_approvals: usize,
    active_workers: HashSet<String>,
    prose_boundary_emitted: bool,
}

impl PulseState {
    fn observe(&mut self, event: &AgentSessionEvent) {
        match event {
            AgentSessionEvent::AgentStart => {
                self.started_at = Some(Instant::now());
                self.stopped_at = None;
                self.status = PulseStatus::Thinking;
                self.failure = None;
                self.tool = None;
                self.pending_approvals = 0;
                self.active_workers.clear();
                self.prose_boundary_emitted = false;
            }
            AgentSessionEvent::TurnStart => {
                self.status = PulseStatus::Thinking;
                self.tool = None;
                self.failure = None;
            }
            AgentSessionEvent::MessageStart { message } => {
                self.prose_boundary_emitted = false;
                if message.role() == "user" {
                    self.last_goal = user_goal(message);
                }
            }
            AgentSessionEvent::MessageEnd { message } => {
                if let Some(message) = message.as_assistant() {
                    self.requested_effort = message.thinking_level;
                    self.reported_effort
                        .clone_from(&message.provider_thinking_level);
                }
            }
            AgentSessionEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
                parent_tool_call_id,
            } => {
                if is_worker_tool(tool_name) {
                    self.active_workers.insert(tool_call_id.clone());
                }
                if parent_tool_call_id.is_none() {
                    self.tool = Some(tool_name.clone());
                    self.status = match tool_name.as_str() {
                        "AskUserQuestion" => PulseStatus::Waiting,
                        "test" | "verify" => PulseStatus::Verifying,
                        "bash" if is_check(args) => PulseStatus::Verifying,
                        _ => PulseStatus::Executing,
                    };
                }
            }
            AgentSessionEvent::PermissionRequested { .. } => {
                self.status = PulseStatus::Waiting;
                self.pending_approvals = self.pending_approvals.saturating_add(1);
            }
            AgentSessionEvent::PermissionDecided { decision, .. } => {
                self.pending_approvals = self.pending_approvals.saturating_sub(1);
                self.status = if decision == "reject" {
                    PulseStatus::Blocked
                } else {
                    PulseStatus::Executing
                };
            }
            AgentSessionEvent::PermissionDenied { .. } => {
                self.pending_approvals = self.pending_approvals.saturating_sub(1);
                self.status = PulseStatus::Blocked;
            }
            AgentSessionEvent::ToolExecutionEnd {
                tool_call_id,
                tool_name,
                parent_tool_call_id,
                ..
            } => {
                self.active_workers.remove(tool_call_id);
                if parent_tool_call_id.is_none()
                    && tool_name == "AskUserQuestion"
                    && self.status == PulseStatus::Waiting
                {
                    self.status = PulseStatus::Thinking;
                    self.tool = None;
                }
            }
            AgentSessionEvent::AgentEnd {
                messages,
                will_retry,
            } => {
                self.tool = None;
                if *will_retry {
                    self.status = PulseStatus::Thinking;
                } else {
                    self.stopped_at = Some(Instant::now());
                    self.pending_approvals = 0;
                    self.active_workers.clear();
                    self.failure = messages
                        .iter()
                        .rev()
                        .find_map(AgentMessage::as_assistant)
                        .and_then(|message| match message.stop_reason {
                            StopReason::Aborted => Some(MessageKey::CockpitPulseBlockAborted),
                            StopReason::Error => Some(MessageKey::CockpitPulseBlockModel),
                            _ => None,
                        });
                    self.status = if self.failure.is_some() {
                        PulseStatus::Blocked
                    } else {
                        PulseStatus::Ready
                    };
                }
            }
            AgentSessionEvent::ThinkingLevelChanged { .. } => {
                self.requested_effort = None;
                self.reported_effort = None;
            }
            AgentSessionEvent::EntryAppended { entry } => self.observe_usage(entry),
            _ => {}
        }
    }

    fn should_flush_exec_cell(&mut self, event: &AgentSessionEvent) -> bool {
        match event {
            AgentSessionEvent::AgentStart => true,
            AgentSessionEvent::MessageStart { message } if message.role() == "user" => true,
            AgentSessionEvent::MessageStart { message }
            | AgentSessionEvent::MessageUpdate { message, .. }
            | AgentSessionEvent::MessageEnd { message }
                if message.role() == "assistant"
                    && !self.prose_boundary_emitted
                    && has_substantive_prose(message) =>
            {
                self.prose_boundary_emitted = true;
                true
            }
            _ => false,
        }
    }

    fn observe_usage(&mut self, entry: &SessionEntry) {
        let usage = match entry {
            SessionEntry::Message(entry) => match entry.message.as_standard() {
                Some(Message::Assistant(message)) => Some(&message.usage),
                Some(Message::ToolResult(result)) => result.usage.as_ref(),
                _ => None,
            },
            SessionEntry::Usage(entry) => Some(&entry.usage),
            SessionEntry::Compaction(entry) => entry.usage.as_ref(),
            SessionEntry::BranchSummary(entry) => entry.usage.as_ref(),
            _ => None,
        };
        if let Some(usage) = usage {
            add_usage_to_totals(&mut self.usage, usage);
        }
    }

    fn elapsed(&self) -> Option<Duration> {
        let start = self.started_at?;
        Some(
            self.stopped_at
                .unwrap_or_else(Instant::now)
                .saturating_duration_since(start),
        )
    }
}

struct PulseComponent(Weak<RefCell<InteractiveModeInner>>);

impl Component for PulseComponent {
    fn render(&mut self, width: usize) -> Vec<String> {
        let Some(inner_rc) = self.0.upgrade() else {
            return Vec::new();
        };
        let Ok(inner) = inner_rc.try_borrow() else {
            return Vec::new();
        };
        let drawer = InteractiveMode {
            inner: Rc::clone(&inner_rc),
        }
        .cockpit_drawer();
        let session = inner.runtime_host.session();
        let plan = session.plan_state();
        let locale = Locale::from_tag(inner.transcript_translator.borrow().locale());
        let pulse = &inner.workbench_ui.cockpit_timeline.pulse;
        let store = inner.workbench_ui.store.borrow();
        let snapshot = store.snapshot();
        let active = snapshot.and_then(|view| match &view.focus {
            FocusResolution::Applied(slot) => Some(slot.work_uid.as_str()),
            _ => None,
        });
        let objective = snapshot.and_then(|view| {
            view.candidates
                .iter()
                .find(|candidate| Some(candidate.work_uid.as_str()) == active)
        });
        let work = snapshot.and_then(|view| {
            view.work_views
                .iter()
                .find(|work| Some(work.work_uid.as_str()) == active)
        });
        let session_name = session.session_manager().get_session_name();
        let goal = objective
            .map(|candidate| candidate.reference.as_str())
            .or(session_name.as_deref())
            .or(pulse.last_goal.as_deref())
            .unwrap_or_default();
        let phase = pulse
            .failure
            .map(|label| locale.format(label, &[]))
            .or_else(|| plan_phase(&plan, locale))
            .or_else(|| pulse.tool.clone());
        let status = match (pulse.status, work) {
            (PulseStatus::Ready, Some(work))
                if work.lifecycle == WorkLifecycle::Accepted.into()
                    || work.acceptance.verdict == Some(Verdict::Passed.into()) =>
            {
                PulseStatus::Verified
            }
            (PulseStatus::Ready, Some(work)) if work.attention_summary.blocking > 0 => {
                PulseStatus::Waiting
            }
            (PulseStatus::Ready, Some(work))
                if matches!(
                    &work.lifecycle,
                    WireState::Known(
                        WorkLifecycle::NeedsManualReconciliation | WorkLifecycle::Rejected
                    )
                ) =>
            {
                PulseStatus::Blocked
            }
            (status, _) => status,
        };
        let effort = pulse
            .requested_effort
            .unwrap_or_else(|| session.thinking_level());
        let fallback_effort = session
            .model()
            .as_ref()
            .map_or(effort, |model| clamp_thinking_level(model, effort));
        let mode = if active.is_some() {
            PulseMode::Work
        } else if plan.plan_mode {
            PulseMode::Plan
        } else {
            PulseMode::Chat
        };
        let bar = PulseBar {
            mode,
            goal,
            phase: phase.as_deref(),
            status,
            requested: effort_label(effort),
            effective: pulse
                .reported_effort
                .as_deref()
                .unwrap_or_else(|| effort_label(fallback_effort)),
            elapsed: pulse.elapsed(),
            usage: Some(usage_display(pulse.usage)),
            context_percent: context_window_percent(&session),
            pending_approvals: pending_approval_count(&inner, snapshot, pulse),
            active_workers: active_worker_count(snapshot, &drawer, pulse),
        };
        vec![bar.render(width, locale)]
    }
}

impl InteractiveMode {
    pub(crate) fn cockpit_pulse_component(&self) -> SharedComponent {
        shared(&Rc::new(RefCell::new(PulseComponent(self.downgrade()))))
    }

    pub(crate) fn observe_cockpit_pulse(&mut self, event: &AgentSessionEvent) {
        let should_flush = {
            let mut inner = self.inner.borrow_mut();
            let pulse = &mut inner.workbench_ui.cockpit_timeline.pulse;
            pulse.observe(event);
            pulse.should_flush_exec_cell(event)
        };
        if should_flush {
            self.cockpit_timeline_boundary();
        }
        match event {
            AgentSessionEvent::PermissionDecided {
                tool_name,
                decision,
                target,
                reason,
                approval_id: None,
                ..
            } => {
                self.project_ephemeral_approval(tool_name, decision, target, reason.as_deref());
                self.request_render();
            }
            AgentSessionEvent::PermissionRequested { .. }
            | AgentSessionEvent::PermissionDenied { .. } => {
                self.request_render();
            }
            _ => {}
        }
    }

    pub(in crate::interactive_mode) fn remember_cockpit_goal(&self, message: &AgentMessage) {
        self.inner
            .borrow_mut()
            .workbench_ui
            .cockpit_timeline
            .pulse
            .last_goal = user_goal(message);
    }
}

pub(super) fn session_usage(mode: &InteractiveMode) -> UsageTotals {
    let mut pulse = PulseState::default();
    for entry in mode.session_manager().get_entries() {
        pulse.observe_usage(&entry);
    }
    pulse.usage
}

fn usage_display(usage: UsageTotals) -> PulseUsage {
    let input = usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write);
    PulseUsage {
        cost_usd: usage.cost,
        tokens: input.saturating_add(usage.output),
        cache_hit_percent: (u128::from(usage.cache_read) * 100 / u128::from(input.max(1))) as u64,
    }
}

fn user_goal(message: &AgentMessage) -> Option<String> {
    let Message::User(message) = message.as_standard()? else {
        return None;
    };
    match &message.content {
        UserContent::Text(text) => first_nonempty_line(text),
        UserContent::Blocks(blocks) => blocks.iter().find_map(|block| match block {
            UserContentBlock::Text(block) => first_nonempty_line(&block.text),
            UserContentBlock::Image(_) => None,
        }),
    }
}

fn plan_phase(plan: &SessionPlanState, locale: Locale) -> Option<String> {
    let (index, step) = plan
        .steps
        .iter()
        .enumerate()
        .find(|(_, step)| step.status == PlanStepStatus::InProgress)
        .or_else(|| {
            plan.steps
                .iter()
                .enumerate()
                .find(|(_, step)| step.status != PlanStepStatus::Completed)
        })?;
    Some(locale.format(
        MessageKey::CockpitPulseStep,
        &[
            &(index + 1).to_string(),
            &plan.steps.len().to_string(),
            step.active_form.as_deref().unwrap_or(&step.step),
        ],
    ))
}

pub(super) fn current_plan_steer_target(mode: &InteractiveMode) -> Option<String> {
    let plan = mode.session().plan_state();
    let locale = Locale::from_tag(mode.inner.borrow().transcript_translator.borrow().locale());
    plan_phase(&plan, locale)
}

fn effort_label(level: ModelThinkingLevel) -> &'static str {
    match level {
        ModelThinkingLevel::Off => "off",
        ModelThinkingLevel::Minimal => "minimal",
        ModelThinkingLevel::Low => "low",
        ModelThinkingLevel::Medium => "medium",
        ModelThinkingLevel::High => "high",
        ModelThinkingLevel::Xhigh => "xhigh",
        ModelThinkingLevel::Max => "max",
    }
}

fn is_check(args: &JsonValue) -> bool {
    let Some(command) = args["command"].as_str() else {
        return false;
    };
    let mut words = command.split_whitespace();
    matches!(
        (words.next(), words.next()),
        (Some("cargo"), Some("test" | "nextest" | "check" | "clippy"))
            | (Some("npm" | "pnpm" | "bun"), Some("test"))
            | (Some("pytest"), _)
            | (Some("go"), Some("test"))
    )
}

fn is_worker_tool(name: &str) -> bool {
    matches!(
        name,
        "subagent" | "agent" | "task" | "delegate" | "work_spawn" | "spawn_agent"
    )
}

fn has_substantive_prose(message: &AgentMessage) -> bool {
    let Some(assistant) = message.as_assistant() else {
        return false;
    };
    assistant.content.iter().any(|block| match block {
        AssistantContentBlock::Text(text) => !text.text.trim().is_empty(),
        _ => false,
    })
}

fn context_window_percent(session: &AgentSession) -> Option<u64> {
    session
        .get_context_usage()
        .and_then(|usage| usage.percent)
        .filter(|percent| percent.is_finite() && *percent >= 0.0)
        .map(|percent| percent.round() as u64)
}

fn pending_approval_count(
    inner: &InteractiveModeInner,
    snapshot: Option<&ForegroundSnapshot>,
    pulse: &PulseState,
) -> usize {
    let dialog_approvals = inner
        .extension_dialogs
        .iter()
        .filter(|dialog| {
            dialog
                .blocked
                .as_ref()
                .is_some_and(|blocked| blocked.kind == ProgramStatusKind::Permission)
        })
        .count();
    let inbox_approvals = snapshot
        .map(|view| view.inbox_counts.approval as usize)
        .unwrap_or(0);
    inbox_approvals
        .max(pulse.pending_approvals)
        .max(dialog_approvals)
}

fn active_worker_count(
    snapshot: Option<&ForegroundSnapshot>,
    drawer: &Rc<RefCell<InspectorDrawer>>,
    pulse: &PulseState,
) -> usize {
    let work_running = snapshot.map_or(0, |view| {
        view.work_views
            .iter()
            .filter(|work| work.run_terminal.state == WireState::Known(RunState::Running))
            .count()
    });
    let graph_running = drawer.try_borrow().ok().map_or(0, |drawer| {
        let InspectorData::Ready(graph) = &drawer.graph else {
            return 0;
        };
        graph
            .nodes()
            .iter()
            .filter(|node| matches!(node.state, WorkGraphState::Running))
            .count()
    });
    work_running
        .max(graph_running)
        .max(pulse.active_workers.len())
}

#[cfg(test)]
mod tests {
    use kiana_ai::types::{AssistantMessage, TextContent, ThinkingContent, ToolCall};
    use serde_json::json;

    use super::*;

    fn assistant_message(content: Vec<AssistantContentBlock>) -> AgentMessage {
        let mut message = AssistantMessage::default();
        message.content = content;
        AgentMessage::Standard(Message::Assistant(message))
    }

    #[test]
    fn multi_turn_exploration_without_prose_does_not_flush_open_exec_cell() {
        let mut pulse = PulseState::default();
        let thinking_only = assistant_message(vec![
            AssistantContentBlock::Thinking(ThinkingContent {
                thinking: "checking another file".into(),
                ..ThinkingContent::default()
            }),
            AssistantContentBlock::ToolCall(ToolCall {
                id: "call-2".into(),
                name: "grep".into(),
                ..ToolCall::default()
            }),
        ]);
        let start = AgentSessionEvent::MessageStart {
            message: assistant_message(Vec::new()),
        };
        pulse.observe(&start);
        assert!(!pulse.should_flush_exec_cell(&start));

        let end = AgentSessionEvent::MessageEnd {
            message: thinking_only,
        };
        pulse.observe(&end);
        assert!(!pulse.should_flush_exec_cell(&end));

        let prose = assistant_message(vec![AssistantContentBlock::Text(TextContent {
            text: "Found the cause.".into(),
            ..TextContent::default()
        })]);
        let prose_start = AgentSessionEvent::MessageStart {
            message: assistant_message(Vec::new()),
        };
        pulse.observe(&prose_start);
        assert!(!pulse.should_flush_exec_cell(&prose_start));

        let prose_end = AgentSessionEvent::MessageEnd { message: prose };
        pulse.observe(&prose_end);
        assert!(pulse.should_flush_exec_cell(&prose_end));
        assert!(!pulse.should_flush_exec_cell(&prose_end));
    }

    #[test]
    fn tracks_pending_approvals_and_active_workers() {
        let mut pulse = PulseState::default();
        pulse.observe(&AgentSessionEvent::PermissionRequested {
            tool_name: "bash".into(),
            action: "execute".into(),
            summary: "rm -rf".into(),
            target: "rm".into(),
            reason: "confirm".into(),
            approval_id: None,
        });
        assert_eq!(pulse.pending_approvals, 1);

        pulse.observe(&AgentSessionEvent::ToolExecutionStart {
            tool_call_id: "w-1".into(),
            tool_name: "subagent".into(),
            args: json!({}),
            parent_tool_call_id: None,
        });
        assert_eq!(pulse.active_workers.len(), 1);

        pulse.observe(&AgentSessionEvent::PermissionDecided {
            tool_name: "bash".into(),
            decision: "allow-once".into(),
            scope: None,
            reason: None,
            target: "rm".into(),
            approval_id: None,
        });
        pulse.observe(&AgentSessionEvent::ToolExecutionEnd {
            tool_call_id: "w-1".into(),
            tool_name: "subagent".into(),
            result: json!({}),
            is_error: false,
            duration_ms: None,
            parent_tool_call_id: None,
        });
        assert_eq!(pulse.pending_approvals, 0);
        assert!(pulse.active_workers.is_empty());
    }
}
