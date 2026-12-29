//! 项目规则列表的会话侧入口：按会话的 cwd、agent 目录和受信任状态列出生效规则。

use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_core::diagnostics::ResourceDiagnostic;

pub use kiana_resources::loader::instructions::{RuleInfo, RuleOrigin};

/// 一次规则列表快照：规则与发现时的诊断。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectRulesSnapshot {
    pub rules: Vec<RuleInfo>,
    pub diagnostics: Vec<ResourceDiagnostic>,
}

/// 按 cwd、agent 目录和受信任状态列出生效的规则。
pub fn list_project_rules(
    cwd: &str,
    agent_dir: &str,
    project_trusted: bool,
) -> ProjectRulesSnapshot {
    let settings = SettingsManager::create_with_options(
        cwd,
        agent_dir,
        SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    );
    list_project_rules_with_settings(cwd, agent_dir, &settings)
}

/// 用现成的设置管理器列出生效的规则。
pub fn list_project_rules_with_settings(
    cwd: &str,
    agent_dir: &str,
    settings: &SettingsManager,
) -> ProjectRulesSnapshot {
    let (rules, diagnostics) =
        kiana_resources::loader::instructions::list_rules(cwd, agent_dir, settings);
    ProjectRulesSnapshot { rules, diagnostics }
}

/// 校验一条 `paths` glob 能否编译。
pub fn validate_rule_pattern(pattern: &str) -> Result<(), String> {
    kiana_resources::loader::instructions::validate_rule_pattern(pattern)
}
