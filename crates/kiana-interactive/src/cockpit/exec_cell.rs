use std::time::{Duration, Instant};

use kiana_tui::sanitizer::sanitize_single_line;
use kiana_tui::theme::theme_tokens::ThemeColor;

use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::{fit_line, paint_fg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExploreKind {
    Read,
    Search,
    Lsp,
}

impl ExploreKind {
    pub fn from_tool(name: &str) -> Option<Self> {
        match name {
            "read" => Some(Self::Read),
            "grep" | "find" | "glob" | "ls" => Some(Self::Search),
            "lsp"
            | "lsp_definition"
            | "lsp_references"
            | "lsp_hover"
            | "lsp_diagnostics"
            | "lsp_document_symbols"
            | "lsp_workspace_symbols" => Some(Self::Lsp),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExecStatus {
    #[default]
    Queued,
    Running,
    Done,
    Failed,
}

impl ExecStatus {
    fn message(self) -> MessageKey {
        match self {
            Self::Queued => MessageKey::CockpitExplorePending,
            Self::Running => MessageKey::CockpitExploreRunning,
            Self::Done => MessageKey::CockpitExploreComplete,
            Self::Failed => MessageKey::CockpitExploreFailed,
        }
    }
}

#[derive(Debug)]
pub struct ExecItem {
    pub kind: ExploreKind,
    pub tool: String,
    pub target: String,
    pub status: ExecStatus,
    pub duration: Option<Duration>,
    pub summary: Option<String>,
}

#[derive(Debug, Default)]
pub struct ExecCell {
    pub items: Vec<ExecItem>,
    pub expanded: bool,
    started_at: Option<Instant>,
    last_completion: Option<Instant>,
}

impl ExecCell {
    pub fn new(expanded: bool) -> Self {
        Self {
            expanded,
            ..Self::default()
        }
    }

    pub fn start(&mut self, index: usize) {
        self.started_at.get_or_insert_with(Instant::now);
        self.items[index].status = ExecStatus::Running;
    }

    pub fn finish(
        &mut self,
        index: usize,
        failed: bool,
        duration: Option<Duration>,
        summary: Option<String>,
    ) {
        self.last_completion = Some(Instant::now());
        let item = &mut self.items[index];
        item.status = if failed {
            ExecStatus::Failed
        } else {
            ExecStatus::Done
        };
        item.duration = duration;
        item.summary = summary;
    }

    pub fn render(&self, width: usize, locale: Locale) -> Vec<String> {
        if width == 0 || self.items.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![self.summary_line(width, locale)];
        if self.expanded {
            for item in &self.items {
                let target = sanitize_single_line(&item.target);
                let mut detail = format!(
                    "  {} {} · {}",
                    item.tool,
                    target,
                    locale.format(item.status.message(), &[])
                );
                if let Some(duration) = item.duration {
                    detail.push_str(&format!(" · {:.1}ms", duration.as_secs_f64() * 1_000.0));
                }
                lines.push(fit_line(&detail, width));
                if let Some(summary) = &item.summary {
                    lines.push(fit_line(
                        &format!("    {}", sanitize_single_line(summary)),
                        width,
                    ));
                }
            }
        }
        lines
    }

    fn summary_line(&self, width: usize, locale: Locale) -> String {
        let running = self
            .items
            .iter()
            .any(|item| item.status == ExecStatus::Running);
        let failed = self
            .items
            .iter()
            .filter(|item| item.status == ExecStatus::Failed)
            .count();
        let marker = if self.expanded {
            "▾"
        } else if running {
            "◌"
        } else {
            "▸"
        };
        let mut fields = vec![format!(
            "{marker} {}",
            locale.format(MessageKey::CockpitExplore, &[])
        )];
        for (kind, key) in [
            (ExploreKind::Read, MessageKey::CockpitExploreReads),
            (ExploreKind::Search, MessageKey::CockpitExploreSearches),
            (ExploreKind::Lsp, MessageKey::CockpitExploreLsp),
        ] {
            let count = self.items.iter().filter(|item| item.kind == kind).count();
            if count > 0 {
                fields.push(locale.format(key, &[&count.to_string()]));
            }
        }
        if failed > 0 {
            fields.push(format!(
                "! {failed} {}",
                locale.format(MessageKey::CockpitExploreFailed, &[])
            ));
        }
        if let Some(elapsed) = self.elapsed(running) {
            fields.push(format!("{:.1}s", elapsed.as_secs_f64()));
        }
        fields.push(locale.format(
            if self.expanded {
                MessageKey::CockpitExploreCollapse
            } else {
                MessageKey::CockpitExploreExpand
            },
            &[],
        ));
        if running
            && width >= 85
            && let Some(item) = self
                .items
                .iter()
                .rev()
                .find(|item| item.status == ExecStatus::Running)
        {
            fields.push(sanitize_single_line(&item.target));
        }
        let text = fit_line(&fields.join(" · "), width);
        paint_fg(ThemeColor::ExecCellMuted, &text)
    }

    fn elapsed(&self, running: bool) -> Option<Duration> {
        if let Some(started) = self.started_at {
            let end = if running {
                Instant::now()
            } else {
                self.last_completion?
            };
            Some(end.saturating_duration_since(started))
        } else {
            self.items
                .iter()
                .filter_map(|item| item.duration)
                .reduce(|a, b| a.saturating_add(b))
        }
    }
}
