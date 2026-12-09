use std::rc::Rc;
use std::time::Duration;

use kiana_tui::theme::theme_tokens::ThemeColor;
use tokio::task::JoinHandle;
use tokio::time::Instant;

const STEP: Duration = Duration::from_millis(50);

/// Briefly extend an accent along the top rule of a newly mounted panel.
pub(crate) struct PanelOpening {
    started_at: Instant,
    repaint: JoinHandle<()>,
}

impl PanelOpening {
    pub(crate) fn start(reduced_motion: bool, request_render: Rc<dyn Fn()>) -> Option<Self> {
        if reduced_motion || tokio::runtime::Handle::try_current().is_err() {
            return None;
        }
        let started_at = Instant::now();
        let repaint =
            super::markdown_transform::catch_unwind_guarded(std::panic::AssertUnwindSafe(|| {
                tokio::task::spawn_local(async move {
                    tokio::time::sleep_until(started_at + STEP).await;
                    if started_at.elapsed() < STEP * 2 {
                        request_render();
                    }
                    tokio::time::sleep_until(started_at + STEP * 2).await;
                    request_render();
                })
            }))
            .ok()?;
        Some(Self {
            started_at,
            repaint,
        })
    }

    pub(crate) fn top_rule(opening: Option<&Self>, width: usize) -> String {
        let accent_width = opening.map_or(0, |opening| {
            let elapsed = opening.started_at.elapsed();
            if elapsed < STEP {
                width.div_ceil(4)
            } else if elapsed < STEP * 2 {
                width.div_ceil(2)
            } else {
                0
            }
        });
        let color = |token, width| {
            let line = "─".repeat(width);
            kiana_tui::theme::THEME.fg(token, &line).unwrap_or(line)
        };
        let mut rule = String::new();
        if accent_width > 0 {
            rule.push_str(&color(ThemeColor::Accent, accent_width));
        }
        if width > accent_width {
            rule.push_str(&color(ThemeColor::BorderMuted, width - accent_width));
        }
        rule
    }
}

impl Drop for PanelOpening {
    fn drop(&mut self) {
        self.repaint.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use kiana_tui::text::visible_width;

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn opening_settles_after_two_repaints_and_preserves_width() {
        kiana_tui::theme::init_theme(Some("dark"), false);
        tokio::task::LocalSet::new()
            .run_until(async {
                let paints = Rc::new(Cell::new(0));
                let observed = Rc::clone(&paints);
                let request: Rc<dyn Fn()> = Rc::new(move || observed.set(observed.get() + 1));
                assert!(PanelOpening::start(true, Rc::clone(&request)).is_none());
                let opening = PanelOpening::start(false, Rc::clone(&request)).unwrap();
                let resting = PanelOpening::top_rule(None, 8);
                let initial = PanelOpening::top_rule(Some(&opening), 8);
                assert_ne!(initial, resting);
                assert_eq!(visible_width(&PanelOpening::top_rule(Some(&opening), 1)), 1);
                tokio::time::sleep(STEP + Duration::from_millis(1)).await;
                assert_eq!(paints.get(), 1);
                let middle = PanelOpening::top_rule(Some(&opening), 8);
                assert_ne!(middle, initial);
                assert_eq!(visible_width(&middle), 8);
                tokio::time::sleep(STEP + Duration::from_millis(1)).await;
                assert_eq!(paints.get(), 2);
                assert_eq!(PanelOpening::top_rule(Some(&opening), 8), resting);

                let closed = PanelOpening::start(false, request).unwrap();
                drop(closed);
                tokio::time::sleep(STEP * 4).await;
                assert_eq!(paints.get(), 2);
            })
            .await;
    }
}
