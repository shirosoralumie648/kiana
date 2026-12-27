//! 权限策略与决策引擎。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use crate::cedar_engine::CedarPrincipal;
use crate::mode::PermissionMode;
use crate::path_glob::PathGlobPattern;
use crate::read_only::ReadOnlyShellConfig;
use crate::request::ActionKind;
use crate::rule_parse::RuleDiagnostic;

mod engine;
mod engine_settings;
mod evaluate;
mod mode_decision;
mod network_domains;
mod rule_domain;
mod rule_matching;
mod rule_serialization;
mod rule_settings;
mod rules;
mod session_rules;
mod tool_authorization;

pub use network_domains::{
    NetworkDomainSuggestion, OneShotNetworkGrant, ProjectDomainGrant, looks_like_network_failure,
    network_pattern_matches, package_preset, suggest_network_domains, validate_exact_domain,
};
use rule_settings::parse_policy_rule_spec;

/// 单条规则的决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuleDecision {
    /// 放行。
    Allow,
    /// 询问。
    Ask,
    /// 拒绝。
    Deny,
}

impl RuleDecision {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

/// 一条权限规则。
///
/// 规则按 `Deny` → `Ask` → `Allow` 的顺序匹配，显式拒绝永远优先。`CommandPrefix`
/// 只对简单命令生效（见 `crate::command`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionRule {
    /// 按工具名匹配；支持开头/结尾的 `*`（`mcp__*`、`*__read`、`*`）。
    Tool {
        /// 工具名模式。
        pattern: String,
        /// 决策。
        decision: RuleDecision,
        /// 展示给用户/模型的原因。
        reason: Option<String>,
    },
    /// 按命令前缀匹配；只对简单命令生效。
    CommandPrefix {
        /// 命令前缀词。
        tokens: Vec<String>,
        /// 决策。
        decision: RuleDecision,
        /// 原因。
        reason: Option<String>,
    },
    /// 按路径前缀匹配。
    PathPrefix {
        /// 路径前缀。
        prefix: PathBuf,
        /// 仅对这些动作生效。`None` 表示任意动作（CLI/settings 显式配置的路径规则）；
        /// 审批生成的规则只作用于当初批准的动作，避免「允许写这个文件」连带放行
        /// shell/MCP 对该路径的访问。
        actions: Option<Vec<ActionKind>>,
        /// 决策。
        decision: RuleDecision,
        /// 原因。
        reason: Option<String>,
    },
    /// 按路径 glob 和动作匹配。
    PathGlob {
        /// 路径模式及其适用的动作。
        pattern: PathGlobPattern,
        /// 决策。
        decision: RuleDecision,
        /// 原因。
        reason: Option<String>,
    },
    /// 按网络请求的精确主机名或 `*.` 子域模式匹配。
    Domain {
        /// 主机名或子域模式。
        host: String,
        /// 决策。
        decision: RuleDecision,
        /// 原因。
        reason: Option<String>,
    },
    /// 按完整命令精确匹配。
    ///
    /// 复合命令（`echo a; rm -rf ./build`）不能安全地退化成前缀规则，所以「总是允许」
    /// 会生成一条精确命令规则。Allow 比较含 `shellCommandPrefix` 的完整原文，
    /// 要求两侧 `trim` 后完全相等。Ask 和 Deny 对单条命令也检查复合脚本中
    /// 的每次调用，参数个数和内容都必须匹配。
    ExactCommand {
        /// 完整命令文本。
        command: String,
        /// 决策。
        decision: RuleDecision,
        /// 原因。
        reason: Option<String>,
    },
    /// 按命令通配模式匹配（`*` 匹配任意字符序列）。
    ///
    /// 与 [`Self::CommandPrefix`] 的区别：通配规则显式声明了通配位置，例如
    /// `git status*` 只匹配以该前缀开头的命令，`git *` 只匹配 `git` 及其参数。
    /// Allow 同样只对**单一简单命令**生效；复合命令里的任一段只用于 Ask/Deny。
    CommandWildcard {
        /// 通配模式（含 `*`）。
        pattern: String,
        /// 决策。
        decision: RuleDecision,
        /// 原因。
        reason: Option<String>,
    },
    /// 按完整 argv（可执行文件 + 全部参数）精确匹配。
    ///
    /// 「总是允许这条精确命令」写回 settings 的形态：
    /// `{"argv": ["python3", "script.py"], "decision": "allow"}`。匹配要求 shell 词法
    /// 归一化后的 argv 与规则**完全相等**。Allow 只对单一简单命令生效。
    /// Ask 和 Deny 按各自的 shell 方言识别每一段调用及常见包装器。
    ///
    /// 与 [`Self::ExactCommand`] 的区别在于后者的 Allow 比较原始命令文本，
    /// 本规则的 Allow 按词法比较，等价的引号和空白不改变 argv。
    ///
    /// Allow 型规则可以覆盖「内联解释器脚本」这一类分析不完整：用户批准的就是这段
    /// 字面代码。变量展开等其它分析不完整、网络访问、危险命令与不可信 shell 分析仍
    /// 不可覆盖，见 `precise_allow_rule_blocked`。
    ExactArgv {
        /// 完整 argv；第一个元素是可执行文件，其余是参数。
        argv: Vec<String>,
        /// 决策。
        decision: RuleDecision,
        /// 原因。
        reason: Option<String>,
    },
    /// 用户通过「总是允许」显式批准生成的规则。
    ///
    /// 包装的规则保持原有匹配语义（[`Self::Tool`]/[`Self::CommandPrefix`]/...），但：
    ///
    /// - `builtin` 记录生成规则时的工具来源，匹配时要求请求来源相同。扩展/SDK 工具可以
    ///   覆盖内建名（自定义 `edit`），没有这个约束时一条 `Tool{"edit", Allow}` 会在之后
    ///   放行真正的内建 `edit`，在 read-only 模式下也一样；
    /// - 引擎在 `Ask` 规则与 shell 分析检查**之前**应用它：用户已经对同一规则明确选择
    ///   「总是允许」，之后不能因为配置里的 `Ask` 规则再次询问。`Deny` 规则、灾难性
    ///   命令检查与 `.git`/`.kiana` 受保护目录检查仍然先执行。
    Approved {
        /// 包装的底层规则。
        rule: Box<PermissionRule>,
        /// 生成规则时的工具来源（`true` = 内建工具）。
        builtin: bool,
    },
}

