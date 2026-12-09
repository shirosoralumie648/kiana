use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;

use kiana_ai::Transport;
use kiana_config::settings::defaults::SETTINGS_DEFAULTS;
use kiana_config::settings::{
    CACHE_WARMING_MODES, CacheWarmingMode, DefaultProjectTrust, DoubleEscapeAction,
    FullscreenExitOutput, FullscreenScrollbar, MermaidRenderingMode, QuietStartup,
    SessionShareDestination, SteeringMode, TreeFilterMode, TuiMode, WarningSettings,
};
use kiana_core::http_dispatcher::{HTTP_IDLE_TIMEOUT_CHOICES, format_http_idle_timeout_ms};
use kiana_tui::components::settings_list::{SettingsDoneCallback, SettingsListOptions};
use kiana_tui::theme::{ThemeColor, get_settings_list_theme};
use kiana_tui::ui_kit::key_display_text;
use kiana_tui::{Component, SettingItem, SettingsList, WheelScrollLines, get_capabilities};

use super::{SettingsCallbacks, SettingsConfig, localized_settings_list, ui_locale_display_name};
use crate::components::extension_input::{ExtensionInputComponent, ExtensionInputOptions};
use crate::render_core::i18n::Translator;

fn js_number_string(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f64::INFINITY {
        "Infinity".to_string()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".to_string()
    } else {
        kiana_json::format_js_number(value)
    }
}

pub(super) fn muted(text: &str) -> String {
    kiana_tui::theme::THEME
        .fg(ThemeColor::Muted, text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

pub(super) fn bold_accent(text: &str) -> String {
    let accent = kiana_tui::theme::THEME
        .fg(ThemeColor::Accent, text)
        .expect("theme must be initialized before rendering (TS throws here)");
    kiana_tui::theme::THEME
        .bold(&accent)
        .expect("theme must be initialized before rendering (TS throws here)")
}
fn quiet_startup_str(value: QuietStartup) -> &'static str {
    match value {
        QuietStartup::Boolean(true) => "true",
        QuietStartup::Boolean(false) => "false",
        QuietStartup::Header => "header",
    }
}

fn double_escape_action_str(value: DoubleEscapeAction) -> &'static str {
    match value {
        DoubleEscapeAction::Fork => "fork",
        DoubleEscapeAction::Tree => "tree",
        DoubleEscapeAction::None => "none",
        DoubleEscapeAction::Rewind => "rewind",
    }
}

fn tree_filter_mode_str(value: TreeFilterMode) -> &'static str {
    match value {
        TreeFilterMode::Default => "default",
        TreeFilterMode::NoTools => "no-tools",
        TreeFilterMode::UserOnly => "user-only",
        TreeFilterMode::LabeledOnly => "labeled-only",
        TreeFilterMode::All => "all",
    }
}

fn tui_mode_str(value: TuiMode) -> &'static str {
    match value {
        TuiMode::Regular => "regular",
        TuiMode::Fullscreen => "fullscreen",
    }
}

fn fullscreen_exit_output_str(value: FullscreenExitOutput) -> &'static str {
    match value {
        FullscreenExitOutput::Transcript => "transcript",
        FullscreenExitOutput::ResumeHint => "resume-hint",
    }
}

fn fullscreen_scrollbar_str(value: FullscreenScrollbar) -> &'static str {
    match value {
        FullscreenScrollbar::Auto => "auto",
        FullscreenScrollbar::Always => "always",
        FullscreenScrollbar::Hidden => "hidden",
    }
}

fn transport_str(value: Transport) -> &'static str {
    match value {
        Transport::Sse => "sse",
        Transport::Websocket => "websocket",
        Transport::WebsocketCached => "websocket-cached",
        Transport::Auto => "auto",
    }
}

fn session_share_destination_str(value: SessionShareDestination) -> &'static str {
    match value {
        SessionShareDestination::Auto => "auto",
        SessionShareDestination::Gist => "gist",
        SessionShareDestination::Radius => "radius",
    }
}

