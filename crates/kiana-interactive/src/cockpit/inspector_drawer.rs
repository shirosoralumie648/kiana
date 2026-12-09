//! The four cockpit views, rendered in a scrollable side drawer.

use std::collections::BTreeSet;

use kiana_session::agent_session::{PlanStepStatus, SessionPlanState};
use kiana_session::cockpit_projection::{ContextControlSelection, ContextXRay};
use kiana_session::subagent::{WorkGraph, WorkGraphState};
use kiana_session_core::work_protocol::WireState;
use kiana_session_core::work_protocol::foreground::{
    GateOutcome, ReceiptStatus, RunState, TerminalOutcome, Verdict, WorkForegroundView,
    WorkLifecycle,
};
use kiana_tui::keys::matches_key;
use kiana_tui::text::mark_no_select;
use kiana_tui::theme::{ThemeBg, ThemeColor};

use crate::workbench::operations::i18n::{Locale, MessageKey as Key};

use super::{fit_line, paint_bg, paint_fg};

#[path = "context_choices.rs"]
mod context_choices;
#[path = "context_xray.rs"]
mod context_xray;

use context_choices::ContextChoices;
pub(crate) use context_choices::{ContextAction, ContextChoice};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum InspectorView {
    #[default]
    Plan,
    Changes,
    Acceptance,
    Context,
}

impl InspectorView {
    const ALL: [Self; 4] = [Self::Plan, Self::Changes, Self::Acceptance, Self::Context];

