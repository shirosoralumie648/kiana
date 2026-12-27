//! 规则列表的只读视图：把当前生效的规则整理成 `RuleInfo`，并返回发现诊断。

use globset::GlobBuilder;
use kiana_config::settings::SettingsManager;
use kiana_core::diagnostics::ResourceDiagnostic;
use serde::Serialize;

use super::super::{InstructionOrigin, InstructionsConfig, load_root_instructions};

/// 规则列表里一条规则的来源分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleOrigin {
    /// 项目规则：`.kiana/rules` 与根 `AGENTS.md`/`CLAUDE.md`。
    Project,
    /// 全局规则：`<agentDir>/rules` 与 `<agentDir>` 的根指令文件。
    Global,
    /// `.claude/rules` 里的 Claude 格式规则。
    Claude,
}

/// 规则列表的一条只读条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleInfo {
    /// 规则文件的绝对路径。
    pub path: String,
    /// 规则来源分类。
    pub origin: RuleOrigin,
    /// `paths` 里原样的匹配模式；开场规则为空。
    pub patterns: Vec<String>,
    /// 没有 `paths`、随根指令一起加载的开场规则。
    pub eager: bool,
    /// 截断前的解码字节数。
    pub bytes: usize,
}

/// 列出当前生效的规则：开场规则（无 `paths` 的规则文件和根 `AGENTS.md`/`CLAUDE.md`）
/// 与按路径规则，并返回发现时的诊断。
pub fn list_rules(
    cwd: &str,
    agent_dir: &str,
    settings: &SettingsManager,
) -> (Vec<RuleInfo>, Vec<ResourceDiagnostic>) {
    let (config, diagnostics) = InstructionsConfig::from_settings(settings);
    if !config.enabled {
        return (Vec::new(), diagnostics);
    }
    let (result, path_rules) = load_root_instructions(
        cwd,
        agent_dir,
        &[],
        settings.is_project_trusted(),
        config,
        diagnostics,
    );
    let mut rules = Vec::new();
    for file in &result.files {
        if let Some(origin) = rule_origin(&file.path, file.origin) {
            rules.push(RuleInfo {
                path: file.path.clone(),
                origin,
                patterns: Vec::new(),
                eager: true,
                bytes: file.original_bytes,
            });
        }
    }
    for rule in &path_rules.rules {
        if let Some(origin) = rule_origin(&rule.file.path, rule.file.origin) {
            rules.push(RuleInfo {
                path: rule.file.path.clone(),
                origin,
                patterns: rule.patterns.clone(),
                eager: false,
                bytes: rule.file.original_bytes,
            });
        }
    }
    (rules, result.diagnostics)
}

/// 校验一条 `paths` glob 能否编译。
pub fn validate_rule_pattern(pattern: &str) -> Result<(), String> {
    if pattern.trim().is_empty() {
        return Err("pattern is empty".to_owned());
    }
    match GlobBuilder::new(pattern).literal_separator(false).build() {
        Ok(_) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn rule_origin(path: &str, origin: InstructionOrigin) -> Option<RuleOrigin> {
    match origin {
        InstructionOrigin::User | InstructionOrigin::UserRule => Some(RuleOrigin::Global),
        InstructionOrigin::Project => Some(RuleOrigin::Project),
        InstructionOrigin::Rule => Some(if path.replace('\\', "/").contains("/.claude/rules/") {
            RuleOrigin::Claude
        } else {
            RuleOrigin::Project
        }),
        _ => None,
    }
}
