//! The native terminal shares its initial language across both views.
use kiana_ai::types::{Model, ModelThinkingLevel};
use kiana_policy::PermissionMode;
use kiana_selectors::render_core::i18n::{Translator, builtin_pack, resolve_supported_locale};
use std::sync::OnceLock;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Locale {
    English,
    #[default]
    Chinese,
}

impl Locale {
    pub(crate) fn from_session(session: &kiana_session::AgentSession) -> Self {
        let settings = session.settings_manager().get_settings();
        let raw_ui = settings.raw("ui");
        let legacy = settings.raw("language");
        let environment = std::env::var("KIANA_LANG").ok();
        let preferences = [
            settings.ui.as_ref().and_then(|ui| ui.locale.as_deref()),
            raw_ui.as_ref().and_then(|ui| ui["locale"].as_str()),
            legacy.as_ref().and_then(|value| value.as_str()),
            environment.as_deref(),
        ];
        match preferences
            .into_iter()
            .flatten()
            .find_map(resolve_supported_locale)
        {
            Some("en") => Self::English,
            _ => Self::Chinese,
        }
    }

    pub(crate) fn text(self, key: &str) -> String {
        self.format(key, &[])
    }

    pub(crate) fn format(self, key: &str, params: &[(&str, &str)]) -> String {
        static CHINESE: OnceLock<Translator> = OnceLock::new();
        static ENGLISH: OnceLock<Translator> = OnceLock::new();
        let (locale, cache) = match self {
            Self::English => ("en", &ENGLISH),
            Self::Chinese => ("zh", &CHINESE),
        };
        cache
            .get_or_init(|| {
                let pack = builtin_pack(locale).expect("native terminal language is built in");
                let fallback = builtin_pack("en").expect("English catalog is built in");
                Translator::new(pack, fallback)
            })
            .t(key, params)
    }

    pub(crate) fn permission(self, mode: Option<PermissionMode>) -> String {
        if self == Self::Chinese
            && let Some(mode) = mode
        {
            return mode.ui_label().into();
        }
        let key = match mode {
            Some(PermissionMode::ReadOnly) => "shell.permission.read-only",
            Some(PermissionMode::Workspace) => "shell.permission.workspace",
            Some(PermissionMode::Default) => "shell.permission.default",
            Some(PermissionMode::AcceptEdits) => "shell.permission.accept-edits",
            Some(PermissionMode::BypassPermissions) => "shell.permission.bypass",
            None => "native.permission.off",
        };
        self.text(key)
    }

    pub(crate) fn title_waiting(self) -> String {
        self.text("native.title.waiting")
    }

    pub(crate) fn title_working(self, minutes: u64) -> String {
        if minutes == 0 {
            self.text("native.title.working")
        } else {
            self.format(
                "native.title.working_minutes",
                &[("minutes", &minutes.to_string())],
            )
        }
    }

    pub(crate) fn title_done(self) -> String {
        self.text("native.title.done")
    }

    pub(crate) fn title_needs(self, count: usize) -> String {
        self.format("native.title.needs", &[("count", &count.to_string())])
    }

    /// Agent 标签标题：等你确认优先于后台仍在运行的工作。
    pub(crate) fn agent_title(
        self,
        enabled: bool,
        waiting: bool,
        busy: bool,
        minutes: u64,
    ) -> Option<String> {
        if !enabled {
            return None;
        }
        Some(if waiting {
            self.title_waiting()
        } else if busy {
            self.title_working(minutes)
        } else {
            self.title_done()
        })
    }

    /// Work 标签标题：待处理决定优先于正在做的工作。
    pub(crate) fn work_title(
        self,
        enabled: bool,
        pending: usize,
        working: bool,
        minutes: u64,
    ) -> Option<String> {
        if !enabled {
            return None;
        }
        Some(if pending > 0 {
            self.title_needs(pending)
        } else if working {
            self.title_working(minutes)
        } else {
            self.title_done()
        })
    }

    pub(crate) fn effort(self, effort: ModelThinkingLevel) -> String {
        use ModelThinkingLevel::*;
        let key = match effort {
            Off => return self.text("shell.effort.off"),
            Minimal => "shell.effort.minimal",
            Low => "shell.effort.low",
            Medium => "shell.effort.medium",
            High => "shell.effort.high",
            Xhigh => "shell.effort.xhigh",
            Max => "shell.effort.max",
        };
        self.format("native.thinking", &[("level", &self.text(key))])
    }

    /// 模型不能关闭思考时，最低档直接显示「最少思考」。
    pub(crate) fn effort_for(self, model: Option<&Model>, effort: ModelThinkingLevel) -> String {
        if model.is_some_and(|model| super::model_catalog::is_minimum_thinking_level(model, effort))
        {
            return self.text("shell.effort.minimum");
        }
        self.effort(effort)
    }
}