    const fn key(self) -> Key {
        match self {
            Self::Plan => Key::InspectorPlan,
            Self::Changes => Key::InspectorChanges,
            Self::Acceptance => Key::InspectorAcceptance,
            Self::Context => Key::InspectorContext,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

struct Line {
    text: String,
    color: ThemeColor,
}

impl Line {
    fn new(text: String, color: ThemeColor) -> Self {
        Self { text, color }
    }

    fn plain(text: String) -> Self {
        Self::new(text, ThemeColor::Text)
    }

    fn render(self, width: usize) -> String {
        let text = fit_line(&self.text, width);
        let padding = width.saturating_sub(kiana_tui::text::visible_width(&text));
        let text = format!("{}{}", paint_fg(self.color, &text), " ".repeat(padding));
        paint_bg(ThemeBg::IslandBg, &text)
    }
}

#[derive(Default)]
pub(crate) enum InspectorData<T> {
    #[default]
    Unavailable,
    Loading,
    Ready(T),
    Failed(String),
}

pub(crate) struct ChangeRow {
    pub(crate) path: String,
    pub(crate) status: char,
    pub(crate) added: usize,
    pub(crate) removed: usize,
}

#[derive(Clone)]
pub(crate) struct ContextSummary {
    pub(crate) report: ContextXRay,
    pub(crate) has_cache_usage: bool,
    pub(crate) raw_system_prompt: String,
}

#[derive(Default)]
pub(crate) struct InspectorDrawer {
    view: InspectorView,
    offset: usize,
    viewport: usize,
    show_raw_prompt: bool,
    context_choices: ContextChoices,
    pub(crate) plan: SessionPlanState,
    pub(crate) graph: InspectorData<WorkGraph>,
    pub(crate) changes: InspectorData<Vec<ChangeRow>>,
    pub(crate) work: Option<WorkForegroundView>,
    pub(crate) snapshot_incomplete: bool,
    pub(crate) session_running: bool,
    pub(crate) context: Option<ContextSummary>,
}

impl InspectorDrawer {
    pub(crate) fn view(&self) -> InspectorView {
        self.view
    }

    pub(crate) fn select(&mut self, view: InspectorView) {
        if self.view != view {
            self.view = view;
            self.offset = 0;
            self.show_raw_prompt = false;
        }
    }

    pub(crate) fn context_document(&self, locale: Locale) -> String {
        context_xray::document(self.context.as_ref(), locale)
    }

    pub(crate) fn update_context(
        &mut self,
        summary: Option<ContextSummary>,
        files: &BTreeSet<String>,
        controls: &ContextControlSelection,
    ) {
        self.context_choices
            .update(summary.as_ref(), files, controls);
        self.context = summary;
    }

    pub(crate) fn clear_context(&mut self) {
        self.context = None;
        self.context_choices = ContextChoices::default();
    }

    pub(crate) fn reveal_context_choice(&mut self) -> Option<(ContextChoice, bool)> {
        self.context_choices.reveal_selected();
        self.context_choices.selected().cloned()
    }

    pub(crate) fn can_toggle_context_prompt(&self) -> bool {
        self.view == InspectorView::Context
            && self
                .context
                .as_ref()
                .is_some_and(|context| !context.raw_system_prompt.is_empty())
    }

    pub(crate) fn handle_input(&mut self, data: &str) -> bool {
        let count = InspectorView::ALL.len();
        let index = self.view.index();
        if matches_key(data, "left") {
            self.select(InspectorView::ALL[(index + count - 1) % count]);
        } else if matches_key(data, "right") {
            self.select(InspectorView::ALL[(index + 1) % count]);
        } else if matches_key(data, "up") {
            self.step(-1);
        } else if matches_key(data, "down") {
            self.step(1);
        } else if matches_key(data, "pageUp") {
            self.offset = self.offset.saturating_sub(self.viewport);
        } else if matches_key(data, "pageDown") {
            self.offset = self.offset.saturating_add(self.viewport);
        } else if matches_key(data, "enter") && self.can_toggle_context_prompt() {
            self.show_raw_prompt = !self.show_raw_prompt;
        } else {
            return false;
        }
        true
    }

    fn step(&mut self, direction: isize) {
        if self.view != InspectorView::Context || !self.context_choices.step(direction) {
            self.offset = self.offset.saturating_add_signed(direction);
        }
    }

    fn context_lines(&mut self, locale: Locale, width: usize) -> Vec<Line> {
        let (mut lines, selection) = self.context_choices.render(locale, width);
        if let Some(selection) = selection {
            let bottom = selection.end.saturating_sub(self.viewport);
            self.offset = self.offset.max(bottom).min(selection.start);
        }
        lines.extend(context_xray::drawer_lines(
            self.context.as_ref(),
            locale,
            width,
            self.show_raw_prompt,
        ));
        lines
    }

    pub(crate) fn render(&mut self, width: usize, height: usize, locale: Locale) -> Vec<String> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        self.viewport = height.saturating_sub(2);
        let lines = match self.view {
            InspectorView::Plan => self.plan_lines(locale),
            InspectorView::Changes => self.change_lines(locale),
            InspectorView::Acceptance => self.acceptance_lines(locale),
            InspectorView::Context => self.context_lines(locale, width),
        };
        self.offset = self.offset.min(lines.len().saturating_sub(self.viewport));
        let end = lines.len().min(self.offset + self.viewport);
        let position = if end != 0 && lines.len() > self.viewport {
            format!(" · {}–{end}/{}", self.offset + 1, lines.len())
        } else {
            String::new()
        };
        let title = Line::new(
            format!(
                "‹ {} ›  {}/{}{position}",
                locale.text(self.view.key()),
                self.view.index() + 1,
                InspectorView::ALL.len(),
            ),
            ThemeColor::Accent,
        );
        let mut out = vec![mark_no_select(title.render(width))];
        if height == 1 {
            return out;
        }
        out.extend(
            lines
                .into_iter()
                .skip(self.offset)
                .take(self.viewport)
                .map(|line| line.render(width)),
        );
        out.resize_with(height - 1, || Line::plain(String::new()).render(width));
        let navigation =
            if self.view == InspectorView::Context && self.context_choices.selected().is_some() {
                Key::InspectorContextNavigation
            } else {
                Key::InspectorNavigation
            };
        out.push(mark_no_select(
            Line::new(locale.text(navigation), ThemeColor::Muted).render(width),
        ));
        out
    }

    fn plan_lines(&self, locale: Locale) -> Vec<Line> {
        let mut lines = Vec::new();
        if self.plan.steps.is_empty() {
            let content = self.plan.content.as_deref().unwrap_or_default();
            lines.extend(
                content
                    .lines()
                    .take(120)
                    .map(|line| Line::plain(line.into())),
            );
            if lines.is_empty() {
                lines.push(Line::plain(locale.text(Key::InspectorNoPlan)));
            }
        } else {
            let (completed, total) =
                kiana_session::panel_commands::plan_step_counts(&self.plan.steps);
            lines.push(Line::plain(locale.format(
                Key::InspectorPlanProgress,
                &[
                    &completed.to_string(),
                    &total.to_string(),
                    &self.plan.revision.to_string(),
                ],
            )));
            lines.extend(self.plan.steps.iter().map(|step| {
                let (symbol, label) = match step.status {
                    PlanStepStatus::Pending => ("○", Key::InspectorPending),
                    PlanStepStatus::InProgress => ("▸", Key::InspectorRunning),
                    PlanStepStatus::Completed => ("✓", Key::InspectorDone),
                    PlanStepStatus::Blocked => ("!", Key::InspectorBlocked),
                };
                let text = if step.status == PlanStepStatus::InProgress {
                    step.active_form.as_deref().unwrap_or(&step.step)
                } else {
                    &step.step
                };
                Line::plain(format!("{symbol} {text} · {}", locale.text(label)))
            }));
        }
        if let Some(explanation) = &self.plan.explanation {
            lines.push(Line::plain(explanation.clone()));
        }
        match &self.graph {
            InspectorData::Ready(graph) if !graph.nodes().is_empty() => {
                lines.push(Line::new(
                    locale.text(Key::InspectorGraph),
                    ThemeColor::Accent,
                ));
                lines.extend(graph.nodes().iter().map(|node| {
                    let id = node.resumed_from.map_or_else(
                        || format!("#{}", node.work_id.0),
                        |parent| format!("#{} → #{}", parent.0, node.work_id.0),
                    );
                    let state = match &node.state {
                        WorkGraphState::Running => locale.text(Key::InspectorRunning),
                        WorkGraphState::Terminal {
                            status,
                            stop_reason,
                        } => {
                            let state = locale.text(match status.as_str() {
                                "success" => Key::InspectorDone,
                                "failed" => Key::InspectorFailed,
                                "cancelled" => Key::InspectorCancelled,
                                "suspended" => Key::InspectorSuspended,
                                "timed_out" => Key::InspectorTimedOut,
                                "skipped" => Key::InspectorSkipped,
                                _ => Key::Unknown,
                            });
                            stop_reason.as_ref().map_or_else(
                                || state.clone(),
                                |reason| format!("{state} · {reason}"),
                            )
                        }
                    };
                    Line::plain(format!("{id} · {} · {state}", node.profile))
                }));
            }
            InspectorData::Failed(detail) => {
                lines.push(Line::plain(locale.text(Key::InspectorGraphError)));
                lines.push(Line::plain(detail.clone()));
            }
            _ => {}
        }
        lines
    }

    fn change_lines(&self, locale: Locale) -> Vec<Line> {
        match &self.changes {
            InspectorData::Ready(changes) if changes.is_empty() => {
                vec![Line::plain(locale.text(Key::InspectorNoChanges))]
            }
            InspectorData::Ready(changes) => changes
                .iter()
                .map(|change| {
                    Line::plain(format!(
                        "{} +{}/−{}  {}",
                        change.status, change.added, change.removed, change.path
                    ))
                })
                .collect(),
            InspectorData::Failed(detail) => vec![
                Line::plain(locale.text(Key::InspectorChangesError)),
                Line::plain(detail.clone()),
            ],
            _ => vec![Line::plain(locale.text(Key::InspectorLoading))],
        }
    }

    fn acceptance_lines(&self, locale: Locale) -> Vec<Line> {
        let work = self.work.as_ref();
        let incomplete = self.snapshot_incomplete || work.is_some_and(|work| work.incomplete);
        let mut lines = Vec::new();
        if incomplete {
            lines.push(Line::new(locale.text(Key::Offline), ThemeColor::StaleBadge));
        } else if work.is_none() {
            lines.push(Line::plain(locale.text(Key::InspectorNoWork)));
        }
        let run = match work {
            Some(work) => run_state(work),
            None if self.session_running => Key::InspectorRunning,
            None => Key::Unknown,
        };
        let receipt = work.map_or(Key::InspectorPending, receipt_state);
        let verification =
            work.map_or(Key::Unverified, |work| verification_state(work, incomplete));
        let settlement = work.map_or(Key::InspectorOpen, |work| {
            settlement_state(work, incomplete)
        });
        lines.extend([
            status_line(locale, Key::InspectorRun, run, false),
            status_line(locale, Key::InspectorReceipt, receipt, false),
            status_line(
                locale,
                Key::InspectorVerification,
                verification,
                verification == Key::InspectorPassed,
            ),
            status_line(
                locale,
                Key::InspectorSettlement,
                settlement,
                settlement == Key::Accepted,
            ),
        ]);
        if let Some(conflict) = work.and_then(|work| work.acceptance.spec_test_conflict.as_ref()) {
            lines.extend(
                conflict
                    .frozen_clause_refs
                    .iter()
                    .chain(&conflict.reproduction_evidence_refs)
                    .map(|reference| Line::plain(reference.clone())),
            );
        }
        lines
    }
}

fn run_state(work: &WorkForegroundView) -> Key {
    match &work.run_terminal.state {
        WireState::Known(RunState::Pending) => Key::InspectorPending,
        WireState::Known(RunState::Running) => Key::InspectorRunning,
        WireState::Known(RunState::AwaitingApproval) => Key::ApprovalPending,
        WireState::Known(RunState::Terminal) => match &work.run_terminal.terminal {
            Some(WireState::Known(TerminalOutcome::Success)) => Key::InspectorDone,
            Some(WireState::Known(TerminalOutcome::Failed)) => Key::InspectorFailed,
            Some(WireState::Known(TerminalOutcome::TimedOut)) => Key::InspectorTimedOut,
            Some(WireState::Known(TerminalOutcome::Cancelled)) => Key::InspectorCancelled,
            Some(WireState::Known(TerminalOutcome::Interrupted)) => Key::InspectorInterrupted,
            _ => Key::Unknown,
        },
        WireState::UnsupportedState(_) => Key::Unsupported,
    }
}

fn receipt_state(work: &WorkForegroundView) -> Key {
    match &work.last_receipt_status {
        Some(WireState::Known(ReceiptStatus::Completed)) => Key::InspectorSubmitted,
        Some(WireState::Known(ReceiptStatus::Partial)) => Key::InspectorPartial,
        Some(WireState::Known(ReceiptStatus::Failed)) => Key::InspectorFailed,
        Some(WireState::Known(ReceiptStatus::Cancelled)) => Key::InspectorCancelled,
        Some(WireState::Known(ReceiptStatus::Interrupted)) => Key::InspectorInterrupted,
        Some(WireState::UnsupportedState(_)) => Key::Unsupported,
        None if work.lifecycle == WorkLifecycle::Submitted.into() => Key::InspectorSubmitted,
        None => Key::InspectorPending,
    }
}

fn verification_state(work: &WorkForegroundView, incomplete: bool) -> Key {
    match &work.acceptance.verdict {
        Some(WireState::Known(Verdict::Passed))
            if !incomplete && work.acceptance.spec_test_conflict.is_none() =>
        {
            Key::InspectorPassed
        }
        Some(WireState::Known(Verdict::Failed)) => Key::InspectorFailed,
        Some(WireState::Known(Verdict::SpecTestConflict)) => Key::InspectorConflict,
        Some(WireState::Known(Verdict::Unverifiable)) => Key::InspectorUnverifiable,
        Some(WireState::UnsupportedState(_)) => Key::Unsupported,
        _ => Key::Unverified,
    }
}

fn settlement_state(work: &WorkForegroundView, incomplete: bool) -> Key {
    match &work.lifecycle {
        WireState::Known(WorkLifecycle::Accepted)
            if !incomplete
                && work.acceptance.spec_test_conflict.is_none()
                && work.acceptance.verdict == Some(Verdict::Passed.into())
                && work.acceptance.gate_outcome == Some(GateOutcome::Accept.into()) =>
        {
            Key::Accepted
        }
        WireState::Known(WorkLifecycle::Accepted) => Key::Unknown,
        WireState::Known(WorkLifecycle::UserAcceptedUnverified) if !incomplete => {
            Key::InspectorUserAccepted
        }
        WireState::Known(WorkLifecycle::Rejected) => Key::Rejected,
        WireState::Known(WorkLifecycle::NeedsManualReconciliation) => Key::InspectorReconcile,
        WireState::Known(WorkLifecycle::Closed) => Key::InspectorClosed,
        WireState::Known(WorkLifecycle::Archived) => Key::InspectorArchived,
        WireState::UnsupportedState(_) => Key::Unsupported,
        _ => Key::InspectorOpen,
    }
}

fn status_line(locale: Locale, name: Key, state: Key, verified: bool) -> Line {
    let (marker, color) = if verified {
        ("✓", ThemeColor::VerifyPassed)
    } else if matches!(
        state,
        Key::InspectorFailed | Key::Rejected | Key::InspectorConflict
    ) {
        ("×", ThemeColor::Error)
    } else {
        ("·", ThemeColor::VerifyPending)
    };
    Line::new(
        format!("{}  {marker} {}", locale.text(name), locale.text(state)),
        color,
    )
}

#[cfg(test)]
mod tests {
    use kiana_session_core::work_protocol::foreground::{
        AcceptanceView, AttentionSummary, BudgetSummary, RunTerminal,
    };

    use super::*;

    fn submitted_work() -> WorkForegroundView {
        WorkForegroundView {
            work_uid: "work-1".into(),
            header_revision: 0,
            lifecycle: WorkLifecycle::Submitted.into(),
            run_terminal: RunTerminal {
                state: RunState::Terminal.into(),
                terminal: Some(TerminalOutcome::Success.into()),
            },
            last_receipt_status: Some(ReceiptStatus::Completed.into()),
            acceptance: AcceptanceView {
                verdict: Some(Verdict::Unverified.into()),
                gate_outcome: Some(GateOutcome::StaySubmitted.into()),
                spec_test_conflict: None,
            },
            budget_summary: BudgetSummary {
                used_micro_usd: 0,
                limit_micro_usd: None,
            },
            attention_summary: AttentionSummary {
                blocking: 0,
                open: 0,
            },
            timeline_cursor: String::new(),
            as_of_seq: 0,
            incomplete: false,
            routing: None,
            local_repair: None,
            deadlock_detected: None,
            failure_event: None,
        }
    }

    #[test]
    fn submission_and_acceptance_are_independent() {
        let mut work = submitted_work();
        assert_eq!(run_state(&work), Key::InspectorDone);
        assert_eq!(receipt_state(&work), Key::InspectorSubmitted);
        assert_eq!(verification_state(&work, false), Key::Unverified);
        assert_eq!(settlement_state(&work, false), Key::InspectorOpen);

        work.acceptance.verdict = Some(Verdict::Passed.into());
        work.acceptance.gate_outcome = Some(GateOutcome::Accept.into());
        assert_eq!(settlement_state(&work, false), Key::InspectorOpen);
        work.lifecycle = WorkLifecycle::Accepted.into();
        assert_eq!(settlement_state(&work, false), Key::Accepted);
        assert_eq!(settlement_state(&work, true), Key::Unknown);
        assert_eq!(verification_state(&work, true), Key::Unverified);
    }

    #[test]
    fn drawer_navigation_and_width_work_with_cjk() {
        let mut drawer = InspectorDrawer::default();
        assert!(drawer.handle_input("\x1b[D"));
        assert_eq!(drawer.view(), InspectorView::Context);
        let lines = drawer.render(19, 3, Locale::ZhCn);
        assert_eq!(lines.len(), 3);
        assert!(
            lines
                .iter()
                .all(|line| kiana_tui::text::visible_width(line) <= 19)
        );
        assert!(lines[0].contains("上下文透视"));
        assert!(!drawer.handle_input("x"));
        assert!(drawer.handle_input("\x1b[C"));
        assert_eq!(drawer.view(), InspectorView::Plan);
    }
}
