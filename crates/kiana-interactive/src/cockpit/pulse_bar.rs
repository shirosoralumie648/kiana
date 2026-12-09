use std::time::Duration;

use kiana_tui::sanitizer::sanitize_single_line;
use kiana_tui::text::visible_width;
use kiana_tui::theme::theme_tokens::{ThemeBg, ThemeColor};

use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::{fit_line, paint_bg, paint_fg};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PulseStatus {
    #[default]
    Ready,
    Thinking,
    Executing,
    Verifying,
    Waiting,
    Verified,
    Blocked,
}

impl PulseStatus {
    fn indicator(self) -> (&'static str, ThemeColor, MessageKey) {
        match self {
            Self::Ready => ("○", ThemeColor::Muted, MessageKey::CockpitPulseReady),
            Self::Thinking => ("◌", ThemeColor::Accent, MessageKey::CockpitPulseThinking),
            Self::Executing => ("▶", ThemeColor::Accent, MessageKey::CockpitPulseExecuting),
            Self::Verifying => (
                "◇",
                ThemeColor::VerifyPending,
                MessageKey::CockpitPulseVerifying,
            ),
            Self::Waiting => (
                "!",
                ThemeColor::VerifyPending,
                MessageKey::CockpitPulseWaiting,
            ),
            Self::Verified => (
                "✓",
                ThemeColor::VerifyPassed,
                MessageKey::CockpitPulseVerified,
            ),
            Self::Blocked => ("×", ThemeColor::Error, MessageKey::CockpitPulseBlocked),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PulseMode {
    Chat,
    Plan,
    Work,
}

impl PulseMode {
    fn label(self) -> MessageKey {
        match self {
            Self::Chat => MessageKey::CockpitModeChat,
            Self::Plan => MessageKey::CockpitModePlan,
            Self::Work => MessageKey::CockpitModeWork,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PulseUsage {
    pub cost_usd: f64,
    pub tokens: u64,
    pub cache_hit_percent: u64,
}

#[derive(Debug)]
pub struct PulseBar<'a> {
    pub mode: PulseMode,
    pub goal: &'a str,
    pub phase: Option<&'a str>,
    pub status: PulseStatus,
    pub requested: &'a str,
    pub effective: &'a str,
    pub elapsed: Option<Duration>,
    pub usage: Option<PulseUsage>,
    pub context_percent: Option<u64>,
    pub pending_approvals: usize,
    pub active_workers: usize,
}

impl PulseBar<'_> {
    pub fn render(&self, width: usize, locale: Locale) -> String {
        if width == 0 {
            return String::new();
        }
        let badge = format!("[{}]", locale.format(self.mode.label(), &[]));
        let (symbol, color, state) = self.status.indicator();
        let state = format!("{symbol} {}", locale.format(state, &[]));
        let prefix_width = visible_width(&badge) + visible_width(&state) + 1;
        if width < prefix_width + 5 {
            return paint_bg(
                ThemeBg::PulseBg,
                &fit_line(&format!("{badge} {state}"), width),
            );
        }

        let permanent_width = prefix_width + 3;
        let mut remaining = width.saturating_sub(permanent_width);
        let mut suffix = String::new();
        let focus_width = if self.phase.is_some() { 20 } else { 8 };
        if self.pending_approvals > 0 {
            let count = self.pending_approvals.to_string();
            let approvals = locale.format(MessageKey::CockpitPulseApprovals, &[&count]);
            reserve_suffix(&mut suffix, &mut remaining, &approvals, focus_width.min(12));
        }
        if self.active_workers > 0 {
            let count = self.active_workers.to_string();
            let workers = locale.format(MessageKey::CockpitPulseWorkers, &[&count]);
            reserve_suffix(&mut suffix, &mut remaining, &workers, focus_width.min(12));
        }
        let requested = sanitize_single_line(self.requested);
        let effective = sanitize_single_line(self.effective);
        let effort = if requested == effective || requested.is_empty() {
            effective
        } else {
            format!("{requested} → {effective}")
        };
        if !effort.is_empty() {
            reserve_suffix(&mut suffix, &mut remaining, &effort, focus_width.min(14));
        }
        if let Some(context_percent) = self.context_percent {
            let pct = context_percent.to_string();
            let ctx = locale.format(MessageKey::CockpitPulseContext, &[&pct]);
            reserve_suffix(&mut suffix, &mut remaining, &ctx, focus_width.min(14));
        }
        if let Some(elapsed) = self.elapsed {
            reserve_suffix(
                &mut suffix,
                &mut remaining,
                &format!("{:.1}s", elapsed.as_secs_f64()),
                focus_width,
            );
        }
        if let Some(usage) = self.usage {
            reserve_suffix(
                &mut suffix,
                &mut remaining,
                &format!("${:.3}", usage.cost_usd),
                focus_width,
            );
            if width >= 105 {
                let tokens = usage.tokens.to_string();
                let cache = usage.cache_hit_percent.to_string();
                let budget = locale.format(MessageKey::CockpitPulseTokens, &[&tokens, &cache]);
                reserve_suffix(&mut suffix, &mut remaining, &budget, focus_width);
            }
        }

        let mut goal = sanitize_single_line(self.goal);
        if goal.is_empty() {
            goal = locale.format(MessageKey::CockpitSession, &[]);
        }
        if let Some(phase) = self.phase.map(sanitize_single_line) {
            if remaining >= 15 {
                let phase_budget = remaining - 3;
                let min_goal = visible_width(&goal).min(8).min(phase_budget / 2);
                let phase_width =
                    visible_width(&phase).clamp(phase_budget / 2, phase_budget - min_goal);
                goal = format!(
                    "{} · {}",
                    fit_line(&goal, phase_budget - phase_width),
                    fit_line(&phase, phase_width)
                );
            } else {
                goal = phase;
            }
        }
        let goal = fit_line(&goal, remaining);
        let state = paint_fg(color, &state);
        paint_bg(
            ThemeBg::PulseBg,
            &format!("{badge} {state} · {goal}{suffix}"),
        )
    }
}

fn reserve_suffix(suffix: &mut String, remaining: &mut usize, field: &str, focus_width: usize) {
    let width = visible_width(field) + 3;
    if *remaining >= width + focus_width {
        suffix.push_str(" · ");
        suffix.push_str(field);
        *remaining -= width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_at_every_width_and_language() {
        let pulse = PulseBar {
            mode: PulseMode::Work,
            goal: "中文目标\n複製計画\x1b[31m",
            phase: Some("Step 3/5 · Run checks"),
            status: PulseStatus::Verifying,
            requested: "high",
            effective: "medium",
            elapsed: Some(Duration::from_millis(1300)),
            usage: Some(PulseUsage {
                cost_usd: 0.125,
                tokens: 4200,
                cache_hit_percent: 71,
            }),
            context_percent: Some(42),
            pending_approvals: 2,
            active_workers: 3,
        };
        for locale in [Locale::En, Locale::ZhCn] {
            for width in 0..=160 {
                let rendered = pulse.render(width, locale);
                assert!(visible_width(&rendered) <= width, "{width} {rendered:?}");
                assert!(!rendered.contains(['\r', '\n']));
            }
        }
        let wide = pulse.render(160, Locale::En);
        for field in [
            "[Work]",
            "Verifying",
            "Approvals 2",
            "Workers 3",
            "high → medium",
            "ctx 42%",
            "1.3s",
            "$0.125",
            "4200 tokens · 71% cache",
        ] {
            assert!(wide.contains(field), "{wide}");
        }
        let wide_zh = pulse.render(160, Locale::ZhCn);
        for field in ["待审批 2", "并行 3", "上下文 42%"] {
            assert!(wide_zh.contains(field), "{wide_zh}");
        }
    }

    #[test]
    fn suppresses_redundant_unclamped_effort_and_zero_counts_on_narrow_terminals() {
        let pulse = PulseBar {
            mode: PulseMode::Chat,
            goal: "Inspect codebase",
            phase: None,
            status: PulseStatus::Thinking,
            requested: "medium",
            effective: "medium",
            elapsed: Some(Duration::from_millis(800)),
            usage: None,
            context_percent: Some(38),
            pending_approvals: 0,
            active_workers: 0,
        };
        let narrow = pulse.render(60, Locale::En);
        assert!(visible_width(&narrow) <= 60, "{narrow}");
        assert!(narrow.contains("medium"), "{narrow}");
        assert!(!narrow.contains("medium → medium"), "{narrow}");
        assert!(narrow.contains("ctx 38%"), "{narrow}");
        assert!(!narrow.contains("Approvals"), "{narrow}");
        assert!(!narrow.contains("Workers"), "{narrow}");
    }
}
