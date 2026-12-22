//! 合成工作台、粘贴及显示选项，保留需要回报给界面的配置诊断。

use serde_json::Value;

use super::defaults::SETTINGS_DEFAULTS;
use super::diagnostics::SettingsDiagnostic;
use super::manager::{SettingsManager, mark_modified};
use super::manager_types::SettingsValueError;
use super::raw_values::{
    boolean_setting, bounded_setting_integer, js_floor, js_max, js_min, number_setting,
};
use super::schema::{
    AccessibilitySettings, DiffSettings, DoubleEscapeAction, MarkdownSettings,
    MermaidRenderingMode, PasteSettings, Settings, StatusLineSettings, TerminalTitleSettings,
    ThinkingDisplay, TreeFilterMode, UiSettings, WorkbenchSettings,
};

impl SettingsManager {
    /// Read the effective workbench mode. Read-only applies only to an enabled workbench.
    pub fn get_workbench_settings(&self) -> WorkbenchSettings {
        self.with_settings(|settings| {
            let Some(input) = &settings.workbench else {
                return WorkbenchSettings::default();
            };
            let enabled = input.enabled.unwrap_or_default();
            WorkbenchSettings {
                enabled,
                readonly: enabled && input.readonly.unwrap_or_default(),
            }
        })
    }

    /// A terminal read may contain several ordinary keystrokes. Fall back
    /// to timing only for consoles without a paste protocol or an explicit
    /// override for legacy bridges.
    pub fn unframed_paste_delay(&self, term: &str) -> Option<u64> {
        self.with_settings(|settings| {
            let paste = settings.ui.as_ref().and_then(|ui| ui.paste.as_ref());
            let framed = paste
                .and_then(|input| input.bracketed)
                .unwrap_or(!matches!(term, "dumb" | "linux" | "cons25" | "vt100"));
            let gap = paste.and_then(|input| input.burst_ms).unwrap_or(8);
            (!framed && gap > 0).then_some(gap.min(100))
        })
    }

    /// Read paste folding settings with validated thresholds.
    pub fn get_paste_settings(&self) -> PasteSettings {
        self.get_paste_settings_with_diagnostics().0
    }

    /// Read paste folding settings and any warnings from the same settings snapshot.
    pub fn get_paste_settings_with_diagnostics(&self) -> (PasteSettings, Vec<SettingsDiagnostic>) {
        self.with_settings(|settings| {
            let mut effective = PasteSettings::default();
            let mut diagnostics = Vec::new();
            if let Some(input) = settings.ui.as_ref().and_then(|ui| ui.paste.as_ref()) {
                effective.enabled = input.enabled.unwrap_or(effective.enabled);
                effective.max_lines = bounded_setting_integer(
                    input.raw("maxLines").as_ref(),
                    "ui.paste.maxLines",
                    effective.max_lines,
                    1,
                    u64::MAX,
                    &mut diagnostics,
                );
                effective.max_chars = bounded_setting_integer(
                    input.raw("maxChars").as_ref(),
                    "ui.paste.maxChars",
                    effective.max_chars,
                    1,
                    u64::MAX,
                    &mut diagnostics,
                );
            }
            (effective, diagnostics)
        })
    }

    /// Read effective diff rendering settings.
    pub fn get_diff_settings(&self) -> DiffSettings {
        self.with_settings(|settings| {
            let mut effective = DiffSettings::default();
            if let Some(input) = &settings.diff {
                effective.syntax_highlight =
                    input.syntax_highlight.unwrap_or(effective.syntax_highlight);
                effective.word_level = input.word_level.unwrap_or(effective.word_level);
                effective.context_lines = input.context_lines.unwrap_or(effective.context_lines);
                effective.show_line_numbers = input
                    .show_line_numbers
                    .unwrap_or(effective.show_line_numbers);
            }
            effective
        })
    }

    /// Read effective status line settings with a validated command timeout.
    pub fn get_status_line_settings(&self) -> StatusLineSettings {
        self.get_status_line_settings_with_diagnostics().0
    }

    /// Read status line settings and any warnings from the same settings snapshot.
    pub fn get_status_line_settings_with_diagnostics(
        &self,
    ) -> (StatusLineSettings, Vec<SettingsDiagnostic>) {
        self.with_settings(|settings| {
            let mut effective = StatusLineSettings::default();
            let mut diagnostics = Vec::new();
            if let Some(input) = &settings.status_line {
                effective.command.clone_from(&input.command);
                effective.kind = input.kind.unwrap_or(effective.kind);
                effective.items = input.items.clone().unwrap_or_default();
                effective.timeout_ms = bounded_setting_integer(
                    input.raw("timeoutMs").as_ref(),
                    "statusLine.timeoutMs",
                    effective.timeout_ms,
                    100,
                    30_000,
                    &mut diagnostics,
                );
                effective.refresh_interval_ms = input
                    .refresh_interval_ms
                    .unwrap_or(effective.refresh_interval_ms);
                effective.include_ops = input.include_ops.unwrap_or(effective.include_ops);
            }
            (effective, diagnostics)
        })
    }

