use std::cell::RefCell;
use std::rc::Rc;

use kiana_tui::components::settings_list::{
    SettingsDoneCallback, SettingsListOptions, SubmenuFactory,
};
use kiana_tui::theme::{SYSTEM_THEME_NAME, get_settings_list_theme, parse_auto_theme_setting};
use kiana_tui::{
    Component, SettingItem, SettingsList, Spacer, TerminalColorScheme, Text, TuiMouseEvent,
    TuiMouseEventResult,
};

use super::values::{bold_accent, muted};
use super::{SettingsCallbacks, SettingsConfig, localized_settings_list};
use crate::components::settings_submenu::{
    SelectSubmenu, SelectSubmenuOptions, SelectValueCallback, VoidCallback,
};
use crate::render_core::i18n::Translator;

#[path = "settings_theme_menu.rs"]
mod menu;

use self::menu::{
    AUTOMATIC_THEME_VALUE, AutomaticMenu, default_automatic_themes, preferred_theme,
    single_mode_theme_items, theme_items,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    Single,
    Automatic,
}

#[derive(Debug, Clone, Copy)]
enum ThemeSelectKind {
    Light,
    Dark,
}

#[derive(Clone)]
enum ThemeContent {
    Single(Rc<RefCell<Box<dyn Component>>>),
    Automatic(Rc<RefCell<AutomaticMenu>>),
}

struct ThemeSubmenuState {
    callbacks: Rc<SettingsCallbacks>,
    translator: Translator,
    available_themes: Vec<String>,
    terminal_theme: TerminalColorScheme,
    on_done: Rc<dyn Fn(Option<String>)>,
    original_theme_setting: String,
    mode: ThemeMode,
    single_theme: String,
    light_theme: String,
    dark_theme: String,
    content: ThemeContent,
}

impl ThemeSubmenuState {
    fn get_theme_setting(&self) -> String {
        if self.mode == ThemeMode::Automatic {
            self.get_automatic_theme_setting()
        } else {
            self.single_theme.clone()
        }
    }

    fn get_active_automatic_theme(&self) -> String {
        if self.terminal_theme == TerminalColorScheme::Light {
            self.light_theme.clone()
        } else {
            self.dark_theme.clone()
        }
    }

    fn get_automatic_theme_setting(&self) -> String {
        format!("{}/{}", self.light_theme, self.dark_theme)
    }
}

struct ThemeSubmenu {
    state: Rc<RefCell<ThemeSubmenuState>>,
}

impl ThemeSubmenu {
    fn new(
        current_theme_setting: String,
        terminal_theme: TerminalColorScheme,
        available_themes: Vec<String>,
        callbacks: Rc<SettingsCallbacks>,
        on_done: Rc<dyn Fn(Option<String>)>,
        translator: Translator,
    ) -> Self {
        let auto_theme = parse_auto_theme_setting(Some(&current_theme_setting));
        let automatic_themes = default_automatic_themes(&current_theme_setting, &available_themes);
        let fixed_theme = if auto_theme.is_some() || current_theme_setting.contains('/') {
            None
        } else {
            Some(current_theme_setting.clone())
        };
        let initial_mode = if auto_theme.is_some() {
            ThemeMode::Automatic
        } else {
            ThemeMode::Single
        };
        let light_theme = automatic_themes.light_theme;
        let dark_theme = automatic_themes.dark_theme;
        let active_automatic = if terminal_theme == TerminalColorScheme::Light {
            light_theme.clone()
        } else {
            dark_theme.clone()
        };
        let preferred = fixed_theme.or_else(|| {
            if auto_theme.is_some() {
                Some(active_automatic)
            } else {
                None
            }
        });
        let single_theme =
            preferred_theme(&available_themes, preferred.as_deref(), SYSTEM_THEME_NAME);

        let placeholder = || Rc::new(RefCell::new(Box::new(Spacer::new()) as Box<dyn Component>));
        let state = Rc::new(RefCell::new(ThemeSubmenuState {
            callbacks,
            translator,
            available_themes,
            terminal_theme,
            on_done,
            original_theme_setting: current_theme_setting,
            mode: initial_mode,
            single_theme,
            light_theme,
            dark_theme,
            content: ThemeContent::Single(placeholder()),
        }));
        if initial_mode == ThemeMode::Automatic {
            theme_show_automatic_menu(&state);
        } else {
            theme_show_single_menu(&state);
        }
        ThemeSubmenu { state }
    }
}

