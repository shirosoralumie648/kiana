//! 管理终端能力覆盖、图片展示及交互相关偏好，供终端界面读取。

use kiana_core::{CapabilityOverrides, ImageProtocol, ScrollViewScrollbar, WheelScrollLines};

use super::defaults::SETTINGS_DEFAULTS;
use super::layers::ConfigLayerSource;
use super::manager::{SettingsManager, mark_modified};
use super::manager_types::SettingsValueError;
use super::raw_values::{
    boolean_setting, js_floor, js_max, js_min, js_truthy, nested_boolean_setting, nested_raw,
};
use super::schema::{
    FullscreenExitOutput, FullscreenScrollbar, FullscreenWheelScrollLines, ImageSettings,
    NotificationsSettings, TerminalImagesSetting, TerminalSettings, TuiMode,
};
use super::{EffectiveNotificationsSettings, schema};

impl SettingsManager {
    /// `getTerminalCapabilityOverrides()`：`"auto"` 与未设置被省略；`false` → `images: null`。
    pub fn get_terminal_capability_overrides(&self) -> CapabilityOverrides {
        self.with_settings(|settings| {
            let mut overrides = CapabilityOverrides::default();
            let Some(terminal) = settings.terminal.as_ref() else {
                return overrides;
            };
            match terminal.images {
                Some(TerminalImagesSetting::Protocol(protocol)) => match protocol {
                    schema::TerminalImageProtocol::Kitty => {
                        overrides.images = Some(Some(ImageProtocol::Kitty));
                    }
                    schema::TerminalImageProtocol::Iterm2 => {
                        overrides.images = Some(Some(ImageProtocol::Iterm2));
                    }
                    schema::TerminalImageProtocol::Auto => {}
                },
                Some(TerminalImagesSetting::Disabled) => {
                    overrides.images = Some(None);
                }
                None => {}
            }
            if let Some(schema::BooleanOrAuto::Boolean(value)) = terminal.true_color {
                overrides.true_color = Some(value);
            }
            if let Some(schema::BooleanOrAuto::Boolean(value)) = terminal.hyperlinks {
                overrides.hyperlinks = Some(value);
            }
            overrides
        })
    }

