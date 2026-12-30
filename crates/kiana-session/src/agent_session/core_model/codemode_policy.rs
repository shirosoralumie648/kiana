//! 按模型名单决定新会话是否自动激活 codemode，保留显式配置、历史和关闭优先。

use super::*;
use kiana_config::settings::tools::apply_tool_modifiers;
use kiana_session_core::session_manager::SessionEntry;
use kiana_tools::index::model_matches_pattern;

/// 默认开启 codemode 的模型模式，支持模型 id 或 `provider/id`，支持 `*`。
/// 先留空，等 #390 真实对比确认“通过率不降、token 明显更低”后由协调者填写。
pub(super) const CODEMODE_DEFAULT_ON_MODELS: &[&str] = &[];
const CODEMODE_TOOL_NAME: &str = "codemode";

struct CodemodeAutoActivation<'a> {
    active_tool_names: &'a [String],
    uses_default_tools: bool,
    default_tools: Option<&'a [String]>,
    cli_modifiers: &'a [String],
    allowed: bool,
    registered: bool,
    has_history: bool,
    prompt_snapshot_frozen: bool,
    model: Option<(&'a str, &'a str)>,
    patterns: &'a [&'a str],
}

fn codemode_default_on_model(provider: &str, id: &str, patterns: &[&str]) -> bool {
    let qualified = format!("{provider}/{id}");
    patterns.iter().any(|pattern| {
        model_matches_pattern(pattern, id) || model_matches_pattern(pattern, &qualified)
    })
}

fn should_auto_activate_codemode(input: &CodemodeAutoActivation<'_>) -> bool {
    if input
        .active_tool_names
        .iter()
        .any(|name| name == CODEMODE_TOOL_NAME)
        || !input.uses_default_tools
        || input.has_history
        || input.prompt_snapshot_frozen
        || !input.allowed
        || !input.registered
        || input
            .default_tools
            .is_some_and(|tools| !tools.iter().any(|name| name == CODEMODE_TOOL_NAME))
    {
        return false;
    }
    let Some((provider, id)) = input.model else {
        return false;
    };
    if !codemode_default_on_model(provider, id, input.patterns) {
        return false;
    }
    let base = [CODEMODE_TOOL_NAME.to_string()];
    apply_tool_modifiers(&base, input.cli_modifiers)
        .iter()
        .any(|name| name == CODEMODE_TOOL_NAME)
}

impl Core {
    /// 初始构建时按模型名单决定是否自动激活 codemode；显式配置、已有历史或冻结快照不覆盖。
    pub(in crate::agent_session) fn maybe_auto_activate_codemode(
        &self,
        active_tool_names: &mut Vec<String>,
    ) {
        self.ensure_prompt_snapshot_loaded();
        let default_tools = self.settings_manager.get_default_tools();
        let model = self.current_model();
        let has_history = self
            .branch()
            .iter()
            .any(|entry| matches!(entry, SessionEntry::Message(_)));
        let registered = self.runner().is_some_and(|runner| {
            runner
                .get_all_registered_tools()
                .iter()
                .any(|tool| tool.definition.name.as_str() == CODEMODE_TOOL_NAME)
        });
        let input = CodemodeAutoActivation {
            active_tool_names,
            uses_default_tools: self.uses_default_tools,
            default_tools: default_tools.as_deref(),
            cli_modifiers: &self.default_tool_modifiers,
            allowed: self.is_allowed_tool(CODEMODE_TOOL_NAME),
            registered,
            has_history,
            prompt_snapshot_frozen: self.prompt_snapshot_frozen(),
            model: model
                .as_ref()
                .map(|model| (model.provider.as_str(), model.id.as_str())),
            patterns: CODEMODE_DEFAULT_ON_MODELS,
        };
        if should_auto_activate_codemode(&input) {
            active_tool_names.push(CODEMODE_TOOL_NAME.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(model: Option<(&'a str, &'a str)>) -> CodemodeAutoActivation<'a> {
        CodemodeAutoActivation {
            active_tool_names: &[],
            uses_default_tools: true,
            default_tools: None,
            cli_modifiers: &[],
            allowed: true,
            registered: true,
            has_history: false,
            prompt_snapshot_frozen: false,
            model,
            patterns: &["approved", "acme/qualified-*", "wild-*"],
        }
    }

    #[test]
    fn approved_models_match_id_provider_and_wildcard() {
        assert!(codemode_default_on_model(
            "acme",
            "approved",
            &["approved", "acme/qualified-*", "wild-*"]
        ));
        assert!(codemode_default_on_model(
            "acme",
            "qualified-1",
            &["approved", "acme/qualified-*", "wild-*"]
        ));
        assert!(codemode_default_on_model(
            "other",
            "wild-card",
            &["approved", "acme/qualified-*", "wild-*"]
        ));
        assert!(!codemode_default_on_model(
            "acme",
            "other",
            &["approved", "acme/qualified-*", "wild-*"]
        ));
        assert!(CODEMODE_DEFAULT_ON_MODELS.is_empty());
    }

    #[test]
    fn guards_keep_codemode_off() {
        let model = Some(("acme", "approved"));
        assert!(should_auto_activate_codemode(&input(model)));
        let active = ["codemode".to_string()];
        let configured = ["read".to_string()];
        let cli_off = ["-codemode".to_string()];
        let cases = [
            CodemodeAutoActivation {
                active_tool_names: &active,
                ..input(model)
            },
            CodemodeAutoActivation {
                uses_default_tools: false,
                ..input(model)
            },
            CodemodeAutoActivation {
                default_tools: Some(&configured),
                ..input(model)
            },
            CodemodeAutoActivation {
                cli_modifiers: &cli_off,
                ..input(model)
            },
            CodemodeAutoActivation {
                allowed: false,
                ..input(model)
            },
            CodemodeAutoActivation {
                registered: false,
                ..input(model)
            },
            CodemodeAutoActivation {
                has_history: true,
                ..input(model)
            },
            CodemodeAutoActivation {
                prompt_snapshot_frozen: true,
                ..input(model)
            },
            CodemodeAutoActivation {
                model: None,
                ..input(None)
            },
            CodemodeAutoActivation {
                model: Some(("acme", "other")),
                ..input(model)
            },
        ];
        for case in &cases {
            assert!(!should_auto_activate_codemode(case));
        }
    }
}