fn theme_apply(state: &Rc<RefCell<ThemeSubmenuState>>, setting: String) {
    let on_done = Rc::clone(&state.borrow().on_done);
    on_done(Some(setting));
}

fn theme_cancel(state: &Rc<RefCell<ThemeSubmenuState>>) {
    let (original, callbacks, on_done) = {
        let state = state.borrow();
        (
            state.original_theme_setting.clone(),
            Rc::clone(&state.callbacks),
            Rc::clone(&state.on_done),
        )
    };
    if let Some(preview) = &callbacks.on_theme_preview {
        preview(&original);
    }
    on_done(None);
}

fn theme_show_single_menu(state: &Rc<RefCell<ThemeSubmenuState>>) {
    state.borrow_mut().mode = ThemeMode::Single;
    let (available_themes, single_theme, translator) = {
        let state = state.borrow();
        (
            state.available_themes.clone(),
            state.single_theme.clone(),
            state.translator.clone(),
        )
    };

    let select_state = Rc::downgrade(state);
    let on_select: SelectValueCallback = Rc::new(move |value: &str| {
        let Some(select_state) = select_state.upgrade() else {
            return;
        };
        if value == AUTOMATIC_THEME_VALUE {
            let setting = {
                let mut state = select_state.borrow_mut();
                state.mode = ThemeMode::Automatic;
                state.get_theme_setting()
            };
            let callbacks = Rc::clone(&select_state.borrow().callbacks);
            if let Some(preview) = &callbacks.on_theme_preview {
                preview(&setting);
            }
            theme_show_automatic_menu(&select_state);
            return;
        }
        select_state.borrow_mut().single_theme = value.to_string();
        theme_apply(&select_state, value.to_string());
    });
    let cancel_state = Rc::downgrade(state);
    let on_cancel: VoidCallback = Rc::new(move || {
        if let Some(state) = cancel_state.upgrade() {
            theme_cancel(&state);
        }
    });
    let change_state = Rc::downgrade(state);
    let on_selection_change: SelectValueCallback = Rc::new(move |value: &str| {
        let Some(change_state) = change_state.upgrade() else {
            return;
        };
        let setting = if value == AUTOMATIC_THEME_VALUE {
            change_state.borrow().get_automatic_theme_setting()
        } else {
            value.to_string()
        };
        let callbacks = Rc::clone(&change_state.borrow().callbacks);
        if let Some(preview) = &callbacks.on_theme_preview {
            preview(&setting);
        }
    });

    let menu = SelectSubmenu::with_callbacks(
        &translator.t("settings.item.theme.label", &[]),
        &translator.t("settings.theme.select_description", &[]),
        single_mode_theme_items(&available_themes, &single_theme, &translator),
        &single_theme,
        on_select,
        on_cancel,
        Some(on_selection_change),
        SelectSubmenuOptions::default(),
    )
    .with_translated_hint(&translator);
    let menu: Rc<RefCell<Box<dyn Component>>> =
        Rc::new(RefCell::new(Box::new(menu) as Box<dyn Component>));
    let mut state = state.borrow_mut();
    state.content = ThemeContent::Single(menu);
}

fn theme_create_select(
    state: &Rc<RefCell<ThemeSubmenuState>>,
    kind: ThemeSelectKind,
    title: &str,
    description: &str,
    current_value: &str,
    done: SettingsDoneCallback,
) -> Box<dyn Component> {
    let translator = state.borrow().translator.clone();
    let items = theme_items(&state.borrow().available_themes, current_value, &translator);
    let done = Rc::new(RefCell::new(done));

    let select_state = Rc::downgrade(state);
    let select_done = Rc::clone(&done);
    let on_select: SelectValueCallback = Rc::new(move |value: &str| {
        let Some(select_state) = select_state.upgrade() else {
            return;
        };
        let setting = {
            let mut state = select_state.borrow_mut();
            match kind {
                ThemeSelectKind::Light => state.light_theme = value.to_string(),
                ThemeSelectKind::Dark => state.dark_theme = value.to_string(),
            }
            state.get_theme_setting()
        };
        let callbacks = Rc::clone(&select_state.borrow().callbacks);
        if let Some(preview) = &callbacks.on_theme_preview {
            preview(&setting);
        }
        (select_done.borrow_mut())(Some(value.to_string()), None);
    });

    let cancel_state = Rc::downgrade(state);
    let cancel_done = Rc::clone(&done);
    let on_cancel: VoidCallback = Rc::new(move || {
        let Some(cancel_state) = cancel_state.upgrade() else {
            return;
        };
        let setting = cancel_state.borrow().get_theme_setting();
        let callbacks = Rc::clone(&cancel_state.borrow().callbacks);
        if let Some(preview) = &callbacks.on_theme_preview {
            preview(&setting);
        }
        (cancel_done.borrow_mut())(None, None);
    });

    let change_state = Rc::downgrade(state);
    let on_selection_change: SelectValueCallback = Rc::new(move |value: &str| {
        let Some(change_state) = change_state.upgrade() else {
            return;
        };
        let callbacks = Rc::clone(&change_state.borrow().callbacks);
        if let Some(preview) = &callbacks.on_theme_preview {
            preview(value);
        }
    });

    Box::new(
        SelectSubmenu::with_callbacks(
            &translator.t(title, &[]),
            &translator.t(description, &[]),
            items,
            current_value,
            on_select,
            on_cancel,
            Some(on_selection_change),
            SelectSubmenuOptions::default(),
        )
        .with_translated_hint(&translator),
    )
}

