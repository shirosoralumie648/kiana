use kiana_ai::Transport;
use kiana_config::settings::{
    CacheWarmingMode, DefaultProjectTrust, DoubleEscapeAction, FullscreenExitOutput,
    FullscreenScrollbar, MermaidRenderingMode, QuietStartup, SessionShareDestination, SteeringMode,
    TreeFilterMode, TuiMode,
};
use kiana_core::http_dispatcher::HTTP_IDLE_TIMEOUT_CHOICES;
use kiana_tui::WheelScrollLines;

use super::SettingsCallbacks;

pub(super) fn apply_value(callbacks: &SettingsCallbacks, id: &str, new_value: &str) {
    match id {
        "autocompact" => (callbacks.on_auto_compact_change)(new_value == "true"),
        "show-images" => (callbacks.on_show_images_change)(new_value == "true"),
        "image-width-cells" => {
            (callbacks.on_image_width_cells_change)(parse_int_js(new_value));
        }
        "auto-resize-images" => {
            (callbacks.on_auto_resize_images_change)(new_value == "true");
        }
        "block-images" => (callbacks.on_block_images_change)(new_value == "true"),
        "skill-commands" => {
            (callbacks.on_enable_skill_commands_change)(new_value == "true");
        }
        "steering-mode" => {
            (callbacks.on_steering_mode_change)(if new_value == "one-at-a-time" {
                SteeringMode::OneAtATime
            } else {
                SteeringMode::All
            });
        }
        "follow-up-mode" => {
            (callbacks.on_follow_up_mode_change)(if new_value == "one-at-a-time" {
                SteeringMode::OneAtATime
            } else {
                SteeringMode::All
            });
        }
        "transport" => {
            (callbacks.on_transport_change)(match new_value {
                "sse" => Transport::Sse,
                "websocket" => Transport::Websocket,
                "websocket-cached" => Transport::WebsocketCached,
                _ => Transport::Auto,
            });
        }
        "share-destination" => {
            (callbacks.on_session_share_destination_change)(match new_value {
                "gist" => SessionShareDestination::Gist,
                "radius" => SessionShareDestination::Radius,
                _ => SessionShareDestination::Auto,
            });
        }
        "http-idle-timeout" => {
            if let Some(choice) = HTTP_IDLE_TIMEOUT_CHOICES
                .iter()
                .find(|choice| choice.label == new_value)
            {
                (callbacks.on_http_idle_timeout_ms_change)(choice.timeout_ms as f64);
            }
        }
        _ => apply_behavior_setting(callbacks, id, new_value),
    }
}

fn apply_behavior_setting(callbacks: &SettingsCallbacks, id: &str, new_value: &str) {
    match id {
        "shell-path" => (callbacks.on_shell_path_change)(new_value),
        "shell-command-prefix" => {
            (callbacks.on_shell_command_prefix_change)(new_value);
        }
        "external-editor" => {
            (callbacks.on_external_editor_command_change)(new_value);
        }
        "cache-warming-mode" => {
            (callbacks.on_cache_warming_mode_change)(match new_value {
                "off" => CacheWarmingMode::Off,
                "idle" => CacheWarmingMode::Idle,
                _ => CacheWarmingMode::Streaming,
            });
        }
        "hide-thinking" => {
            (callbacks.on_hide_thinking_block_change)(new_value == "true");
        }
        "mermaid-rendering" => {
            (callbacks.on_mermaid_rendering_mode_change)(match new_value {
                "off" => MermaidRenderingMode::Off,
                "final" => MermaidRenderingMode::Final,
                _ => MermaidRenderingMode::Streaming,
            });
        }
        "cache-miss-notices" => {
            (callbacks.on_show_cache_miss_notices_change)(new_value == "true");
        }
        "collapse-changelog" => {
            (callbacks.on_collapse_changelog_change)(new_value == "true");
        }
        "quiet-startup" => {
            (callbacks.on_quiet_startup_change)(if new_value == "header" {
                QuietStartup::Header
            } else {
                QuietStartup::Boolean(new_value == "true")
            });
        }
        "install-telemetry" => {
            (callbacks.on_enable_install_telemetry_change)(new_value == "true");
        }
        "analytics-consent" => {
            (callbacks.on_enable_analytics_change)(new_value == "true");
        }
        "retry-enabled" => {
            (callbacks.on_retry_enabled_change)(new_value == "true");
        }
        "branch-summary-skip-prompt" => {
            (callbacks.on_branch_summary_skip_prompt_change)(new_value == "true");
        }
        "default-project-trust" => {
            if let Some(trust) = default_project_trust_by_label(new_value) {
                (callbacks.on_default_project_trust_change)(trust);
            }
        }
        "double-escape-action" => {
            (callbacks.on_double_escape_action_change)(match new_value {
                "fork" => DoubleEscapeAction::Fork,
                "none" => DoubleEscapeAction::None,
                "rewind" => DoubleEscapeAction::Rewind,
                _ => DoubleEscapeAction::Tree,
            });
        }
        "tree-filter-mode" => {
            (callbacks.on_tree_filter_mode_change)(match new_value {
                "no-tools" => TreeFilterMode::NoTools,
                "user-only" => TreeFilterMode::UserOnly,
                "labeled-only" => TreeFilterMode::LabeledOnly,
                "all" => TreeFilterMode::All,
                _ => TreeFilterMode::Default,
            });
        }
        _ => apply_presentation_setting(callbacks, id, new_value),
    }
}

