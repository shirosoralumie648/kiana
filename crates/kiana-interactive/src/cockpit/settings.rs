//! Settings pages for the interactive cockpit.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use indexmap::IndexMap;
use kiana_ai::{Model, ModelThinkingLevel, Transport};
use kiana_config::settings::{
    CacheWarmingMode, DefaultProjectTrust, DoubleEscapeAction, FullscreenExitOutput,
    FullscreenScrollbar, MermaidRenderingMode, QuietStartup, SessionShareDestination, SteeringMode,
    TreeFilterMode, TuiMode, WarningSettings,
};
use kiana_tui::components::settings_list::{
    SettingChangeCallback, SettingsDoneCallback, SettingsListLabels, SettingsListOptions,
    SubmenuFactory,
};
use kiana_tui::theme::get_settings_list_theme;
use kiana_tui::ui_kit::DynamicBorder;
use kiana_tui::{
    Component, SelectItem, SettingItem, SettingsList, TerminalColorScheme, TuiMouseEvent,
    TuiMouseEventResult, WheelScrollLines,
};

use crate::components::extension_input::{ExtensionInputComponent, ExtensionInputOptions};
use crate::components::settings_submenu::SelectSubmenu;
use crate::render_core::i18n::Translator;

#[path = "settings_bindings.rs"]
mod bindings;
#[path = "settings_models.rs"]
mod models;
#[path = "settings_theme.rs"]
mod theme;
#[path = "settings_values.rs"]
mod values;

use self::bindings::apply_value;
use self::values::settings_items;

pub(crate) type ModelThinkingLevelChangeCallback = Rc<dyn Fn(&str, &str, ModelThinkingLevel)>;
pub(crate) type ModelThinkingRemoveCallback = Rc<dyn Fn(&str, &str)>;
pub(crate) type TextCallback = Rc<dyn Fn(&str)>;

#[derive(Clone)]
pub(crate) struct SettingsConfig {
    pub auto_compact: bool,
    pub default_model: String,
    pub current_model: Option<Model>,
    pub available_default_models: Vec<Model>,
    pub show_images: bool,
    pub image_width_cells: f64,
    pub auto_resize_images: bool,
    pub block_images: bool,
    pub enable_skill_commands: bool,
    pub steering_mode: SteeringMode,
    pub follow_up_mode: SteeringMode,
    pub transport: Transport,
    pub session_share_destination: SessionShareDestination,
    pub http_idle_timeout_ms: f64,
    pub shell_path: Option<String>,
    pub shell_command_prefix: Option<String>,
    pub external_editor_command: String,
    pub cache_warming_mode: CacheWarmingMode,
    pub thinking_level: ModelThinkingLevel,
    pub model_thinking_levels: IndexMap<String, ModelThinkingLevel>,
    pub current_theme: String,
    pub ui_locale: String,
    pub terminal_theme: TerminalColorScheme,
    pub available_themes: Vec<String>,
    pub hide_thinking_block: bool,
    pub mermaid_rendering_mode: MermaidRenderingMode,
    pub show_cache_miss_notices: bool,
    pub collapse_changelog: bool,
    pub enable_install_telemetry: bool,
    pub enable_analytics: bool,
    pub retry_enabled: bool,
    pub branch_summary_skip_prompt: bool,
    pub double_escape_action: DoubleEscapeAction,
    pub tree_filter_mode: TreeFilterMode,
    pub show_hardware_cursor: bool,
    pub editor_padding_x: f64,
    pub output_pad: u8,
    pub autocomplete_max_visible: f64,
    pub quiet_startup: QuietStartup,
    pub default_project_trust: DefaultProjectTrust,
    pub clear_on_shrink: bool,
    pub show_terminal_progress: bool,
    pub notifications_enabled: bool,
    pub tui_mode: TuiMode,
    pub fullscreen_exit_output: FullscreenExitOutput,
    pub fullscreen_scrollbar: FullscreenScrollbar,
    pub fullscreen_copy_on_select: bool,
    pub fullscreen_wheel_scroll_lines: WheelScrollLines,
    pub warnings: WarningSettings,
}