fn automatic_theme_items(
    state: &Rc<RefCell<ThemeSubmenuState>>,
    translator: &Translator,
    light_theme: String,
    dark_theme: String,
) -> Vec<SettingItem> {
    let light_factory_state = Rc::downgrade(state);
    let light_submenu: SubmenuFactory =
        Rc::new(move |current_value: &str, done: SettingsDoneCallback| {
            let Some(state) = light_factory_state.upgrade() else {
                return Box::new(Spacer::new());
            };
            theme_create_select(
                &state,
                ThemeSelectKind::Light,
                "settings.theme.light_title",
                "settings.theme.select_light",
                current_value,
                done,
            )
        });
    let dark_factory_state = Rc::downgrade(state);
    let dark_submenu: SubmenuFactory =
        Rc::new(move |current_value: &str, done: SettingsDoneCallback| {
            let Some(state) = dark_factory_state.upgrade() else {
                return Box::new(Spacer::new());
            };
            theme_create_select(
                &state,
                ThemeSelectKind::Dark,
                "settings.theme.dark_title",
                "settings.theme.select_dark",
                current_value,
                done,
            )
        });

    vec![
        SettingItem {
            id: "light-theme".to_string(),
            label: translator.t("settings.item.light-theme.label", &[]),
            description: Some(translator.t("settings.item.light-theme.description", &[])),
            current_value: light_theme,
            values: None,
            submenu: Some(light_submenu),
        },
        SettingItem {
            id: "dark-theme".to_string(),
            label: translator.t("settings.item.dark-theme.label", &[]),
            description: Some(translator.t("settings.item.dark-theme.description", &[])),
            current_value: dark_theme,
            values: None,
            submenu: Some(dark_submenu),
        },
        SettingItem {
            id: "apply".to_string(),
            label: translator.t("settings.item.apply.label", &[]),
            description: Some(translator.t("settings.item.apply.description", &[])),
            current_value: "save and go back".to_string(),
            values: Some(vec!["save and go back".to_string()]),
            submenu: None,
        },
        SettingItem {
            id: "single-mode".to_string(),
            label: translator.t("settings.item.single-mode.label", &[]),
            description: Some(translator.t("settings.item.single-mode.description", &[])),
            current_value: "switch to single theme".to_string(),
            values: Some(vec!["switch to single theme".to_string()]),
            submenu: None,
        },
    ]
}