fn steering_mode_str(value: SteeringMode) -> &'static str {
    match value {
        SteeringMode::All => "all",
        SteeringMode::OneAtATime => "one-at-a-time",
    }
}

fn cache_warming_mode_str(value: CacheWarmingMode) -> &'static str {
    match value {
        CacheWarmingMode::Off => "off",
        CacheWarmingMode::Streaming => "streaming",
        CacheWarmingMode::Idle => "idle",
    }
}

fn mermaid_rendering_mode_str(value: MermaidRenderingMode) -> &'static str {
    match value {
        MermaidRenderingMode::Off => "off",
        MermaidRenderingMode::Final => "final",
        MermaidRenderingMode::Streaming => "streaming",
    }
}

fn wheel_scroll_lines_str(value: WheelScrollLines) -> String {
    match value {
        WheelScrollLines::Auto => "auto".to_string(),
        WheelScrollLines::Fixed(lines) => js_number_string(lines),
    }
}

fn default_project_trust_label(value: DefaultProjectTrust) -> &'static str {
    match value {
        DefaultProjectTrust::Ask => "Ask",
        DefaultProjectTrust::Always => "Always trust",
        DefaultProjectTrust::Never => "Never trust",
    }
}

fn text_setting_submenu(
    title: String,
    description: String,
    current_value: &str,
    done: SettingsDoneCallback,
) -> Box<dyn Component> {
    let done = Rc::new(RefCell::new(done));
    let submit_done = Rc::clone(&done);
    let cancel_done = Rc::clone(&done);
    Box::new(ExtensionInputComponent::new(
        &title,
        None,
        move |value| {
            (submit_done.borrow_mut())(Some(value.to_string()), None);
        },
        move || {
            (cancel_done.borrow_mut())(None, None);
        },
        ExtensionInputOptions {
            initial_value: Some(current_value.to_string()),
            description: Some(description),
            ..ExtensionInputOptions::default()
        },
    ))
}

fn fullscreen_wheel_values(current: WheelScrollLines) -> Vec<String> {
    let mut candidates: Vec<f64> = vec![1.0, 2.0, 3.0, 5.0, 10.0];
    if let WheelScrollLines::Fixed(lines) = current
        && !candidates.contains(&lines)
    {
        candidates.push(lines);
    }
    candidates.sort_by(|left, right| left.partial_cmp(right).unwrap_or(Ordering::Equal));
    let mut values = vec!["auto".to_string()];
    values.extend(candidates.into_iter().map(js_number_string));
    values
}
fn setting(
    translator: &Translator,
    id: &str,
    current: impl ToString,
    options: &[&str],
) -> SettingItem {
    let params = if id == "follow-up-mode" {
        vec![("follow_up_key", key_display_text("app.message.followUp"))]
    } else {
        Vec::new()
    };
    let params: Vec<_> = params
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    SettingItem {
        id: id.into(),
        label: translator.t(&format!("settings.item.{id}.label"), &[]),
        description: Some(translator.t(&format!("settings.item.{id}.description"), &params)),
        current_value: current.to_string(),
        values: (!options.is_empty()).then(|| options.iter().map(ToString::to_string).collect()),
        submenu: None,
    }
}

pub(super) fn insert_after(items: &mut Vec<SettingItem>, id: &str, item: SettingItem) {
    if let Some(index) = items.iter().position(|existing| existing.id == id) {
        items.insert(index + 1, item);
    }
}