#[derive(Clone)]
pub(crate) struct SettingsCallbacks {
    pub on_auto_compact_change: Rc<dyn Fn(bool)>,
    pub on_show_images_change: Rc<dyn Fn(bool)>,
    pub on_image_width_cells_change: Rc<dyn Fn(f64)>,
    pub on_auto_resize_images_change: Rc<dyn Fn(bool)>,
    pub on_block_images_change: Rc<dyn Fn(bool)>,
    pub on_enable_skill_commands_change: Rc<dyn Fn(bool)>,
    pub on_steering_mode_change: Rc<dyn Fn(SteeringMode)>,
    pub on_follow_up_mode_change: Rc<dyn Fn(SteeringMode)>,
    pub on_transport_change: Rc<dyn Fn(Transport)>,
    pub on_session_share_destination_change: Rc<dyn Fn(SessionShareDestination)>,
    pub on_http_idle_timeout_ms_change: Rc<dyn Fn(f64)>,
    pub on_shell_path_change: TextCallback,
    pub on_shell_command_prefix_change: TextCallback,
    pub on_external_editor_command_change: TextCallback,
    pub on_cache_warming_mode_change: Rc<dyn Fn(CacheWarmingMode)>,
    pub on_model_thinking_level_change: ModelThinkingLevelChangeCallback,
    pub on_model_thinking_level_remove: ModelThinkingRemoveCallback,
    pub on_theme_change: Rc<dyn Fn(&str)>,
    pub on_theme_preview: Option<TextCallback>,
    pub on_ui_locale_change: TextCallback,
    pub on_hide_thinking_block_change: Rc<dyn Fn(bool)>,
    pub on_mermaid_rendering_mode_change: Rc<dyn Fn(MermaidRenderingMode)>,
    pub on_show_cache_miss_notices_change: Rc<dyn Fn(bool)>,
    pub on_collapse_changelog_change: Rc<dyn Fn(bool)>,
    pub on_enable_install_telemetry_change: Rc<dyn Fn(bool)>,
    pub on_enable_analytics_change: Rc<dyn Fn(bool)>,
    pub on_retry_enabled_change: Rc<dyn Fn(bool)>,
    pub on_branch_summary_skip_prompt_change: Rc<dyn Fn(bool)>,
    pub on_double_escape_action_change: Rc<dyn Fn(DoubleEscapeAction)>,
    pub on_tree_filter_mode_change: Rc<dyn Fn(TreeFilterMode)>,
    pub on_show_hardware_cursor_change: Rc<dyn Fn(bool)>,
    pub on_editor_padding_x_change: Rc<dyn Fn(f64)>,
    pub on_output_pad_change: Rc<dyn Fn(u8)>,
    pub on_autocomplete_max_visible_change: Rc<dyn Fn(f64)>,
    pub on_quiet_startup_change: Rc<dyn Fn(QuietStartup)>,
    pub on_default_project_trust_change: Rc<dyn Fn(DefaultProjectTrust)>,
    pub on_clear_on_shrink_change: Rc<dyn Fn(bool)>,
    pub on_show_terminal_progress_change: Rc<dyn Fn(bool)>,
    pub on_notifications_enabled_change: Rc<dyn Fn(bool)>,
    pub on_tui_mode_change: Rc<dyn Fn(TuiMode)>,
    pub on_fullscreen_exit_output_change: Rc<dyn Fn(FullscreenExitOutput)>,
    pub on_fullscreen_scrollbar_change: Rc<dyn Fn(FullscreenScrollbar)>,
    pub on_fullscreen_copy_on_select_change: Rc<dyn Fn(bool)>,
    pub on_fullscreen_wheel_scroll_lines_change: Rc<dyn Fn(WheelScrollLines)>,
    pub on_warnings_change: Rc<dyn Fn(WarningSettings)>,
    pub on_cancel: Rc<dyn Fn()>,
}

pub(crate) fn ui_locale_display_name(code: &str) -> &'static str {
    match crate::render_core::i18n::resolve_supported_locale(code) {
        Some("zh") => "简体中文",
        _ => "English",
    }
}

pub(crate) fn normalize_output_language(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        "auto".to_string()
    } else if trimmed.eq_ignore_ascii_case("en") {
        "en".to_string()
    } else if trimmed.eq_ignore_ascii_case("zh-cn") {
        "zh-CN".to_string()
    } else if trimmed.eq_ignore_ascii_case("ja") {
        "ja".to_string()
    } else {
        trimmed.to_string()
    }
}

