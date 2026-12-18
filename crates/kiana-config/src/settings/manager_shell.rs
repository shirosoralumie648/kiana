//! 集中解析外部编辑器和 shell 相关设置，供启动子进程的上层按需读取。

use serde_json::Value;

use super::diagnostics::SettingsDiagnostic;
use super::manager::{SettingsManager, mark_modified};
use super::manager_state::ManagerState;
use super::raw_values::npm_command_setting;
use super::shell;
use super::shell::ShellSettings;

impl SettingsManager {
    /// `getExternalEditorCommand()`：配置值（非空）→ `$VISUAL` → `$EDITOR` → 平台默认。
    pub fn get_external_editor_command(&self) -> String {
        let configured = self.with_settings(|settings| settings.external_editor.clone());
        if let Some(editor) = configured
            && !kiana_json::js_trim(&editor).is_empty()
        {
            return editor;
        }
        let environment = std::env::var("VISUAL")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::env::var("EDITOR")
                    .ok()
                    .filter(|value| !value.is_empty())
            });
        if let Some(editor) = environment {
            return editor;
        }
        if cfg!(windows) {
            "notepad".to_string()
        } else {
            "nano".to_string()
        }
    }

    /// `setExternalEditorCommand(command)`（空值时回退到环境变量或平台默认）。
    pub fn set_external_editor_command(&self, command: Option<String>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.external_editor = command;
            state
                .global_settings
                .typed
                .extra
                .shift_remove("externalEditor");
            mark_modified(state, "externalEditor", None);
        });
    }

    /// 生效的 shell 设置，非法字段逐个回落默认值。
    pub fn get_shell_settings(&self) -> ShellSettings {
        self.get_shell_settings_with_diagnostics().0
    }

    /// 解析 shell 设置与读取旧别名时产生的 Warning。
    pub fn shell_settings_diagnostics(&self) -> Vec<SettingsDiagnostic> {
        self.get_shell_settings_with_diagnostics().1
    }

    /// 从同一份快照读出生效的 shell 设置及其 Warning。
    pub fn get_shell_settings_with_diagnostics(&self) -> (ShellSettings, Vec<SettingsDiagnostic>) {
        let state = self.read_state();
        let raw = state.raw_object_setting("shell");
        let (mut shell, mut diagnostics) =
            shell::parse_shell_settings(raw.as_ref(), &self.shared.agent_dir);
        let settings = state.settings();
        let canonical = |key| raw.as_ref().and_then(|shell| shell.get(key)).is_some();
        if !canonical("path")
            && let Some(path) = &settings.shell_path
        {
            shell.path = Some(shell::normalize_shell_path(path));
            diagnostics.push(shell::warning("shellPath is deprecated; use shell.path"));
        }
        if !canonical("commandPrefix")
            && let Some(prefix) = &settings.shell_command_prefix
        {
            shell.command_prefix = Some(prefix.clone());
            diagnostics.push(shell::warning(
                "shellCommandPrefix is deprecated; use shell.commandPrefix",
            ));
        }
        (shell, diagnostics)
    }

    /// `getShellPath()`：非空值经 `normalizePath`（展开 `~`）。
    pub fn get_shell_path(&self) -> Option<String> {
        self.get_shell_settings().path
    }

    /// `setShellPath(path)`（允许 `undefined`：写盘时该键被删除）。
    pub fn set_shell_path(&self, path: Option<String>) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "path", path.map(Value::String));
            state.global_settings.typed.shell_path = None;
            state.global_settings.typed.extra.shift_remove("shellPath");
            mark_modified(state, "shellPath", None);
        });
    }

    /// 写入 global 作用域的 `shell.login`。
    pub fn set_shell_login(&self, login: bool) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "login", Some(Value::Bool(login)))
        });
    }

    /// 写入 global 作用域的 `shell.persistCwd`。
    pub fn set_shell_persist_cwd(&self, persist_cwd: bool) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "persistCwd", Some(Value::Bool(persist_cwd)));
        });
    }

    /// `getShellCommandPrefix()`。
    pub fn get_shell_command_prefix(&self) -> Option<String> {
        self.get_shell_settings().command_prefix
    }

    /// `setShellCommandPrefix(prefix)`。
    pub fn set_shell_command_prefix(&self, prefix: Option<String>) {
        self.mutate_global_and_save(|state| {
            set_shell_member(state, "commandPrefix", prefix.map(Value::String));
            state.global_settings.typed.shell_command_prefix = None;
            state
                .global_settings
                .typed
                .extra
                .shift_remove("shellCommandPrefix");
            mark_modified(state, "shellCommandPrefix", None);
        });
    }

    /// `getNpmCommand()`。
    pub fn get_npm_command(&self) -> Option<Vec<String>> {
        self.with_settings(npm_command_setting)
    }

    /// `setNpmCommand(command)`。
    pub fn set_npm_command(&self, command: Option<Vec<String>>) {
        self.mutate_global_and_save(|state| {
            state.global_settings.typed.npm_command = command;
            state.global_settings.typed.extra.shift_remove("npmCommand");
            mark_modified(state, "npmCommand", None);
        });
    }
}

fn set_shell_member(state: &mut ManagerState, key: &str, value: Option<Value>) {
    let settings = &mut state.global_settings.typed;
    let extra = settings.extra.shift_remove("shell");
    let mut shell = match settings.shell.take().or(extra) {
        Some(Value::Object(shell)) => shell,
        _ => serde_json::Map::new(),
    };
    if let Some(value) = value {
        shell.insert(key.to_string(), value);
    } else {
        shell.shift_remove(key);
    }
    settings.shell = (!shell.is_empty()).then_some(Value::Object(shell));
    mark_modified(state, "shell", Some(key));
}