pub(super) fn settings_items(config: &SettingsConfig, translator: &Translator) -> Vec<SettingItem> {
    let boolean = ["true", "false"];
    let queue = ["one-at-a-time", "all"];
    let http: Vec<_> = HTTP_IDLE_TIMEOUT_CHOICES
        .iter()
        .map(|choice| choice.label)
        .collect();
    let cache: Vec<_> = CACHE_WARMING_MODES
        .iter()
        .copied()
        .map(cache_warming_mode_str)
        .collect();

    macro_rules! choice {
        ($id:literal, $current:expr, $options:expr) => {
            setting(translator, $id, $current, &$options)
        };
    }
    let mut items = vec![choice!("autocompact", config.auto_compact, boolean)];
    if get_capabilities().images.is_some() {
        items.extend([
            choice!("show-images", config.show_images, boolean),
            choice!(
                "image-width-cells",
                js_number_string(config.image_width_cells),
                ["60", "80", "120"]
            ),
        ]);
    }
    items.extend([
        choice!("auto-resize-images", config.auto_resize_images, boolean),
        choice!("block-images", config.block_images, boolean),
        choice!("skill-commands", config.enable_skill_commands, boolean),
        choice!(
            "steering-mode",
            steering_mode_str(config.steering_mode),
            queue
        ),
        choice!(
            "follow-up-mode",
            steering_mode_str(config.follow_up_mode),
            queue
        ),
        choice!(
            "transport",
            transport_str(config.transport),
            ["sse", "websocket", "websocket-cached", "auto"]
        ),
        choice!(
            "share-destination",
            session_share_destination_str(config.session_share_destination),
            ["auto", "gist", "radius"]
        ),
        choice!(
            "http-idle-timeout",
            format_http_idle_timeout_ms(config.http_idle_timeout_ms),
            http
        ),
        choice!(
            "cache-warming-mode",
            cache_warming_mode_str(config.cache_warming_mode),
            cache
        ),
        choice!("hide-thinking", config.hide_thinking_block, boolean),
        choice!(
            "mermaid-rendering",
            mermaid_rendering_mode_str(config.mermaid_rendering_mode),
            ["off", "final", "streaming"]
        ),
        choice!(
            "cache-miss-notices",
            config.show_cache_miss_notices,
            boolean
        ),
        choice!("collapse-changelog", config.collapse_changelog, boolean),
        choice!(
            "quiet-startup",
            quiet_startup_str(config.quiet_startup),
            ["true", "header", "false"]
        ),
        choice!(
            "install-telemetry",
            config.enable_install_telemetry,
            boolean
        ),
        choice!(
            "default-project-trust",
            default_project_trust_label(config.default_project_trust),
            ["Ask", "Always trust", "Never trust"]
        ),
        choice!(
            "double-escape-action",
            double_escape_action_str(config.double_escape_action),
            ["tree", "fork", "none", "rewind"]
        ),
        choice!(
            "tree-filter-mode",
            tree_filter_mode_str(config.tree_filter_mode),
            ["default", "no-tools", "user-only", "labeled-only", "all"]
        ),
    ]);
    items.extend(screen_settings(config, translator));
    insert_extra_settings(config, translator, &mut items);
    items
}

fn screen_settings(config: &SettingsConfig, translator: &Translator) -> [SettingItem; 6] {
    let boolean = ["true", "false"];
    let wheel = fullscreen_wheel_values(config.fullscreen_wheel_scroll_lines);
    let wheel: Vec<_> = wheel.iter().map(String::as_str).collect();
    macro_rules! choice {
        ($id:literal, $current:expr, $options:expr) => {
            setting(translator, $id, $current, &$options)
        };
    }
    [
        choice!(
            "tui-mode",
            tui_mode_str(config.tui_mode),
            ["regular", "fullscreen"]
        ),
        choice!(
            "fullscreen-exit-output",
            fullscreen_exit_output_str(config.fullscreen_exit_output),
            ["transcript", "resume-hint"]
        ),
        choice!(
            "fullscreen-scrollbar",
            fullscreen_scrollbar_str(config.fullscreen_scrollbar),
            ["auto", "always", "hidden"]
        ),
        choice!(
            "fullscreen-copy-on-select",
            config.fullscreen_copy_on_select,
            boolean
        ),
        choice!(
            "fullscreen-wheel-scroll-lines",
            wheel_scroll_lines_str(config.fullscreen_wheel_scroll_lines),
            wheel
        ),
        choice!(
            "ui-locale",
            ui_locale_display_name(&config.ui_locale),
            ["English", "简体中文"]
        ),
    ]
}