type OutputLanguageSetter = Rc<dyn Fn(&str) -> Result<String, String>>;

pub(crate) struct OutputLanguageBinding {
    get: Rc<dyn Fn() -> String>,
    set: OutputLanguageSetter,
}

thread_local! {
    static ACTIVE_OUTPUT_LANGUAGE: RefCell<Option<Weak<OutputLanguageBinding>>> =
        const { RefCell::new(None) };
}

pub(crate) fn bind_output_language(
    get: Rc<dyn Fn() -> String>,
    set: OutputLanguageSetter,
) -> Rc<OutputLanguageBinding> {
    let binding = Rc::new(OutputLanguageBinding { get, set });
    ACTIVE_OUTPUT_LANGUAGE.with(|slot| {
        *slot.borrow_mut() = Some(Rc::downgrade(&binding));
    });
    binding
}

fn active_output_language_binding() -> Option<Rc<OutputLanguageBinding>> {
    ACTIVE_OUTPUT_LANGUAGE.with(|slot| slot.borrow().as_ref().and_then(Weak::upgrade))
}

const OUTPUT_LANGUAGE_CUSTOM: &str = "__custom__";

#[derive(Clone)]
enum OutputLanguageStage {
    Select(Rc<RefCell<SelectSubmenu>>),
    Custom(Rc<RefCell<ExtensionInputComponent>>),
}

struct OutputLanguageSubmenu {
    stage: Rc<RefCell<OutputLanguageStage>>,
}

fn output_language_options(
    current: &str,
    is_preset: bool,
    translator: &Translator,
) -> Vec<SelectItem> {
    let custom_description = if is_preset {
        translator.t("settings.output_language.custom_description", &[])
    } else {
        format!(
            "{} ({current})",
            translator.t("settings.output_language.custom_description", &[])
        )
    };
    vec![
        SelectItem {
            value: "auto".to_string(),
            label: "auto".to_string(),
            description: Some(translator.t("settings.output_language.auto_description", &[])),
        },
        SelectItem {
            value: "en".to_string(),
            label: "en".to_string(),
            description: Some(translator.t("settings.output_language.en_description", &[])),
        },
        SelectItem {
            value: "zh-CN".to_string(),
            label: "zh-CN".to_string(),
            description: Some(translator.t("settings.output_language.zh_cn_description", &[])),
        },
        SelectItem {
            value: "ja".to_string(),
            label: "ja".to_string(),
            description: Some(translator.t("settings.output_language.ja_description", &[])),
        },
        SelectItem {
            value: OUTPUT_LANGUAGE_CUSTOM.to_string(),
            label: translator.t("settings.output_language.custom_label", &[]),
            description: Some(custom_description),
        },
    ]
}

