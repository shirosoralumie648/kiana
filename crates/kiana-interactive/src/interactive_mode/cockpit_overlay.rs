use std::cell::RefCell;
use std::rc::{Rc, Weak};

use kiana_tui::accessibility::{AccessibilityCapabilities, ColorPolicy};
use kiana_tui::keybindings::get_keybindings;
use kiana_tui::keys::matches_key;
use kiana_tui::sanitizer::{SanitizeOptions, sanitize};
use kiana_tui::text::{mark_no_select, wrap_selectable_text};
use kiana_tui::theme::ThemeColor;
use kiana_tui::tui::{Component, Focusable, TuiMouseEvent, TuiMouseEventResult, TuiMouseEventType};

use crate::cockpit::command_palette::{CommandPalette, InputEffect};
use crate::cockpit::{fit_line, paint_fg};
use crate::workbench::operations::i18n::{Locale, MessageKey};

use super::super::{InteractiveMode, InteractiveModeInner};

type Host = Weak<RefCell<InteractiveModeInner>>;

pub(super) struct PaletteView {
    palette: Rc<RefCell<CommandPalette>>,
    host: Host,
    focused: bool,
}

impl PaletteView {
    pub(super) fn new(palette: Rc<RefCell<CommandPalette>>, host: Host) -> Self {
        Self {
            palette,
            host,
            focused: false,
        }
    }
}

impl Focusable for PaletteView {
    fn focused(&self) -> bool {
        self.focused
    }

    fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.palette.borrow_mut().set_focused(focused);
    }
}

impl Component for PaletteView {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.palette.borrow_mut().render(width)
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        Some(self)
    }

    fn handle_input(&mut self, data: &str) {
        let effect = self.palette.borrow_mut().handle_input(data);
        if effect != InputEffect::None {
            after_input(&self.host, |mode| mode.apply_cockpit_palette_effect(effect));
        }
    }
}

pub(super) struct DocumentView {
    build: Box<dyn Fn(usize) -> String>,
    wrapped: Vec<String>,
    wrapped_width: Option<usize>,
    top: usize,
    page: usize,
    title: String,
    hint: String,
    host: Host,
}

impl DocumentView {
    pub(super) fn new(
        build: impl Fn(usize) -> String + 'static,
        locale: Locale,
        title: MessageKey,
        rows: usize,
        host: Host,
    ) -> Self {
        Self {
            build: Box::new(build),
            wrapped: Vec::new(),
            wrapped_width: None,
            top: 0,
            page: rows.saturating_sub(2).max(1),
            title: locale.text(title),
            hint: locale.text(MessageKey::CockpitDocumentKeys),
            host,
        }
    }

    pub(super) fn resize(&mut self, rows: usize) {
        self.page = rows.saturating_sub(2).max(1);
    }

    fn scroll(&mut self, delta: isize) {
        self.top = self
            .top
            .saturating_add_signed(delta)
            .min(self.wrapped.len().saturating_sub(self.page));
    }

    fn wrap(&mut self, width: usize) {
        if self.wrapped_width == Some(width) {
            return;
        }
        let text = sanitize(
            &(self.build)(width),
            SanitizeOptions {
                allow_sgr: AccessibilityCapabilities::detect().color_policy
                    != ColorPolicy::Disabled,
                preserve_tabs: false,
                ..Default::default()
            },
        );
        self.wrapped = wrap_selectable_text(&text, width.max(1));
        self.wrapped_width = Some(width);
    }
}

impl Component for DocumentView {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.wrap(width);
        self.scroll(0);
        let header = paint_fg(ThemeColor::DecisionAccent, &fit_line(&self.title, width));
        let hint = fit_line(&self.hint, width);
        let mut frame = vec![mark_no_select(header)];
        frame.extend(self.wrapped.iter().skip(self.top).take(self.page).cloned());
        frame.resize(self.page + 1, String::new());
        frame.push(mark_no_select(hint));
        frame
    }

    fn handle_input(&mut self, data: &str) {
        let page = self.page as isize;
        if is_document_close_key(data) {
            after_input(&self.host, InteractiveMode::close_cockpit_overlay);
        } else if matches_key(data, "up") || matches_key(data, "k") {
            self.scroll(-1);
        } else if matches_key(data, "down") || matches_key(data, "j") {
            self.scroll(1);
        } else if matches_key(data, "pageUp") {
            self.scroll(-page);
        } else if matches_key(data, "pageDown") {
            self.scroll(page);
        } else if matches_key(data, "home") {
            self.top = 0;
        } else if matches_key(data, "end") {
            self.top = self.wrapped.len().saturating_sub(self.page);
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.event_type != TuiMouseEventType::Wheel {
            return None;
        }
        self.scroll(event.wheel_delta? as isize);
        Some(TuiMouseEventResult {
            handled: Some(true),
            ..Default::default()
        })
    }
}

fn is_document_close_key(data: &str) -> bool {
    matches_key(data, "escape")
        || get_keybindings().matches(data, "app.cockpit.palette")
        || matches_key(data, "ctrl+c")
        || matches_key(data, "q")
}

fn after_input(host: &Host, action: impl FnOnce(&mut InteractiveMode) + 'static) {
    let host = host.clone();
    tokio::task::spawn_local(async move {
        if let Some(inner) = host.upgrade() {
            action(&mut InteractiveMode { inner });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_view_supports_vim_scroll_and_close_keys() {
        let mut view = DocumentView::new(
            |_| {
                (1..=10)
                    .map(|index| format!("line {index}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            },
            Locale::En,
            MessageKey::CockpitPaletteDiff,
            5,
            Weak::new(),
        );
        let first = view.render(40);
        assert!(first.iter().any(|line| line.contains("line 1")));
        assert!(first.last().is_some_and(|line| line.contains("j/k")));
        assert!(first.last().is_some_and(|line| line.contains("Esc/q")));

        view.handle_input("j");
        assert_eq!(view.top, 1);
        view.handle_input("j");
        assert_eq!(view.top, 2);
        view.handle_input("k");
        assert_eq!(view.top, 1);

        assert!(is_document_close_key("q"));
        assert!(is_document_close_key("\x03"));
        assert!(is_document_close_key("\x1b"));
    }
}