fn insert_extra_settings(
    config: &SettingsConfig,
    translator: &Translator,
    items: &mut Vec<SettingItem>,
) {
    let boolean = ["true", "false"];
    for (after, item) in [
        (
            "skill-commands",
            setting(
                translator,
                "show-hardware-cursor",
                config.show_hardware_cursor,
                &boolean,
            ),
        ),
        (
            "show-hardware-cursor",
            setting(
                translator,
                "editor-padding",
                js_number_string(config.editor_padding_x),
                &["0", "1", "2", "3"],
            ),
        ),
        (
            "editor-padding",
            setting(translator, "output-padding", config.output_pad, &["0", "1"]),
        ),
        (
            "output-padding",
            setting(
                translator,
                "autocomplete-max-visible",
                js_number_string(config.autocomplete_max_visible),
                &["3", "5", "7", "10", "15", "20"],
            ),
        ),
        (
            "autocomplete-max-visible",
            setting(
                translator,
                "clear-on-shrink",
                config.clear_on_shrink,
                &boolean,
            ),
        ),
        (
            "clear-on-shrink",
            setting(
                translator,
                "terminal-progress",
                config.show_terminal_progress,
                &boolean,
            ),
        ),
        (
            "ui-locale",
            setting(
                translator,
                "notifications",
                config.notifications_enabled,
                &boolean,
            ),
        ),
        (
            "cache-warming-mode",
            setting(translator, "retry-enabled", config.retry_enabled, &boolean),
        ),
        (
            "double-escape-action",
            setting(
                translator,
                "branch-summary-skip-prompt",
                config.branch_summary_skip_prompt,
                &boolean,
            ),
        ),
        (
            "install-telemetry",
            setting(
                translator,
                "analytics-consent",
                config.enable_analytics,
                &boolean,
            ),
        ),
        (
            "notifications",
            text_item(
                translator,
                "shell-path",
                config.shell_path.as_deref().unwrap_or_default(),
            ),
        ),
        (
            "shell-path",
            text_item(
                translator,
                "shell-command-prefix",
                config.shell_command_prefix.as_deref().unwrap_or_default(),
            ),
        ),
        (
            "shell-command-prefix",
            text_item(
                translator,
                "external-editor",
                &config.external_editor_command,
            ),
        ),
    ] {
        insert_after(items, after, item);
    }
}

fn text_item(translator: &Translator, id: &str, current: &str) -> SettingItem {
    let mut item = setting(translator, id, current, &[]);
    let label = item.label.clone();
    let description = item.description.clone().unwrap_or_default();
    item.submenu = Some(Rc::new(move |value, done| {
        text_setting_submenu(label.clone(), description.clone(), value, done)
    }));
    item
}

pub(super) fn warnings_item(
    warnings: WarningSettings,
    callbacks: Rc<SettingsCallbacks>,
    translator: &Translator,
) -> SettingItem {
    let mut item = setting(translator, "warnings", "configure", &[]);
    let warnings = Rc::new(RefCell::new(warnings));
    let translator = translator.clone();
    item.submenu = Some(Rc::new(move |_, done| {
        warning_settings(
            Rc::clone(&warnings),
            Rc::clone(&callbacks),
            &translator,
            done,
        )
    }));
    item
}

fn warning_settings(
    warnings: Rc<RefCell<WarningSettings>>,
    callbacks: Rc<SettingsCallbacks>,
    translator: &Translator,
    mut done: SettingsDoneCallback,
) -> Box<dyn Component> {
    let enabled = warnings
        .borrow()
        .anthropic_extra_usage
        .unwrap_or(SETTINGS_DEFAULTS.warnings.anthropic_extra_usage);
    Box::new(localized_settings_list(
        SettingsList::new(
            vec![setting(
                translator,
                "anthropic-extra-usage",
                enabled,
                &["true", "false"],
            )],
            1,
            get_settings_list_theme(),
            Box::new(move |_, value| {
                warnings.borrow_mut().anthropic_extra_usage = Some(value == "true");
                (callbacks.on_warnings_change)(warnings.borrow().clone());
            }),
            Box::new(move || done(None, None)),
            SettingsListOptions::default(),
        ),
        translator,
    ))
}
