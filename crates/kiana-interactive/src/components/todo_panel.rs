//! Renders the session plan above the editor and in the `/todos` selector.

use kiana_session::agent_session::{PlanStep, PlanStepStatus};
use kiana_session::panel_commands::{NO_SESSION_PLAN, plan_step_counts, sanitize_status_text};
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::text::truncate_to_width;
use kiana_tui::theme::{THEME, ThemeColor};
use kiana_tui::tui::Component;

pub struct TodoPanel {
    steps: Vec<PlanStep>,
    on_close: Option<Box<dyn FnOnce()>>,
}

impl TodoPanel {
    pub fn new(steps: Vec<PlanStep>) -> Self {
        Self {
            steps,
            on_close: None,
        }
    }

    /// Invoke the host callback when the plan is dismissed.
    pub fn dismissible(mut self, on_close: impl FnOnce() + 'static) -> Self {
        self.on_close = Some(Box::new(on_close));
        self
    }

    pub fn set_steps(&mut self, steps: Vec<PlanStep>) {
        self.steps = steps;
    }
}

impl Component for TodoPanel {
    fn render(&mut self, width: usize) -> Vec<String> {
        let theme = THEME.current().expect("theme initialized");
        let mut lines = if self.steps.is_empty() {
            vec![theme.fg(ThemeColor::Muted, NO_SESSION_PLAN)]
        } else {
            let (completed, total) = plan_step_counts(&self.steps);
            let mut lines = vec![theme.bold(&format!("Plan ({completed}/{total})"))];
            lines.extend(self.steps.iter().map(|step| {
                let (marker, color) = match step.status {
                    PlanStepStatus::Completed => ("✓", ThemeColor::Success),
                    PlanStepStatus::InProgress => ("●", ThemeColor::Accent),
                    PlanStepStatus::Pending => ("○", ThemeColor::Muted),
                    PlanStepStatus::Blocked => ("!", ThemeColor::Warning),
                };
                let text = sanitize_status_text(&step.step);
                if step.status == PlanStepStatus::InProgress {
                    theme.bold(&theme.fg(color, &format!("{marker} {text}")))
                } else {
                    format!("{} {text}", theme.fg(color, marker))
                }
            }));
            lines
        };
        if self.on_close.is_some() {
            lines.push(theme.fg(ThemeColor::Muted, "Esc close"));
        }
        lines
            .into_iter()
            .map(|line| truncate_to_width(&line, width, "…", false))
            .collect()
    }

    fn handle_input(&mut self, data: &str) {
        if get_keybindings().matches(data, "tui.select.cancel")
            && let Some(on_close) = self.on_close.take()
        {
            on_close();
        }
    }

    fn handles_input(&self) -> bool {
        self.on_close.is_some()
    }
}
