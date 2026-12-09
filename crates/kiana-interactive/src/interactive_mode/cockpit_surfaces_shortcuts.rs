//! Focus-aware shortcut resolution for the Cockpit TUI surfaces.

use kiana_config::keybindings::KeybindingsManager;
use kiana_tui::keys::matches_key;

use crate::cockpit::inspector_drawer::{ContextAction, InspectorView};

use super::{INSPECTOR_MIN_COLUMNS, InteractiveMode, PalettePage};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shortcut {
    Inspector,
    FocusInspector,
    Palette,
    Expand,
    Steer,
    Unfocus,
    Drawer,
    Context(ContextAction),
}

pub(super) fn resolve_cockpit_shortcut(
    data: &str,
    keybindings: &KeybindingsManager,
    inspector_open: bool,
    inspector_focused: bool,
    can_toggle_context_prompt: bool,
) -> Option<Shortcut> {
    if keybindings.matches(data, "app.cockpit.inspector") {
        Some(Shortcut::Inspector)
    } else if inspector_open && keybindings.matches(data, "app.cockpit.focusInspector") {
        Some(Shortcut::FocusInspector)
    } else if keybindings.matches(data, "app.cockpit.palette") {
        Some(Shortcut::Palette)
    } else if keybindings.matches(data, "app.cockpit.expand") {
        Some(Shortcut::Expand)
    } else if keybindings.matches(data, "app.cockpit.steer") {
        Some(Shortcut::Steer)
    } else if inspector_open && inspector_focused {
        if matches_key(data, "escape") {
            Some(Shortcut::Unfocus)
        } else if ["left", "right", "up", "down", "pageUp", "pageDown"]
            .into_iter()
            .any(|key| matches_key(data, key))
            || (matches_key(data, "enter") && can_toggle_context_prompt)
        {
            Some(Shortcut::Drawer)
        } else {
            None
        }
    } else {
        None
    }
}

impl InteractiveMode {
    pub(super) fn cockpit_shortcut(&self, data: &str) -> Option<Shortcut> {
        if self.cockpit_bottom_is_blocking() {
            return None;
        }
        let inner = self.inner.borrow();
        let surfaces = &inner.render_core_host.cockpit_surfaces;
        if surfaces.overlay.is_some()
            || inner.active_selector_token.is_some()
            || inner.workbench_ui.is_overlay_open()
            || !inner.extension_dialogs.is_empty()
        {
            return None;
        }
        let open = surfaces.inspector_open.get();
        let focused = open && surfaces.inspector_focused.get();
        let drawer = surfaces.inspector.borrow();
        let can_toggle = focused && drawer.can_toggle_context_prompt();
        resolve_cockpit_shortcut(data, &inner.keybindings, open, focused, can_toggle).or_else(
            || {
                if focused
                    && drawer.view() == InspectorView::Context
                    && self.cockpit_size().0 >= INSPECTOR_MIN_COLUMNS
                {
                    ContextAction::from_key(data).map(Shortcut::Context)
                } else {
                    None
                }
            },
        )
    }

    pub(super) fn handle_cockpit_shortcut(&mut self, shortcut: Shortcut, data: Option<&str>) {
        if self.cockpit_bottom_is_blocking() {
            return;
        }
        match shortcut {
            Shortcut::Inspector => {
                if self.cockpit_inspector_open() {
                    self.close_cockpit_inspector();
                } else {
                    self.open_cockpit_inspector(None);
                }
            }
            Shortcut::FocusInspector => {
                if self.cockpit_inspector_open() {
                    let next = !self.cockpit_inspector_focused();
                    self.set_cockpit_inspector_focused(next);
                    self.request_render();
                }
            }
            Shortcut::Palette => self.open_cockpit_palette(PalettePage::Commands),
            Shortcut::Expand => {
                if self.toggle_recent_exec_cell() {
                    self.request_render();
                }
            }
            Shortcut::Steer => {
                if let Some(target) = self.recent_cockpit_steer_target() {
                    self.open_cockpit_steer(&target);
                }
            }
            Shortcut::Unfocus => {
                self.set_cockpit_inspector_focused(false);
                self.request_render();
            }
            Shortcut::Drawer => {
                if let Some(data) = data {
                    let drawer = self.cockpit_drawer();
                    if drawer.borrow_mut().handle_input(data) {
                        self.refresh_cockpit_inspector(drawer);
                        self.request_render();
                    }
                }
            }
            Shortcut::Context(action) => {
                let drawer = self.cockpit_drawer();
                if self.cockpit_inspector_focused()
                    && drawer.borrow().view() == InspectorView::Context
                {
                    self.apply_cockpit_context_action(&drawer, action);
                    self.refresh_cockpit_inspector(drawer);
                    self.request_render();
                }
            }
        }
    }
}