    /// Read the effective terminal title switch and template.
    pub fn get_terminal_title_settings(&self) -> TerminalTitleSettings {
        self.with_settings(|settings| {
            let mut effective = TerminalTitleSettings::default();
            if let Some(input) = &settings.terminal_title {
                effective.enabled = input.enabled.unwrap_or(effective.enabled);
                if let Some(template) = &input.template {
                    effective.template.clone_from(template);
                }
            }
            effective
        })
    }

    /// Read effective accessibility settings, including the process override.
    pub fn get_accessibility_settings(&self) -> AccessibilitySettings {
        self.get_accessibility_settings_with_env(std::env::var("KIANA_A11Y").ok().as_deref())
    }

    /// Apply an explicit `KIANA_A11Y` value, or use settings when the variable is absent.
    pub fn get_accessibility_settings_with_env(
        &self,
        value: Option<&str>,
    ) -> AccessibilitySettings {
        let linear_mode = match value {
            Some(value) => {
                value == "1"
                    || value.eq_ignore_ascii_case("true")
                    || value.eq_ignore_ascii_case("yes")
            }
            None => self.with_settings(|settings| {
                settings
                    .accessibility
                    .as_ref()
                    .and_then(|input| input.linear_mode)
                    .unwrap_or_default()
            }),
        };
        AccessibilitySettings { linear_mode }
    }

    /// `getThemeSetting()`：只返回字符串值。
    pub fn get_theme_setting(&self) -> Option<String> {
        self.with_settings(|settings| settings.theme.clone())
    }

    /// `getTheme()`：含 `/` 的自动主题设置不当作固定主题。
    pub fn get_theme(&self) -> Option<String> {
        let theme = self.get_theme_setting();
        theme.filter(|theme| !theme.contains('/'))
    }