impl OutputLanguageSubmenu {
    fn new(current_value: &str, done: SettingsDoneCallback, translator: Translator) -> Self {
        let current = normalize_output_language(current_value);
        let is_preset = matches!(current.as_str(), "auto" | "en" | "zh-CN" | "ja");
        let initial_selection = if is_preset {
            current.as_str()
        } else {
            OUTPUT_LANGUAGE_CUSTOM
        };
        let options = output_language_options(&current, is_preset, &translator);

        let done = Rc::new(RefCell::new(done));
        let stage_slot: Rc<RefCell<Weak<RefCell<OutputLanguageStage>>>> =
            Rc::new(RefCell::new(Weak::new()));
        let select_done = Rc::clone(&done);
        let select_stage = Rc::clone(&stage_slot);
        let custom_translator = translator.clone();
        let initial_custom = (!is_preset).then(|| current.clone());
        let on_select: Rc<dyn Fn(&str)> = Rc::new(move |value: &str| {
            if value != OUTPUT_LANGUAGE_CUSTOM {
                (select_done.borrow_mut())(Some(normalize_output_language(value)), None);
                return;
            }
            let submit_done = Rc::clone(&select_done);
            let cancel_done = Rc::clone(&select_done);
            let input = ExtensionInputComponent::new(
                &custom_translator.t("settings.output_language.custom_title", &[]),
                None,
                move |raw| {
                    (submit_done.borrow_mut())(Some(normalize_output_language(raw)), None);
                },
                move || {
                    (cancel_done.borrow_mut())(None, None);
                },
                ExtensionInputOptions {
                    initial_value: initial_custom.clone(),
                    description: Some(
                        custom_translator.t("settings.output_language.custom_prompt", &[]),
                    ),
                    ..ExtensionInputOptions::default()
                },
            );
            if let Some(stage) = select_stage.borrow().upgrade() {
                *stage.borrow_mut() = OutputLanguageStage::Custom(Rc::new(RefCell::new(input)));
            }
        });
        let cancel_done = Rc::clone(&done);
        let on_cancel: Rc<dyn Fn()> = Rc::new(move || {
            (cancel_done.borrow_mut())(None, None);
        });

        let menu = SelectSubmenu::new(
            &translator.t("settings.item.output-language.label", &[]),
            &translator.t("settings.item.output-language.description", &[]),
            options,
            initial_selection,
            on_select,
            on_cancel,
        )
        .with_translated_hint(&translator);
        let stage = Rc::new(RefCell::new(OutputLanguageStage::Select(Rc::new(
            RefCell::new(menu),
        ))));
        *stage_slot.borrow_mut() = Rc::downgrade(&stage);
        Self { stage }
    }
}

impl Component for OutputLanguageSubmenu {
    fn render(&mut self, width: usize) -> Vec<String> {
        let stage = self.stage.borrow().clone();
        match stage {
            OutputLanguageStage::Select(menu) => menu.borrow_mut().render(width),
            OutputLanguageStage::Custom(input) => input.borrow_mut().render(width),
        }
    }

    fn handle_input(&mut self, data: &str) {
        let stage = self.stage.borrow().clone();
        match stage {
            OutputLanguageStage::Select(menu) => menu.borrow_mut().handle_input(data),
            OutputLanguageStage::Custom(input) => input.borrow_mut().handle_input(data),
        }
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        let stage = self.stage.borrow().clone();
        match stage {
            OutputLanguageStage::Select(menu) => menu.borrow_mut().handle_mouse(event),
            OutputLanguageStage::Custom(input) => input.borrow_mut().handle_mouse(event),
        }
    }

    fn invalidate(&mut self) {
        let stage = self.stage.borrow().clone();
        match stage {
            OutputLanguageStage::Select(menu) => menu.borrow_mut().invalidate(),
            OutputLanguageStage::Custom(input) => input.borrow_mut().invalidate(),
        }
    }

    fn for_each_container_child(&self, f: &mut dyn FnMut(&dyn Component) -> bool) {
        let stage = self.stage.borrow().clone();
        match stage {
            OutputLanguageStage::Select(menu) => {
                let menu = menu.borrow();
                let _ = f(&*menu);
            }
            OutputLanguageStage::Custom(input) => {
                let input = input.borrow();
                let _ = f(&*input);
            }
        }
    }

