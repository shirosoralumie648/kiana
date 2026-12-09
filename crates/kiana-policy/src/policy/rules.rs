use std::path::PathBuf;

use crate::path_glob::{PathGlobPattern, parse_glob};
use crate::request::{ActionKind, PermissionRequest};

use super::rule_domain::validate_domain_pattern;
use super::rule_matching::{precise_allow_rule_blocked, single_simple_command_words};
use super::{PermissionRule, RuleDecision};

impl PermissionRule {
    /// 工具名规则。
    pub fn tool(pattern: impl Into<String>, decision: RuleDecision) -> Self {
        Self::Tool {
            pattern: pattern.into(),
            decision,
            reason: None,
        }
    }

    /// 命令前缀规则。
    pub fn command(tokens: Vec<String>, decision: RuleDecision) -> Self {
        Self::CommandPrefix {
            tokens,
            decision,
            reason: None,
        }
    }

    /// 路径前缀规则。
    pub fn path(prefix: impl Into<PathBuf>, decision: RuleDecision) -> Self {
        Self::PathPrefix {
            prefix: prefix.into(),
            actions: None,
            decision,
            reason: None,
        }
    }

    /// 路径 glob 规则。
    pub fn path_glob(
        actions: Vec<ActionKind>,
        glob: impl Into<String>,
        decision: RuleDecision,
    ) -> Self {
        let glob = glob.into();
        let pattern = parse_glob(&glob, actions.clone())
            .unwrap_or_else(|_| PathGlobPattern::unparsed(glob, actions));
        Self::PathGlob {
            pattern,
            decision,
            reason: None,
        }
    }

    /// 构造域名规则。无效模式保留原文，匹配时拒绝将其作为授权。
    pub fn domain(host: impl AsRef<str>, decision: RuleDecision) -> Self {
        let host = host.as_ref();
        Self::Domain {
            host: validate_domain_pattern(host).unwrap_or_else(|_| host.to_owned()),
            decision,
            reason: None,
        }
    }

    /// 完整命令规则。
    pub fn exact_command(command: impl Into<String>, decision: RuleDecision) -> Self {
        Self::ExactCommand {
            command: command.into(),
            decision,
            reason: None,
        }
    }

    /// 命令通配规则（`*` 匹配任意字符序列）。
    pub fn wildcard_command(pattern: impl Into<String>, decision: RuleDecision) -> Self {
        Self::CommandWildcard {
            pattern: pattern.into(),
            decision,
            reason: None,
        }
    }

    /// 精确 argv 规则（「总是允许这条精确命令」）。
    pub fn exact_argv(argv: Vec<String>, decision: RuleDecision) -> Self {
        Self::ExactArgv {
            argv,
            decision,
            reason: None,
        }
    }

    /// 从一次请求生成精确 argv 规则；无法精确表达时返回 `None`。
    ///
    /// 只有单一简单命令能用一条 argv 规则表达：复合命令、重定向、命令替换、未闭合
    /// 引号（shell 分析不可信）都返回 `None`，调用方必须继续原有的审批交互，**不能**
    /// 退化到前缀规则——那会扩大权限。
    ///
    /// Allow 型规则还会跳过网络访问、危险命令与不可信 shell：这类规则在匹配时永远
    /// 不会生效，写回配置只会造成「批准了却仍然询问」的假象。
    pub fn exact_argv_for(request: &PermissionRequest, decision: RuleDecision) -> Option<Self> {
        let argv = single_simple_command_words(request)?;
        if argv.is_empty() || argv.iter().any(String::is_empty) {
            return None;
        }
        if decision == RuleDecision::Allow && precise_allow_rule_blocked(request) {
            return None;
        }
        Some(Self::ExactArgv {
            argv: argv.to_vec(),
            decision,
            reason: None,
        })
    }

    /// 补充原因。
    pub fn with_reason(self, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        match self {
            Self::Approved { rule, builtin } => Self::Approved {
                rule: Box::new(rule.with_reason(reason)),
                builtin,
            },
            mut rule => {
                match &mut rule {
                    Self::Tool { reason: slot, .. }
                    | Self::CommandPrefix { reason: slot, .. }
                    | Self::PathPrefix { reason: slot, .. }
                    | Self::PathGlob { reason: slot, .. }
                    | Self::Domain { reason: slot, .. }
                    | Self::ExactCommand { reason: slot, .. }
                    | Self::CommandWildcard { reason: slot, .. }
                    | Self::ExactArgv { reason: slot, .. } => *slot = Some(reason),
                    Self::Approved { .. } => unreachable!("handled above"),
                }
                rule
            }
        }
    }

    /// 规则的决策。
    pub fn decision(&self) -> RuleDecision {
        match self {
            Self::Tool { decision, .. }
            | Self::CommandPrefix { decision, .. }
            | Self::PathPrefix { decision, .. }
            | Self::PathGlob { decision, .. }
            | Self::Domain { decision, .. }
            | Self::ExactCommand { decision, .. }
            | Self::CommandWildcard { decision, .. }
            | Self::ExactArgv { decision, .. } => *decision,
            Self::Approved { rule, .. } => rule.decision(),
        }
    }

    /// 是否是「总是允许」审批生成的规则。
    pub fn is_approved(&self) -> bool {
        matches!(self, Self::Approved { .. })
    }

    /// 规则的规范显示文本。决策和原因由调用方单独处理。
    pub fn display_text(&self) -> String {
        let action_names = |actions: &[ActionKind]| {
            actions
                .iter()
                .map(|action| action.as_str())
                .collect::<Vec<_>>()
                .join(",")
        };
        match self {
            Self::Tool { pattern, .. } => format!("tool:{pattern}"),
            Self::CommandPrefix { tokens, .. } => format!("command:{}", tokens.join(" ")),
            Self::PathPrefix {
                prefix, actions, ..
            } => match actions {
                Some(actions) => format!(
                    "path:actions={}:{}",
                    action_names(actions),
                    prefix.display()
                ),
                None => format!("path:{}", prefix.display()),
            },
            Self::PathGlob { pattern, .. } => {
                format!(
                    "glob:actions={}:{}",
                    action_names(pattern.actions()),
                    pattern.source()
                )
            }
            Self::Domain { host, .. } => format!("domain:{host}"),
            Self::ExactCommand { command, .. } => format!("exact:{command}"),
            Self::CommandWildcard { pattern, .. } => format!("wildcard:{pattern}"),
            Self::ExactArgv { argv, .. } => format!("argv:{}", argv.join(" ")),
            Self::Approved { rule, .. } => format!("approved:{}", rule.display_text()),
        }
    }

    pub(super) fn reason(&self) -> Option<&str> {
        match self {
            Self::Tool { reason, .. }
            | Self::CommandPrefix { reason, .. }
            | Self::PathPrefix { reason, .. }
            | Self::PathGlob { reason, .. }
            | Self::Domain { reason, .. }
            | Self::ExactCommand { reason, .. }
            | Self::CommandWildcard { reason, .. }
            | Self::ExactArgv { reason, .. } => reason.as_deref(),
            Self::Approved { rule, .. } => rule.reason(),
        }
    }
}
