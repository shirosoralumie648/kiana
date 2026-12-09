use kiana_tui::sanitizer::sanitize_single_line;
use kiana_tui::theme::theme_tokens::{ThemeBg, ThemeColor};

use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::{fit_line, paint_bg, paint_fg};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionEvidence {
    pub path: String,
    pub line: u64,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionPivot {
    pub attempt: u64,
    pub previous_failure: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionCard {
    pub id: String,
    pub conclusion: String,
    pub rejected_alternatives: Vec<String>,
    pub evidence: Vec<DecisionEvidence>,
    pub pivot: Option<DecisionPivot>,
    pub steerable: bool,
}

impl DecisionCard {
    pub fn render(&self, width: usize, locale: Locale) -> Vec<String> {
        if width == 0 {
            return Vec::new();
        }
        let styled = |text: &str, color| {
            let line = fit_line(text, width);
            paint_bg(ThemeBg::DecisionBg, &paint_fg(color, &line))
        };
        let title = locale.format(MessageKey::CockpitDecision, &[]);
        let conclusion = sanitize_single_line(&self.conclusion);
        let mut lines = vec![styled(
            &format!("◆ {title} · {conclusion}"),
            ThemeColor::DecisionAccent,
        )];

        for alternative in &self.rejected_alternatives {
            let alternative = sanitize_single_line(alternative);
            let text = locale.format(MessageKey::CockpitDecisionAlternative, &[&alternative]);
            lines.push(styled(&format!("  {text}"), ThemeColor::Text));
        }
        for evidence in &self.evidence {
            let path = sanitize_single_line(&evidence.path);
            let reference = format!("{path}:{}", evidence.line);
            let text = locale.format(MessageKey::CockpitDecisionEvidence, &[&reference]);
            if evidence.stale {
                lines.push(styled(&format!("  [STALE] {text}"), ThemeColor::StaleBadge));
            } else {
                lines.push(styled(&format!("  {text}"), ThemeColor::Text));
            }
        }
        if let Some(pivot) = &self.pivot {
            let attempt = pivot.attempt.to_string();
            let failure = sanitize_single_line(&pivot.previous_failure);
            let text = locale.format(MessageKey::CockpitDecisionPivot, &[&attempt, &failure]);
            lines.push(styled(&format!("  {text}"), ThemeColor::Text));
        }
        if self.steerable {
            let hint = locale.format(MessageKey::CockpitDecisionSteer, &[]);
            lines.push(styled(&format!("  {hint}"), ThemeColor::DecisionAccent));
        }
        lines
    }
}
