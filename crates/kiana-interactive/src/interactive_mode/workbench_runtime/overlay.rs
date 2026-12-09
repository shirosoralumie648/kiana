use std::cell::RefCell;
use std::rc::{Rc, Weak};

use kiana_config::keybindings::KeybindingsManager;
use kiana_tui::terminal_colors::Terminal;
use kiana_tui::text::truncate_to_width;
use kiana_tui::tui::Component;

use crate::workbench::core::layout::{ScreenAction, WorkbenchBoard};

use super::super::{InteractiveMode, InteractiveModeInner};

pub(super) struct WorkbenchOverlay {
    pub(super) weak: Weak<RefCell<InteractiveModeInner>>,
    pub(super) board: Rc<RefCell<WorkbenchBoard>>,
    pub(super) terminal: Rc<RefCell<Box<dyn Terminal>>>,
    pub(super) keybindings: std::sync::Arc<KeybindingsManager>,
}

pub(super) fn workbench_hint(keybindings: &KeybindingsManager) -> String {
    let mut hint = String::from("Esc/q close · Tab pane · Up/Down scroll · r refresh");
    for binding in kiana_config::keybindings::work_keybinding_slash_equivalents() {
        let keys = keybindings.get_keys(binding.id);
        if !keys.is_empty() {
            hint.push_str(&format!(
                " · {} {}",
                keys.join("/"),
                binding.id.trim_start_matches("app.work.")
            ));
        }
    }
    hint
}

impl Component for WorkbenchOverlay {
    fn render(&mut self, width: usize) -> Vec<String> {
        if width == 0 {
            return Vec::new();
        }
        let rows = self.terminal.borrow().rows().max(8);
        let board_rows = rows.saturating_sub(1).max(6);
        let mut lines = self.board.borrow().render_board(width, board_rows);
        let hint = workbench_hint(&self.keybindings);
        lines.push(truncate_to_width(&hint, width, "…", false));
        lines
    }

    fn handles_input(&self) -> bool {
        true
    }

    fn handle_input(&mut self, data: &str) {
        // Check configured `app.work.*` bindings (including F4–F10 and Alt+1..9).
        for binding in kiana_config::keybindings::work_keybinding_slash_equivalents() {
            if self.keybindings.matches(data, binding.id) {
                let id = binding.id;
                self.dispatch(move |mode| mode.handle_work_action(id));
                return;
            }
        }
        let action = self.board.borrow_mut().state.handle_navigation_key(data);
        match action {
            ScreenAction::LeaveAltScreen => {
                self.dispatch(|mode| mode.close_workbench());
                return;
            }
            ScreenAction::EnterAltScreen | ScreenAction::Redraw => {
                self.dispatch(|mode| mode.request_render());
                return;
            }
            ScreenAction::Unhandled => {}
        }

        if data == "q" || data == "Q" {
            self.dispatch(|mode| mode.close_workbench());
            return;
        }
        if data == "j" {
            self.board.borrow_mut().state.handle_key("\x1b[B");
            self.dispatch(|mode| mode.request_render());
            return;
        }
        if data == "k" {
            self.board.borrow_mut().state.handle_key("\x1b[A");
            self.dispatch(|mode| mode.request_render());
            return;
        }
        if data == "r" || data == "R" {
            self.dispatch_async(|mut mode| async move {
                mode.refresh_workbench_now().await;
            });
        }
    }
}

impl WorkbenchOverlay {
    fn dispatch(&self, f: impl FnOnce(&mut InteractiveMode) + 'static) {
        let weak = self.weak.clone();
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                let mut mode = InteractiveMode { inner };
                f(&mut mode);
            }
        });
    }

    fn dispatch_async<Fut>(&self, f: impl FnOnce(InteractiveMode) -> Fut + 'static)
    where
        Fut: std::future::Future<Output = ()> + 'static,
    {
        let weak = self.weak.clone();
        tokio::task::spawn_local(async move {
            if let Some(inner) = weak.upgrade() {
                f(InteractiveMode { inner }).await;
            }
        });
    }
}