    fn for_each_container_child_mut(
        &mut self,
        f: &mut dyn FnMut(&mut (dyn Component + 'static)) -> bool,
    ) {
        let stage = self.stage.borrow().clone();
        match stage {
            OutputLanguageStage::Select(menu) => {
                let mut menu = menu.borrow_mut();
                let _ = f(&mut *menu);
            }
            OutputLanguageStage::Custom(input) => {
                let mut input = input.borrow_mut();
                let _ = f(&mut *input);
            }
        }
    }
}

fn output_language_item(binding: &OutputLanguageBinding, translator: &Translator) -> SettingItem {
    let submenu_translator = translator.clone();
    let submenu: SubmenuFactory =
        Rc::new(move |current_value: &str, done: SettingsDoneCallback| {
            Box::new(OutputLanguageSubmenu::new(
                current_value,
                done,
                submenu_translator.clone(),
            ))
        });
    SettingItem {
        id: "output-language".to_string(),
        label: translator.t("settings.item.output-language.label", &[]),
        description: Some(translator.t("settings.item.output-language.description", &[])),
        current_value: normalize_output_language(&(binding.get)()),
        values: None,
        submenu: Some(submenu),
    }
}

fn localized_settings_list(list: SettingsList, translator: &Translator) -> SettingsList {
    let labels = SettingsListLabels {
        empty: translator.t("settings.list.empty", &[]),
        no_matches: translator.t("settings.list.no_matches", &[]),
        hint: translator.t("settings.list.hint", &[]),
        search_hint: translator.t("settings.list.search_hint", &[]),
    };
    let translator = translator.clone();
    list.with_labels(labels).with_value_label(move |item| {
        if matches!(
            item.id.as_str(),
            "shell-path" | "shell-command-prefix" | "external-editor"
        ) && item.current_value.is_empty()
        {
            let value = match item.id.as_str() {
                "shell-path" | "external-editor" => "settings.value.default",
                _ => "settings.value.none",
            };
            return translator.t(value, &[]);
        }
        if matches!(
            item.id.as_str(),
            "model-thinking"
                | "ui-locale"
                | "output-language"
                | "theme"
                | "light-theme"
                | "dark-theme"
        ) {
            return item.current_value.clone();
        }
        setting_value_label(&translator, &item.current_value)
    })
}

pub(crate) fn setting_value_label(translator: &Translator, value: &str) -> String {
    if let Some(count) = value.strip_suffix(" sec") {
        translator.t("settings.value.seconds", &[("count", count)])
    } else if let Some(count) = value.strip_suffix(" min") {
        translator.t("settings.value.minutes", &[("count", count)])
    } else {
        let key = format!("settings.value.{value}");
        let label = translator.t(&key, &[]);
        if label == key {
            value.to_string()
        } else {
            label
        }
    }
}

pub(crate) struct SettingsPane {
    settings_list: SettingsList,
}

impl SettingsPane {
    pub(crate) fn new(
        config: SettingsConfig,
        callbacks: SettingsCallbacks,
        translator: Translator,
    ) -> Self {
        Self::with_output_language(
            config,
            callbacks,
            translator,
            active_output_language_binding(),
        )
    }

    pub(crate) fn with_output_language(
        config: SettingsConfig,
        callbacks: SettingsCallbacks,
        translator: Translator,
        output_language: Option<Rc<OutputLanguageBinding>>,
    ) -> Self {
        let callbacks = Rc::new(callbacks);
        let mut items = settings_items(&config, &translator);
        values::insert_after(
            &mut items,
            "tree-filter-mode",
            values::warnings_item(config.warnings.clone(), Rc::clone(&callbacks), &translator),
        );
        values::insert_after(
            &mut items,
            "warnings",
            models::item(&config, Rc::clone(&callbacks), &translator),
        );
        values::insert_after(
            &mut items,
            "fullscreen-wheel-scroll-lines",
            theme::item(&config, Rc::clone(&callbacks), &translator),
        );
        if let Some(binding) = output_language.as_deref() {
            values::insert_after(
                &mut items,
                "ui-locale",
                output_language_item(binding, &translator),
            );
        }

        let change = Rc::clone(&callbacks);
        let on_change: SettingChangeCallback = Box::new(move |id, value| {
            if id == "output-language" {
                if let Some(binding) = &output_language {
                    let _ = (binding.set)(value);
                }
                return;
            }
            apply_value(&change, id, value);
        });
        let settings_list = SettingsList::new(
            items,
            10,
            get_settings_list_theme(),
            on_change,
            Box::new(move || (callbacks.on_cancel)()),
            SettingsListOptions {
                enable_search: Some(true),
            },
        );
        Self {
            settings_list: localized_settings_list(settings_list, &translator),
        }
    }

    pub(crate) fn get_settings_list(&mut self) -> &mut SettingsList {
        &mut self.settings_list
    }
}
impl Component for SettingsPane {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = Vec::new();
        lines.extend(DynamicBorder::default().render(width));
        lines.extend(self.settings_list.render(width));
        lines.extend(DynamicBorder::default().render(width));
        lines
    }

    fn handle_input(&mut self, data: &str) {
        self.settings_list.handle_input(data);
    }

    fn handle_mouse(&mut self, event: &TuiMouseEvent) -> Option<TuiMouseEventResult> {
        if event.y < 1 {
            return None;
        }
        let mut local = event.clone();
        local.y -= 1;
        local.height = local.height.saturating_sub(1);
        self.settings_list.handle_mouse(&local)
    }

    fn invalidate(&mut self) {
        self.settings_list.invalidate();
    }

    fn for_each_container_child(&self, f: &mut dyn FnMut(&dyn Component) -> bool) {
        let _ = f(&self.settings_list);
    }

    fn for_each_container_child_mut(
        &mut self,
        f: &mut dyn FnMut(&mut (dyn Component + 'static)) -> bool,
    ) {
        let _ = f(&mut self.settings_list);
    }
}

#[cfg(test)]
#[path = "../../tests/cockpit/settings.rs"]
mod tests;

#[cfg(test)]
mod output_language_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use kiana_tui::Component;
    use kiana_tui::text::strip_terminal_sequences;

    use super::{
        OutputLanguageBinding, SettingsCallbacks, SettingsConfig, SettingsPane,
        bind_output_language, normalize_output_language,
    };
    use crate::render_core::i18n::{Translator, builtin_pack};

    fn translator(locale: &str) -> Translator {
        let en = builtin_pack("en").expect("English pack");
        let pack = builtin_pack(locale).unwrap_or_else(|| en.clone());
        Translator::new(pack, en)
    }

    fn render_plain(pane: &mut SettingsPane) -> String {
        pane.render(100)
            .into_iter()
            .map(|line| strip_terminal_sequences(&line))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn output_language_setting_supports_presets_and_custom_input() {
        kiana_tui::theme::init_theme(Some("dark"), false);
        kiana_tui::set_keybindings(kiana_tui::keybindings::KeybindingsManager::new(
            kiana_config::keybindings::keybindings().clone(),
            kiana_tui::keybindings::KeybindingsConfig::new(),
        ));
        let value = Rc::new(RefCell::new("auto".to_string()));
        let get_val = Rc::clone(&value);
        let set_val = Rc::clone(&value);
        let _guard = bind_output_language(
            Rc::new(move || get_val.borrow().clone()),
            Rc::new(move |next| {
                let normalized = normalize_output_language(next);
                *set_val.borrow_mut() = normalized.clone();
                Ok(normalized)
            }),
        );
        let mut pane = SettingsPane::new(
            SettingsConfig::default(),
            SettingsCallbacks::default(),
            translator("en"),
        );

        for ch in "output language".chars() {
            pane.handle_input(&ch.to_string());
        }
        let filtered = render_plain(&mut pane);
        assert!(filtered.contains("Output language"), "{filtered}");
        assert!(filtered.contains("auto"), "{filtered}");

        // Open submenu, pick zh-CN (index 2: auto -> en -> zh-CN).
        pane.handle_input("\r");
        let submenu = render_plain(&mut pane);
        assert!(submenu.contains("zh-CN"), "{submenu}");
        assert!(submenu.contains("Custom..."), "{submenu}");
        pane.handle_input("\x1b[B");
        pane.handle_input("\x1b[B");
        pane.handle_input("\r");
        assert_eq!(value.borrow().as_str(), "zh-CN");

        // Reopen submenu, select Custom... (index 4), type "fr", and submit.
        pane.handle_input("\r");
        pane.handle_input("\x1b[B");
        pane.handle_input("\x1b[B");
        pane.handle_input("\r");
        let prompt = render_plain(&mut pane);
        assert!(prompt.contains("Custom output language"), "{prompt}");
        for ch in "fr".chars() {
            pane.handle_input(&ch.to_string());
        }
        pane.handle_input("\r");
        assert_eq!(value.borrow().as_str(), "fr");
    }

    #[test]
    fn output_language_normalizes_presets_and_blank_to_auto() {
        assert_eq!(normalize_output_language(""), "auto");
        assert_eq!(normalize_output_language("  AUTO "), "auto");
        assert_eq!(normalize_output_language("zh-cn"), "zh-CN");
        assert_eq!(normalize_output_language("JA"), "ja");
        assert_eq!(normalize_output_language("  ko  "), "ko");
        let _ = OutputLanguageBinding {
            get: Rc::new(|| "auto".to_string()),
            set: Rc::new(|v| Ok(normalize_output_language(v))),
        };
    }
}
