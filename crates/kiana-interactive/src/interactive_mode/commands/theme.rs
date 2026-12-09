use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use kiana_config::settings::{FingerprintExpectation, SettingsManager, SettingsScope};
use kiana_tui::components::select_list::SelectItem;
use kiana_tui::theme::{AvailableTheme, ThemeSource};

use crate::components::theme_selector::ThemeSelectorComponent;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, run_after_dispatch, shared_component};

pub(in crate::interactive_mode) fn configured_theme_paths(
    settings: &SettingsManager,
    cwd: &str,
) -> Vec<PathBuf> {
    let mut paths = settings.get_theme_paths();
    if let Some(legacy) = settings.get_key_info("themePaths", None).value {
        paths.extend(
            legacy
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|path| path.as_str().map(str::to_owned)),
        );
    }
    paths
        .iter()
        .map(|path| {
            Path::new(cwd)
                .join(kiana_resources::loader::source_info_map::resolve_resource_path(cwd, path))
        })
        .collect()
}

pub(in crate::interactive_mode) fn register_session_themes(session: &kiana_session::AgentSession) {
    let mut registered = session.resource_loader().get_themes().themes;
    let settings = session.settings_manager();
    let manager = session.session_manager();
    let mut paths = configured_theme_paths(&settings, manager.get_cwd());
    let default_path = settings.agent_dir().join("themes");
    if default_path.exists() {
        paths.push(default_path);
    }
    if !paths.is_empty() {
        for entry in kiana_tui::theme::list_available_themes(&paths).themes {
            if matches!(entry.source, ThemeSource::Custom(_))
                && registered
                    .iter()
                    .all(|theme| theme.name() != Some(&entry.name))
                && let Ok(theme) = entry.resolve(None)
            {
                registered.push(theme);
            }
        }
    }
    let _ = kiana_tui::theme::set_registered_themes(registered);
}

impl InteractiveMode {
    pub(super) fn handle_theme_command(&mut self, args: &str) {
        let settings = self.settings_manager();
        let session = self.session_manager();
        let mut paths = configured_theme_paths(&settings, session.get_cwd());
        let default_path = settings.agent_dir().join("themes");
        if default_path.exists() {
            paths.push(default_path);
        }
        let available = kiana_tui::theme::list_available_themes(&paths);
        for diagnostic in available.diagnostics {
            self.show_warning(&format!(
                "{}: {}",
                diagnostic.path.display(),
                diagnostic.message
            ));
        }
        let themes = Rc::new(available.themes);
        if !args.is_empty() {
            if let Some(theme) = themes.iter().find(|theme| theme.name == args) {
                self.save_selected_theme(theme);
            } else {
                self.show_error(&format!("Unknown theme: {args}"));
            }
            return;
        }

        let original = kiana_tui::theme::current_theme();
        let original_name = kiana_tui::theme::current_theme_name();
        let current = settings
            .get_theme_setting()
            .or_else(kiana_tui::theme::current_theme_name)
            .unwrap_or_else(|| kiana_tui::theme::SYSTEM_THEME_NAME.to_owned());
        let items = themes
            .iter()
            .map(|theme| SelectItem {
                value: theme.name.clone(),
                label: theme.name.clone(),
                description: Some(match theme.source {
                    ThemeSource::Builtin => "(builtin)".to_owned(),
                    ThemeSource::Custom(_) => "(custom)".to_owned(),
                }),
            })
            .collect();
        let weak = self.downgrade();
        self.show_selector(move |_, done| {
            let closed = Rc::new(Cell::new(false));
            let committed = Rc::new(Cell::new(false));
            let select_done = done.clone();
            let select_closed = Rc::clone(&closed);
            let select_committed = Rc::clone(&committed);
            let select_weak = weak.clone();
            let select_themes = Rc::clone(&themes);
            let preview_closed = Rc::clone(&closed);
            let preview_weak = weak.clone();
            SelectorCreation {
                component: shared_component(ThemeSelectorComponent::with_preview(
                    &current,
                    items,
                    move |name| {
                        let theme = select_themes
                            .iter()
                            .find(|theme| theme.name == name)
                            .cloned();
                        let done = select_done.clone();
                        let closed = Rc::clone(&select_closed);
                        let committed = Rc::clone(&select_committed);
                        run_after_dispatch(&select_weak, move |mode| {
                            if !closed.get() {
                                committed.set(
                                    theme
                                        .as_ref()
                                        .is_some_and(|theme| mode.save_selected_theme(theme)),
                                );
                                done.finish();
                            }
                        });
                    },
                    move || done.finish(),
                    move |name| {
                        let theme = themes.iter().find(|theme| theme.name == name).cloned();
                        let closed = Rc::clone(&preview_closed);
                        run_after_dispatch(&preview_weak, move |mode| {
                            if !closed.get()
                                && let Some(theme) = theme
                            {
                                match theme.resolve(None) {
                                    Ok(resolved) => {
                                        if !kiana_tui::theme::set_theme(&theme.name, false).success
                                        {
                                            kiana_tui::theme::set_theme_instance(resolved);
                                        }
                                        mode.inner.borrow_mut().ui.invalidate();
                                        mode.request_render();
                                    }
                                    Err(error) => mode.show_error(&error.to_string()),
                                }
                            }
                        });
                    },
                )),
                focus: SelectorFocus::Child(1),
                dispose: Some(Box::new(move || {
                    closed.set(true);
                    if !committed.get()
                        && let Some(original) = &original
                    {
                        if !original_name.as_ref().is_some_and(|name| {
                            name != "<in-memory>" && kiana_tui::theme::set_theme(name, true).success
                        }) {
                            kiana_tui::theme::set_theme_instance(original.clone());
                        }
                        run_after_dispatch(&weak, |mode| {
                            mode.inner.borrow_mut().ui.invalidate();
                            mode.request_render();
                        });
                    }
                })),
            }
        });
    }

    fn save_selected_theme(&mut self, theme: &AvailableTheme) -> bool {
        let resolved = match theme.resolve(None) {
            Ok(resolved) => resolved,
            Err(error) => {
                self.show_error(&error.to_string());
                return false;
            }
        };
        let settings = self.settings_manager();
        if let Err(error) = settings.set_value(
            SettingsScope::Global,
            "theme",
            serde_json::Value::String(theme.name.clone()),
            &FingerprintExpectation::Any,
        ) {
            self.show_error(&error.to_string());
            return false;
        }
        if matches!(theme.source, ThemeSource::Custom(_)) {
            register_session_themes(&self.session());
        }
        if self.inner.borrow().theme_controller.is_some() {
            self.apply_theme_setting(&theme.name);
        } else {
            kiana_tui::theme::set_theme_instance(resolved);
            self.inner.borrow_mut().ui.invalidate();
        }
        self.show_status(&format!("Theme: {}", theme.name));
        true
    }
}