fn theme_show_automatic_menu(state: &Rc<RefCell<ThemeSubmenuState>>) {
    state.borrow_mut().mode = ThemeMode::Automatic;
    let (light_theme, dark_theme, translator) = {
        let state = state.borrow();
        (
            state.light_theme.clone(),
            state.dark_theme.clone(),
            state.translator.clone(),
        )
    };

    let items = automatic_theme_items(state, &translator, light_theme, dark_theme);

    let change_state = Rc::downgrade(state);
    let cancel_state = Rc::downgrade(state);
    let settings_list = SettingsList::new(
        items,
        4,
        get_settings_list_theme(),
        Box::new(move |id: &str, _new_value: &str| {
            let Some(change_state) = change_state.upgrade() else {
                return;
            };
            match id {
                "single-mode" => {
                    let (single_theme, callbacks) = {
                        let mut state = change_state.borrow_mut();
                        state.mode = ThemeMode::Single;
                        state.single_theme = state.get_active_automatic_theme();
                        (state.single_theme.clone(), Rc::clone(&state.callbacks))
                    };
                    if let Some(preview) = &callbacks.on_theme_preview {
                        preview(&single_theme);
                    }
                    theme_show_single_menu(&change_state);
                }
                "apply" => {
                    let setting = change_state.borrow().get_automatic_theme_setting();
                    theme_apply(&change_state, setting);
                }
                _ => {}
            }
        }),
        Box::new(move || {
            if let Some(state) = cancel_state.upgrade() {
                theme_cancel(&state);
            }
        }),
        SettingsListOptions::default(),
    );

    let settings_list = Rc::new(RefCell::new(localized_settings_list(
        settings_list,
        &translator,
    )));
    let menu = AutomaticMenu {
        title: Text::with_padding(
            bold_accent(&translator.t("settings.theme.automatic_title", &[])),
            0,
            0,
        ),
        line1: Text::with_padding(muted(&translator.t("settings.theme.choose", &[])), 0, 0),
        line2: Text::with_padding(
            muted(&translator.t("settings.theme.requires_terminal", &[])),
            0,
            0,
        ),
        settings_list: Rc::clone(&settings_list),
    };
    let menu = Rc::new(RefCell::new(menu));
    let mut state = state.borrow_mut();
    state.content = ThemeContent::Automatic(menu);
}

impl Component for ThemeSubmenu {
    fn render(&mut self, width: usize) -> Vec<String> {
        let content = self.state.borrow().content.clone();
        match content {
            ThemeContent::Single(menu) => menu.borrow_mut().render(width),
            ThemeContent::Automatic(menu) => menu.borrow_mut().render(width),
        }
    }

    fn handle_input(&mut self, data: &str) {
        let content = self.state.borrow().content.clone();
        match content {
            ThemeContent::Single(menu) => menu.borrow_mut().handle_input(data),
            ThemeContent::Automatic(menu) => menu.borrow_mut().handle_input(data),
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        let content = self.state.borrow().content.clone();
        match content {
            ThemeContent::Single(menu) => menu.borrow_mut().handle_mouse(event),
            ThemeContent::Automatic(menu) => menu.borrow_mut().handle_mouse(event),
        }
    }

    fn invalidate(&mut self) {
        let content = self.state.borrow().content.clone();
        match content {
            ThemeContent::Single(menu) => menu.borrow_mut().invalidate(),
            ThemeContent::Automatic(menu) => menu.borrow_mut().invalidate(),
        }
    }

    fn for_each_container_child(&self, f: &mut dyn FnMut(&dyn Component) -> bool) {
        let content = self.state.borrow().content.clone();
        match content {
            ThemeContent::Single(menu) => {
                let menu = menu.borrow();
                let _ = f(menu.as_ref());
            }
            ThemeContent::Automatic(menu) => {
                let menu = menu.borrow();
                let _ = f(&*menu);
            }
        }
    }

    fn for_each_container_child_mut(
        &mut self,
        f: &mut dyn FnMut(&mut (dyn Component + 'static)) -> bool,
    ) {
        let content = self.state.borrow().content.clone();
        match content {
            ThemeContent::Single(menu) => {
                let mut menu = menu.borrow_mut();
                let _ = f(menu.as_mut());
            }
            ThemeContent::Automatic(menu) => {
                let mut menu = menu.borrow_mut();
                let _ = f(&mut *menu);
            }
        }
    }
}

pub(super) fn item(
    config: &SettingsConfig,
    callbacks: Rc<SettingsCallbacks>,
    translator: &Translator,
) -> SettingItem {
    let current_value = config.current_theme.clone();
    let terminal = config.terminal_theme;
    let themes = config.available_themes.clone();
    let submenu_translator = translator.clone();
    let submenu: SubmenuFactory =
        Rc::new(move |current_value: &str, done: SettingsDoneCallback| {
            let done = Rc::new(RefCell::new(done));
            let on_done: Rc<dyn Fn(Option<String>)> = Rc::new(move |value| {
                (done.borrow_mut())(value, None);
            });
            Box::new(ThemeSubmenu::new(
                current_value.to_string(),
                terminal,
                themes.clone(),
                Rc::clone(&callbacks),
                on_done,
                submenu_translator.clone(),
            ))
        });
    SettingItem {
        id: "theme".to_string(),
        label: translator.t("settings.item.theme.label", &[]),
        description: Some(translator.t("settings.item.theme.description", &[])),
        current_value,
        values: None,
        submenu: Some(submenu),
    }
}