fn apply_presentation_setting(callbacks: &SettingsCallbacks, id: &str, new_value: &str) {
    match id {
        "show-hardware-cursor" => {
            (callbacks.on_show_hardware_cursor_change)(new_value == "true");
        }
        "editor-padding" => {
            (callbacks.on_editor_padding_x_change)(parse_int_js(new_value));
        }
        "output-padding" => {
            (callbacks.on_output_pad_change)(if new_value == "0" { 0 } else { 1 });
        }
        "autocomplete-max-visible" => {
            (callbacks.on_autocomplete_max_visible_change)(parse_int_js(new_value));
        }
        "clear-on-shrink" => {
            (callbacks.on_clear_on_shrink_change)(new_value == "true");
        }
        "terminal-progress" => {
            (callbacks.on_show_terminal_progress_change)(new_value == "true");
        }
        "notifications" => {
            (callbacks.on_notifications_enabled_change)(new_value == "true");
        }
        "tui-mode" => {
            (callbacks.on_tui_mode_change)(if new_value == "regular" {
                TuiMode::Regular
            } else {
                TuiMode::Fullscreen
            });
        }
        "fullscreen-exit-output" => {
            (callbacks.on_fullscreen_exit_output_change)(if new_value == "resume-hint" {
                FullscreenExitOutput::ResumeHint
            } else {
                FullscreenExitOutput::Transcript
            });
        }
        "fullscreen-scrollbar" => {
            (callbacks.on_fullscreen_scrollbar_change)(match new_value {
                "always" => FullscreenScrollbar::Always,
                "hidden" => FullscreenScrollbar::Hidden,
                _ => FullscreenScrollbar::Auto,
            });
        }
        "fullscreen-copy-on-select" => {
            (callbacks.on_fullscreen_copy_on_select_change)(new_value == "true");
        }
        "fullscreen-wheel-scroll-lines" => {
            (callbacks.on_fullscreen_wheel_scroll_lines_change)(if new_value == "auto" {
                WheelScrollLines::Auto
            } else {
                WheelScrollLines::Fixed(parse_int_js(new_value))
            });
        }
        "theme" => (callbacks.on_theme_change)(new_value),
        "ui-locale" => (callbacks.on_ui_locale_change)(ui_locale_code(new_value)),
        _ => {}
    }
}

fn parse_int_js(value: &str) -> f64 {
    let trimmed = value.trim_start();
    let mut end = 0usize;
    let mut saw_digit = false;
    for (index, character) in trimmed.char_indices() {
        let is_sign = index == 0 && (character == '+' || character == '-');
        if character.is_ascii_digit() || is_sign {
            if character.is_ascii_digit() {
                saw_digit = true;
            }
            end = index + character.len_utf8();
        } else {
            break;
        }
    }
    if !saw_digit {
        return f64::NAN;
    }
    trimmed[..end].parse::<f64>().unwrap_or(f64::NAN)
}

fn default_project_trust_by_label(label: &str) -> Option<DefaultProjectTrust> {
    match label {
        "Ask" => Some(DefaultProjectTrust::Ask),
        "Always trust" => Some(DefaultProjectTrust::Always),
        "Never trust" => Some(DefaultProjectTrust::Never),
        _ => None,
    }
}

fn ui_locale_code(display: &str) -> &'static str {
    match display {
        "简体中文" => "zh",
        _ => "en",
    }
}