    /// `getShowImages()`。
    pub fn get_show_images(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["terminal"],
                "showImages",
                settings
                    .terminal
                    .as_ref()
                    .and_then(|terminal| terminal.show_images),
                SETTINGS_DEFAULTS.terminal.show_images,
            )
        })
    }

    /// `setShowImages(show)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回 `Cannot create property 'showImages' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_show_images(&self, show: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "showImages", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .show_images = Some(show);
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("showImages"));
        })
    }

    /// `getImageWidthCells()`：非有限数 → 默认 60；否则 `max(1, floor(w))`。
    pub fn get_image_width_cells(&self) -> f64 {
        self.with_settings(|settings| {
            let width = settings
                .terminal
                .as_ref()
                .and_then(|terminal| terminal.image_width_cells);
            match width {
                Some(width) if width.is_finite() => js_max(1.0, js_floor(width)),
                _ => SETTINGS_DEFAULTS.terminal.image_width_cells,
            }
        })
    }

    /// `setImageWidthCells(width)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回 `Cannot create property 'imageWidthCells' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_image_width_cells(&self, width: f64) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "imageWidthCells", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .image_width_cells = Some(js_max(1.0, js_floor(width)));
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("imageWidthCells"));
        })
    }

    /// `getClearOnShrink()`：设置优先，其次 `KIANA_CLEAR_ON_SHRINK === "1"`，最后默认 `false`。
    pub fn get_clear_on_shrink(&self) -> bool {
        let state = self.read_state();
        let settings = state.settings();
        if state.resolved.origin("terminal.clearOnShrink") != Some(ConfigLayerSource::Builtin) {
            if let Some(value) = settings
                .terminal
                .as_ref()
                .and_then(|terminal| terminal.clear_on_shrink)
            {
                return value;
            }
            // `terminal?.clearOnShrink !== undefined`：原始值（含 `null`）参与真假判定，
            // 只有父对象/字段不存在时才看环境变量。
            if let Some(raw) = nested_raw(settings, "terminal", "clearOnShrink") {
                return js_truthy(&raw);
            }
        }
        if std::env::var("KIANA_CLEAR_ON_SHRINK").is_ok_and(|value| value == "1") {
            return true;
        }
        SETTINGS_DEFAULTS.terminal.clear_on_shrink
    }

    /// `setClearOnShrink(enabled)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回 `Cannot create property 'clearOnShrink' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_clear_on_shrink(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "clearOnShrink", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .clear_on_shrink = Some(enabled);
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("clearOnShrink"));
        })
    }

    /// `getShowTerminalProgress()`。
    pub fn get_show_terminal_progress(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["terminal"],
                "showTerminalProgress",
                settings
                    .terminal
                    .as_ref()
                    .and_then(|terminal| terminal.show_terminal_progress),
                SETTINGS_DEFAULTS.terminal.show_terminal_progress,
            )
        })
    }

    /// `setShowTerminalProgress(enabled)`。
    ///
    /// # Errors
    ///
    /// `terminal` 是 truthy 的原始值时返回
    /// `Cannot create property 'showTerminalProgress' on …`（TS 严格模式的 `TypeError`），
    /// 内存与磁盘不变。
    pub fn set_show_terminal_progress(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("terminal", "showTerminalProgress", false, |state| {
            state
                .global_settings
                .typed
                .terminal
                .get_or_insert_with(TerminalSettings::default)
                .show_terminal_progress = Some(enabled);
            state.global_settings.typed.extra.shift_remove("terminal");
            mark_modified(state, "terminal", Some("showTerminalProgress"));
        })
    }

    /// `getNotificationsEnabled()`：是否向终端发送桌面通知（默认开启）。
    pub fn get_notifications_enabled(&self) -> bool {
        self.get_notifications_settings().enabled
    }

    /// Read the notification switch and OSC 9 opt-in independently.
    pub fn get_notifications_settings(&self) -> EffectiveNotificationsSettings {
        self.with_settings(|settings| {
            let notifications = settings.notifications.as_ref();
            EffectiveNotificationsSettings {
                enabled: nested_boolean_setting(
                    settings,
                    &["notifications"],
                    "enabled",
                    notifications.and_then(|input| input.enabled),
                    SETTINGS_DEFAULTS.notifications.enabled,
                ),
                osc9: notifications
                    .and_then(|input| input.osc9)
                    .unwrap_or(SETTINGS_DEFAULTS.notifications.osc9),
            }
        })
    }

    /// `setNotificationsEnabled(enabled)`。
    ///
    /// # Errors
    ///
    /// `notifications` 是 truthy 的原始值时返回 `Cannot create property 'enabled' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_notifications_enabled(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("notifications", "enabled", false, |state| {
            state
                .global_settings
                .typed
                .notifications
                .get_or_insert_with(NotificationsSettings::default)
                .enabled = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("notifications");
            mark_modified(state, "notifications", Some("enabled"));
        })
    }

    // -- TUI 模式 / 全屏 ---------------------------------------------------

    /// The configured TUI mode, falling back to the built-in default.
    pub fn get_tui_mode(&self) -> TuiMode {
        self.with_settings(|settings| settings.tui_mode.unwrap_or(SETTINGS_DEFAULTS.tui_mode))
    }

    /// `setTuiMode(mode)`。
    pub fn set_tui_mode(&self, mode: TuiMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.tui_mode = Some(mode);
            state.global_settings.typed.extra.shift_remove("tuiMode");
            mark_modified(state, "tuiMode", None);
        });
    }

    /// `getFullscreenExitOutput()`：仅 `"resume-hint"` 原样，其余 `"transcript"`。
    pub fn get_fullscreen_exit_output(&self) -> FullscreenExitOutput {
        self.with_settings(|settings| match settings.fullscreen_exit_output {
            Some(FullscreenExitOutput::ResumeHint) => FullscreenExitOutput::ResumeHint,
            _ => SETTINGS_DEFAULTS.fullscreen_exit_output,
        })
    }

    /// `setFullscreenExitOutput(output)`。
    pub fn set_fullscreen_exit_output(&self, output: FullscreenExitOutput) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_exit_output = Some(output);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenExitOutput");
            mark_modified(state, "fullscreenExitOutput", None);
        });
    }

    /// `getFullscreenScrollbar()`：`"always"` / `"hidden"` 原样，其余 `"auto"`。
    pub fn get_fullscreen_scrollbar(&self) -> ScrollViewScrollbar {
        self.with_settings(|settings| match settings.fullscreen_scrollbar {
            Some(FullscreenScrollbar::Always) => ScrollViewScrollbar::Always,
            Some(FullscreenScrollbar::Hidden) => ScrollViewScrollbar::Hidden,
            _ => ScrollViewScrollbar::Auto,
        })
    }

    /// `setFullscreenScrollbar(mode)`。
    pub fn set_fullscreen_scrollbar(&self, mode: ScrollViewScrollbar) {
        let mode = match mode {
            ScrollViewScrollbar::Always => FullscreenScrollbar::Always,
            ScrollViewScrollbar::Hidden => FullscreenScrollbar::Hidden,
            ScrollViewScrollbar::Auto => FullscreenScrollbar::Auto,
        };
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_scrollbar = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenScrollbar");
            mark_modified(state, "fullscreenScrollbar", None);
        });
    }

    /// `getFullscreenCopyOnSelect()`。
    pub fn get_fullscreen_copy_on_select(&self) -> bool {
        self.with_settings(|settings| {
            boolean_setting(
                settings,
                "fullscreenCopyOnSelect",
                settings.fullscreen_copy_on_select,
                SETTINGS_DEFAULTS.fullscreen_copy_on_select,
            )
        })
    }

    /// `setFullscreenCopyOnSelect(enabled)`。
    pub fn set_fullscreen_copy_on_select(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_copy_on_select = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenCopyOnSelect");
            mark_modified(state, "fullscreenCopyOnSelect", None);
        });
    }

    /// `getFullscreenWheelScrollLines()`：有限数 → `max(1, min(100, floor))`；否则 `"auto"`。
    pub fn get_fullscreen_wheel_scroll_lines(&self) -> WheelScrollLines {
        self.with_settings(|settings| match settings.fullscreen_wheel_scroll_lines {
            Some(FullscreenWheelScrollLines::Lines(lines)) if lines.is_finite() => {
                WheelScrollLines::Fixed(js_max(1.0, js_min(100.0, js_floor(lines))))
            }
            _ => match SETTINGS_DEFAULTS.fullscreen_wheel_scroll_lines {
                FullscreenWheelScrollLines::Auto => WheelScrollLines::Auto,
                FullscreenWheelScrollLines::Lines(lines) => WheelScrollLines::Fixed(lines),
            },
        })
    }

    /// `setFullscreenWheelScrollLines(lines)`。
    pub fn set_fullscreen_wheel_scroll_lines(&self, lines: WheelScrollLines) {
        let value = match lines {
            WheelScrollLines::Auto => FullscreenWheelScrollLines::Auto,
            WheelScrollLines::Fixed(lines) => {
                FullscreenWheelScrollLines::Lines(js_max(1.0, js_min(100.0, js_floor(lines))))
            }
        };
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.fullscreen_wheel_scroll_lines = Some(value);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("fullscreenWheelScrollLines");
            mark_modified(state, "fullscreenWheelScrollLines", None);
        });
    }

    /// `getImageAutoResize()`。
    pub fn get_image_auto_resize(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["images"],
                "autoResize",
                settings
                    .images
                    .as_ref()
                    .and_then(|images| images.auto_resize),
                SETTINGS_DEFAULTS.images.auto_resize,
            )
        })
    }

    /// `setImageAutoResize(enabled)`。
    ///
    /// # Errors
    ///
    /// `images` 是 truthy 的原始值时返回 `Cannot create property 'autoResize' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_image_auto_resize(&self, enabled: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("images", "autoResize", false, |state| {
            state
                .global_settings
                .typed
                .images
                .get_or_insert_with(ImageSettings::default)
                .auto_resize = Some(enabled);
            state.global_settings.typed.extra.shift_remove("images");
            mark_modified(state, "images", Some("autoResize"));
        })
    }

    /// `getBlockImages()`。
    pub fn get_block_images(&self) -> bool {
        self.with_settings(|settings| {
            nested_boolean_setting(
                settings,
                &["images"],
                "blockImages",
                settings
                    .images
                    .as_ref()
                    .and_then(|images| images.block_images),
                SETTINGS_DEFAULTS.images.block_images,
            )
        })
    }

    /// `setBlockImages(blocked)`。
    ///
    /// # Errors
    ///
    /// `images` 是 truthy 的原始值时返回 `Cannot create property 'blockImages' on …`
    /// （TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_block_images(&self, blocked: bool) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("images", "blockImages", false, |state| {
            state
                .global_settings
                .typed
                .images
                .get_or_insert_with(ImageSettings::default)
                .block_images = Some(blocked);
            state.global_settings.typed.extra.shift_remove("images");
            mark_modified(state, "images", Some("blockImages"));
        })
    }
}
