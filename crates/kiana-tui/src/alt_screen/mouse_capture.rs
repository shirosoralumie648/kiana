//! Alternate-screen mouse modes, terminal sequences and mouse input routing.

use super::*;

impl TuiAltScreen {
    /// Whether the alternate screen captures mouse events for application selection and scrolling.
    pub fn mouse_enabled(&self) -> bool {
        self.state.borrow().mouse_enabled
    }

    /// Switch mouse capture at runtime. Disabling it lets the terminal handle its native selection.
    pub fn set_mouse_enabled(&mut self, enabled: bool) {
        let active = {
            let mut state = self.state.borrow_mut();
            if state.mouse_enabled == enabled {
                return;
            }
            state.mouse_enabled = enabled;
            state.clear_text_selection();
            state.stop_scrollbar_hover();
            state.stop_scrollbar_drag();
            state.clear_component_mouse_gesture();
            state.last_click = None;
            state.last_component_click = None;
            state.alt_screen_active
        };
        if active {
            self.set_search_hovered_direction(None);
            self.terminal_write(if enabled {
                mouse_capture_sequence()
            } else {
                DISABLE_MOUSE
            });
            self.request_render(false);
        }
    }

    pub(super) fn handle_mouse_capture_input(&mut self, data: &str) -> bool {
        if data == FOCUS_OUT {
            self.base.motion_scheduler().set_visible(false);
            let had_active_selection = self.state.borrow().selection_press_active;
            let had_non_empty_active_selection =
                had_active_selection && self.get_selection_bounds().is_some();
            {
                let mut state = self.state.borrow_mut();
                state.selection_press_active = false;
                state.stop_selection_auto_scroll();
                state.stop_scrollbar_hover();
            }
            if self.set_search_hovered_direction(None) {
                self.request_render(false);
            }
            {
                let mut state = self.state.borrow_mut();
                state.stop_scrollbar_drag();
                state.pressed_url = None;
                state.selection_dragged = false;
                state.clear_component_mouse_gesture();
                state.last_component_click = None;
                if had_active_selection {
                    state.selection_anchor = None;
                    state.selection_focus = None;
                    state.selection_granularity = SelectionGranularity::Character;
                    state.selection_initial_range = None;
                }
                state.last_click = None;
            }
            if had_active_selection && had_non_empty_active_selection {
                self.request_render(false);
            }
            return true;
        }
        if data == FOCUS_IN {
            let scheduler = self.base.motion_scheduler();
            let active_before = scheduler.active_count();
            scheduler.set_visible(true);
            if scheduler.active_count() < active_before {
                self.request_render(false);
            }
            return true;
        }

        if self.mouse_enabled()
            && let Some(wheel_event) = parse_wheel_event(data)
        {
            let now = crate::tui::monotonic_clock();
            let lines = self.wheel_scroll.next(wheel_event.direction as i32, now);
            // SGR 鼠标按键码用 bit 3（值 8）表示 Alt 修饰键。
            let multiplier = if wheel_event.button & 8 != 0 {
                lines as f64 * ALT_WHEEL_SCROLL_MULTIPLIER
            } else {
                lines as f64
            };
            let wheel_delta = wheel_event.direction as f64 * multiplier;
            let event = self.create_mouse_event(
                TuiMouseEventType::Wheel,
                wheel_event.button,
                wheel_event.x,
                wheel_event.y,
                Some(wheel_delta),
                None,
            );
            let (overlay_hit, overlay_result) = self.dispatch_mouse_to_overlay(&event);
            let result = overlay_result.or(if overlay_hit {
                None
            } else {
                self.dispatch_mouse_to_layout(&event)
            });
            if let Some(result) = result {
                if self.apply_mouse_dispatch_result(&event, &result) {
                    self.request_render(false);
                }
                return true;
            }
            self.route_wheel(&wheel_event, wheel_delta);
            return true;
        }
        if self.mouse_enabled()
            && let Some(mouse_event) = parse_sgr_mouse_event(data)
        {
            self.handle_mouse_event(mouse_event);
            return true;
        }
        if is_mouse_sequence(data) {
            return true;
        }

        let keybindings = get_keybindings();
        const TOGGLE_MOUSE: &str = "tui.altScreen.toggleMouse";
        if keybindings.matches(data, TOGGLE_MOUSE) {
            if !is_key_release(data) && !crate::keys::is_key_repeat(data) {
                let enabled = !self.mouse_enabled();
                self.set_mouse_enabled(enabled);
                let message = if enabled {
                    "App mouse capture on".to_string()
                } else {
                    let keys = keybindings
                        .get_keys(TOGGLE_MOUSE)
                        .iter()
                        .map(|key| crate::keys::format_key_hint(key))
                        .collect::<Vec<_>>()
                        .join(" / ");
                    format!("Terminal native selection on ({keys} restores app mouse capture)")
                };
                self.flash(&message, Some(4000.0));
            }
            return true;
        }
        false
    }
}

pub(super) fn mouse_capture_sequence() -> &'static str {
    let term = std::env::var("TERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if std::env::var_os("TMUX").is_some()
        || std::env::var_os("ZELLIJ").is_some()
        || std::env::var_os("STY").is_some()
        || term.starts_with("tmux")
        || term.starts_with("screen")
    {
        ENABLE_BUTTON_MOTION_MOUSE
    } else {
        ENABLE_ALL_MOTION_MOUSE
    }
}