/// 权限策略。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionPolicy {
    /// 当前模式。
    pub mode: PermissionMode,
    /// 工作区根；`accept-edits` 用它们判断“区内写”。
    pub workspace_roots: Vec<PathBuf>,
    /// 规则。
    pub rules: Vec<PermissionRule>,
}

impl PermissionPolicy {
    /// 用单个工作区根构造。
    pub fn new(mode: PermissionMode, cwd: impl Into<PathBuf>) -> Self {
        Self {
            mode,
            workspace_roots: vec![cwd.into()],
            rules: Vec::new(),
        }
    }

    /// 替换工作区根。
    pub fn with_workspace_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.workspace_roots = roots;
        self
    }

    /// 追加规则。
    pub fn with_rule(mut self, rule: PermissionRule) -> Self {
        self.rules.push(rule);
        self
    }

    /// 批量追加规则。
    pub fn with_rules(mut self, rules: impl IntoIterator<Item = PermissionRule>) -> Self {
        self.rules.extend(rules);
        self
    }
}

/// 单次调用的权限结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    /// 允许。
    Allow {
        /// 原因（规则/模式）。
        reason: String,
    },
    /// 需要询问用户。
    Ask {
        /// 给确认对话框的说明（可以包含完整命令/路径，只用于 UI）。
        prompt: String,
        /// 决策原因（模式/规则/安全策略）；用于审计事件，不含完整参数。
        reason: String,
    },
    /// 拒绝。
    Deny {
        /// 给模型/用户的拒绝原因。
        reason: String,
    },
}

impl PermissionDecision {
    /// 是否允许。
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    /// 是否需要询问。
    pub fn is_ask(&self) -> bool {
        matches!(self, Self::Ask { .. })
    }

    /// 是否拒绝。
    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }

    /// 原因/提示文本。
    pub fn text(&self) -> &str {
        match self {
            Self::Allow { reason } | Self::Deny { reason } => reason,
            Self::Ask { prompt, .. } => prompt,
        }
    }

    /// 决策原因（`Ask` 不含完整参数，用于事件/审计）。
    pub fn reason(&self) -> &str {
        match self {
            Self::Allow { reason } | Self::Deny { reason } => reason,
            Self::Ask { reason, .. } => reason,
        }
    }
}

/// 命令行传入的权限覆盖项。
///
/// 与 settings 里的 `permissions` 对象一起交给
/// [`PermissionEngine::from_settings_and_flags`]。优先级：命令行 > settings > 环境变量；
/// `Deny` 规则永远优先于 `Allow`，与运行时一致。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionFlags {
    /// `--permission-mode`。
    pub mode: Option<PermissionMode>,
    /// `--allow`，每条是 [`parse_cli_rule`] 接受的规则文本。
    pub allow: Vec<String>,
    /// `--deny`，每条是 [`parse_cli_rule`] 接受的规则文本。
    pub deny: Vec<String>,
    /// `--ask`，命中时请求审批。
    pub ask: Vec<String>,
    /// `--add-dir`，追加到可写工作区根。
    pub add_dirs: Vec<PathBuf>,
}

/// 权限引擎：策略 + 本会话已批准的 key。
#[derive(Debug)]
pub struct PermissionEngine {
    policy: RwLock<PermissionPolicy>,
    read_only_shell: RwLock<ReadOnlyShellConfig>,
    session_allow: Mutex<session_rules::SessionRules>,
    network_once: Mutex<std::collections::HashMap<String, OneShotNetworkGrant>>,
    project_network_domains: Mutex<Vec<ProjectDomainGrant>>,
    glob_home: Option<PathBuf>,
    glob_diagnostics: Mutex<Vec<RuleDiagnostic>>,
    /// 设置和命令行条目的解析诊断。
    parse_diagnostics: Mutex<Vec<RuleDiagnostic>>,
    /// 与策略中的规则一一对应。仅设置规则带键路径。
    rule_keys: Mutex<Vec<Option<String>>>,
    /// managed policy 的 `disableBypassPermissionsMode`：为真时任何路径都不能进入
    /// `bypass`（settings、`--permission-mode bypass`、运行期 `set_mode`）。
    bypass_disabled: bool,
    /// `permissions.blockReadsOutsideWorkingDirectories`：读越界直接 Deny。
    block_reads_outside_workspace: bool,
    /// `permissions.blockWritesOutsideWorkingDirectories`：写越界直接 Deny。
    block_writes_outside_workspace: bool,
    /// `permissions.denyInsteadOfPrompting`：所有 Ask 改写为 Deny。
    deny_instead_of_prompting: bool,
    authorization: Option<Arc<Result<tool_authorization::ToolAuthorization, String>>>,
    authorization_caller: Option<CedarPrincipal>,
}

/// 解析命令行 `--allow` / `--deny` 的规则文本。
pub fn parse_cli_rule(spec: &str, decision: RuleDecision) -> Option<PermissionRule> {
    let outcome = parse_policy_rule_spec(spec, decision);
    if outcome
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "invalid-domain")
    {
        return None;
    }
    outcome.rule
}

#[cfg(test)]
mod tests;