    /// `setTheme(theme)`。
    pub fn set_theme(&self, theme: String) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.theme = Some(theme);
            state.global_settings.typed.extra.shift_remove("theme");
            mark_modified(state, "theme", None);
        });
    }

    // -- ui ----------------------------------------------------------------

    /// The display preference does not change the model's reasoning effort.
    pub fn get_ui_thinking(&self) -> ThinkingDisplay {
        self.with_settings(|settings| {
            settings
                .ui
                .as_ref()
                .and_then(|ui| ui.thinking)
                .unwrap_or_default()
        })
    }

    /// `getUiLocale()`：界面语言标识。
    ///
    /// 优先取合并后可类型化的 `ui.locale`（`ui` 整体无法解析时回落到原始对象里的
    /// 字符串 `locale`）；空串或纯空白视为未设置。其次回退旧键 `language`（不在
    /// schema 中，只存在于 `extra`）；都没有时返回 `"en"`。
    pub fn get_ui_locale(&self) -> String {
        self.with_settings(|settings| {
            let locale = settings
                .ui
                .as_ref()
                .and_then(|ui| ui.locale.clone())
                .or_else(|| match settings.raw("ui") {
                    Some(Value::Object(ui)) => {
                        ui.get("locale").and_then(Value::as_str).map(str::to_string)
                    }
                    _ => None,
                });
            if let Some(locale) = locale
                && !locale.trim().is_empty()
            {
                return locale;
            }
            match settings.raw("language") {
                Some(Value::String(language)) if !language.trim().is_empty() => language,
                _ => "en".to_string(),
            }
        })
    }

    /// A project must not opt a user into sending an interrupted prompt.
    pub fn resume_interrupted(&self) -> bool {
        self.get_global_settings()
            .ui
            .and_then(|ui| ui.resume_interrupted)
            == Some(true)
    }

    /// Write only the user's default. Keep the rest of the UI object intact.
    pub fn set_resume_interrupted(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            let global = &mut state.global_settings.typed;
            global.extra.shift_remove("ui");
            let ui = global.ui.get_or_insert_with(Default::default);
            ui.extra.shift_remove("resumeInterrupted");
            ui.resume_interrupted = Some(enabled);
            mark_modified(state, "ui", None);
        });
    }

    /// `setUiLocale(locale)`：写全局 `ui.locale`，保留 `ui` 的其它字段。
    ///
    /// `ui` 之前是非法原始值（`null`/字符串/数组等）时，它保存在
    /// `global_settings.extra["ui"]`；这里随类型化写入一起删除，避免旧值继续写回。
    /// 整个 `ui` 对象按顶层字段写盘（不是逐子键合并），因此旧的非法值不会残留成
    /// 下标键。
    pub fn set_ui_locale(&self, locale: &str) {
        self.mutate_global_and_save(|state| {
            Self::assign_ui_locale(&mut state.global_settings.typed, locale);
            mark_modified(state, "ui", None);
        });
    }

    /// 保存界面语言到已覆盖此设置的项目，或在没有项目覆盖时写入全局配置。
    pub fn set_effective_ui_locale(&self, locale: &str) -> Result<(), SettingsValueError> {
        let project_has_override = {
            let state = self.read_state();
            let settings = &state.project_settings.typed;
            settings.extra.contains_key("ui")
                || settings
                    .ui
                    .as_ref()
                    .is_some_and(|ui| ui.locale.is_some() || ui.extra.contains_key("locale"))
        };
        if project_has_override {
            self.mutate_project_and_save("ui", |settings| {
                Self::assign_ui_locale(settings, locale);
            })
        } else {
            let mut state = self.write_state();
            self.mutate_global_locked(&mut state, |state| {
                Self::assign_ui_locale(&mut state.global_settings.typed, locale);
                mark_modified(state, "ui", None);
                true
            })?;
            Ok(())
        }
    }

    fn assign_ui_locale(settings: &mut Settings, locale: &str) {
        let ui = settings.ui.get_or_insert_with(UiSettings::default);
        ui.locale = Some(locale.to_string());
        ui.extra.shift_remove("locale");
        settings.extra.shift_remove("ui");
    }

    /// `getDoubleEscapeAction()`。
    pub fn get_double_escape_action(&self) -> DoubleEscapeAction {
        self.with_settings(|settings| {
            settings
                .double_escape_action
                .unwrap_or(SETTINGS_DEFAULTS.double_escape_action)
        })
    }

    /// `setDoubleEscapeAction(action)`。
    pub fn set_double_escape_action(&self, action: DoubleEscapeAction) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.double_escape_action = Some(action);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("doubleEscapeAction");
            mark_modified(state, "doubleEscapeAction", None);
        });
    }

    /// `getTreeFilterMode()`：合法值原样，其余 `"default"`。
    pub fn get_tree_filter_mode(&self) -> TreeFilterMode {
        self.with_settings(|settings| {
            settings
                .tree_filter_mode
                .unwrap_or(SETTINGS_DEFAULTS.tree_filter_mode)
        })
    }

    /// `setTreeFilterMode(mode)`。
    pub fn set_tree_filter_mode(&self, mode: TreeFilterMode) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.tree_filter_mode = Some(mode);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("treeFilterMode");
            mark_modified(state, "treeFilterMode", None);
        });
    }

    /// `getShowHardwareCursor()`：设置值优先；未配置时遵循 `KIANA_HARDWARE_CURSOR`，默认 `true`
    /// （与 `TuiBase::new` 一致，确保中文/CJK IME 候选窗准确跟随输入光标）。
    pub fn get_show_hardware_cursor(&self) -> bool {
        let env_value = std::env::var("KIANA_HARDWARE_CURSOR").ok();
        self.get_show_hardware_cursor_with_env(env_value.as_deref())
    }

    fn get_show_hardware_cursor_with_env(&self, env_value: Option<&str>) -> bool {
        self.with_settings(|settings| {
            let fallback = match env_value {
                Some(value) if value == "0" || value.eq_ignore_ascii_case("false") => false,
                Some(value) if value == "1" || value.eq_ignore_ascii_case("true") => true,
                _ => true,
            };
            boolean_setting(
                settings,
                "showHardwareCursor",
                settings.show_hardware_cursor,
                fallback,
            )
        })
    }

    /// `setShowHardwareCursor(enabled)`。
    pub fn set_show_hardware_cursor(&self, enabled: bool) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.show_hardware_cursor = Some(enabled);
            state
                .global_settings
                .typed
                .extra
                .shift_remove("showHardwareCursor");
            mark_modified(state, "showHardwareCursor", None);
        });
    }

    /// `getEditorPaddingX()`：读取时不 clamp。
    pub fn get_editor_padding_x(&self) -> f64 {
        self.with_settings(|settings| {
            number_setting(
                settings,
                "editorPaddingX",
                settings.editor_padding_x,
                SETTINGS_DEFAULTS.editor_padding_x,
            )
        })
    }

    /// `setEditorPaddingX(padding)`：写 `max(0, min(3, floor))`。
    pub fn set_editor_padding_x(&self, padding: f64) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.editor_padding_x =
                Some(js_max(0.0, js_min(3.0, js_floor(padding))));
            state
                .global_settings
                .typed
                .extra
                .shift_remove("editorPaddingX");
            mark_modified(state, "editorPaddingX", None);
        });
    }

    /// `getOutputPad()`：`0` 原样，其余 `1`。
    pub fn get_output_pad(&self) -> i64 {
        self.with_settings(|settings| {
            if settings.output_pad == Some(0.0) {
                0
            } else {
                SETTINGS_DEFAULTS.output_pad as i64
            }
        })
    }

    /// `setOutputPad(padding)`（`0` / `1`）。
    pub fn set_output_pad(&self, padding: i64) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.output_pad = Some(padding as f64);
            state.global_settings.typed.extra.shift_remove("outputPad");
            mark_modified(state, "outputPad", None);
        });
    }

    /// `getAutocompleteMaxVisible()`。
    pub fn get_autocomplete_max_visible(&self) -> f64 {
        self.with_settings(|settings| {
            number_setting(
                settings,
                "autocompleteMaxVisible",
                settings.autocomplete_max_visible,
                SETTINGS_DEFAULTS.autocomplete_max_visible,
            )
        })
    }

    /// `setAutocompleteMaxVisible(maxVisible)`：写 `max(3, min(20, floor))`。
    pub fn set_autocomplete_max_visible(&self, max_visible: f64) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.autocomplete_max_visible =
                Some(js_max(3.0, js_min(20.0, js_floor(max_visible))));
            state
                .global_settings
                .typed
                .extra
                .shift_remove("autocompleteMaxVisible");
            mark_modified(state, "autocompleteMaxVisible", None);
        });
    }

    /// `getCodeBlockIndent()`。
    pub fn get_code_block_indent(&self) -> String {
        self.with_settings(|settings| {
            settings
                .markdown
                .as_ref()
                .and_then(|markdown| markdown.code_block_indent.clone())
                .unwrap_or_else(|| SETTINGS_DEFAULTS.markdown.code_block_indent.to_string())
        })
    }

    /// `getMermaidRenderingMode()`：`"off"` / `"final"` 原样，其余 `"streaming"`。
    pub fn get_mermaid_rendering_mode(&self) -> MermaidRenderingMode {
        self.with_settings(|settings| {
            match settings
                .markdown
                .as_ref()
                .and_then(|markdown| markdown.mermaid)
            {
                Some(MermaidRenderingMode::Off) => MermaidRenderingMode::Off,
                Some(MermaidRenderingMode::Final) => MermaidRenderingMode::Final,
                _ => SETTINGS_DEFAULTS.markdown.mermaid,
            }
        })
    }

    /// `setMermaidRenderingMode(mode)`。
    ///
    /// TS 用 `markdown ??= {}`（只替换 `null`/缺失），因此 falsy 的原始值也不会被替换。
    ///
    /// # Errors
    ///
    /// `markdown` 是任何原始值（数字/字符串/布尔，含 `0`、`""`、`false`）时返回
    /// `Cannot create property 'mermaid' on …`（TS 严格模式的 `TypeError`），内存与磁盘不变。
    pub fn set_mermaid_rendering_mode(
        &self,
        mode: MermaidRenderingMode,
    ) -> Result<(), SettingsValueError> {
        self.mutate_global_nested_and_save("markdown", "mermaid", true, |state| {
            state
                .global_settings
                .typed
                .markdown
                .get_or_insert_with(MarkdownSettings::default)
                .mermaid = Some(mode);
            state.global_settings.typed.extra.shift_remove("markdown");
            mark_modified(state, "markdown", Some("mermaid"));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_cursor_defaults_to_true_and_honors_explicit_overrides() {
        let default_manager = SettingsManager::in_memory(Settings::default());
        assert!(default_manager.get_show_hardware_cursor_with_env(None));
        assert!(default_manager.get_show_hardware_cursor_with_env(Some("1")));
        assert!(!default_manager.get_show_hardware_cursor_with_env(Some("0")));
        assert!(!default_manager.get_show_hardware_cursor_with_env(Some("false")));

        let disabled = SettingsManager::in_memory(Settings {
            show_hardware_cursor: Some(false),
            ..Settings::default()
        });
        assert!(!disabled.get_show_hardware_cursor_with_env(None));
        assert!(!disabled.get_show_hardware_cursor_with_env(Some("1")));

        let enabled = SettingsManager::in_memory(Settings {
            show_hardware_cursor: Some(true),
            ..Settings::default()
        });
        assert!(enabled.get_show_hardware_cursor_with_env(Some("0")));
    }
}
