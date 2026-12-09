use kiana_tui::components::text_component::Text;
use kiana_tui::theme::ThemeColor;
use kiana_tui::tui::Component;

use super::{ThemeSnapshot, js_round};

pub(super) struct ProgressBar {
    theme: ThemeSnapshot,
    ratio: f64,
}

impl ProgressBar {
    pub(super) fn new(theme: ThemeSnapshot, ratio: f64) -> Self {
        Self { theme, ratio }
    }
}

impl Component for ProgressBar {
    fn render(&mut self, width: usize) -> Vec<String> {
        let percent = kiana_json::js_num::to_radix_string(js_round(self.ratio * 100.0), 10);
        let percent = format!("{percent}%");
        // Keep space for the percentage before adding any bar cells.
        let padding = usize::from(width >= percent.len() + 2);
        let cells = width
            .saturating_sub(2 * padding + percent.len() + 1)
            .min(40);
        let line = if cells == 0 || self.ratio.is_nan() {
            percent
        } else {
            let filled = js_round(self.ratio.clamp(0.0, 1.0) * cells as f64) as usize;
            format!(
                "{}{} {percent}",
                "█".repeat(filled),
                "─".repeat(cells - filled)
            )
        };
        Text::with_padding(self.theme.fg(ThemeColor::Accent, &line), padding, 0).render(width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_tui::text::visible_width;

    #[test]
    fn keeps_the_percentage_on_one_line_when_the_terminal_narrows() {
        let theme = kiana_tui::theme::theme::get_theme_by_name("dark").expect("dark theme");
        let mut bar = ProgressBar::new(ThemeSnapshot::capture(&theme), 1.0);
        for width in [80, 22, 6, 4] {
            let rendered = bar.render(width);
            assert_eq!(rendered.len(), 1, "width {width}: {rendered:?}");
            assert!(rendered[0].contains("100%"), "width {width}: {rendered:?}");
            assert_eq!(visible_width(&rendered[0]), width);
        }
    }
}
