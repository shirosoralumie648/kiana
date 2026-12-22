//! How the terminal displays content already supplied by a model. No setting
//! here asks the provider for more reasoning or changes the request budget.
use indexmap::IndexMap;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::{FieldSchema, FieldTypeSchema, PasteSettingsInput, settings_enum, settings_object};

settings_enum! {
    #[derive(Default)]
    pub enum ThinkingDisplay {
        Hidden = "hidden",
        #[default]
        Collapsed = "collapsed",
        Expanded = "expanded",
    }
}

settings_enum! {
    #[derive(Default)]
    pub enum ToolDisplay {
        #[default]
        Compact = "compact",
        Grouped = "grouped",
        Detailed = "detailed",
    }
}
settings_enum! {
    #[derive(Default)]
    pub enum NotifyMode {
        #[default]
        Bell = "bell",
        Osc9 = "osc9",
        Command = "command",
        Off = "off",
    }
}
settings_enum! {
    #[derive(Default)]
    pub enum MouseMode {
        #[default]
        On = "on",
        Off = "off",
    }
}

settings_object! {
    /// `UiSettingsSchema`：TUI 界面相关设置。
    ///
    /// `locale`（界面语言标识，如 `"en"` / `"zh-CN"`）的字符串内容不做
    /// 白名单校验，由 `/settings` 与 i18n 层自行解释。旧键 `language` 不在 schema
    /// 里，`SettingsManager::get_ui_locale` 会在 `ui.locale` 缺失时回退读取它。
    pub struct UiSettings {
        locale: String = "locale",
        output_language: String = "outputLanguage",
        paste: PasteSettingsInput = "paste",
        thinking: ThinkingDisplay = "thinking",
        exit_transcript: bool = "exit_transcript",
        tools: ToolDisplay = "tools",
        notify: NotifyMode = "notify",
        notify_command: Vec<String> = "notifyCommand",
        mouse: MouseMode = "mouse",
        resume_interrupted: bool = "resumeInterrupted",
    }
}
